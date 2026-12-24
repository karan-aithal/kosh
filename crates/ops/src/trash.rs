//! freedesktop.org Trash spec: home trash, plus `.Trash/$uid` or `.Trash-$uid`
//! at the top of any other drive (a rename cannot cross drives).
//!
//! Everything below a trash root is reached through directory file descriptors
//! opened with NOFOLLOW and checked for owner and permissions: on a shared
//! drive someone else may have planted `.Trash-<uid>` as a symlink or as their
//! own folder, and our files must not end up there.
use crate::{ctx_uid, io_err, remove_at};
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{self, AtFlags, FileType, Mode, OFlags},
    io::Errno,
};
use std::{
    ffi::{OsStr, OsString},
    io,
    io::{Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::DirBuilderExt,
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct TrashCfg {
    /// `~/.local/share/Trash`; tests point this elsewhere.
    pub home: PathBuf,
    /// Only names the per-drive folder (`.Trash-<uid>`). Ownership is always
    /// checked against the real user id.
    pub uid: u32,
}

impl TrashCfg {
    pub fn for_user() -> Self {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
            });
        TrashCfg {
            home: data.join("Trash"),
            uid: rustix::process::getuid().as_raw(),
        }
    }
}

const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

/// Ours, a real folder, and not writable by other users, or an error. Others may be able to
/// look in: drives such as USB sticks give every folder the same permissions, and other
/// programs keep their trash there too. New trash folders are closed to everyone else.
fn check_private(fd: &OwnedFd, uid: u32, what: &Path) -> io::Result<()> {
    let st = fs::fstat(fd)?;
    if st.st_uid != uid || st.st_mode & 0o022 != 0 {
        return Err(io_err(format!(
            "{} is not a private folder of yours; not using it as trash",
            what.display()
        )));
    }
    Ok(())
}

/// Creates (if needed) and opens `parent/name` without following a symlink.
fn private_child(parent: &impl AsFd, name: &OsStr, uid: u32, shown: &Path) -> io::Result<OwnedFd> {
    match fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(e) => return Err(e.into()),
    }
    let fd = fs::openat(parent, name, DIR | OFlags::NOFOLLOW, Mode::empty())?;
    check_private(&fd, uid, shown)?;
    Ok(fd)
}

/// Opens an existing private folder by path (used for restore).
fn open_private_path(p: &Path, uid: u32) -> io::Result<OwnedFd> {
    let fd = fs::open(p, DIR | OFlags::NOFOLLOW, Mode::empty())?;
    check_private(&fd, uid, p)?;
    Ok(fd)
}

struct Root {
    path: PathBuf,
    files: OwnedFd,
    info: OwnedFd,
    /// Top of the drive, for the `Path=` entry of non-home trash.
    top: Option<PathBuf>,
}

fn open_root(root: OwnedFd, path: PathBuf, top: Option<PathBuf>, uid: u32) -> io::Result<Root> {
    let files = private_child(&root, OsStr::new("files"), uid, &path.join("files"))?;
    let info = private_child(&root, OsStr::new("info"), uid, &path.join("info"))?;
    Ok(Root {
        path,
        files,
        info,
        top,
    })
}

fn root_for(cfg: &TrashCfg, dev: u64, abs: &Path) -> io::Result<Root> {
    // The home trash is the user's own tree; a symlinked Trash folder there is their choice.
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&cfg.home)?;
    let home = fs::open(&cfg.home, DIR, Mode::empty())?;
    check_private(&home, ctx_uid(), &cfg.home)?;
    if fs::fstat(&home)?.st_dev == dev {
        return open_root(home, cfg.home.clone(), None, ctx_uid());
    }
    // Another drive: find its top folder.
    let mut top = abs.parent().unwrap_or(abs);
    while let Some(p) = top.parent() {
        if std::fs::metadata(p)?.st_dev_() != dev {
            break;
        }
        top = p;
    }
    let top_fd = fs::open(top, DIR, Mode::empty())?;
    let shared = OsStr::new(".Trash");
    let shared_ok = fs::statat(&top_fd, shared, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|st| {
        FileType::from_raw_mode(st.st_mode) == FileType::Directory && st.st_mode & 0o1000 != 0
    });
    let (fd, path) = if shared_ok {
        let s = fs::openat(&top_fd, shared, DIR | OFlags::NOFOLLOW, Mode::empty())?;
        let p = top.join(".Trash").join(cfg.uid.to_string());
        (
            private_child(&s, OsStr::new(&cfg.uid.to_string()), ctx_uid(), &p)?,
            p,
        )
    } else {
        let n = format!(".Trash-{}", cfg.uid);
        let p = top.join(&n);
        (private_child(&top_fd, OsStr::new(&n), ctx_uid(), &p)?, p)
    };
    open_root(fd, path, Some(top.to_owned()), ctx_uid())
}

trait DevExt {
    fn st_dev_(&self) -> u64;
}
impl DevExt for std::fs::Metadata {
    fn st_dev_(&self) -> u64 {
        std::os::unix::fs::MetadataExt::dev(self)
    }
}

fn encode(p: &Path) -> String {
    let mut s = String::new();
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// Moves `dir/name` into the right trash. `abs` is its absolute path, used
/// only for the info file. Returns where the item now lives.
pub fn trash_at(cfg: &TrashCfg, dir: &impl AsFd, name: &OsStr, abs: &Path) -> io::Result<PathBuf> {
    let st = fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    // `Unsupported` tells the caller that only deleting for good is left.
    let none = |e: io::Error| {
        let why = format!(
            "there is no usable trash on this drive ({})",
            crate::why(&e)
        );
        io::Error::new(io::ErrorKind::Unsupported, why)
    };
    let root = root_for(cfg, st.st_dev, abs).map_err(none)?;
    let stored = root
        .top
        .as_ref()
        .and_then(|t| abs.strip_prefix(t).ok())
        .unwrap_or(abs);
    let text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(stored),
        jiff::ZonedDateTime::now().strftime("%Y-%m-%dT%H:%M:%S")
    );
    let mut n = 0u32;
    loop {
        let mut t = name.as_bytes().to_vec();
        if n > 0 {
            t.extend_from_slice(format!(".{n}").as_bytes());
        }
        n += 1;
        let t = OsString::from_vec(t);
        let mut info_name = t.clone();
        info_name.push(".trashinfo");
        let made = fs::openat(
            &root.info,
            &info_name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        );
        match made {
            Ok(fd) => {
                std::fs::File::from(fd).write_all(text.as_bytes())?;
                match crate::rename_noreplace(dir, name, &root.files, &t) {
                    Ok(()) => return Ok(root.path.join("files").join(t)),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        let _ = fs::unlinkat(&root.info, &info_name, AtFlags::empty());
                    }
                    Err(e) => {
                        let _ = fs::unlinkat(&root.info, &info_name, AtFlags::empty());
                        // Another part of the same drive: a rename cannot get there.
                        return Err(if e.raw_os_error() == Some(Errno::XDEV.raw_os_error()) {
                            none(e)
                        } else {
                            e
                        });
                    }
                }
            }
            Err(Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Where a trashed item is: the `files` folder, its name there, and the `info` folder.
pub(crate) fn locate(trashed: &Path) -> io::Result<(OwnedFd, &OsStr, OwnedFd)> {
    let bad = || io_err("that is not in the trash");
    let files_dir = trashed.parent().ok_or_else(bad)?;
    let name = trashed.file_name().ok_or_else(bad)?;
    if files_dir.file_name() != Some(OsStr::new("files")) {
        return Err(bad());
    }
    let files = open_private_path(files_dir, ctx_uid())?;
    let info = open_private_path(&files_dir.with_file_name("info"), ctx_uid())?;
    Ok((files, name, info))
}

fn info_name(name: &OsStr) -> OsString {
    let mut i = name.to_owned();
    i.push(".trashinfo");
    i
}

pub(crate) fn drop_info(info: &OwnedFd, name: &OsStr) {
    let _ = fs::unlinkat(info, info_name(name), AtFlags::empty());
}

/// Puts a trashed item back at `to_dir/to_name`. Never overwrites.
pub fn restore(trashed: &Path, to_dir: &impl AsFd, to_name: &OsStr) -> io::Result<()> {
    let (files, name, info) = locate(trashed)?;
    crate::rename_noreplace(&files, name, to_dir, to_name)?;
    drop_info(&info, name);
    Ok(())
}

/// Deletes a trashed item for good.
pub(crate) fn purge(trashed: &Path) -> io::Result<()> {
    let (files, name, info) = locate(trashed)?;
    remove_at(&files, name)?;
    drop_info(&info, name);
    Ok(())
}

fn decode(s: &[u8]) -> PathBuf {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let (mut out, mut i) = (Vec::with_capacity(s.len()), 0);
    while i < s.len() {
        let pair = (s.get(i + 1).copied(), s.get(i + 2).copied());
        if let (b'%', (Some(a), Some(b))) = (s[i], pair) {
            if let (Some(a), Some(b)) = (hex(a), hex(b)) {
                out.push(a << 4 | b);
                i += 3;
                continue;
            }
        }
        out.push(s[i]);
        i += 1;
    }
    OsString::from_vec(out).into()
}

/// The original path and the date in an info file. `top` is the top of the drive, or `None` in
/// the home trash. A drive may come from someone else, so a path that leaves it is refused:
/// restoring must not put files into the home folder.
fn parse_info(text: &[u8], top: Option<&Path>) -> Option<(PathBuf, String)> {
    let mut lines = text.split(|&b| b == b'\n').map(|l| l.trim_ascii());
    if lines.next()? != b"[Trash Info]" {
        return None;
    }
    let (mut path, mut date) = (None, None);
    for l in lines {
        if let Some(p) = l.strip_prefix(b"Path=") {
            path.get_or_insert_with(|| decode(p));
        } else if let Some(d) = l.strip_prefix(b"DeletionDate=") {
            date.get_or_insert_with(|| String::from_utf8_lossy(d).into_owned());
        }
    }
    let path = path?;
    let clean = path
        .components()
        .all(|c| !matches!(c, std::path::Component::ParentDir));
    let path = match top {
        None => path,
        Some(top) => top.join(path), // an absolute path stays as it is
    };
    let inside = path.is_absolute() && path.starts_with(top.unwrap_or(Path::new("/")));
    let named = path.file_name().is_some() && !path.as_os_str().as_bytes().contains(&0);
    (clean && inside && named).then(|| (path, date.unwrap_or_default()))
}

fn read_info(info: &OwnedFd, name: &OsStr, top: Option<&Path>) -> Option<(PathBuf, String)> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = fs::openat(info, info_name(name), flags, Mode::empty()).ok()?;
    let mut text = Vec::new();
    let f = std::fs::File::from(fd);
    f.take(64 << 10).read_to_end(&mut text).ok()?;
    parse_info(&text, top)
}

/// Where a trashed item came from.
pub(crate) fn origin(cfg: &TrashCfg, trashed: &Path) -> io::Result<PathBuf> {
    let (_, name, info) = locate(trashed)?;
    let root = trashed.ancestors().nth(2).unwrap_or(Path::new("/"));
    let top = if root == cfg.home {
        None
    } else if root.parent().and_then(Path::file_name) == Some(OsStr::new(".Trash")) {
        root.ancestors().nth(2)
    } else {
        root.parent()
    };
    let found = read_info(&info, name, top);
    Ok(found
        .ok_or_else(|| io_err("it is not known where this item came from"))?
        .0)
}

/// One item in a trash.
#[derive(Clone, Debug)]
pub struct Trashed {
    /// Where it is now.
    pub path: PathBuf,
    /// Where it was, unless that is not known or not to be trusted.
    pub original: Option<PathBuf>,
    /// When it was deleted, local time, as `2026-12-23T16:30:00`. May be empty.
    pub deleted: String,
    pub is_dir: bool,
    pub size: u64,
}

/// The tops of all drives, network ones last because they may not answer.
fn tops() -> Vec<PathBuf> {
    let text = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    parse_mounts(&text)
}

fn parse_mounts(text: &[u8]) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for l in text.split(|&b| b == b'\n') {
        let mut parts = l.split(|&b| b == b' ');
        let Some(at) = parts.nth(4) else { continue };
        let Some(kind) = parts.skip_while(|p| *p != b"-").nth(1) else {
            continue;
        };
        if kind == b"autofs" {
            continue; // looking would mount it
        }
        // Spaces and line breaks are written as \040 and \012.
        let (mut path, mut i) = (Vec::new(), 0);
        while i < at.len() {
            let octal = at.get(i + 1..i + 4).filter(|_| at[i] == b'\\');
            let code = octal.and_then(|o| u8::from_str_radix(std::str::from_utf8(o).ok()?, 8).ok());
            path.push(code.unwrap_or(at[i]));
            i += if code.is_some() { 4 } else { 1 };
        }
        let remote = [
            &b"nfs"[..],
            b"cifs",
            b"smb",
            b"9p",
            b"fuse.",
            b"ceph",
            b"afs",
        ]
        .iter()
        .any(|r| kind.starts_with(r));
        all.push((remote, PathBuf::from(OsString::from_vec(path))));
    }
    all.sort_by_key(|m| m.0);
    all.into_iter().map(|m| m.1).collect()
}

/// Looks through the trash of every drive. `tell` gets the items of one trash at a time, or
/// why one could not be used, and returns whether to go on.
pub fn trashed(cfg: &TrashCfg, mut tell: impl FnMut(Result<Vec<Trashed>, String>) -> bool) {
    let mut seen = Vec::new();
    let mut roots = vec![(cfg.home.clone(), None)];
    for top in tops() {
        let shared = top.join(".Trash");
        let sticky = |m: &std::fs::Metadata| {
            use std::os::unix::fs::PermissionsExt;
            m.is_dir() && m.permissions().mode() & 0o1000 != 0
        };
        if shared.symlink_metadata().is_ok_and(|m| sticky(&m)) {
            roots.push((shared.join(cfg.uid.to_string()), Some(top.clone())));
        }
        roots.push((top.join(format!(".Trash-{}", cfg.uid)), Some(top)));
    }
    for (root, top) in roots {
        if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let part = match list_root(&root, top.as_deref(), &mut seen) {
            Ok(v) if v.is_empty() => continue,
            Ok(v) => Ok(v),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => Err(format!("{}: {e}", root.display())),
        };
        if !tell(part) {
            return;
        }
    }
}

fn list_root(
    root: &Path,
    top: Option<&Path>,
    seen: &mut Vec<(u64, u64)>,
) -> io::Result<Vec<Trashed>> {
    let at = root.join("files");
    let files = open_private_path(&at, ctx_uid())?;
    let info = open_private_path(&root.join("info"), ctx_uid())?;
    let st = fs::fstat(&files)?;
    // One drive can be mounted in several places.
    if seen.contains(&(st.st_dev, st.st_ino)) {
        return Ok(vec![]);
    }
    seen.push((st.st_dev, st.st_ino));
    let mut out = Vec::new();
    for e in fs::Dir::read_from(&files)? {
        let e = e?;
        let name = OsStr::from_bytes(e.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let Ok(st) = fs::statat(&files, name, AtFlags::SYMLINK_NOFOLLOW) else {
            continue; // gone meanwhile
        };
        let (original, deleted) =
            read_info(&info, name, top).map_or((None, String::new()), |(p, d)| (Some(p), d));
        out.push(Trashed {
            path: at.join(name),
            original,
            deleted,
            is_dir: FileType::from_raw_mode(st.st_mode) == FileType::Directory,
            size: st.st_size as u64,
        });
    }
    Ok(out)
}

/// Crash recovery: drop info files whose trashed file never arrived.
pub fn sweep_orphans(cfg: &TrashCfg) {
    let (Ok(files), Ok(info)) = (
        open_private_path(&cfg.home.join("files"), ctx_uid()),
        open_private_path(&cfg.home.join("info"), ctx_uid()),
    ) else {
        return;
    };
    let Ok(rd) = fs::Dir::read_from(&info) else {
        return;
    };
    for e in rd.flatten() {
        let n = e.file_name().to_bytes();
        let Some(stem) = n.strip_suffix(b".trashinfo") else {
            continue;
        };
        if fs::statat(&files, OsStr::from_bytes(stem), AtFlags::SYMLINK_NOFOLLOW).is_err() {
            let _ = fs::unlinkat(&info, OsStr::from_bytes(n), AtFlags::empty());
        }
    }
}

#[test]
fn info_files_and_mounts_are_read_with_care() {
    let info = |path: &str, top: Option<&str>| {
        let text =
            format!("[Trash Info]\nPath={path}\nDeletionDate=2026-01-02T03:04:05\nPath=/x\n");
        parse_info(text.as_bytes(), top.map(Path::new)).map(|i| i.0)
    };
    let odd = Path::new(OsStr::from_bytes(b"/a b/\xff%\n"));
    assert_eq!(info(&encode(odd), None).as_deref(), Some(odd));
    assert_eq!(info("/a%zz%4", None), Some("/a%zz%4".into()));
    assert_eq!(info("d/f", Some("/usb")), Some("/usb/d/f".into()));
    assert_eq!(info("/usb/d/f", Some("/usb")), Some("/usb/d/f".into()));
    for (path, top) in [
        ("/home/u/.bashrc", Some("/usb")),
        ("../home/u/x", Some("/usb")),
        ("d/%2E%2E/%2E%2E/x", Some("/usb")),
        ("relative", None),
        ("/a/../b", None),
        ("/a%00b", None),
        ("/", None),
        ("", None),
    ] {
        assert_eq!(info(path, top), None, "{path}");
    }
    assert!(parse_info(b"Path=/a\n", None).is_none());

    let mounts = b"1 2 0:3 / /net rw shared:1 - nfs4 host:/ rw\n\
        1 2 0:3 / /auto rw - autofs x rw\n\
        1 2 8:1 / /media/u/My\\040Disk rw shared:2 master:1 - fuseblk /dev/sda1 rw\nbroken\n";
    let want: [PathBuf; 2] = ["/media/u/My Disk".into(), "/net".into()];
    assert_eq!(parse_mounts(mounts), want);
}
