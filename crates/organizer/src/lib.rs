//! Applies an approved sorting plan inside ONE drive.
//!
//! The classifier (rules or AI) only ever returns a category index. It never
//! supplies a path, so a hostile file name or document cannot steer a move.
//! Folders below a category (a year, an album) are single cleaned names, see `Place`.
//! Staying on the drive is enforced by the kernel, not by comparing strings:
//! * `openat2` with BENEATH | NO_XDEV | NO_SYMLINKS refuses `..`, other mounts
//!   and symlinks while resolving folders;
//! * `renameat2` with NOREPLACE cannot cross filesystems and cannot overwrite.
//!
//! ntfs-3g (Windows drives) rejects NOREPLACE. There we hard-link the new name
//! and then remove the old one. `linkat` has the same two properties, and a crash
//! in between leaves one file with two names, never a lost file.
//!
//! The system and installed programs are left alone: `scan` never lists them, a category can't
//! be in them, and `go` refuses them by name once more.
//!
//! There is deliberately no copy-and-delete fallback and no plain `rename`.
mod cats;
mod drives;
mod own;
mod review;
mod rules;
pub mod sample;
mod scan;
pub use cats::{starters, Category, Takes};
pub use drives::{drives, Found, Kind};
pub use listing::{hides, visible};
pub use own::{Count, Own, Rule};
pub use review::Fate;
pub use rules::{Note, Pick, Place, Reason, Rules};
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags, ResolveFlags};
use rustix::io::Errno;
pub use scan::{in_use, How, Item, Scan, Why};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

pub struct Drive {
    root: OwnedFd,
    /// FAT and exFAT invent inode numbers, so they may change after a remount.
    stable_inodes: bool,
    /// Windows may read it too, so names have to suit it.
    windows: bool,
}

/// One reviewed move. `ino`, `size` and `mtime` pin the file the user looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
    ino: u64,
    size: i64,
    mtime: i64,
}

impl Move {
    /// What identifies the file, as it is written into the journal.
    pub fn mark(&self) -> String {
        format!("{} {} {}", self.ino, self.size, self.mtime)
    }

    /// Nothing if this is no mark.
    pub fn from_mark(from: PathBuf, to: PathBuf, mark: &str) -> Option<Move> {
        let mut m = mark.split(' ');
        let ino = m.next()?.parse().ok()?;
        let size = m.next()?.parse().ok()?;
        let mtime = m.next()?.parse().ok()?;
        m.next().is_none().then_some(Move {
            from,
            to,
            ino,
            size,
            mtime,
        })
    }

    pub fn back(&self) -> Move {
        Move {
            from: self.to.clone(),
            to: self.from.clone(),
            ..*self
        }
    }
}

/// Under which of its two names a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    From,
    To,
    /// A move by linking was cut off between its two steps.
    Both,
    /// Under none of them, or changed since.
    Neither,
}

fn plain(p: &Path) -> io::Result<()> {
    let ok = p.components().next().is_some()
        && p.components().all(|c| matches!(c, Component::Normal(_)));
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path must be relative and plain",
        ))
    }
}

fn split(p: &Path) -> io::Result<(&Path, &OsStr)> {
    plain(p)?;
    Ok((
        p.parent().unwrap_or(Path::new("")),
        p.file_name().expect("plain path has a name"),
    ))
}

impl Drive {
    /// `mount_point` is the drive's root, taken from the mount table.
    pub fn open(mount_point: &Path) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let root = fs::open(mount_point, flags, Mode::empty())?;
        const FAT: u64 = 0x4d44;
        const EXFAT: u64 = 0x2011_bab0;
        // ext4 and its older kinds, btrfs, xfs, f2fs, tmpfs.
        const LINUX: [u64; 5] = [0xef53, 0x9123_683e, 0x5846_5342, 0xf2f5_2010, 0x0102_1994];
        let kind = fs::fstatfs(&root)?.f_type as u64;
        Ok(Self {
            root,
            windows: !LINUX.contains(&kind),
            stable_inodes: kind != FAT && kind != EXFAT,
        })
    }

    fn dir(&self, rel: &Path) -> io::Result<OwnedFd> {
        let rel = if rel.as_os_str().is_empty() {
            Path::new(".")
        } else {
            plain(rel)?;
            rel
        };
        Ok(fs::openat2(
            &self.root,
            rel,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS,
        )?)
    }

    /// Tries on small files of its own in `folder` whether a move here is safe: it arrives, and it
    /// never replaces anything. Leaves nothing behind.
    pub fn probe(&self, folder: &Path) -> io::Result<()> {
        let at = self.dir(folder)?;
        let mut n = 0;
        let name = loop {
            let name = format!(".fm-probe-{}-{n}", std::process::id());
            match fs::mkdirat(&at, &name, Mode::from_raw_mode(0o700)) {
                Ok(()) => break name,
                Err(Errno::EXIST) if n < 1000 => n += 1,
                Err(e) => return Err(e.into()),
            }
        };
        let own = folder.join(&name);
        let tried = self.try_moves(&own);
        // Only what was made here, by name.
        let cleaned = self.dir(&own).and_then(|d| {
            for f in ["a", "b", "c"] {
                match fs::unlinkat(&d, f, AtFlags::empty()) {
                    Ok(()) | Err(Errno::NOENT) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(fs::unlinkat(&at, &name, AtFlags::REMOVEDIR)?)
        });
        tried.and(cleaned)
    }

    fn try_moves(&self, own: &Path) -> io::Result<()> {
        let d = self.dir(own)?;
        for name in ["a", "b"] {
            let new = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
            let f = fs::openat(&d, name, new, Mode::from_raw_mode(0o600))?;
            File::from(f).write_all(name.as_bytes())?;
        }
        let to_c = |name: &str| {
            let st = fs::statat(&d, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let m = Move {
                from: own.join(name),
                to: own.join("c"),
                ino: st.st_ino,
                size: st.st_size,
                mtime: st.st_mtime,
            };
            self.rename(&m, false)
        };
        // Nothing if it is not there.
        let holds = |name: &str| {
            let how = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match fs::openat(&d, name, how, Mode::empty()) {
                Ok(f) => io::read_to_string(File::from(f)),
                Err(Errno::NOENT) => Ok(String::new()),
                Err(e) => Err(e.into()),
            }
        };
        to_c("a")?;
        let refused = to_c("b").is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists);
        match refused && [holds("a")?, holds("b")?, holds("c")?] == ["", "b", "a"] {
            true => Ok(()),
            false => Err(io::Error::other("this drive does not move files safely")),
        }
    }

    fn make_dirs(&self, rel: &Path) -> io::Result<OwnedFd> {
        let mut at = PathBuf::new();
        for part in rel.components() {
            let parent = self.dir(&at)?;
            match fs::mkdirat(&parent, part.as_os_str(), Mode::from_raw_mode(0o755)) {
                Ok(()) | Err(Errno::EXIST) => at.push(part),
                Err(e) => return Err(e.into()),
            }
        }
        self.dir(rel)
    }

    /// With folders that are there already, or come earlier in the plan, as they are written:
    /// "ABBA" and "Abba" would be two folders here and one in Windows.
    fn folder_of(
        &self,
        cat: &Category,
        place: &Place,
        spelled: &mut HashMap<(PathBuf, String), OsString>,
    ) -> PathBuf {
        let mut at = cat.folder.clone();
        for name in place.below() {
            let known = spelled.entry((at.clone(), name.to_lowercase()));
            let name = known.or_insert_with(|| {
                let there = self.spelled(&at, OsStr::new(name));
                there.unwrap_or_else(|| name.into())
            });
            at.push(name);
        }
        at
    }

    fn rename(&self, m: &Move, undoing: bool) -> io::Result<()> {
        let ((fp, fname), (tp, tname)) = (split(&m.from)?, split(&m.to)?);
        let src = self.dir(fp)?;
        let st = fs::statat(&src, fname, AtFlags::SYMLINK_NOFOLLOW)?;
        if !self.is(m, &st) {
            return Err(io::Error::other("it changed since then"));
        }
        let dst = self.make_dirs(tp)?;
        match fs::renameat_with(&src, fname, &dst, tname, RenameFlags::NOREPLACE) {
            Err(Errno::INVAL | Errno::NOSYS) => {
                let linked = match fs::linkat(&src, fname, &dst, tname, AtFlags::empty()) {
                    // An earlier run was cut off between link and unlink.
                    Err(Errno::EXIST) if undoing && self.stable_inodes => {
                        let t = fs::statat(&dst, tname, AtFlags::SYMLINK_NOFOLLOW)?;
                        if (t.st_dev, t.st_ino) != (st.st_dev, st.st_ino) {
                            return Err(taken());
                        }
                        false
                    }
                    Err(Errno::EXIST) => return Err(taken()),
                    r => r.map(|()| true)?,
                };
                fs::fsync(&dst)?;
                if let Err(e) = fs::unlinkat(&src, fname, AtFlags::empty()) {
                    if linked {
                        // The new name was made just now, and the file keeps the old one.
                        fs::unlinkat(&dst, tname, AtFlags::empty())?;
                    }
                    return Err(e.into());
                }
            }
            Err(Errno::EXIST) => return Err(taken()),
            r => r?,
        }
        // Make the move durable before reporting success.
        fs::fsync(&dst)?;
        fs::fsync(&src)?;
        Ok(())
    }

    fn is(&self, m: &Move, st: &fs::Stat) -> bool {
        (m.size, m.mtime) == (st.st_size, st.st_mtime)
            && (!self.stable_inodes || m.ino == st.st_ino)
            && fs::FileType::from_raw_mode(st.st_mode).is_file()
    }

    /// Moves one file. The caller has written it into a journal before.
    pub fn go(&self, m: &Move) -> io::Result<()> {
        self.allowed(m)?;
        self.rename(m, false)
    }

    /// Takes a move back. A file edited or replaced since stays where it is.
    pub fn go_back(&self, m: &Move) -> io::Result<()> {
        self.rename(&m.back(), true)
    }

    fn stat(&self, p: &Path) -> io::Result<Option<fs::Stat>> {
        let (parent, name) = split(p)?;
        let none = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
        match self.dir(parent) {
            Err(e) if none(&e) => Ok(None),
            dir => match fs::statat(dir?, name, AtFlags::SYMLINK_NOFOLLOW) {
                Err(Errno::NOENT) => Ok(None),
                st => Ok(Some(st?)),
            },
        }
    }

    /// Whether something has this name.
    pub fn is_there(&self, p: &Path) -> io::Result<bool> {
        Ok(self.stat(p)?.is_some())
    }

    /// Where the file is now, after a move that may or may not have happened.
    pub fn find(&self, m: &Move) -> io::Result<At> {
        let (from, to) = (self.stat(&m.from)?, self.stat(&m.to)?);
        let is = |s: &Option<fs::Stat>| s.as_ref().is_some_and(|s| self.is(m, s));
        Ok(match (is(&from), is(&to)) {
            // Without lasting numbers there are no links either, so this is another file.
            (true, true) if !self.stable_inodes => At::From,
            (true, true) => At::Both,
            (true, false) => At::From,
            (false, true) => At::To,
            (false, false) => At::Neither,
        })
    }

    /// Ends a move that was cut off between its two steps: the old name goes. Does nothing unless
    /// both names are of this very file.
    pub fn finish(&self, m: &Move) -> io::Result<At> {
        let at = self.find(m)?;
        if at != At::Both {
            return Ok(at);
        }
        let ((from, name), (to, _)) = (split(&m.from)?, split(&m.to)?);
        let from = self.dir(from)?;
        fs::fsync(self.dir(to)?)?;
        fs::unlinkat(&from, name, AtFlags::empty())?;
        fs::fsync(from)?;
        Ok(At::To)
    }

    /// Folders that have to be made for this one, the outer ones first.
    pub fn missing(&self, folder: &Path) -> io::Result<Vec<PathBuf>> {
        let mut all = vec![];
        for p in folder.ancestors().filter(|p| !p.as_os_str().is_empty()) {
            if self.is_there(p)? {
                break;
            }
            all.push(p.to_owned());
        }
        all.reverse();
        Ok(all)
    }

    /// Removes a folder if nothing is in it. False if it stays.
    pub fn remove_empty(&self, folder: &Path) -> io::Result<bool> {
        let (parent, name) = split(folder)?;
        match fs::unlinkat(self.dir(parent)?, name, AtFlags::REMOVEDIR) {
            Ok(()) | Err(Errno::NOENT) => Ok(true),
            Err(Errno::NOTEMPTY | Errno::EXIST | Errno::NOTDIR) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}

fn taken() -> io::Error {
    let why = "the folder has something with this name already";
    io::Error::new(io::ErrorKind::AlreadyExists, why)
}
