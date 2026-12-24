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
//! There is deliberately no copy-and-delete fallback and no plain `rename`.
mod cats;
mod drives;
mod own;
mod review;
mod rules;
mod scan;
pub use cats::{starters, Category, Takes};
pub use drives::{drives, Found, Kind};
pub use own::{Count, Own, Rule};
pub use review::{visible, Fate};
pub use rules::{Note, Pick, Place, Reason, Rules};
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags, ResolveFlags};
use rustix::io::Errno;
pub use scan::{in_use, How, Item, Scan, Why};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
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

#[derive(Debug)]
pub enum Outcome {
    Moved,
    Skipped(String),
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
            self.rename(&m, false, || Ok(()))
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

    /// Builds a reviewable plan. Changes nothing. `None` means "leave it alone".
    pub fn plan(
        &self,
        picks: &[(PathBuf, Option<Place>)],
        cats: &[Category],
    ) -> io::Result<Vec<Move>> {
        let mut out = Vec::new();
        let mut spelled = HashMap::new();
        for (from, place) in picks {
            let place = place.as_ref();
            let Some((cat, place)) = place.and_then(|p| Some((cats.get(p.category)?, p))) else {
                continue;
            };
            plain(&cat.folder)?;
            let folder = self.folder_of(cat, place, &mut spelled);
            let (parent, name) = split(from)?;
            if parent == folder {
                continue;
            }
            let st = fs::statat(self.dir(parent)?, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if !fs::FileType::from_raw_mode(st.st_mode).is_file() {
                continue;
            }
            out.push(Move {
                from: from.clone(),
                to: folder.join(name),
                ino: st.st_ino,
                size: st.st_size,
                mtime: st.st_mtime,
            });
        }
        Ok(out)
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

    fn rename(
        &self,
        m: &Move,
        undoing: bool,
        before: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let ((fp, fname), (tp, tname)) = (split(&m.from)?, split(&m.to)?);
        let src = self.dir(fp)?;
        let st = fs::statat(&src, fname, AtFlags::SYMLINK_NOFOLLOW)?;
        let same = (m.size, m.mtime) == (st.st_size, st.st_mtime)
            && (!self.stable_inodes || m.ino == st.st_ino);
        if !same || !fs::FileType::from_raw_mode(st.st_mode).is_file() {
            return Err(io::Error::other("file changed since then"));
        }
        let dst = self.make_dirs(tp)?;
        before()?;
        match fs::renameat_with(&src, fname, &dst, tname, RenameFlags::NOREPLACE) {
            Err(Errno::INVAL | Errno::NOSYS) => {
                match fs::linkat(&src, fname, &dst, tname, AtFlags::empty()) {
                    // An earlier run was cut off between link and unlink.
                    Err(Errno::EXIST) if undoing && self.stable_inodes => {
                        let t = fs::statat(&dst, tname, AtFlags::SYMLINK_NOFOLLOW)?;
                        if (t.st_dev, t.st_ino) != (st.st_dev, st.st_ino) {
                            return Err(Errno::EXIST.into());
                        }
                    }
                    r => r?,
                }
                fs::fsync(&dst)?;
                fs::unlinkat(&src, fname, AtFlags::empty())?;
            }
            r => r?,
        }
        // Make the move durable before reporting success.
        fs::fsync(&dst)?;
        fs::fsync(&src)?;
        Ok(())
    }

    /// Applies an approved plan. Each move is journalled and synced BEFORE it
    /// happens, so `undo` also works after a crash. Journal errors stop the run.
    pub fn apply(&self, moves: &[Move], journal: &mut File) -> io::Result<Vec<Outcome>> {
        let mut out = Vec::with_capacity(moves.len());
        for m in moves {
            let mut journal_failed = None;
            let r = self.rename(m, false, || {
                writeln!(
                    journal,
                    "{} {} {} {} {}",
                    m.ino,
                    m.size,
                    m.mtime,
                    hex(m.from.as_os_str()),
                    hex(m.to.as_os_str())
                )
                .and_then(|()| journal.sync_data())
                .inspect_err(|e| journal_failed = Some(e.kind()))
            });
            match r {
                Ok(()) => out.push(Outcome::Moved),
                Err(e) if journal_failed.is_some() => return Err(e),
                Err(e) => out.push(Outcome::Skipped(e.to_string())),
            }
        }
        Ok(out)
    }

    /// Reverses a journal, newest first. A move that never happened, or a file
    /// edited or replaced since, no longer matches its record and is skipped.
    pub fn undo(&self, journal: &Path) -> io::Result<Vec<Outcome>> {
        let lines: Vec<String> = BufReader::new(File::open(journal)?)
            .lines()
            .collect::<Result<_, _>>()?;
        Ok(lines
            .iter()
            .rev()
            .map(|l| {
                let Some(m) = parse(l) else {
                    return Outcome::Skipped("damaged journal line".into());
                };
                match self.rename(&m, true, || Ok(())) {
                    Ok(()) => Outcome::Moved,
                    Err(e) => Outcome::Skipped(e.to_string()),
                }
            })
            .collect())
    }
}

// Names may contain newlines or invalid UTF-8, so the journal stores hex.
fn hex(s: &OsStr) -> String {
    s.as_bytes().iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(s: &str) -> Option<PathBuf> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    let v: Option<Vec<u8>> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect();
    Some(PathBuf::from(OsString::from_vec(v?)))
}
/// Reads a line as the move that undoes it: `from` and `to` are swapped.
fn parse(l: &str) -> Option<Move> {
    let mut p = l.split(' ');
    let (ino, size, mtime) = (
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
    );
    let (from, to) = (unhex(p.next()?)?, unhex(p.next()?)?);
    p.next().is_none().then_some(Move {
        from: to,
        to: from,
        ino,
        size,
        mtime,
    })
}
