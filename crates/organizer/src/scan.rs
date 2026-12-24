//! Finds the files that may be proposed for sorting. Reads folders only, never a file.
use crate::{plain, Drive};
use rustix::{
    fs::{self, Access, AtFlags, FileType},
    process::getuid,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// Seconds without a change before a file counts as finished.
const SETTLED: i64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Project,
    Library,
    NoPermission,
    OtherOwner,
    Unfinished,
    JustChanged,
    InUse,
    /// A web page whose folder can't be moved with it.
    HasFolder,
    /// It belongs to another file that stays.
    Together,
    Unreadable,
}

impl Why {
    /// Follows the name of the file or folder.
    pub fn text(self) -> &'static str {
        match self {
            Why::Project => "belongs to a project",
            Why::Library => "belongs to a program or a library",
            Why::NoPermission => "can't be changed by you",
            Why::OtherOwner => "belongs to someone else",
            Why::Unfinished => "is not finished downloading",
            Why::JustChanged => "was changed in the last two minutes",
            Why::InUse => "is open in a program",
            Why::HasFolder => "has a folder that belongs to it",
            Why::Together => "belongs to another file that stays",
            Why::Unreadable => "could not be read",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// On its drive.
    pub path: PathBuf,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Debug, Default)]
pub struct Scan {
    /// Files that belong together are one group: all of them move, or none.
    pub groups: Vec<Vec<Item>>,
    /// Hidden files and links are not even listed here.
    pub skipped: Vec<(PathBuf, Why)>,
}

pub struct How<'a> {
    /// Also the folders inside. Otherwise they stay as they are.
    pub inside: bool,
    /// The home folder on this drive. Programs leave things in it that look like a project.
    pub home: Option<&'a Path>,
    /// Seconds since 1970.
    pub now: i64,
    /// See `in_use`.
    pub in_use: &'a HashSet<PathBuf>,
}

pub(crate) fn is_hidden(name: &OsStr) -> bool {
    name.as_bytes().starts_with(b".")
}

/// Folders of programs, games, photo managers, mail and virtual machines, by name.
#[rustfmt::skip]
pub(crate) fn is_library(name: &OsStr) -> bool {
    const NAMES: &[&str] = &[
        "$recycle.bin", "appdata", "applications", "calibre library", "epic games", "gog games",
        "lost+found", "maildir", "node_modules", "program files", "program files (x86)",
        "programdata", "recovery", "snap", "steam", "steamapps", "steamlibrary",
        "system volume information", "thunderbird", "virtualbox vms", "vmware", "windows",
        "xboxgames",
    ];
    const ENDS: &[&str] = &[
        ".app", ".aplibrary", ".lrdata", ".lrlibrary", ".mbox", ".photoslibrary", ".utm",
        ".vmwarevm",
    ];
    let name = name.as_bytes().to_ascii_lowercase();
    NAMES.iter().any(|n| n.as_bytes() == name) || ENDS.iter().any(|e| name.ends_with(e.as_bytes()))
}

pub(crate) type Names = Vec<(OsString, FileType)>;

/// What a folder belongs to, by the names in it.
#[rustfmt::skip]
pub(crate) fn owner_of(names: &Names) -> Option<Why> {
    const PROJECT: &[&str] = &[
        ".git", "Cargo.toml", "package.json", "pyproject.toml", "go.mod", "CMakeLists.txt",
        "Makefile", ".idea", ".vscode",
    ];
    const LIBRARY: &[&str] = &["metadata.db", "digikam4.db", "libraryfolder.vdf"];
    let has = |list: &[&str], ends: &[&str]| {
        names.iter().map(|n| n.0.as_bytes()).any(|n| {
            list.iter().any(|l| l.as_bytes() == n) || ends.iter().any(|e| n.ends_with(e.as_bytes()))
        })
    };
    if has(PROJECT, &[".sln"]) {
        return Some(Why::Project);
    }
    has(LIBRARY, &[".vbox", ".vmx", ".lrcat"]).then_some(Why::Library)
}

/// Files on the drive mounted at `drive` that programs of this user have open. Can miss some.
pub fn in_use(drive: &Path) -> HashSet<PathBuf> {
    let own = std::process::id().to_string();
    let all = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten();
    let is_process = |n: &OsStr| n != &*own && is_number(n.as_bytes());
    all(Path::new("/proc"))
        .filter(|p| is_process(&p.file_name()))
        .flat_map(|p| all(&p.path().join("fd")).collect::<Vec<_>>())
        // Not opened or followed: that could wait for a network drive that is gone.
        .filter_map(|fd| std::fs::read_link(fd.path()).ok())
        .filter_map(|p| Some(p.strip_prefix(drive).ok()?.to_owned()))
        .collect()
}

/// `a.b.TXT` to `a.b` and `txt`.
pub(crate) fn parts(name: &[u8]) -> (&[u8], Vec<u8>) {
    match name.iter().rposition(|b| *b == b'.').filter(|d| *d > 0) {
        Some(d) => (&name[..d], name[d + 1..].to_ascii_lowercase()),
        None => (name, vec![]),
    }
}

pub(crate) fn is_number(t: &[u8]) -> bool {
    !t.is_empty() && t.iter().all(u8::is_ascii_digit)
}

/// The same for all parts of one archive. Nothing for other files.
fn archive(name: &[u8]) -> Option<Vec<u8>> {
    let (stem, end) = parts(name);
    let key = |kind: &[u8], stem: &[u8]| Some([kind, &stem.to_ascii_lowercase()].concat());
    match &end[..] {
        b"rar" => match parts(stem) {
            (first, part) if part.strip_prefix(b"part").is_some_and(is_number) => {
                key(b"rar/", first)
            }
            _ => key(b"rar/", stem),
        },
        b"zip" => key(b"zip/", stem),
        [b'r', n @ ..] if n.len() == 2 && is_number(n) => key(b"rar/", stem),
        [b'z', n @ ..] if n.len() == 2 && is_number(n) => key(b"zip/", stem),
        n if n.len() == 3 && is_number(n) => key(b"cut/", stem),
        _ => None,
    }
}

/// For each name in one folder a key that is the same for files that belong together.
fn keys(names: &[&[u8]]) -> Vec<Vec<u8>> {
    let there: HashSet<Vec<u8>> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let kind = |n: &[u8]| listing::kind(n, false).0;
    let stem = |n: &[u8]| parts(n).0.to_ascii_lowercase();
    let films = names.iter().filter(|n| kind(n) == "Video");
    let films: HashSet<_> = films.map(|n| stem(n)).collect();
    // Subtitles: `film.srt` or `film.en.srt`.
    let film_of = |n: &[u8]| {
        let mut s = stem(n);
        while !films.contains(&s) {
            let dot = s.iter().rposition(|b| *b == b'.')?;
            s = s[..dot].to_vec();
        }
        Some(s)
    };
    // Notes of a photo program: `a.xmp` or `a.jpg.xmp`.
    let photo_of = |n: &[u8]| match stem(n) {
        s if there.contains(&s) => stem(&s),
        s => s,
    };
    let (mut with_text, mut with_notes) = (HashSet::new(), HashSet::new());
    let mut lead = vec![];
    for n in names {
        let (s, all) = match &parts(n).1[..] {
            b"srt" | b"sub" | b"idx" | b"ass" | b"ssa" | b"vtt" => (film_of(n), &mut with_text),
            b"xmp" | b"aae" | b"thm" => (Some(photo_of(n)), &mut with_notes),
            _ => (None, &mut with_notes),
        };
        all.extend(s.clone());
        lead.push(s);
    }
    let all = names.iter().zip(lead).map(|(n, lead)| {
        let (s, k) = (stem(n), kind(n));
        let film = k == "Video" && with_text.contains(&s);
        let photo = matches!(k, "Video" | "Image") && with_notes.contains(&s);
        if let Some(s) = lead.or((film || photo).then_some(s)) {
            return [b"media/", &s[..]].concat();
        }
        // No key above begins with a slash, and no name holds one.
        archive(n).unwrap_or_else(|| [b"/", *n].concat())
    });
    all.collect()
}

impl Drive {
    pub(crate) fn names(&self, dir: &Path) -> io::Result<Names> {
        let mut all = vec![];
        for e in fs::Dir::new(self.dir(dir)?)? {
            let e = e?;
            let name = e.file_name().to_bytes();
            if name != b"." && name != b".." {
                all.push((OsString::from_vec(name.to_vec()), e.file_type()));
            }
        }
        all.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(all)
    }

    pub(crate) fn may_change(&self, dir: &Path) -> bool {
        let both = Access::WRITE_OK | Access::EXEC_OK;
        let may = |d| fs::accessat(d, ".", both, AtFlags::EACCESS).is_ok();
        self.dir(dir).is_ok_and(may)
    }

    /// Looks through `folder` for files that may be sorted. Changes nothing. An error means that
    /// nothing in this folder may be, and says why.
    pub fn scan(&self, folder: &Path, how: &How, stop: &AtomicBool) -> io::Result<Scan> {
        if !folder.as_os_str().is_empty() {
            plain(folder)?;
        }
        let refuse = |p: &Path, why: &str| {
            let name = match p.as_os_str().is_empty() {
                true => "This drive".into(),
                false => p.display().to_string(),
            };
            Err(io::Error::other(format!("{name} {why}")))
        };
        // Whatever is above it counts too.
        for p in folder.ancestors() {
            if p.file_name().is_some_and(is_hidden) {
                return refuse(p, "is hidden");
            }
            if p.file_name().is_some_and(is_library) {
                return refuse(p, Why::Library.text());
            }
            let names = match self.names(p) {
                Err(e) if p == folder => return Err(e),
                // One above that can't be read says nothing about this one.
                r => r.unwrap_or_default(),
            };
            let home = p != folder && how.home == Some(p);
            if let Some(why) = owner_of(&names).filter(|_| !home) {
                return refuse(p, why.text());
            }
        }
        if !self.may_change(folder) {
            return refuse(folder, Why::NoPermission.text());
        }
        let mut found = Scan::default();
        let mut folders = vec![folder.to_owned()];
        while let Some(dir) = folders.pop() {
            if stop.load(Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            match self.scan_one(&dir, dir != folder, how, &mut found) {
                Ok(below) => folders.extend(below.into_iter().rev()),
                Err(why) => found.skipped.push((dir, why)),
            }
        }
        Ok(found)
    }

    /// Gives the folders in it that are to be looked through too, or why all of it stays.
    fn scan_one(
        &self,
        dir: &Path,
        below: bool,
        how: &How,
        found: &mut Scan,
    ) -> Result<Vec<PathBuf>, Why> {
        let names = self.names(dir).map_err(|e| match e.kind() {
            io::ErrorKind::PermissionDenied => Why::NoPermission,
            _ => Why::Unreadable,
        })?;
        if below {
            if let Some(why) = owner_of(&names) {
                return Err(why);
            }
            // A program that was only unpacked. In Downloads itself one may lie about.
            if names.iter().any(|n| parts(n.0.as_bytes()).1 == b"dll") {
                return Err(Why::Library);
            }
            if !self.may_change(dir) {
                return Err(Why::NoPermission);
            }
        }
        let at = self.dir(dir).map_err(|_| Why::Unreadable)?;
        let there: HashSet<&[u8]> = names.iter().map(|n| n.0.as_bytes()).collect();
        let beside = |stem: &[u8], ends: &[&str]| {
            let is = |e: &&str| there.contains(&[stem, e.as_bytes()].concat()[..]);
            ends.iter().any(is)
        };
        let (mut files, mut folders) = (vec![], vec![]);
        for name in names.iter().map(|n| &n.0).filter(|n| !is_hidden(n)) {
            let path = dir.join(name);
            // Not the kind from the list of names: some drives leave it out.
            let Ok(st) = fs::statat(&at, name, AtFlags::SYMLINK_NOFOLLOW) else {
                found.skipped.push((path, Why::Unreadable));
                continue;
            };
            match FileType::from_raw_mode(st.st_mode) {
                FileType::RegularFile => {}
                FileType::Directory if how.inside => {
                    match is_library(name) {
                        true => found.skipped.push((path, Why::Library)),
                        // Another drive mounted here ends as "could not be read".
                        false => folders.push(path),
                    }
                    continue;
                }
                _ => continue,
            }
            let b = name.as_bytes();
            let (stem, end) = parts(b);
            let page = matches!(&end[..], b"html" | b"htm" | b"xhtml");
            let part = matches!(&end[..], b"part" | b"crdownload" | b"download" | b"tmp");
            let why = if st.st_uid != getuid().as_raw() {
                Some(Why::OtherOwner)
            } else if part || beside(b, &[".part", ".crdownload"]) {
                // Firefox puts an empty file beside the one it is loading.
                Some(Why::Unfinished)
            } else if page && beside(stem, &["_files", ".files"]) {
                Some(Why::HasFolder)
            } else if (how.now - st.st_mtime).abs() < SETTLED {
                Some(Why::JustChanged)
            } else {
                how.in_use.contains(&path).then_some(Why::InUse)
            };
            let item = Item {
                path,
                size: st.st_size as u64,
                mtime: st.st_mtime,
            };
            files.push((b, item, why));
        }

        let own: Vec<_> = files.iter().map(|f| f.0).collect();
        let mut groups: Vec<Vec<(Item, Option<Why>)>> = vec![];
        let mut known = HashMap::new();
        for (key, (_, item, why)) in keys(&own).into_iter().zip(files) {
            let n = *known.entry(key).or_insert(groups.len());
            if n == groups.len() {
                groups.push(vec![]);
            }
            groups[n].push((item, why));
        }
        for group in groups {
            if group.iter().all(|f| f.1.is_none()) {
                found.groups.push(group.into_iter().map(|f| f.0).collect());
            } else {
                let of = |(i, why): (Item, Option<Why>)| (i.path, why.unwrap_or(Why::Together));
                found.skipped.extend(group.into_iter().map(of));
            }
        }
        Ok(folders)
    }
}
