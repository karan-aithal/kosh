//! To the trash with a file that has a copy. The hashes of the search are only a hint: here both
//! are read and compared byte for byte, right before one of them goes.
use crate::{ino, kind, lstat, msg, open_parent, open_same, same_bytes, wait_while_paused, Ops};
use rustix::fs::{fstat, FileType, Stat};
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

fn state(s: &Stat) -> impl PartialEq {
    let (m, c) = ((s.st_mtime, s.st_mtime_nsec), (s.st_ctime, s.st_ctime_nsec));
    (s.st_dev, s.st_ino, s.st_size, m, c)
}

impl Ops {
    /// Moves `p` to the trash if `stays` is another file with the same contents.
    pub fn trash_copy(&mut self, p: &Path, stays: &Path, stop: &AtomicBool) -> io::Result<PathBuf> {
        let open = |p: &Path| -> io::Result<_> {
            let (dir, name) = open_parent(p)?;
            let st = lstat(&dir, &name)?;
            if kind(&st) != FileType::RegularFile {
                return Err(msg("it is no longer a file"));
            }
            let (file, now): (File, Stat) = open_same(&dir, &name, &st, p)?;
            Ok((dir, name, file, now))
        };
        let (dir, name, a, was_a) = open(p)?;
        let (keep_dir, keep_name, b, was_b) =
            open(stays).map_err(|e| msg(format!("the copy that stays: {}", crate::why(&e))))?;
        if ino(&was_a) == ino(&was_b) {
            return Err(msg("both names are of the same file, not a copy"));
        }
        let differs = || msg(format!("it is not the same as {}", stays.display()));
        if was_a.st_size != was_b.st_size {
            return Err(differs());
        }
        let (pause, bytes) = (self.pause_flag(), self.bytes());
        bytes.moved.store(0, Relaxed);
        bytes.size.store(was_a.st_size as u64, Relaxed);
        let same = same_bytes(&a, &b, |n| {
            bytes.moved.fetch_add(n as u64, Relaxed);
            wait_while_paused(&pause, stop);
            match stop.load(Relaxed) {
                true => Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")),
                false => Ok(()),
            }
        });
        bytes.size.store(0, Relaxed);
        if !same? {
            return Err(differs());
        }
        // Still those files, under these names, and nobody wrote to them meanwhile.
        let still = state(&fstat(&a)?) == state(&was_a)
            && state(&fstat(&b)?) == state(&was_b)
            && state(&lstat(&dir, &name)?) == state(&was_a)
            && state(&lstat(&keep_dir, &keep_name)?) == state(&was_b);
        if !still {
            return Err(msg("one of the copies changed just now"));
        }
        self.trash_from(&dir, &name, p)
    }
}
