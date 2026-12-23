//! File operations that never lose data: safe copy, move, rename, trash, undo.
//!
//! Every action writes its intent to a SQLite journal first and its result
//! after. Data is copied into a private staging folder next to the destination,
//! synced, then renamed into place with `RENAME_NOREPLACE`, so a crash leaves
//! either nothing new or a complete file, and the source is never removed
//! before the copy is verified. Recovery on start only deletes its own staging
//! folders.
//!
//! Symlink safety: a path given by the user is resolved once, to the folder
//! that holds the item (following links the way the user meant). From then on
//! everything works through folder file descriptors with `*at` calls and
//! NOFOLLOW, never by rebuilding path strings. A folder swapped for a symlink
//! while we work is therefore refused instead of followed, whether it is in
//! the source tree, the destination tree or the staging area. Strings are kept
//! only for messages, the journal and trash info files.
use rusqlite::{params, Connection};
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{
        self as rfs, AtFlags, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat, Timespec,
        Timestamps,
    },
    io::Errno,
};
use std::{
    ffi::{CString, OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

mod folders;
mod perms;
mod queue;
mod trash;
pub use folders::Folders;
pub use perms::{change, count, my_uid, open_file, Change, Changed, Count};
pub use queue::{run, Event, Kind, Queue, Status};
pub use trash::{trashed, TrashCfg, Trashed};

/// What to do when the destination name is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Skip,
    KeepBoth,
    /// The old file goes to the trash, never straight to oblivion.
    Replace,
    /// Folder onto folder: combine them. Files inside that collide are kept both,
    /// unless the contents are identical: then there is nothing to do.
    Merge,
}

#[derive(Debug, Default)]
pub struct Report {
    /// Where the item ended up; `None` when it was skipped.
    pub dest: Option<PathBuf>,
    /// Things the destination could not store, skipped files, kept originals.
    pub warnings: Vec<String>,
}

pub struct Ops {
    db: Connection,
    cfg: TrashCfg,
    /// The queue job and item being worked on. Actions of one job undo together.
    job: Option<(i64, i64)>,
    /// While true, a running copy waits. Cancel still works.
    pause: Arc<AtomicBool>,
    /// Shared while we run. Whoever gets it exclusively is alone and may repair.
    _lock: Option<File>,
}

pub(crate) fn io_err(m: impl Into<String>) -> io::Error {
    io::Error::other(m.into())
}
fn msg(m: impl Into<String>) -> io::Error {
    io_err(m)
}
pub(crate) fn ctx_uid() -> u32 {
    rustix::process::getuid().as_raw()
}
fn other<E: std::error::Error + Send + Sync + 'static>(e: E) -> io::Error {
    io::Error::other(e)
}

const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);
type Ino = (u64, u64);

// ---- descriptor helpers -------------------------------------------------

/// The one place a user-supplied path is resolved (links followed, as meant).
fn open_dir_path(p: &Path) -> io::Result<OwnedFd> {
    Ok(rfs::open(p, DIR, Mode::empty())?)
}
/// A child folder, never through a symlink.
fn open_dir_at(dir: &impl AsFd, name: &OsStr) -> io::Result<OwnedFd> {
    Ok(rfs::openat(
        dir,
        name,
        DIR | OFlags::NOFOLLOW,
        Mode::empty(),
    )?)
}
fn lstat(dir: &impl AsFd, name: &OsStr) -> io::Result<Stat> {
    Ok(rfs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?)
}
fn present(dir: &impl AsFd, name: &OsStr) -> bool {
    lstat(dir, name).is_ok()
}
fn kind(st: &Stat) -> FileType {
    FileType::from_raw_mode(st.st_mode)
}
fn ino(st: &Stat) -> Ino {
    (st.st_dev, st.st_ino)
}
fn rename_noreplace(fd1: &impl AsFd, n1: &OsStr, fd2: &impl AsFd, n2: &OsStr) -> io::Result<()> {
    Ok(rfs::renameat_with(
        fd1,
        n1,
        fd2,
        n2,
        RenameFlags::NOREPLACE,
    )?)
}
fn sync(fd: &impl AsFd) {
    let _ = rfs::fsync(fd);
}

/// "a/b/c" -> (folder "a/b", name "c"). `..` and `/` have no name and are refused.
fn split(p: &Path) -> io::Result<(PathBuf, OsString)> {
    let name = p.file_name().ok_or_else(|| msg("no file name"))?.to_owned();
    let parent = match p.parent() {
        Some(x) if !x.as_os_str().is_empty() => x.to_owned(),
        _ => PathBuf::from("."),
    };
    Ok((parent, name))
}
fn open_parent(p: &Path) -> io::Result<(OwnedFd, OsString)> {
    let (parent, name) = split(p)?;
    Ok((open_dir_path(&parent)?, name))
}

fn names_in(fd: &impl AsFd) -> io::Result<Vec<(OsString, FileType)>> {
    let mut v = Vec::new();
    for e in rfs::Dir::read_from(fd)? {
        let e = e?;
        let n = e.file_name().to_bytes();
        if n != b"." && n != b".." {
            v.push((OsString::from_vec(n.to_vec()), e.file_type()));
        }
    }
    Ok(v)
}

/// A fingerprint used to notice that something changed since we looked.
fn tree_sig(dir: &impl AsFd, name: &OsStr) -> io::Result<String> {
    let st = lstat(dir, name)?;
    match kind(&st) {
        FileType::Symlink => {
            let t = rfs::readlinkat(dir, name, Vec::new())?;
            Ok(format!("l{}", t.to_string_lossy()))
        }
        FileType::Directory => {
            fn walk(fd: &OwnedFd, acc: &mut (u64, u64, i128)) -> io::Result<()> {
                for (n, _) in names_in(fd)? {
                    let st = lstat(fd, &n)?;
                    acc.0 += 1;
                    acc.1 += st.st_size as u64;
                    acc.2 = acc.2.max(
                        i128::from(st.st_mtime) * 1_000_000_000 + i128::from(st.st_mtime_nsec),
                    );
                    if kind(&st) == FileType::Directory {
                        walk(&open_dir_at(fd, &n)?, acc)?;
                    }
                }
                Ok(())
            }
            let mut acc = (0, 0, 0);
            walk(&open_dir_at(dir, name)?, &mut acc)?;
            Ok(format!("d{}:{}:{}", acc.0, acc.1, acc.2))
        }
        _ => Ok(format!(
            "f{}:{}:{}",
            st.st_size, st.st_mtime, st.st_mtime_nsec
        )),
    }
}

/// Deletes by file descriptor, so a folder swapped for a link is unlinked, not entered.
pub(crate) fn remove_at(dir: &impl AsFd, name: &OsStr) -> io::Result<()> {
    if kind(&lstat(dir, name)?) == FileType::Directory {
        let fd = open_dir_at(dir, name)?;
        for (n, _) in names_in(&fd)? {
            remove_at(&fd, &n)?;
        }
        Ok(rfs::unlinkat(dir, name, AtFlags::REMOVEDIR)?)
    } else {
        Ok(rfs::unlinkat(dir, name, AtFlags::empty())?)
    }
}

/// Is the folder `fd` equal to, or somewhere below, the folder `target`?
fn is_inside(fd: &OwnedFd, target: Ino) -> io::Result<bool> {
    let mut cur = fd.try_clone()?;
    loop {
        let here = ino(&rfs::fstat(&cur)?);
        if here == target {
            return Ok(true);
        }
        let up = rfs::openat(&cur, "..", DIR, Mode::empty())?;
        if ino(&rfs::fstat(&up)?) == here {
            return Ok(false); // reached the root
        }
        cur = up;
    }
}

/// "name.txt" -> "name (copy).txt" -> "name (copy 2).txt"
fn keep_name(name: &OsStr, k: u32) -> OsString {
    let b = name.as_bytes();
    let dot = b.iter().rposition(|&c| c == b'.').filter(|&i| i > 0);
    let (stem, ext) = dot.map_or((b, &b""[..]), |i| b.split_at(i));
    let mut out = stem.to_vec();
    if k <= 1 {
        out.extend_from_slice(b" (copy)");
    } else {
        out.extend_from_slice(format!(" (copy {k})").as_bytes());
    }
    out.extend_from_slice(ext);
    OsString::from_vec(out)
}

// ---- one operation's working state ---------------------------------------

struct Ctx<'a> {
    id: i64,
    /// The destination folder; the staging folder is created inside it.
    root: OwnedFd,
    stage: Option<(OwnedFd, OsString)>,
    n: u32,
    policy: Policy,
    cancel: &'a AtomicBool,
    pause: &'a AtomicBool,
    /// We are filling a folder that is itself still in staging.
    staged: bool,
    cfg: &'a TrashCfg,
    warnings: Vec<String>,
    undoable: bool,
    replaced: Option<PathBuf>,
    skipped: u32,
}

pub(crate) fn wait_while_paused(pause: &AtomicBool, cancel: &AtomicBool) {
    while pause.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn random_hex() -> io::Result<String> {
    let mut b = [0u8; 8];
    rustix::rand::getrandom(&mut b, rustix::rand::GetRandomFlags::empty())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

impl Ctx<'_> {
    /// Names can still clash inside a staged folder (a drive that ignores case):
    /// both came from the source, so both are kept.
    fn policy(&self) -> Policy {
        if self.staged {
            Policy::KeepBoth
        } else {
            self.policy
        }
    }

    fn check(&self) -> io::Result<()> {
        wait_while_paused(self.pause, self.cancel);
        if self.cancel.load(Ordering::Relaxed) {
            Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
        } else {
            Ok(())
        }
    }

    /// A fresh entry name inside the private staging folder. The folder has an
    /// unguessable name and must be new: if the name is taken, we do not use it.
    fn stage_file(&mut self) -> io::Result<(OwnedFd, OsString)> {
        if self.stage.is_none() {
            let mut last = None;
            for _ in 0..8 {
                let name = OsString::from(format!(".fm-tmp-{}-{}", self.id, random_hex()?));
                match rfs::mkdirat(&self.root, &name, Mode::from_raw_mode(0o700)) {
                    Ok(()) => {
                        let fd = open_dir_at(&self.root, &name)?;
                        if rfs::fstat(&fd)?.st_uid != ctx_uid() {
                            return Err(msg("staging folder is not ours"));
                        }
                        self.stage = Some((fd, name));
                        break;
                    }
                    Err(Errno::EXIST) => last = Some(Errno::EXIST),
                    Err(e) => return Err(e.into()),
                }
            }
            if self.stage.is_none() {
                return Err(last.map_or_else(|| msg("no staging folder"), Into::into));
            }
        }
        self.n += 1;
        let fd = self.stage.as_ref().map(|s| s.0.try_clone()).transpose()?;
        Ok((
            fd.ok_or_else(|| msg("no staging folder"))?,
            self.n.to_string().into(),
        ))
    }

    fn cleanup(&mut self) {
        if let Some((fd, name)) = self.stage.take() {
            drop(fd);
            let _ = remove_at(&self.root, &name);
        }
    }

    /// Old item goes to the trash. Only a top-level replace can be undone.
    fn trash_old(
        &mut self,
        dir: &OwnedFd,
        name: &OsStr,
        shown: &Path,
        depth: u32,
    ) -> io::Result<()> {
        let t = trash::trash_at(self.cfg, dir, name, shown)?;
        if depth == 0 {
            self.replaced = Some(t);
        } else {
            self.undoable = false;
        }
        Ok(())
    }
}

// ---- copying ---------------------------------------------------------------

/// Clone if the drive can, else chunked `copy_file_range`, else read/write.
/// Chunks let a cancel take effect mid-file.
fn copy_data(src: &File, dst: &File, len: u64, ctx: &Ctx) -> io::Result<u64> {
    if rfs::ioctl_ficlone(dst, src).is_ok() {
        return Ok(len);
    }
    let (mut total, mut kernel) = (0u64, true);
    let mut buf = Vec::new();
    loop {
        ctx.check()?;
        if kernel {
            match rfs::copy_file_range(src, None, dst, None, 8 << 20) {
                Ok(0) => return Ok(total),
                Ok(n) => {
                    total += n as u64;
                    continue;
                }
                Err(Errno::XDEV | Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP | Errno::PERM) => {
                    kernel = false
                }
                Err(e) => return Err(e.into()),
            }
        }
        buf.resize(1 << 20, 0);
        let n = (&*src).read(&mut buf)?;
        if n == 0 {
            return Ok(total);
        }
        (&*dst).write_all(&buf[..n])?;
        total += n as u64;
    }
}

fn copy_xattrs(src: &impl AsFd, dst: &impl AsFd, shown: &Path, ctx: &mut Ctx) {
    let mut list = vec![0u8; 65536];
    let Ok(n) = rfs::flistxattr(src, &mut list) else {
        return;
    };
    for name in list[..n].split(|&b| b == 0).filter(|n| !n.is_empty()) {
        let Ok(c) = CString::new(name) else { continue };
        let mut val = vec![0u8; 65536];
        let r = rfs::fgetxattr(src, &c, &mut val)
            .and_then(|l| rfs::fsetxattr(dst, &c, &val[..l], rfs::XattrFlags::empty()));
        if let Err(e) = r {
            ctx.warnings.push(format!(
                "{}: could not keep attribute {}: {e}",
                shown.display(),
                String::from_utf8_lossy(name)
            ));
        }
    }
}

fn times(st: &Stat) -> Timestamps {
    Timestamps {
        last_access: Timespec {
            tv_sec: st.st_atime as _,
            tv_nsec: st.st_atime_nsec as _,
        },
        last_modification: Timespec {
            tv_sec: st.st_mtime as _,
            tv_nsec: st.st_mtime_nsec as _,
        },
    }
}

/// Writes a complete, synced copy of `src_dir/name` into the staging folder.
/// Returns the staging entry (folder fd and name).
fn write_stage(
    ctx: &mut Ctx,
    src_dir: &OwnedFd,
    name: &OsStr,
    st: &Stat,
    shown: &Path,
) -> io::Result<(OwnedFd, OsString)> {
    let (stage, entry) = ctx.stage_file()?;
    let r = (|| -> io::Result<()> {
        if kind(st) == FileType::Symlink {
            let target = rfs::readlinkat(src_dir, name, Vec::new())?;
            return Ok(rfs::symlinkat(target.as_c_str(), &stage, &entry)?);
        }
        // NONBLOCK so a FIFO swapped in cannot hang us; then prove it is the same regular file.
        let s = rfs::openat(
            src_dir,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let now = rfs::fstat(&s)?;
        if kind(&now) != FileType::RegularFile || ino(&now) != ino(st) {
            return Err(msg(format!("{} changed while copying", shown.display())));
        }
        let d = rfs::openat(
            &stage,
            &entry,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?;
        let (s, d) = (File::from(s), File::from(d));
        let copied = copy_data(&s, &d, now.st_size as u64, ctx)?;
        let after = rfs::fstat(&s)?;
        let touched = (after.st_mtime, after.st_mtime_nsec) != (now.st_mtime, now.st_mtime_nsec);
        if touched || copied != after.st_size as u64 || copied != rfs::fstat(&d)?.st_size as u64 {
            return Err(msg(format!("{} changed while copying", shown.display())));
        }
        copy_xattrs(&s, &d, shown, ctx);
        rfs::fchmod(&d, Mode::from_raw_mode(now.st_mode & 0o7777))?;
        rfs::futimens(&d, &times(&now))?;
        d.sync_all()
    })();
    match r {
        Ok(()) => Ok((stage, entry)),
        Err(e) => {
            let _ = rfs::unlinkat(&stage, &entry, AtFlags::empty());
            Err(e)
        }
    }
}

/// Where an item is: a folder and a name in it.
#[derive(Clone, Copy)]
struct At<'a> {
    dir: &'a OwnedFd,
    name: &'a OsStr,
}

/// Copies one item (file, symlink or folder tree) to `dst`, applying the policy.
/// `shown` is the destination as text, for messages and trash info only.
/// Returns the final name used in the destination folder.
fn place(
    ctx: &mut Ctx,
    src: At,
    dst: At,
    shown: &Path,
    depth: u32,
) -> io::Result<Option<OsString>> {
    ctx.check()?;
    let st = lstat(src.dir, src.name)?;
    match kind(&st) {
        FileType::Directory => place_dir(ctx, src, &st, dst, shown, depth),
        FileType::RegularFile | FileType::Symlink => place_file(ctx, src, &st, dst, shown, depth),
        _ => {
            ctx.warnings
                .push(format!("{}: not a regular file, skipped", shown.display()));
            ctx.skipped += 1;
            Ok(None)
        }
    }
}

/// Same bytes (or same link target)? Then a merge has nothing to do for this file.
fn identical(a: At, st: &Stat, b: At) -> bool {
    let Ok(other) = lstat(b.dir, b.name) else {
        return false;
    };
    if kind(&other) != kind(st) || other.st_size != st.st_size {
        return false;
    }
    if kind(st) == FileType::Symlink {
        let link = |x: At| rfs::readlinkat(x.dir, x.name, Vec::new()).ok();
        return link(a).is_some_and(|t| Some(t) == link(b));
    }
    let open = |x: At, want: &Stat| -> io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let f = File::from(rfs::openat(x.dir, x.name, flags, Mode::empty())?);
        if ino(&rfs::fstat(&f)?) == ino(want) {
            Ok(f)
        } else {
            Err(msg("changed"))
        }
    };
    let same = || -> io::Result<bool> {
        let (mut fa, mut fb) = (open(a, st)?, open(b, &other)?);
        let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
        loop {
            let n = fa.read(&mut ba)?;
            if n == 0 {
                return Ok(fb.read(&mut bb)? == 0);
            }
            fb.read_exact(&mut bb[..n])?;
            if ba[..n] != bb[..n] {
                return Ok(false);
            }
        }
    };
    same().unwrap_or(false)
}

/// Renames a finished staging entry into place, applying the policy if the name is taken.
fn settle(
    ctx: &mut Ctx,
    from: At,
    dst: At,
    shown: &Path,
    depth: u32,
) -> io::Result<Option<OsString>> {
    let mut target = dst.name.to_owned();
    let mut k = 1;
    let r = loop {
        match rename_noreplace(from.dir, from.name, dst.dir, &target) {
            Ok(()) => {
                sync(dst.dir);
                return Ok(Some(target));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => match ctx.policy() {
                Policy::Skip => {
                    ctx.skipped += 1;
                    break Ok(None);
                }
                Policy::KeepBoth | Policy::Merge => {
                    target = keep_name(dst.name, k);
                    k += 1;
                }
                Policy::Replace => {
                    let p = shown.with_file_name(&target);
                    if let Err(e) = ctx.trash_old(dst.dir, &target, &p, depth) {
                        break Err(e);
                    }
                }
            },
            Err(e) => break Err(e),
        }
    };
    let _ = remove_at(from.dir, from.name);
    r
}

fn place_file(
    ctx: &mut Ctx,
    src: At,
    st: &Stat,
    dst: At,
    shown: &Path,
    depth: u32,
) -> io::Result<Option<OsString>> {
    if ctx.policy() == Policy::Skip && present(dst.dir, dst.name) {
        ctx.skipped += 1;
        return Ok(None);
    }
    if ctx.policy() == Policy::Merge && identical(src, st, dst) {
        return Ok(Some(dst.name.to_owned()));
    }
    let (stage, entry) = write_stage(ctx, src.dir, src.name, st, shown)?;
    let from = At {
        dir: &stage,
        name: &entry,
    };
    settle(ctx, from, dst, shown, depth)
}

fn place_dir(
    ctx: &mut Ctx,
    src: At,
    st: &Stat,
    dst: At,
    shown: &Path,
    depth: u32,
) -> io::Result<Option<OsString>> {
    // The folder we are about to read must be the one we looked at.
    let src_fd = open_dir_at(src.dir, src.name)?;
    if ino(&rfs::fstat(&src_fd)?) != ino(st) {
        return Err(msg(format!("{} changed while copying", shown.display())));
    }
    // Only a real folder is merged into; a symlink in its place is a conflict.
    if ctx.policy() == Policy::Merge
        && lstat(dst.dir, dst.name).is_ok_and(|s| kind(&s) == FileType::Directory)
    {
        ctx.undoable = false;
        let dst_fd = open_dir_at(dst.dir, dst.name)?;
        place_children(ctx, &src_fd, &dst_fd, shown, depth)?;
        sync(&dst_fd);
        return Ok(Some(dst.name.to_owned()));
    }
    if ctx.policy() == Policy::Skip && present(dst.dir, dst.name) {
        ctx.skipped += 1;
        return Ok(None);
    }
    // A new folder is filled in staging and appears complete or not at all, so
    // a cancel or crash never leaves a half-copied folder that looks finished.
    let (stage, entry) = ctx.stage_file()?;
    rfs::mkdirat(&stage, &entry, Mode::from_raw_mode(0o700))?;
    let dst_fd = open_dir_at(&stage, &entry)?;
    let outer = std::mem::replace(&mut ctx.staged, true);
    let filled = place_children(ctx, &src_fd, &dst_fd, shown, depth);
    ctx.staged = outer;
    filled?;
    sync(&dst_fd);
    let from = At {
        dir: &stage,
        name: &entry,
    };
    let done = settle(ctx, from, dst, shown, depth)?;
    if done.is_some() {
        // Metadata last: a read-only folder can be neither filled nor moved.
        rfs::fchmod(&dst_fd, Mode::from_raw_mode(st.st_mode & 0o7777))?;
        copy_xattrs(&src_fd, &dst_fd, shown, ctx);
        rfs::futimens(&dst_fd, &times(st))?;
        sync(&dst_fd);
    }
    Ok(done)
}

fn place_children(
    ctx: &mut Ctx,
    src: &OwnedFd,
    dst: &OwnedFd,
    shown: &Path,
    depth: u32,
) -> io::Result<()> {
    for (n, _) in names_in(src)? {
        let (from, to) = (At { dir: src, name: &n }, At { dir: dst, name: &n });
        place(ctx, from, to, &shown.join(&n), depth + 1)?;
    }
    Ok(())
}

/// Moves one item: a rename when possible, else copy, verify, then delete.
fn move_item(ctx: &mut Ctx, src: At, dst: At, shown: &Path) -> io::Result<Option<OsString>> {
    let before = tree_sig(src.dir, src.name)?;
    let src_is_dir = kind(&lstat(src.dir, src.name)?) == FileType::Directory;
    let mut target = dst.name.to_owned();
    let mut k = 1;
    loop {
        match rename_noreplace(src.dir, src.name, dst.dir, &target) {
            Ok(()) => {
                sync(dst.dir);
                sync(src.dir);
                return Ok(Some(target));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => match ctx.policy {
                Policy::Merge
                    if src_is_dir
                        && lstat(dst.dir, &target)
                            .is_ok_and(|s| kind(&s) == FileType::Directory) =>
                {
                    break
                }
                Policy::KeepBoth | Policy::Merge => {
                    target = keep_name(dst.name, k);
                    k += 1;
                }
                Policy::Skip => {
                    ctx.skipped += 1;
                    return Ok(None);
                }
                Policy::Replace => {
                    let p = shown.with_file_name(&target);
                    ctx.trash_old(dst.dir, &target, &p, 0)?;
                }
            },
            Err(e) if e.raw_os_error() == Some(Errno::XDEV.raw_os_error()) => break,
            Err(e) => return Err(e),
        }
    }
    let Some(dest) = place(ctx, src, dst, shown, 0)? else {
        return Ok(None);
    };
    if ctx.skipped == 0 && tree_sig(src.dir, src.name)? == before {
        remove_at(src.dir, src.name)?;
        sync(src.dir);
    } else {
        ctx.undoable = false;
        ctx.warnings.push(format!(
            "{}: copied, but the original was kept because it changed or parts were skipped",
            shown.display()
        ));
    }
    Ok(Some(dest))
}

// ---- journal ---------------------------------------------------------------

fn db<T>(r: rusqlite::Result<T>) -> io::Result<T> {
    r.map_err(other)
}
fn blob(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}
fn path(b: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(b))
}

impl Ops {
    /// Opens the journal and repairs after a crash. The returned notes are for the user.
    pub fn open(db_path: &Path, cfg: TrashCfg) -> io::Result<(Ops, Vec<String>)> {
        let lock = File::create(db_path.with_extension("lock"))?;
        let alone = rfs::flock(&lock, FlockOperation::NonBlockingLockExclusive).is_ok();
        let conn = db(Connection::open(db_path))?;
        db(conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS journal(
               id INTEGER PRIMARY KEY, kind TEXT NOT NULL, a BLOB, b BLOB, extra BLOB,
               stage BLOB, sig TEXT, state TEXT NOT NULL);",
        ))?;
        let _ = conn.execute("ALTER TABLE journal ADD COLUMN grp INTEGER", []); // older journals
        let _ = conn.execute("ALTER TABLE journal ADD COLUMN item INTEGER", []);
        db(queue::create_tables(&conn))?;
        db(folders::create_table(&conn))?;
        let mut ops = Ops {
            db: conn,
            cfg,
            job: None,
            pause: Arc::default(),
            _lock: None,
        };
        let mut notes = Vec::new();
        // A second window must not "repair" what the first is still doing.
        if alone {
            notes = ops.recover()?;
            db(queue::restore(&ops.db))?;
        }
        rfs::flock(&lock, FlockOperation::LockShared)?;
        ops._lock = Some(lock);
        Ok((ops, notes))
    }

    /// A second handle on the same journal, so a rename or an undo does not wait
    /// for a long copy. Only valid while the first one lives (it holds the lock).
    pub fn sibling(&self) -> io::Result<Ops> {
        let conn = db(Connection::open(self.db.path().unwrap_or_default()))?;
        db(conn.execute_batch("PRAGMA synchronous=FULL;"))?;
        Ok(Ops {
            db: conn,
            cfg: self.cfg.clone(),
            job: None,
            pause: Arc::default(),
            _lock: None,
        })
    }

    pub fn pause_flag(&self) -> Arc<AtomicBool> {
        self.pause.clone()
    }

    fn recover(&mut self) -> io::Result<Vec<String>> {
        type Row = (i64, String, Vec<u8>, Vec<u8>, Option<Vec<u8>>, String);
        let rows: Vec<Row> = {
            let mut q = db(self.db.prepare(
                "SELECT id,kind,a,b,stage,state FROM journal WHERE state IN ('intent','undoing')",
            ))?;
            let it = db(q.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            }))?;
            it.filter_map(Result::ok).collect()
        };
        let mut notes = Vec::new();
        for (id, kind, a, b, stage, state) in rows {
            if let Some(dir) = stage.and_then(|s| open_dir_path(&path(s)).ok()) {
                // Only our own staging folders: right prefix, a real folder, owned by us.
                let prefix = format!(".fm-tmp-{id}-");
                for (n, _) in names_in(&dir).unwrap_or_default() {
                    let ours = n.as_bytes().starts_with(prefix.as_bytes())
                        && lstat(&dir, &n).is_ok_and(|s| kind_is_dir(&s) && s.st_uid == ctx_uid());
                    if ours {
                        let _ = remove_at(&dir, &n);
                    }
                }
            }
            let (a, b) = (path(a), path(b));
            let both = |p: &Path| split(p).and_then(|(d, n)| Ok((open_dir_path(&d)?, n)));
            let present_at = |p: &Path| both(p).is_ok_and(|(d, n)| present(&d, &n));
            if matches!(kind.as_str(), "move" | "restore") && present_at(&a) && present_at(&b) {
                notes.push(format!(
                    "An interrupted move left both {} and {}. Both were kept; check them.",
                    a.display(),
                    b.display()
                ));
            } else if state == "intent" && !matches!(kind.as_str(), "mkdir" | "new file" | "link") {
                notes.push(format!(
                    "An interrupted {kind} of {} was cleaned up.",
                    a.display()
                ));
            }
            let next = if state == "undoing" {
                "done"
            } else {
                "aborted"
            };
            db(self
                .db
                .execute("UPDATE journal SET state=?1 WHERE id=?2", params![next, id]))?;
        }
        trash::sweep_orphans(&self.cfg);
        Ok(notes)
    }

    fn begin(&self, kind: &str, a: &Path, b: &Path, stage_dir: &Path) -> io::Result<i64> {
        db(self.db.execute(
            "INSERT INTO journal(kind,a,b,stage,state,grp,item) VALUES(?1,?2,?3,?4,'intent',?5,?6)",
            params![
                kind,
                blob(a),
                blob(b),
                blob(stage_dir),
                // Negative, so a job never shares a group with a single action.
                self.job.map(|j| -j.0),
                self.job.map(|j| j.1)
            ],
        ))?;
        let id = self.db.last_insert_rowid();
        if self.job.is_none() {
            db(self
                .db
                .execute("UPDATE journal SET grp=id WHERE id=?1", [id]))?;
        }
        Ok(id)
    }

    fn finish(
        &self,
        id: i64,
        b: &Path,
        sig: Option<String>,
        extra: Option<&Path>,
    ) -> io::Result<()> {
        db(self.db.execute(
            "UPDATE journal SET b=?1,sig=?2,extra=?3,state='done' WHERE id=?4",
            params![blob(b), sig, extra.map(blob), id],
        ))?;
        Ok(())
    }

    fn state(&self, id: i64, s: &str) {
        let _ = self
            .db
            .execute("UPDATE journal SET state=?1 WHERE id=?2", params![s, id]);
    }

    fn ctx<'a>(
        &'a self,
        id: i64,
        root: &OwnedFd,
        policy: Policy,
        cancel: &'a AtomicBool,
    ) -> io::Result<Ctx<'a>> {
        Ok(Ctx {
            id,
            root: root.try_clone()?,
            stage: None,
            n: 0,
            policy,
            cancel,
            pause: &self.pause,
            staged: false,
            cfg: &self.cfg,
            warnings: Vec::new(),
            undoable: true,
            replaced: None,
            skipped: 0,
        })
    }

    pub fn copy(
        &mut self,
        src: &Path,
        dst_dir: &Path,
        policy: Policy,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        self.transfer("copy", src, dst_dir, policy, cancel)
    }

    pub fn mv(
        &mut self,
        src: &Path,
        dst_dir: &Path,
        policy: Policy,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        self.transfer("move", src, dst_dir, policy, cancel)
    }

    fn transfer(
        &mut self,
        kind: &str,
        src: &Path,
        dst_dir: &Path,
        policy: Policy,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        let (src_dir, name) = open_parent(src)?;
        let dst_fd = open_dir_path(dst_dir)?;
        let st = lstat(&src_dir, &name)?;
        let same = ino(&rfs::fstat(&src_dir)?) == ino(&rfs::fstat(&dst_fd)?);
        if kind_is_dir(&st) && is_inside(&dst_fd, ino(&st))? {
            return Err(msg("a folder cannot go into itself"));
        }
        if same {
            if kind == "move" || policy == Policy::Skip {
                return Ok(Report::default());
            }
            if matches!(policy, Policy::Replace | Policy::Merge) {
                return Err(msg("source and destination are the same item"));
            }
        }
        let target = dst_dir.join(&name);
        let id = self.begin(kind, src, &target, dst_dir)?;
        let mut ctx = self.ctx(id, &dst_fd, policy, cancel)?;
        let (s, d) = (
            At {
                dir: &src_dir,
                name: &name,
            },
            At {
                dir: &dst_fd,
                name: &name,
            },
        );
        let r = if kind == "copy" {
            place(&mut ctx, s, d, &target, 0)
        } else {
            move_item(&mut ctx, s, d, &target)
        };
        ctx.cleanup();
        let (undoable, replaced, warnings) = (ctx.undoable, ctx.replaced.take(), ctx.warnings);
        match r {
            Ok(Some(final_name)) => {
                let dest = dst_dir.join(&final_name);
                let sig = if undoable {
                    tree_sig(&dst_fd, &final_name).ok()
                } else {
                    None
                };
                self.finish(id, &dest, sig, replaced.as_deref())?;
                Ok(Report {
                    dest: Some(dest),
                    warnings,
                })
            }
            Ok(None) => {
                self.finish(id, &target, None, None)?;
                self.state(id, "skipped");
                Ok(Report {
                    dest: None,
                    warnings,
                })
            }
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    pub fn rename(&mut self, from: &Path, new_name: &OsStr) -> io::Result<PathBuf> {
        valid_name(new_name)?;
        let (dir, old) = open_parent(from)?;
        let to = from.with_file_name(new_name);
        let id = self.begin("move", from, &to, from.parent().unwrap_or(Path::new(".")))?;
        match rename_noreplace(&dir, &old, &dir, new_name) {
            Ok(()) => {
                sync(&dir);
                self.finish(id, &to, tree_sig(&dir, new_name).ok(), None)?;
                Ok(to)
            }
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    /// Journals the making of one new thing with a name of its own.
    fn make(
        &mut self,
        kind: &str,
        parent: &Path,
        name: &OsStr,
        f: impl FnOnce(&OwnedFd) -> rustix::io::Result<()>,
    ) -> io::Result<PathBuf> {
        valid_name(name)?;
        let dir = open_dir_path(parent)?;
        let p = parent.join(name);
        let id = self.begin(kind, &p, &p, parent)?;
        match f(&dir) {
            Ok(()) => {
                sync(&dir);
                self.finish(id, &p, tree_sig(&dir, name).ok(), None)?;
                Ok(p)
            }
            Err(e) => {
                self.state(id, "failed");
                Err(e.into())
            }
        }
    }

    pub fn mkdir(&mut self, parent: &Path, name: &OsStr) -> io::Result<PathBuf> {
        self.make("mkdir", parent, name, |d| {
            rfs::mkdirat(d, name, Mode::from_raw_mode(0o777))
        })
    }

    /// A new, empty file.
    pub fn mkfile(&mut self, parent: &Path, name: &OsStr) -> io::Result<PathBuf> {
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        self.make("new file", parent, name, |d| {
            rfs::openat(d, name, flags, Mode::from_raw_mode(0o666)).map(drop)
        })
    }

    /// A symbolic link to `to`, named after it, in the folder `dir`.
    pub fn link(&mut self, to: &Path, dir: &Path) -> io::Result<PathBuf> {
        let (at, name) = open_parent(to)?;
        lstat(&at, &name)?;
        let to = std::path::absolute(to)?;
        let mut base = OsString::from("Link to ");
        base.push(&name);
        for k in 0.. {
            let n = if k == 0 {
                base.clone()
            } else {
                keep_name(&base, k)
            };
            match self.make("link", dir, &n, |d| rfs::symlinkat(&to, d, &n)) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) if e.raw_os_error() == Some(Errno::PERM.raw_os_error()) => {
                    return Err(msg("this drive cannot store links"));
                }
                r => return r,
            }
        }
        unreachable!("the loop ends only by returning")
    }

    /// Takes an item out of the trash, back to where it was. If the name is taken there, both
    /// are kept.
    pub fn restore(&mut self, trashed: &Path, cancel: &AtomicBool) -> io::Result<Report> {
        let to = trash::origin(&self.cfg, trashed)?;
        let (files, name, info) = trash::locate(trashed)?;
        let (parent, to_name) = split(&to)?;
        // The folder it was in may have been deleted after it.
        std::fs::create_dir_all(&parent)?;
        let dir = open_dir_path(&parent)?;
        let id = self.begin("restore", trashed, &to, &parent)?;
        let mut ctx = self.ctx(id, &dir, Policy::KeepBoth, cancel)?;
        let (from, at) = (
            At { dir: &files, name },
            At {
                dir: &dir,
                name: &to_name,
            },
        );
        let r = move_item(&mut ctx, from, at, &to);
        ctx.cleanup();
        let mut warnings = ctx.warnings;
        match r {
            Ok(Some(n)) => {
                if !present(&files, name) {
                    trash::drop_info(&info, name);
                }
                let dest = parent.join(&n);
                if n != to_name {
                    warnings.push(format!(
                        "{} exists again, so it came back as {}",
                        to.display(),
                        n.to_string_lossy()
                    ));
                }
                self.finish(id, &dest, tree_sig(&dir, &n).ok(), None)?;
                Ok(Report {
                    dest: Some(dest),
                    warnings,
                })
            }
            Ok(None) => {
                self.state(id, "skipped");
                Ok(Report {
                    dest: None,
                    warnings,
                })
            }
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    /// Deletes an item in the trash for good. The caller must have asked.
    pub fn purge(&mut self, trashed: &Path) -> io::Result<()> {
        let parent = trashed.parent().unwrap_or(Path::new("/"));
        let id = self.begin("delete", trashed, trashed, parent)?;
        match trash::purge(trashed) {
            Ok(()) => {
                // Moving it to the trash can no longer be undone.
                db(self.db.execute(
                    "UPDATE journal SET state='final' WHERE kind='trash' AND state='done' AND b=?1",
                    [blob(trashed)],
                ))?;
                self.finish(id, trashed, None, None)
            }
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    pub fn trash(&mut self, p: &Path) -> io::Result<PathBuf> {
        let (dir, name) = open_parent(p)?;
        let id = self.begin("trash", p, p, p.parent().unwrap_or(Path::new("/")))?;
        let abs = std::path::absolute(p)?;
        match trash::trash_at(&self.cfg, &dir, &name, &abs) {
            Ok(t) => {
                let sig = split(&t)
                    .and_then(|(d, n)| tree_sig(&open_dir_path(&d)?, &n))
                    .ok();
                self.finish(id, &t, sig, None)?;
                Ok(t)
            }
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    /// Permanent. The caller must have asked for a specific confirmation.
    pub fn delete_permanently(&mut self, p: &Path) -> io::Result<()> {
        let (dir, name) = open_parent(p)?;
        let id = self.begin("delete", p, p, p.parent().unwrap_or(Path::new("/")))?;
        match remove_at(&dir, &name) {
            Ok(()) => self.finish(id, p, None, None),
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    /// Undoes the latest action (or the whole latest batch). Refuses, with a
    /// reason, if anything changed since.
    pub fn undo(&mut self) -> io::Result<String> {
        let ids: Vec<i64> = {
            let mut q = db(self.db.prepare(
                "SELECT id FROM journal WHERE state='done' AND grp=
                   (SELECT grp FROM journal WHERE state='done' ORDER BY id DESC LIMIT 1)
                 ORDER BY id DESC",
            ))?;
            let it = db(q.query_map([], |r| r.get(0)))?;
            it.filter_map(Result::ok).collect()
        };
        if ids.is_empty() {
            return Err(msg("nothing to undo"));
        }
        let mut last = String::new();
        let n = ids.len();
        for id in ids {
            last = self.undo_one(id)?;
        }
        Ok(if n > 1 {
            format!("undid {n} actions")
        } else {
            last
        })
    }

    fn undo_one(&mut self, id: i64) -> io::Result<String> {
        let row = db(self.db.query_row(
            "SELECT id,kind,a,b,extra,sig FROM journal WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, Option<Vec<u8>>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        ))?;
        let (id, kind, a, b, extra, sig) = row;
        let (a, b, extra) = (path(a), path(b), extra.map(path));
        let Some(sig) = sig else {
            self.state(id, "final");
            return Err(msg(format!(
                "the last action ({kind} {}) cannot be undone; press undo again for the one before",
                a.display()
            )));
        };
        let subject = if kind == "mkdir" { &a } else { &b };
        let current = split(subject)
            .and_then(|(d, n)| tree_sig(&open_dir_path(&d)?, &n))
            .ok();
        if current.as_deref() != Some(&sig) {
            return Err(msg(format!(
                "{} has changed since, so undo was refused",
                subject.display()
            )));
        }
        self.state(id, "undoing");
        let cancel = AtomicBool::new(false);
        let r: io::Result<()> = (|| {
            let (bdir, bname) = open_parent(&b)?;
            match kind.as_str() {
                "copy" | "new file" | "link" | "restore" => {
                    trash::trash_at(&self.cfg, &bdir, &bname, &std::path::absolute(&b)?)?;
                }
                "move" => {
                    let (adir, aname) = open_parent(&a)?;
                    if present(&adir, &aname) {
                        return Err(msg(format!("{} is occupied again", a.display())));
                    }
                    let mut ctx = self.ctx(id, &adir, Policy::Skip, &cancel)?;
                    let moved = move_item(
                        &mut ctx,
                        At {
                            dir: &bdir,
                            name: &bname,
                        },
                        At {
                            dir: &adir,
                            name: &aname,
                        },
                        &a,
                    );
                    ctx.cleanup();
                    if moved?.is_none() {
                        return Err(msg("could not move it back"));
                    }
                }
                "trash" => {
                    let (adir, aname) = open_parent(&a)?;
                    return trash::restore(&b, &adir, &aname);
                }
                "mkdir" => {
                    let (adir, aname) = open_parent(&a)?;
                    return Ok(rfs::unlinkat(&adir, &aname, AtFlags::REMOVEDIR)?);
                }
                _ => return Err(msg("cannot undo this")),
            }
            if let Some(old) = &extra {
                trash::restore(old, &bdir, &bname)?;
            }
            Ok(())
        })();
        match r {
            Ok(()) => {
                self.state(id, "undone");
                let what = if kind == "restore" { &b } else { &a };
                Ok(format!("undid {kind} of {}", what.display()))
            }
            Err(e) => {
                self.state(id, "done");
                Err(e)
            }
        }
    }
}

fn kind_is_dir(st: &Stat) -> bool {
    kind(st) == FileType::Directory
}

fn valid_name(n: &OsStr) -> io::Result<()> {
    let b = n.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') || b.contains(&0) {
        return Err(msg("that is not a valid name"));
    }
    Ok(())
}
