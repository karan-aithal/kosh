//! Counting what is in a folder, and changing permissions.
//!
//! Links are never followed. Everything goes through folder descriptors, as in the copy code.
//! Other drives mounted inside a folder are left alone.
use crate::{ctx_uid, kind, msg, names_in, open_parent, DIR};
use rustix::{
    fd::{AsFd, AsRawFd, OwnedFd},
    fs::{self as rfs, FileType, Mode, OFlags, Stat},
};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

const RWX: u32 = 0o777;
const RUN: u32 = 0o111;

pub fn my_uid() -> u32 {
    ctx_uid()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Count {
    pub files: u64,
    pub folders: u64,
    /// Symbolic links. Counted, never followed.
    pub links: u64,
    /// Sockets, pipes and devices.
    pub special: u64,
    /// Files and folders of another user, whose permissions we cannot change.
    pub foreign: u64,
    /// Folders on another drive. Not looked into.
    pub elsewhere: u64,
    /// Could not be read.
    pub unread: u64,
    pub bytes: u64,
    /// Space taken on the drive.
    pub disk: u64,
}

/// Permission bits to add and to take away.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    pub set: u32,
    pub clear: u32,
}

#[derive(Debug, Default)]
pub struct Changed {
    pub done: u64,
    /// Already as wanted.
    pub same: u64,
    pub failed: u64,
    /// The drive accepted the change but did not keep it, as FAT does.
    pub ignored: u64,
    pub error: Option<String>,
    pub stopped: bool,
}

/// Holds on to an item without opening it, so it cannot be swapped for something else.
fn hold(dir: &impl AsFd, name: &OsStr) -> io::Result<OwnedFd> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(rfs::openat(dir, name, flags, Mode::empty())?)
}

fn hold_path(p: &Path) -> io::Result<OwnedFd> {
    if p == Path::new("/") {
        return Ok(rfs::open(p, OFlags::PATH | DIR, Mode::empty())?);
    }
    let (dir, name) = open_parent(p)?;
    hold(&dir, &name)
}

fn open_held(held: &OwnedFd) -> io::Result<OwnedFd> {
    Ok(rfs::openat(held, ".", DIR, Mode::empty())?)
}

fn stopped(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

/// Counts the items and all they contain. `tell` hears about it now and then.
pub fn count(paths: &[PathBuf], cancel: &AtomicBool, tell: &mut dyn FnMut(&Count)) -> Count {
    if paths.iter().any(|p| crate::far::is_far(p)) {
        return crate::far::count_far(paths, cancel, tell);
    }
    let mut c = Count::default();
    for p in paths {
        if stopped(cancel) {
            break;
        }
        match hold_path(p).and_then(|h| Ok((rfs::fstat(&h)?, h))) {
            Ok((st, h)) => count_one(&h, &st, st.st_dev, &mut c, cancel, tell),
            Err(_) => c.unread += 1,
        }
    }
    c
}

fn count_one(
    held: &OwnedFd,
    st: &Stat,
    dev: u64,
    c: &mut Count,
    cancel: &AtomicBool,
    tell: &mut dyn FnMut(&Count),
) {
    if st.st_dev != dev {
        c.elsewhere += 1;
        return;
    }
    let what = kind(st);
    match what {
        FileType::RegularFile => {
            c.files += 1;
            c.bytes += st.st_size as u64;
        }
        FileType::Directory => c.folders += 1,
        FileType::Symlink => c.links += 1,
        _ => c.special += 1,
    }
    c.disk += st.st_blocks as u64 * 512;
    if matches!(what, FileType::RegularFile | FileType::Directory) && st.st_uid != ctx_uid() {
        c.foreign += 1;
    }
    if (c.files + c.folders).is_multiple_of(4096) {
        tell(c);
    }
    if what != FileType::Directory {
        return;
    }
    let Ok((names, dir)) = open_held(held).and_then(|d| Ok((names_in(&d)?, d))) else {
        c.unread += 1;
        return;
    };
    for (name, _) in names {
        if stopped(cancel) {
            return;
        }
        match hold(&dir, &name).and_then(|h| Ok((rfs::fstat(&h)?, h))) {
            Ok((st, h)) => count_one(&h, &st, dev, c, cancel, tell),
            Err(_) => c.unread += 1,
        }
    }
}

/// Changes the items and, with `inside`, all they contain. Files inside a folder keep their
/// own "run" permission: folders need it to be opened, but it would turn every document
/// into a program.
pub fn change(paths: &[PathBuf], how: Change, inside: bool, cancel: &AtomicBool) -> Changed {
    let mut out = Changed::default();
    let how = Change {
        set: how.set & RWX,
        clear: how.clear & RWX & !how.set,
    };
    for p in paths {
        if stopped(cancel) {
            break;
        }
        if crate::far::is_far(p) {
            crate::far::change_modes(p, how, inside, cancel, &mut out);
            continue;
        }
        let r = hold_path(p).and_then(|h| Ok((rfs::fstat(&h)?, h)));
        match r {
            Ok((st, h)) => change_one(&h, &st, st.st_dev, how, inside, cancel, &mut out),
            Err(e) => out.fail(&e),
        }
    }
    out.stopped = stopped(cancel);
    out
}

impl Changed {
    pub(crate) fn fail(&mut self, e: &io::Error) {
        self.failed += 1;
        self.error.get_or_insert_with(|| e.to_string());
    }
}

fn change_one(
    held: &OwnedFd,
    st: &Stat,
    dev: u64,
    how: Change,
    inside: bool,
    cancel: &AtomicBool,
    out: &mut Changed,
) {
    let is_dir = kind(st) == FileType::Directory;
    if st.st_dev != dev || !(is_dir || kind(st) == FileType::RegularFile) {
        return;
    }
    let old = st.st_mode & 0o7777;
    let new = (old | how.set) & !how.clear;
    let enter = is_dir && inside;
    // Permissions are added before going in and taken away after, so the way in stays open.
    let first = if enter { old | how.set } else { new };
    if first != old {
        if let Err(e) = chmod(held, first) {
            return out.fail(&e);
        }
    }
    if enter {
        match open_held(held).and_then(|d| Ok((names_in(&d)?, d))) {
            Err(e) => out.fail(&e),
            Ok((names, dir)) => {
                for (name, _) in names {
                    if stopped(cancel) {
                        break;
                    }
                    match hold(&dir, &name).and_then(|h| Ok((rfs::fstat(&h)?, h))) {
                        Ok((st, h)) => {
                            let mut how = how;
                            if kind(&st) != FileType::Directory {
                                how.set &= !RUN;
                                how.clear &= !RUN;
                            }
                            change_one(&h, &st, dev, how, true, cancel, out);
                        }
                        Err(e) => out.fail(&e),
                    }
                }
            }
        }
    }
    if new != first {
        if let Err(e) = chmod(held, new) {
            return out.fail(&e);
        }
    }
    if new == old {
        out.same += 1;
    } else if rfs::fstat(held).is_ok_and(|s| s.st_mode & RWX != new & RWX) {
        out.ignored += 1;
    } else {
        out.done += 1;
    }
}

/// The kernel has no "change this held item" call before 6.6; its /proc entry always works.
fn chmod(held: &OwnedFd, mode: u32) -> io::Result<()> {
    let p = format!("/proc/self/fd/{}", held.as_raw_fd());
    Ok(rfs::chmod(p, Mode::from_raw_mode(mode))?)
}

/// Opens an ordinary file for reading. Refuses links, and does not hang on a pipe.
pub fn open_file(p: &Path) -> io::Result<File> {
    let (dir, name) = open_parent(p)?;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = rfs::openat(&dir, &name, flags, Mode::empty())?;
    if kind(&rfs::fstat(&fd)?) != FileType::RegularFile {
        return Err(msg("not an ordinary file"));
    }
    Ok(fd.into())
}
