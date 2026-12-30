//! Which drives of this computer can be sorted. Only reads the system's table of mounts.
use std::{
    ffi::OsString,
    fs, io,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ext4,
    /// By `ntfs-3g`, the usual driver on Ubuntu 22.04.
    Ntfs,
    /// Might do, but the safety tests have not been run on it.
    Untested,
}

/// One mounted drive that can be written to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    /// Stays the same when the drive is mounted somewhere else.
    pub uuid: String,
    pub kind: Kind,
    /// What the system calls the kind.
    pub system_name: String,
}

pub fn drives() -> io::Result<Vec<Found>> {
    let by_uuid: Vec<_> = fs::read_dir("/dev/disk/by-uuid")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let device = fs::canonicalize(e.path()).ok()?;
            Some((device, e.file_name().into_string().ok()?))
        })
        .collect();
    let uuid = |source: &Path| {
        let device = fs::canonicalize(source).ok()?;
        Some(by_uuid.iter().find(|d| d.0 == device)?.1.clone())
    };
    Ok(read(&fs::read("/proc/self/mountinfo")?, uuid))
}

fn read(table: &[u8], uuid: impl Fn(&Path) -> Option<String>) -> Vec<Found> {
    // With the device and the part of it that is shown.
    let mut all = vec![];
    for line in table.split(|b| *b == b'\n') {
        let words: Vec<_> = line.split(|b| *b == b' ').collect();
        let Some(dash) = words.iter().position(|w| *w == b"-") else {
            continue;
        };
        let ([_, _, device, root, at, how, ..], [kind, source, more, ..]) =
            (&words[..dash], &words[dash + 1..])
        else {
            continue;
        };
        let path = plain_text(at);
        // Whatever was mounted here before is covered now.
        all.retain(|(_, f): &(_, Found)| f.path != path);
        let is_ro = |o: &[u8]| o.split(|b| *b == b',').any(|o| o == b"ro");
        let part_of_it = *root != b"/" && *kind != b"btrfs";
        if is_ro(how) || is_ro(more) || part_of_it || of_system(&path) || !known(kind) {
            continue;
        }
        let Some(uuid) = uuid(&plain_text(source)) else {
            continue;
        };
        let kind_of = match *kind {
            b"ext4" => Kind::Ext4,
            // Other drivers share the name. Only NTFS has 16 digits here.
            b"fuseblk" if uuid.len() == 16 && uuid.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Kind::Ntfs
            }
            _ => Kind::Untested,
        };
        let found = Found {
            path,
            uuid,
            kind: kind_of,
            system_name: String::from_utf8_lossy(kind).into_owned(),
        };
        all.push(((device.to_vec(), root.to_vec()), found));
    }
    // The same drive in two places: the shorter path is the one people know.
    all.sort_by_key(|(_, f)| f.path.as_os_str().len());
    let mut seen = std::collections::HashSet::new();
    all.retain(|(id, _)| seen.insert(id.clone()));
    let mut all: Vec<_> = all.into_iter().map(|(_, f)| f).collect();
    all.sort_by(|a, b| a.path.cmp(&b.path));
    all
}

/// Parts of the system can have a drive of their own.
fn of_system(path: &Path) -> bool {
    let all = "/boot /etc /opt /root /usr /var".split(' ');
    all.into_iter().any(|p| path.starts_with(p))
}

/// Drives of this computer. Everything else is a network, a pretended drive, or not known.
fn known(kind: &[u8]) -> bool {
    let all = "ext2 ext3 ext4 btrfs xfs f2fs vfat exfat ntfs ntfs3 fuseblk";
    all.split(' ').any(|k| k.as_bytes() == kind)
}

/// Spaces and a few others are written as `\040`.
fn plain_text(t: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        let code = t.get(i + 1..i + 4).filter(|_| t[i] == b'\\');
        let code = code.and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 8).ok());
        out.push(code.unwrap_or(t[i]));
        i += if code.is_some() { 4 } else { 1 };
    }
    OsString::from_vec(out).into()
}

impl Found {
    /// Where new categories go: the home folder if it is on this drive, otherwise its top.
    /// Nothing on a drive with only the system.
    pub fn base(&self, home: &Path) -> Option<PathBuf> {
        match home.strip_prefix(&self.path) {
            // The home folder can have a drive of its own, mounted below this one.
            Ok(p) if crate::Drive::open(&self.path).is_ok_and(|d| d.dir(p).is_ok()) => {
                Some(p.into())
            }
            _ => (self.path != Path::new("/")).then(PathBuf::new),
        }
    }

    /// Folders to offer, as paths on this drive. `usual` are Downloads, Pictures and so on. On a
    /// drive with the system or the home folder only those, elsewhere the drive itself and the
    /// folders at its top, and the usual ones of the people on a drive of Windows.
    pub fn offers(&self, home: &Path, usual: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
        let mut all: Vec<PathBuf> = vec![];
        if home.starts_with(&self.path) || self.path == Path::new("/") {
            let drive = crate::Drive::open(&self.path)?;
            for p in usual {
                // One that is not set up is given as the home folder.
                if let Some(p) = p.strip_prefix(&self.path).ok().filter(|_| p != home) {
                    // Fails for another drive and for links.
                    if !p.as_os_str().is_empty() && drive.dir(p).is_ok() {
                        all.push(p.into());
                    }
                }
            }
        } else {
            all.push(PathBuf::new());
            let drive = crate::Drive::open(&self.path)?;
            for e in fs::read_dir(&self.path)?.flatten() {
                let name = e.file_name();
                let hidden = crate::scan::is_hidden(&name) || drive.named(name.as_ref()).is_some();
                if !hidden && e.file_type().is_ok_and(|t| t.is_dir()) {
                    all.push(name.into());
                }
            }
            for e in fs::read_dir(self.path.join("Users"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let person = Path::new("Users").join(e.file_name());
                // Not of the one that Windows copies for new people.
                if drive.named(&person).is_some() {
                    continue;
                }
                if drive
                    .names(&person)
                    .is_ok_and(|n| crate::scan::is_person(&n))
                {
                    let usual = "Desktop Documents Downloads Music Pictures Videos".split(' ');
                    let usual = usual.map(|n| person.join(n));
                    all.extend(usual.filter(|p| drive.dir(p).is_ok()));
                }
            }
        }
        all.sort();
        all.dedup();
        Ok(all)
    }
}

#[test]
fn from_the_table_of_mounts() {
    let table = br"29 30 0:26 / /run rw,nosuid shared:5 - tmpfs tmpfs rw,size=1k
30 1 259:3 / / rw,relatime shared:1 - ext4 /dev/a3 rw,errors=remount-ro
31 30 7:1 / /snap/x/1 ro shared:1 - squashfs /dev/loop1 ro
188 30 259:4 / /home rw,relatime shared:109 - ext4 /dev/a4 rw
189 30 259:4 / /mnt/home-again rw - ext4 /dev/a4 rw
190 30 259:4 /me/w /srv/w rw - ext4 /dev/a4 rw
191 30 259:6 / /boot/efi rw - vfat /dev/a6 rw,fmask=0077
192 30 259:7 / /var rw - ext4 /dev/a7 rw
193 30 259:8 / /opt/games rw - ext4 /dev/a8 rw
200 30 8:1 / /media/me/My\040Pass\134port rw - fuseblk /dev/b1 rw,user_id=0
201 30 8:2 / /media/me/stick rw,nosuid - vfat /dev/b2 rw
202 30 8:3 / /media/me/locked ro,nosuid - ext4 /dev/b3 rw
203 30 8:4 / /media/me/broken rw - ext4 /dev/b4 ro
204 30 8:5 / /media/me/other-fuse rw - fuseblk /dev/b5 rw
205 30 0:50 / /mnt/net rw - nfs4 host:/x rw
206 30 0:51 /@data /data rw - btrfs /dev/c1 rw,subvol=/@data
207 30 8:7 / /mnt/covered rw - ext4 /dev/b7 rw
208 30 0:60 / /mnt/covered rw - tmpfs tmpfs rw
209 30 8:9 / /mnt/nameless rw - ext4 /dev/b9 rw
nonsense
1 2 -
";
    let uuid = |p: &Path| match p.to_str().unwrap() {
        "/dev/b9" => None,
        "/dev/b1" => Some("FC46C77046C72A6A".into()),
        d => Some(format!("F408-{}", &d[5..])),
    };
    let all = read(table, uuid);
    let short = |f: &Found| (f.path.display().to_string(), f.kind);
    let short: Vec<_> = all.iter().map(short).collect();
    use Kind::*;
    let want = [
        ("/", Ext4),
        ("/data", Untested),
        ("/home", Ext4),
        ("/media/me/My Pass\\port", Ntfs),
        ("/media/me/other-fuse", Untested),
        ("/media/me/stick", Untested),
    ];
    assert_eq!(short, want.map(|(p, k)| (p.to_string(), k)));
}

/// Shows the drives of the computer it runs on. Reads only.
#[test]
#[ignore = "to look at"]
fn of_this_computer() {
    for f in drives().unwrap() {
        println!("{f:?}");
    }
}
