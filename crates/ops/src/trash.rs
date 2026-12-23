//! freedesktop.org Trash spec: home trash, plus `.Trash/$uid` or `.Trash-$uid`
//! at the top of any other drive (a rename cannot cross drives).
//!
//! Everything below a trash root is reached through directory file descriptors
//! opened with NOFOLLOW and checked for owner and permissions: on a shared
//! drive someone else may have planted `.Trash-<uid>` as a symlink or as their
//! own folder, and our files must not end up there.
use crate::{ctx_uid, io_err};
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{self, AtFlags, FileType, Mode, OFlags, RenameFlags},
    io::Errno,
};
use std::{
    ffi::{OsStr, OsString},
    io,
    io::Write,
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

/// Ours, a real folder, and closed to other users, or an error.
fn check_private(fd: &OwnedFd, uid: u32, what: &Path) -> io::Result<()> {
    let st = fs::fstat(fd)?;
    if st.st_uid != uid || st.st_mode & 0o077 != 0 {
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
    let root = root_for(cfg, st.st_dev, abs)?;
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
                match fs::renameat_with(dir, name, &root.files, &t, RenameFlags::NOREPLACE) {
                    Ok(()) => return Ok(root.path.join("files").join(t)),
                    Err(Errno::EXIST) => {
                        let _ = fs::unlinkat(&root.info, &info_name, AtFlags::empty());
                    }
                    Err(e) => {
                        let _ = fs::unlinkat(&root.info, &info_name, AtFlags::empty());
                        return Err(e.into());
                    }
                }
            }
            Err(Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Puts a trashed item back at `to_dir/to_name`. Never overwrites.
pub fn restore(trashed: &Path, to_dir: &impl AsFd, to_name: &OsStr) -> io::Result<()> {
    let uid = ctx_uid();
    let files_dir = trashed.parent().ok_or_else(|| io_err("bad trash path"))?;
    let fname = trashed
        .file_name()
        .ok_or_else(|| io_err("bad trash path"))?;
    let files = open_private_path(files_dir, uid)?;
    let info = open_private_path(&files_dir.with_file_name("info"), uid)?;
    fs::renameat_with(&files, fname, to_dir, to_name, RenameFlags::NOREPLACE)?;
    let mut i = fname.to_owned();
    i.push(".trashinfo");
    let _ = fs::unlinkat(&info, &i, AtFlags::empty());
    Ok(())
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
