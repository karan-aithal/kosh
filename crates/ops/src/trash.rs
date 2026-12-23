//! freedesktop.org Trash spec: home trash, plus `.Trash/$uid` or `.Trash-$uid`
//! at the top of any other drive (a rename cannot cross drives).
use crate::rename_noreplace;
use std::{
    fs, io,
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct TrashCfg {
    /// `~/.local/share/Trash`; tests point this elsewhere.
    pub home: PathBuf,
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

fn private_dirs(root: &Path) -> io::Result<()> {
    for d in ["files", "info"] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root.join(d))?;
    }
    Ok(())
}

/// Returns (trash root, top directory of the drive when not the home trash).
fn root_for(cfg: &TrashCfg, path: &Path) -> io::Result<(PathBuf, Option<PathBuf>)> {
    private_dirs(&cfg.home)?;
    let dev = fs::symlink_metadata(path)?.dev();
    if fs::metadata(&cfg.home)?.dev() == dev {
        return Ok((cfg.home.clone(), None));
    }
    let mut top = path.parent().unwrap_or(path);
    while let Some(p) = top.parent() {
        if fs::metadata(p)?.dev() != dev {
            break;
        }
        top = p;
    }
    let shared = top.join(".Trash");
    let ok = fs::symlink_metadata(&shared)
        .map(|m| m.is_dir() && m.mode() & 0o1000 != 0)
        .unwrap_or(false);
    let root = if ok {
        shared.join(cfg.uid.to_string())
    } else {
        top.join(format!(".Trash-{}", cfg.uid))
    };
    private_dirs(&root)?;
    Ok((root, Some(top.to_owned())))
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

/// Moves `path` into the right trash. Returns where it now lives.
pub fn trash_file(cfg: &TrashCfg, path: &Path) -> io::Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    let (root, top) = root_for(cfg, &abs)?;
    let base = abs
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?
        .as_bytes()
        .to_vec();
    let stored = top
        .as_ref()
        .and_then(|t| abs.strip_prefix(t).ok())
        .unwrap_or(&abs);
    let text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(stored),
        jiff::ZonedDateTime::now().strftime("%Y-%m-%dT%H:%M:%S")
    );
    let mut n = 0u32;
    loop {
        let mut name = base.clone();
        if n > 0 {
            name.extend_from_slice(format!(".{n}").as_bytes());
        }
        n += 1;
        let name = std::ffi::OsStr::from_bytes(&name).to_owned();
        let mut info = name.clone();
        info.push(".trashinfo");
        let (info, dest) = (root.join("info").join(info), root.join("files").join(&name));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&info)
        {
            Ok(mut f) => {
                f.write_all(text.as_bytes())?;
                match rename_noreplace(&abs, &dest) {
                    Ok(()) => return Ok(dest),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        let _ = fs::remove_file(&info);
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&info);
                        return Err(e);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

/// Puts a trashed file back at `to`. Never overwrites.
pub fn restore(trashed: &Path, to: &Path) -> io::Result<()> {
    rename_noreplace(trashed, to)?;
    if let (Some(root), Some(name)) = (trashed.parent().and_then(Path::parent), trashed.file_name())
    {
        let mut info = name.to_owned();
        info.push(".trashinfo");
        let _ = fs::remove_file(root.join("info").join(info));
    }
    Ok(())
}

/// Crash recovery: drop info files whose trashed file never arrived.
pub fn sweep_orphans(cfg: &TrashCfg) {
    let Ok(rd) = fs::read_dir(cfg.home.join("info")) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(stem) = name.as_bytes().strip_suffix(b".trashinfo") else {
            continue;
        };
        let f = cfg
            .home
            .join("files")
            .join(std::ffi::OsStr::from_bytes(stem));
        if f.symlink_metadata().is_err() {
            let _ = fs::remove_file(e.path());
        }
    }
}
