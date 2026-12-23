//! Applies an approved sorting plan inside ONE drive.
//!
//! The classifier (rules or AI) only ever returns a category index. It never
//! supplies a path, so a hostile file name or document cannot steer a move.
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
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags, ResolveFlags};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

pub struct Drive {
    root: OwnedFd,
    /// FAT and exFAT invent inode numbers, so they may change after a remount.
    stable_inodes: bool,
}

/// A destination the user allowed, relative to the drive root.
#[derive(Clone, Debug)]
pub struct Category {
    pub folder: PathBuf,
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
        let kind = fs::fstatfs(&root)?.f_type as u64;
        Ok(Self {
            root,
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
        picks: &[(PathBuf, Option<usize>)],
        cats: &[Category],
    ) -> io::Result<Vec<Move>> {
        let mut out = Vec::new();
        for (from, pick) in picks {
            let Some(cat) = pick.and_then(|i| cats.get(i)) else {
                continue;
            };
            plain(&cat.folder)?;
            let (parent, name) = split(from)?;
            if parent == cat.folder {
                continue;
            }
            let st = fs::statat(self.dir(parent)?, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if !fs::FileType::from_raw_mode(st.st_mode).is_file() {
                continue;
            }
            out.push(Move {
                from: from.clone(),
                to: cat.folder.join(name),
                ino: st.st_ino,
                size: st.st_size,
                mtime: st.st_mtime,
            });
        }
        Ok(out)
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
