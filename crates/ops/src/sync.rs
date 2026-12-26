//! One-way sync: makes a folder like another, one reviewed item at a time. Every item says how
//! both sides looked when the user agreed. If either looks different now it is left alone.
use crate::{
    identical, ino, kind, lstat, msg, names_in, open_dir_at, open_dir_path, At, Ops, Policy, Report,
};
use rustix::{
    fd::OwnedFd,
    fs::{fstat, FileType},
    io::Errno,
};
use std::{
    collections::HashMap,
    ffi::OsStr,
    io,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// One line of the list that the user agreed to.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncItem {
    /// Below both folders.
    pub path: PathBuf,
    /// How it looked where it comes from, see `sign`. `None`: it is not there, so it goes to the
    /// trash on the other side.
    pub from: Option<String>,
    /// How it looked where it goes. `None`: nothing was there.
    pub to: Option<String>,
}

/// How an item looks: what it is, the length of all files in it, how many items, and the latest
/// change. `search::Side::sign` writes the same.
fn sign(dir: &OwnedFd, name: &OsStr) -> io::Result<Option<String>> {
    fn add(dir: &OwnedFd, name: &OsStr, sum: &mut (u64, u64, i128)) -> io::Result<char> {
        let s = lstat(dir, name)?;
        let time = i128::from(s.st_mtime) * 1_000_000_000 + i128::from(s.st_mtime_nsec);
        sum.2 = sum.2.max(time);
        Ok(match kind(&s) {
            FileType::RegularFile => {
                sum.0 += s.st_size as u64;
                'f'
            }
            FileType::Directory => {
                let fd = open_dir_at(dir, name)?;
                for (n, _) in names_in(&fd)? {
                    sum.1 += 1;
                    add(&fd, &n, sum)?;
                }
                'd'
            }
            FileType::Symlink => 'l',
            _ => 's',
        })
    }
    let mut sum = (0, 0, i128::MIN);
    match add(dir, name, &mut sum) {
        Ok(k) => Ok(Some(format!("{k}{}:{}:{}", sum.0, sum.1, sum.2))),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !crate::present(dir, name) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Which folder this is, so that another drive in its place is noticed.
fn identity(fd: &OwnedFd) -> io::Result<String> {
    let (dev, ino) = ino(&fstat(fd)?);
    Ok(format!("{dev}:{ino}"))
}

fn plain(p: &Path) -> bool {
    p.file_name().is_some() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// The two folders, and for each item how it looked. Kept with the job.
pub(crate) fn write_how(from: &Path, to: &Path, items: &[SyncItem]) -> io::Result<Vec<Vec<u8>>> {
    if let Some(i) = items.iter().find(|i| !plain(&i.path)) {
        return Err(msg(format!("{} is not below the folder", i.path.display())));
    }
    let mut how = vec![
        from.as_os_str().as_bytes().to_vec(),
        identity(&open_dir_path(from)?)?.into_bytes(),
        identity(&open_dir_path(to)?)?.into_bytes(),
    ];
    for i in items {
        how.push(i.path.as_os_str().as_bytes().to_vec());
        for s in [&i.from, &i.to] {
            how.push(s.clone().unwrap_or_default().into_bytes());
        }
    }
    Ok(how)
}

pub(crate) struct Folders<'a> {
    from: (&'a Path, &'a [u8]),
    to: (&'a Path, &'a [u8]),
}

/// How both sides looked: from, to. Empty if nothing was there.
pub(crate) type Looks<'a> = [&'a [u8]; 2];

/// What `write_how` wrote: the folders, and the looks of every item by its path.
pub(crate) fn read_how<'a>(
    how: &'a [Vec<u8>],
    to: &'a Path,
) -> Option<(Folders<'a>, impl Iterator<Item = (&'a [u8], Looks<'a>)>)> {
    let [from, a, b, rest @ ..] = how else {
        return None;
    };
    let folders = Folders {
        from: (Path::new(OsStr::from_bytes(from)), a),
        to: (to, b),
    };
    let all = rest.as_chunks::<3>().0.iter();
    Some((folders, all.map(|[p, f, t]| (&**p, [&**f, &**t]))))
}

/// The folder that `below` is in, never through a link.
fn parent((root, id): (&Path, &[u8]), below: &Path) -> io::Result<OwnedFd> {
    let mut fd = open_dir_path(root)?;
    if identity(&fd)?.as_bytes() != id {
        return Err(msg(format!("{} is another folder now", root.display())));
    }
    for name in below.parent().into_iter().flatten() {
        fd = open_dir_at(&fd, name).map_err(|e| match Errno::from_io_error(&e) {
            Some(Errno::NOTDIR | Errno::LOOP | Errno::NOENT) => {
                msg("the folder it is in is no longer there")
            }
            _ => e,
        })?;
    }
    Ok(fd)
}

impl Ops {
    /// `src`: the item where it comes from, or, if it is to go, the item itself.
    pub(crate) fn sync_one(
        &mut self,
        src: &Path,
        folders: &Folders,
        looks: &HashMap<&[u8], Looks>,
        stop: &AtomicBool,
    ) -> io::Result<Report> {
        let goes = src.strip_prefix(folders.to.0).ok();
        let below = goes.or_else(|| src.strip_prefix(folders.from.0).ok());
        let below = below.filter(|p| plain(p));
        let below = below.ok_or_else(|| msg("it is in neither of the folders"))?;
        let [want_from, want_to] = *looks
            .get(below.as_os_str().as_bytes())
            .ok_or_else(|| msg("it is not on the list"))?;
        let name = below.file_name().unwrap_or_default();
        let (from, to) = (parent(folders.from, below)?, parent(folders.to, below)?);
        let is = |dir: &OwnedFd| Ok::<_, io::Error>(sign(dir, name)?.unwrap_or_default());
        let (now_from, now_to) = (is(&from)?, is(&to)?);
        let changed = |root: &Path| msg(format!("it changed in {} meanwhile", root.display()));
        if now_from.as_bytes() != want_from {
            return Err(changed(folders.from.0));
        }
        let target = folders.to.0.join(below);
        if want_from.is_empty() {
            if now_to.is_empty() {
                return Ok(Report::default());
            }
            if now_to.as_bytes() != want_to {
                return Err(changed(folders.to.0));
            }
            let dest = Some(self.trash_from(&to, name, &target)?);
            return Ok(Report {
                dest,
                ..Report::default()
            });
        }
        // Copied before a crash, and only the note about it is missing.
        let same = || {
            let (a, b) = (At { dir: &from, name }, At { dir: &to, name });
            let folder = now_from.starts_with('d');
            folder || lstat(&from, name).is_ok_and(|s| identical(a, &s, b))
        };
        if now_to == now_from && want_from != want_to && same() {
            return Ok(Report {
                dest: Some(target),
                ..Report::default()
            });
        }
        let policy = match now_to.is_empty() {
            true => Policy::Skip,
            false if now_to.as_bytes() == want_to => Policy::Replace,
            false => return Err(changed(folders.to.0)),
        };
        let into = target.parent().unwrap_or(folders.to.0);
        let done = self.transfer_at("copy", (&from, name, src), (&to, into), policy, stop)?;
        match done.dest {
            Some(_) => Ok(done),
            None => Err(match done.warnings.first() {
                Some(w) => msg(w.clone()),
                None => changed(folders.to.0),
            }),
        }
    }
}
