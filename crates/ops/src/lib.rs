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
use rusqlite::{params, Connection, OptionalExtension};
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
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
};

mod archive;
mod edit;
mod far;
mod folders;
mod many;
mod names;
mod part;
mod perms;
mod queue;
mod save;
mod sorting;
mod store;
mod sync;
mod tidy;
mod trash;
mod twins;
pub use archive::Limits;
pub use edit::{Edit, Look, Put, Sig};
pub use folders::Folders;
pub use perms::{change, count, my_uid, open_file, Change, Changed, Count};
pub use queue::{run, Event, Kind, Queue, Status};
pub use save::may_edit;
pub use sorting::{Kept, KeptRule, Lesson, Sorting, LESSONS};
use store::Store;
pub use sync::SyncItem;
pub use tidy::Tidied;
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

/// One line of the history: a single action, or a whole job.
#[derive(Clone, Debug)]
pub struct Past {
    /// For `undo_group` and `redo_group`.
    pub group: i64,
    /// copy, move, trash, sync, delete, mkdir, new file, link, restore, sort, rename, extract, compress, edit.
    pub kind: String,
    /// Unix time; `None` for entries from before this was kept.
    pub at: Option<i64>,
    pub items: i64,
    pub can_undo: bool,
    pub can_redo: bool,
    /// From and to of the first item.
    pub from: PathBuf,
    pub to: PathBuf,
}

/// How far the current file is on its way to or from a server.
#[derive(Default)]
pub struct Bytes {
    pub moved: AtomicU64,
    pub size: AtomicU64,
}

pub struct Ops {
    db: Connection,
    store: Store,
    /// Why the database cannot be written. Then no action on files is possible.
    problem: Option<String>,
    cfg: TrashCfg,
    /// The queue job and item being worked on. Actions of one job undo together.
    job: Option<(i64, i64)>,
    /// Groups whose undo was refused: the next undo goes to the one before.
    refused: Vec<i64>,
    /// While true, a running copy waits. Cancel still works.
    pause: Arc<AtomicBool>,
    bytes: Arc<Bytes>,
    /// The drive that sorted files are being put back on.
    drive: Option<tidy::Known>,
    trouble: Vec<String>,
    /// Unpacks archives. `None`: the one beside this program.
    worker: Option<PathBuf>,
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
/// Gives something another name or folder, and never replaces what is there.
pub(crate) fn rename_noreplace(
    fd1: &impl AsFd,
    n1: &OsStr,
    fd2: &impl AsFd,
    n2: &OsStr,
) -> io::Result<()> {
    match rfs::renameat_with(fd1, n1, fd2, n2, RenameFlags::NOREPLACE) {
        // The driver for Windows drives, ntfs-3g, does not know this flag.
        Err(Errno::INVAL | Errno::NOSYS) => {}
        r => return Ok(r?),
    }
    if kind_is_dir(&lstat(fd1, n1)?) {
        if present(fd2, n2) {
            return Err(Errno::EXIST.into());
        }
        // Folders can't have two names. Should one come just now, only an empty one gives way.
        return Ok(rfs::renameat(fd1, n1, fd2, n2)?);
    }
    // Two names for a moment. The system refuses if the new one is taken.
    rfs::linkat(fd1, n1, fd2, n2, AtFlags::empty())?;
    sync(fd2);
    if let Err(e) = rfs::unlinkat(fd1, n1, AtFlags::empty()) {
        // It keeps its old name.
        rfs::unlinkat(fd2, n2, AtFlags::empty())?;
        return Err(e.into());
    }
    Ok(())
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

/// May something be taken out of this folder? Asked first, because a folder is emptied, or copied
/// to another drive, before the system says no to its removal.
fn may_remove_from(dir: &impl AsFd) -> io::Result<()> {
    let how = rfs::Access::WRITE_OK | rfs::Access::EXEC_OK;
    Ok(rfs::accessat(dir, ".", how, AtFlags::EACCESS)?)
}

/// An error in plain words.
pub fn why(e: &io::Error) -> String {
    use io::ErrorKind as K;
    let gone = [
        Errno::IO,
        Errno::NODEV,
        Errno::NXIO,
        Errno::STALE,
        Errno::NOTCONN,
    ];
    let text = match e.kind() {
        // One with a text of its own already says it.
        _ if e.raw_os_error().is_none() => return e.to_string(),
        K::StorageFull => "the drive is full",
        _ if e.raw_os_error() == Some(Errno::MFILE.raw_os_error()) => {
            "its folders are nested too deeply, or too many files are open"
        }
        K::QuotaExceeded => "your share of this drive is used up",
        K::ReadOnlyFilesystem => "the drive is read-only",
        K::PermissionDenied => "you don't have permission",
        K::NotFound => "it is not there any more",
        _ if gone
            .iter()
            .any(|g| e.raw_os_error() == Some(g.raw_os_error())) =>
        {
            "the drive was unplugged or has a fault"
        }
        _ => {
            let all = e.to_string();
            return all.split(" (os error").next().unwrap_or(&all).to_owned();
        }
    };
    text.to_owned()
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
    bytes: &'a Bytes,
    /// We are filling a folder that is itself still in staging.
    staged: bool,
    cfg: &'a TrashCfg,
    warnings: Vec<String>,
    undoable: bool,
    replaced: Option<PathBuf>,
    skipped: u32,
    /// Files whose time a server did not keep.
    untimed: Vec<PathBuf>,
    /// The originals go away afterwards. Only used when one side is on a server.
    moving: bool,
    /// What a move has brought from a server so far, the inside of a folder before the folder.
    brought: Vec<(PathBuf, remote::Attrs)>,
    /// For going on after an interruption, see `part.rs`. The item of the queue, if it is one.
    item: Option<i64>,
    db: &'a Connection,
    /// Our folder is one that an earlier try left.
    resumed: bool,
    part: Option<part::Part>,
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
        self.halt().check()
    }
    fn halt(&self) -> many::Halt<'_> {
        many::Halt {
            cancel: self.cancel,
            pause: self.pause,
        }
    }

    fn starts(&self, size: u64) {
        self.bytes.moved.store(0, Ordering::Relaxed);
        self.bytes.size.store(size, Ordering::Relaxed);
    }
    fn moved(&self, n: usize) {
        self.bytes.moved.fetch_add(n as u64, Ordering::Relaxed);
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

    /// False if something of ours was left, because the drive is gone.
    fn cleanup(&mut self) -> bool {
        let Some((fd, name)) = self.stage.take() else {
            return true;
        };
        drop(fd);
        remove_at(&self.root, &name).is_ok()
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
fn copy_data(src: &File, dst: &File, len: u64, halt: many::Halt) -> io::Result<u64> {
    if rfs::ioctl_ficlone(dst, src).is_ok() {
        return Ok(len);
    }
    let (mut total, mut kernel) = (0u64, true);
    let mut buf = Vec::new();
    loop {
        halt.check()?;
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

fn copy_xattrs(src: &impl AsFd, dst: &impl AsFd, shown: &Path, notes: &mut Vec<String>) {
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
            notes.push(format!(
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

/// Opens a regular file for reading, if it is still the one of `st`.
fn open_same(dir: &OwnedFd, name: &OsStr, st: &Stat, shown: &Path) -> io::Result<(File, Stat)> {
    // NONBLOCK so a FIFO swapped in cannot hang us; then prove it is the same regular file.
    let s = rfs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let now = rfs::fstat(&s)?;
    if kind(&now) != FileType::RegularFile || ino(&now) != ino(st) {
        let what = remote::shown(shown);
        return Err(msg(format!("{what} changed while copying")));
    }
    Ok((File::from(s), now))
}

/// Writes a complete, synced copy of a file or link to `to`, in the staging folder.
/// Returns what is to be said about it.
fn write_stage(
    halt: many::Halt,
    At { dir, name }: At,
    st: &Stat,
    to: At,
    shown: &Path,
) -> io::Result<Vec<String>> {
    let (stage, entry) = (to.dir, to.name);
    let mut notes = vec![];
    let r = (|| -> io::Result<()> {
        if kind(st) == FileType::Symlink {
            let target = rfs::readlinkat(dir, name, Vec::new())?;
            return Ok(rfs::symlinkat(target.as_c_str(), stage, entry)?);
        }
        let (s, now) = open_same(dir, name, st, shown)?;
        let d = rfs::openat(
            stage,
            entry,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?;
        let d = File::from(d);
        let copied = copy_data(&s, &d, now.st_size as u64, halt)?;
        let after = rfs::fstat(&s)?;
        let touched = (after.st_mtime, after.st_mtime_nsec) != (now.st_mtime, now.st_mtime_nsec);
        if touched || copied != after.st_size as u64 || copied != rfs::fstat(&d)?.st_size as u64 {
            return Err(msg(format!("{} changed while copying", shown.display())));
        }
        copy_xattrs(&s, &d, shown, &mut notes);
        rfs::fchmod(&d, Mode::from_raw_mode(now.st_mode & 0o7777))?;
        rfs::futimens(&d, &times(&now))?;
        d.sync_all()
    })();
    match r {
        Ok(()) => Ok(notes),
        Err(e) => {
            let _ = rfs::unlinkat(stage, entry, AtFlags::empty());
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
    let same = || same_bytes(&open(a, st)?, &open(b, &other)?, |_| Ok(()));
    same().unwrap_or(false)
}

/// Reads both to the end. `step` hears of every piece and can end it with an error.
fn same_bytes(
    mut a: &File,
    mut b: &File,
    mut step: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<bool> {
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let n = a.read(&mut ba)?;
        if n == 0 {
            return Ok(b.read(&mut bb)? == 0);
        }
        b.read_exact(&mut bb[..n])?;
        if ba[..n] != bb[..n] {
            return Ok(false);
        }
        step(n)?;
    }
}

/// Renames a finished staging entry into place, applying the policy if the name is taken.
/// Inside a folder that is being copied (`depth` above 0) the new names are saved by the caller,
/// all at once when the folder is done.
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
                if depth == 0 {
                    sync(dst.dir);
                }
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
    if let Some(there) = nothing_to_do(ctx, src, st, dst) {
        return Ok(there);
    }
    let (stage, entry) = ctx.stage_file()?;
    let from = At {
        dir: &stage,
        name: &entry,
    };
    let notes = write_stage(ctx.halt(), src, st, from, shown)?;
    ctx.warnings.extend(notes);
    settle(ctx, from, dst, shown, depth)
}

/// Is a file not to be copied because of what is there? Then this is where it ended up.
fn nothing_to_do(ctx: &mut Ctx, src: At, st: &Stat, dst: At) -> Option<Option<OsString>> {
    if ctx.policy() == Policy::Skip && present(dst.dir, dst.name) {
        ctx.skipped += 1;
        return Some(None);
    }
    let same = ctx.policy() == Policy::Merge && identical(src, st, dst);
    same.then(|| Some(dst.name.to_owned()))
}

/// A small file on its way: its name, how it looked, its entry in the staging folder.
struct Small {
    name: OsString,
    st: Stat,
    entry: OsString,
}

/// `place_file` for many small files of one folder.
fn place_small(
    ctx: &mut Ctx,
    src: &OwnedFd,
    dst: &OwnedFd,
    shown: &Path,
    depth: u32,
    all: &mut Vec<Small>,
) -> io::Result<()> {
    if all.is_empty() {
        return Ok(());
    }
    let (stage, halt) = (ctx.stage_file()?.0, ctx.halt());
    let done = many::at_once(all, |_, f| {
        halt.check()?;
        let at = |dir, name| At { dir, name };
        let (from, to) = (at(src, &f.name), at(&stage, &f.entry));
        write_stage(halt, from, &f.st, to, &shown.join(&f.name))
    });
    for (f, notes) in all.drain(..).zip(done) {
        ctx.warnings.extend(notes?);
        let from = At {
            dir: &stage,
            name: &f.entry,
        };
        let to = At {
            dir: dst,
            name: &f.name,
        };
        settle(ctx, from, to, &shown.join(&f.name), depth)?;
    }
    Ok(())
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
    if !ctx.staged {
        sync(&dst_fd); // inside another new folder nobody sees it yet
    }
    let from = At {
        dir: &stage,
        name: &entry,
    };
    let done = settle(ctx, from, dst, shown, depth)?;
    if done.is_some() {
        // Metadata last: a read-only folder can be neither filled nor moved.
        rfs::fchmod(&dst_fd, Mode::from_raw_mode(st.st_mode & 0o7777))?;
        copy_xattrs(&src_fd, &dst_fd, shown, &mut ctx.warnings);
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
    let mut small = vec![];
    for (n, _) in names_in(src)? {
        let (from, to) = (At { dir: src, name: &n }, At { dir: dst, name: &n });
        let st = lstat(src, &n)?;
        if kind(&st) != FileType::RegularFile || !many::is_small(st.st_size as u64) {
            place(ctx, from, to, &shown.join(&n), depth + 1)?;
            continue;
        }
        ctx.check()?;
        if nothing_to_do(ctx, from, &st, to).is_none() {
            let entry = ctx.stage_file()?.1;
            small.push(Small { name: n, st, entry });
        }
        if small.len() == many::MOST {
            place_small(ctx, src, dst, shown, depth + 1, &mut small)?;
        }
    }
    place_small(ctx, src, dst, shown, depth + 1, &mut small)
}

/// Moves one item: a rename when possible, else copy, verify, then delete.
fn move_item(ctx: &mut Ctx, src: At, dst: At, shown: &Path) -> io::Result<Option<OsString>> {
    may_remove_from(src.dir)?;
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
    take_away(ctx, src, &before, shown)?;
    Ok(Some(dest))
}

/// The last step of a move that had to copy: removes the original, if all of it was copied and it
/// is still as it was `before`.
fn take_away(ctx: &mut Ctx, src: At, before: &str, shown: &Path) -> io::Result<()> {
    if ctx.skipped == 0 && tree_sig(src.dir, src.name)? == before {
        let r = remove_at(src.dir, src.name);
        sync(src.dir);
        if let Err(e) = r {
            left_behind(ctx, shown, &e);
        }
    } else {
        kept(ctx, shown);
    }
    Ok(())
}

fn left_behind(ctx: &mut Ctx, shown: &Path, e: &io::Error) {
    ctx.undoable = false;
    ctx.warnings.push(format!(
        "{}: everything was copied, but the original could not be removed completely: {}",
        remote::shown(shown),
        why(e)
    ));
}

fn kept(ctx: &mut Ctx, shown: &Path) {
    ctx.undoable = false;
    ctx.warnings.push(format!(
        "{}: copied, but the original was kept because it changed or parts were skipped",
        remote::shown(shown)
    ));
}

// ---- journal ---------------------------------------------------------------

fn db<T>(r: rusqlite::Result<T>) -> io::Result<T> {
    r.map_err(|e| match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::ReadOnly) => {
            io_err("File actions are off, because the program can't use its own database. Nothing was changed.")
        }
        Some(rusqlite::ErrorCode::DiskFull) => {
            io_err("the drive that holds this program's own database is full")
        }
        _ => other(e),
    })
}
fn blob(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}
fn path(b: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(b))
}

/// Removes what action `id` left half done in a folder: only entries with our prefix that are real
/// folders of this user. False if the folder cannot be looked at, or something stayed.
fn remove_staging(dir: &Path, id: i64) -> bool {
    if far::is_far(dir) {
        return far::remove_stage(dir); // there the whole path is known
    }
    let prefix = format!(".fm-tmp-{id}-");
    let Ok(dir) = open_dir_path(dir) else {
        return false;
    };
    let Ok(names) = names_in(&dir) else {
        return false;
    };
    let mut clean = true;
    for (n, _) in names {
        let ours = n.as_bytes().starts_with(prefix.as_bytes())
            && lstat(&dir, &n).is_ok_and(|s| kind_is_dir(&s) && s.st_uid == ctx_uid());
        if ours {
            clean &= remove_at(&dir, &n).is_ok();
        }
    }
    clean
}

impl Ops {
    /// Opens the journal and repairs after a crash. The returned notes are for the user.
    /// If the database cannot be used, `problem` says why and only looking around is possible.
    pub fn open(db_path: &Path, cfg: TrashCfg) -> io::Result<(Ops, Vec<String>)> {
        let shown = db_path.display();
        let (store, problem) = match Ops::open_usable(db_path, &cfg) {
            Ok(Some(done)) => return Ok(done),
            Ok(None) => (
                Store::Newer(db_path.to_owned()),
                format!("The database {shown} was made by a newer version of this program."),
            ),
            Err(e) => (
                Store::Unusable,
                format!("The database {shown} can't be used: {e}."),
            ),
        };
        let mut ops = Ops::with(store, cfg)?;
        ops.problem = Some(format!(
            "{problem} You can look around, but actions on files are off."
        ));
        Ok((ops, Vec::new()))
    }

    /// Nothing if the database was made by a newer version.
    fn open_usable(db_path: &Path, cfg: &TrashCfg) -> io::Result<Option<(Ops, Vec<String>)>> {
        let lock = File::create(db_path.with_extension("lock"))?;
        let alone = rfs::flock(&lock, FlockOperation::NonBlockingLockExclusive).is_ok();
        if !alone {
            // Another window may be starting, and upgrading or repairing.
            rfs::flock(&lock, FlockOperation::LockShared)?;
        }
        if !store::upgrade(db_path, alone)? {
            return Ok(None);
        }
        let mut ops = Ops::with(Store::Usable(db_path.to_owned()), cfg.clone())?;
        let mut notes = Vec::new();
        // A second window must not "repair" what the first is still doing.
        if alone {
            notes = ops.recover()?;
            db(queue::restore(&ops.db))?;
            rfs::flock(&lock, FlockOperation::LockShared)?;
        }
        ops._lock = Some(lock);
        Ok(Some((ops, notes)))
    }

    fn with(store: Store, cfg: TrashCfg) -> io::Result<Ops> {
        Ok(Ops {
            db: store.connect("FULL")?,
            store,
            problem: None,
            cfg,
            job: None,
            refused: Vec::new(),
            pause: Arc::default(),
            bytes: Arc::default(),
            drive: None,
            trouble: Vec::new(),
            worker: None,
            _lock: None,
        })
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// A second handle on the same journal, so a rename or an undo does not wait
    /// for a long copy. Only valid while the first one lives (it holds the lock).
    pub fn sibling(&self) -> io::Result<Ops> {
        let mut other = Ops::with(self.store.clone(), self.cfg.clone())?;
        other.problem.clone_from(&self.problem);
        Ok(other)
    }

    pub fn pause_flag(&self) -> Arc<AtomicBool> {
        self.pause.clone()
    }

    pub fn bytes(&self) -> Arc<Bytes> {
        self.bytes.clone()
    }

    /// What the last undo or redo could not do, one line for each item.
    pub fn trouble(&self) -> &[String] {
        &self.trouble
    }

    fn recover(&mut self) -> io::Result<Vec<String>> {
        let mut notes = self.settle_sorted(&["intent", "undoing", "redoing"])?;
        notes.extend(self.settle_names()?);
        type Row = (i64, String, Vec<u8>, Vec<u8>, Option<Vec<u8>>, String);
        let rows: Vec<Row> = {
            let mut q = db(self.db.prepare(
                "SELECT id,kind,a,b,stage,state FROM journal WHERE state IN ('intent','undoing','redoing')
                 AND kind NOT IN ('sort','sort folder','rename','rename step')",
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
        for (id, kind, a, b, stage, state) in rows {
            let (a, b) = (path(a), path(b));
            if state == "intent"
                && matches!(kind.as_str(), "copy" | "move")
                && (far::is_far(&a) || far::is_far(&b))
                && self.may_go_on(id)?
            {
                self.state(id, "part");
                notes.push(format!(
                    "The {kind} of {} was interrupted. It can go on where it stopped.",
                    remote::shown(&a)
                ));
                continue;
            }
            // An undone move is copied back next to where it came from.
            let back = a
                .parent()
                .filter(|_| state == "undoing")
                .map(Path::to_owned);
            let dirs = stage.map(path).into_iter().chain(back);
            let mut clean = true;
            for d in dirs {
                clean &= remove_staging(&d, id);
            }
            let both = |p: &Path| split(p).and_then(|(d, n)| Ok((open_dir_path(&d)?, n)));
            let present_at = |p: &Path| both(p).is_ok_and(|(d, n)| present(&d, &n));
            if matches!(kind.as_str(), "move" | "restore") && present_at(&a) && present_at(&b) {
                notes.push(format!(
                    "An interrupted move left both {} and {}. Both were kept; check them.",
                    a.display(),
                    b.display()
                ));
            } else if kind == "move" && (far::is_far(&a) || far::is_far(&b)) {
                // It may have been cut off while the original was being removed.
                notes.push(format!(
                    "The move of {} to {} was interrupted. An original is only removed when \
                     everything has arrived, so look in both places.",
                    remote::shown(&a),
                    remote::shown(&b)
                ));
            } else if state == "intent" && !matches!(kind.as_str(), "mkdir" | "new file" | "link") {
                let how = match clean || !far::is_far(&b) {
                    true => "was cleaned up",
                    false => "left a hidden folder on the server. It goes away when you connect",
                };
                let what = remote::shown(&a);
                notes.push(format!("An interrupted {kind} of {what} {how}."));
            }
            let next = match state.as_str() {
                "undoing" => "done",
                "redoing" => "undone",
                _ if !clean
                    && matches!(
                        kind.as_str(),
                        "copy" | "move" | "upload" | "extract" | "compress" | "edit"
                    ) =>
                {
                    "litter"
                }
                _ => "aborted",
            };
            db(self
                .db
                .execute("UPDATE journal SET state=?1 WHERE id=?2", params![next, id]))?;
        }
        trash::sweep_orphans(&self.cfg);
        self.sweep()?;
        Ok(notes)
    }

    /// Removes half copies from drives that were unplugged during a copy and are back now.
    pub fn sweep(&mut self) -> io::Result<()> {
        if self.problem.is_none() {
            self.settle_sorted(&["litter", "adrift"])?;
            self.drop_parts()?;
        }
        let rows: Vec<(i64, Vec<u8>)> = {
            let mut q = db(self.db.prepare(
                "SELECT id,stage FROM journal WHERE state='litter'
                 AND kind NOT IN ('sort','sort folder')",
            ))?;
            let it = db(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))))?;
            it.filter_map(Result::ok).collect()
        };
        for (id, dir) in rows {
            if remove_staging(&path(dir), id) {
                self.state(id, "aborted");
            }
        }
        Ok(())
    }

    fn begin(&self, kind: &str, a: &Path, b: &Path, stage_dir: &Path) -> io::Result<i64> {
        // After something new, the redo key has nothing to go on with.
        db(self
            .db
            .execute("UPDATE journal SET turn=NULL WHERE turn IS NOT NULL", []))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        db(self.db.execute(
            "INSERT INTO journal(kind,a,b,stage,state,grp,item,at)
             VALUES(?1,?2,?3,?4,'intent',?5,?6,?7)",
            params![
                kind,
                blob(a),
                blob(b),
                blob(stage_dir),
                // Negative, so a job never shares a group with a single action.
                self.job.map(|j| -j.0),
                self.job.map(|j| j.1),
                now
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
            bytes: &self.bytes,
            staged: false,
            cfg: &self.cfg,
            warnings: Vec::new(),
            undoable: true,
            replaced: None,
            skipped: 0,
            untimed: vec![],
            moving: false,
            brought: Vec::new(),
            item: self.job.map(|j| j.1),
            db: &self.db,
            resumed: false,
            part: None,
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
        if far::is_far(src) || far::is_far(dst_dir) {
            return self.transfer_far(kind, src, dst_dir, policy, cancel);
        }
        let (src_dir, name) = open_parent(src)?;
        let dst_fd = open_dir_path(dst_dir)?;
        self.transfer_at(
            kind,
            (&src_dir, &name, src),
            (&dst_fd, dst_dir),
            policy,
            cancel,
        )
    }

    /// With both folders open already. The paths are for messages and the journal.
    fn transfer_at(
        &mut self,
        kind: &str,
        (src_dir, name, src): (&OwnedFd, &OsStr, &Path),
        (dst_fd, dst_dir): (&OwnedFd, &Path),
        policy: Policy,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        let st = lstat(src_dir, name)?;
        let same = ino(&rfs::fstat(src_dir)?) == ino(&rfs::fstat(dst_fd)?);
        if kind_is_dir(&st) && is_inside(dst_fd, ino(&st))? {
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
        let target = dst_dir.join(name);
        let id = self.begin(kind, src, &target, dst_dir)?;
        let mut ctx = self.ctx(id, dst_fd, policy, cancel)?;
        let (s, d) = (At { dir: src_dir, name }, At { dir: dst_fd, name });
        let r = if kind == "copy" {
            place(&mut ctx, s, d, &target, 0)
        } else {
            move_item(&mut ctx, s, d, &target)
        };
        self.conclude(ctx, r, dst_dir, &target)
    }

    /// Cleans up after a transfer to a local folder, and writes down how it went.
    fn conclude(
        &self,
        mut ctx: Ctx,
        r: io::Result<Option<OsString>>,
        dst_dir: &Path,
        target: &Path,
    ) -> io::Result<Report> {
        let kept = r.as_ref().is_err_and(|e| ctx.keeps(e));
        if kept {
            ctx.stage = None; // the folder itself stays
        }
        let (id, clean) = (ctx.id, ctx.cleanup());
        let (undoable, replaced, warnings) = (ctx.undoable, ctx.replaced.take(), ctx.warnings);
        match r {
            Ok(Some(final_name)) => {
                let dest = dst_dir.join(&final_name);
                let sig = if undoable {
                    tree_sig(&ctx.root, &final_name).ok()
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
                self.finish(id, target, None, None)?;
                self.state(id, "skipped");
                Ok(Report {
                    dest: None,
                    warnings,
                })
            }
            Err(e) => Err(self.failed(id, kept, clean, e)),
        }
    }

    pub fn rename(&mut self, from: &Path, new_name: &OsStr) -> io::Result<PathBuf> {
        valid_name(new_name)?;
        let to = from.with_file_name(new_name);
        if far::is_far(from) {
            return self.rename_far(from, &to).map(|()| to);
        }
        let (dir, old) = open_parent(from)?;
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
        let p = parent.join(name);
        if far::is_far(parent) {
            return self.make_far(kind, &p).map(|()| p);
        }
        let dir = open_dir_path(parent)?;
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
        self.trash_from(&dir, &name, p)
    }

    fn trash_from(&mut self, dir: &OwnedFd, name: &OsStr, p: &Path) -> io::Result<PathBuf> {
        let id = self.begin("trash", p, p, p.parent().unwrap_or(Path::new("/")))?;
        let abs = std::path::absolute(p)?;
        match trash::trash_at(&self.cfg, dir, name, &abs) {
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
        may_remove_from(&dir)?;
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
    /// reason, if anything changed since. After a refusal the next call goes to the action before.
    pub fn undo(&mut self) -> io::Result<String> {
        let not: Vec<_> = self.refused.iter().map(i64::to_string).collect();
        let sql = format!(
            "SELECT grp FROM journal WHERE state='done' AND grp NOT IN ({})
             ORDER BY id DESC LIMIT 1",
            not.join(",")
        );
        let group = db(self.db.query_row(&sql, [], |r| r.get(0)).optional())?;
        let group = group.ok_or_else(|| msg("nothing to undo"))?;
        self.undo_group(group).map_err(|e| {
            self.refused.push(group);
            msg(format!("{e}. Undo again takes the action before it"))
        })
    }

    /// Does again what was undone last, unless something new was done since.
    pub fn redo(&mut self) -> io::Result<String> {
        let group = db(self
            .db
            .query_row(
                "SELECT grp FROM journal WHERE turn IS NOT NULL ORDER BY turn DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional())?;
        self.redo_group(group.ok_or_else(|| msg("nothing to redo"))?)
    }

    /// Undoes one entry of the history. Items that changed since stay as they are.
    pub fn undo_group(&mut self, group: i64) -> io::Result<String> {
        let turn: i64 = db(self.db.query_row(
            "SELECT COALESCE(MAX(turn),0)+1 FROM journal WHERE turn IS NOT NULL",
            [],
            |r| r.get(0),
        ))?;
        if self.is_renaming(group)? {
            return self.rename_again(group, Some(turn));
        }
        let ids = self.rows_of(group, "done", "DESC")?;
        self.each(&ids, "Undone", |o, id| o.undo_one(id, turn))
    }

    /// Does an undone entry of the history again.
    pub fn redo_group(&mut self, group: i64) -> io::Result<String> {
        let r = match self.is_renaming(group)? {
            true => self.rename_again(group, None),
            false => {
                let ids = self.rows_of(group, "undone", "ASC")?;
                self.each(&ids, "Done again", Self::redo_one)
            }
        };
        if r.is_err() {
            // The redo key should not stay stuck on it. The history still offers it.
            db(self
                .db
                .execute("UPDATE journal SET turn=NULL WHERE grp=?1", [group]))?;
        }
        r
    }

    fn rows_of(&self, group: i64, state: &str, order: &str) -> io::Result<Vec<i64>> {
        let mut q = db(self.db.prepare(&format!(
            "SELECT id FROM journal WHERE grp=?1 AND state=?2 ORDER BY id {order}"
        )))?;
        let it = db(q.query_map(params![group, state], |r| r.get(0)))?;
        db(it.collect())
    }

    /// One item that cannot be done does not hold up the others.
    fn each(
        &mut self,
        ids: &[i64],
        word: &str,
        f: impl Fn(&mut Self, i64) -> io::Result<String>,
    ) -> io::Result<String> {
        let (mut last, mut good, mut why) = (String::new(), 0, None);
        let mut all = ids.len();
        self.trouble.clear();
        // The drive may be mounted elsewhere by now.
        self.drive = None;
        for &id in ids {
            match f(self, id) {
                // Nothing that a user would count.
                Ok(m) if m.is_empty() => all -= 1,
                Ok(m) => (last, good) = (m, good + 1),
                Err(e) => {
                    self.trouble.push(e.to_string());
                    why = why.or(Some(e));
                }
            }
        }
        self.drive = None;
        match (why, all) {
            (None, 0) => Err(msg("there is nothing left of it to do")),
            (None, 1) => Ok(format!("{word}: {last}")),
            (None, n) => Ok(format!("{word}: {n} items")),
            (Some(e), 1) => Err(e),
            (Some(e), n) => Err(msg(format!("{word}: {good} of {n} items. {e}"))),
        }
    }

    /// The latest actions, newest first.
    pub fn history(&self, limit: u32) -> io::Result<Vec<Past>> {
        // A newer version may have written it in a shape this one cannot read.
        if let Some(p) = &self.problem {
            return Err(io_err(p));
        }
        // ponytail: reads the whole journal, which is never shortened; fine up to about a
        // million items, then drop old rows at the start.
        let mut q = db(self.db.prepare(
            "WITH g AS (
               SELECT grp, MIN(CASE WHEN kind NOT IN ('sort folder','rename step') THEN id END) AS first,
                      MAX(id) AS last, SUM(kind NOT IN ('sort folder','rename step')) AS n,
                      SUM(state='done' AND sig IS NOT NULL) AS u, SUM(state='undone' AND (back IS NOT NULL
                        OR kind IN ('move','trash','mkdir','sort','rename'))) AS r,
                      -- Only a sync has both in one job.
                      SUM(kind='copy')>0 AND SUM(kind='trash')>0 AS s
               FROM journal WHERE state IN ('done','undone','final') AND grp IS NOT NULL
               GROUP BY grp ORDER BY last DESC LIMIT ?1)
             SELECT g.grp, CASE WHEN g.s THEN 'sync' ELSE j.kind END, j.at, g.n, g.u>0, g.r>0, j.a, j.b
             FROM g JOIN journal j ON j.id=g.first ORDER BY g.last DESC",
        ))?;
        let it = db(q.query_map([limit], |r| {
            Ok(Past {
                group: r.get(0)?,
                kind: r.get(1)?,
                at: r.get(2)?,
                items: r.get(3)?,
                can_undo: r.get(4)?,
                can_redo: r.get(5)?,
                from: path(r.get(6)?),
                to: path(r.get(7)?),
            })
        }))?;
        db(it.collect())
    }

    fn row(&self, id: i64) -> io::Result<Row> {
        db(self.db.query_row(
            "SELECT kind,a,b,extra,sig,back FROM journal WHERE id=?1",
            [id],
            |r| {
                Ok(Row {
                    kind: r.get(0)?,
                    a: path(r.get(1)?),
                    b: path(r.get(2)?),
                    extra: r.get::<_, Option<Vec<u8>>>(3)?.map(path),
                    sig: r.get(4)?,
                    back: r.get::<_, Option<Vec<u8>>>(5)?.map(path),
                })
            },
        ))
    }

    fn move_between(&self, id: i64, from: &Path, to: &Path) -> io::Result<()> {
        let (fdir, fname) = open_parent(from)?;
        let (tdir, tname) = open_parent(to)?;
        if present(&tdir, &tname) {
            return Err(msg(format!("{} is occupied again", to.display())));
        }
        let cancel = AtomicBool::new(false);
        let mut ctx = self.ctx(id, &tdir, Policy::Skip, &cancel)?;
        let (src, dst) = (
            At {
                dir: &fdir,
                name: &fname,
            },
            At {
                dir: &tdir,
                name: &tname,
            },
        );
        let moved = move_item(&mut ctx, src, dst, to);
        ctx.cleanup();
        moved?
            .map(drop)
            .ok_or_else(|| msg("could not move it back"))
    }

    fn undo_one(&mut self, id: i64, turn: i64) -> io::Result<String> {
        let row = self.row(id)?;
        if row.kind.starts_with("sort") {
            return self.sort_again(id, Some(turn));
        }
        let what = row.words();
        let Row {
            kind, a, b, extra, ..
        } = row;
        let Some(sig) = row.sig else {
            self.state(id, "final");
            return Err(msg(format!("{what} cannot be undone")));
        };
        unchanged(&b, &sig, "undo")?;
        self.state(id, "undoing");
        let r: io::Result<Option<PathBuf>> = (|| {
            let (bdir, bname) = open_parent(&b)?;
            let mut back = None;
            match kind.as_str() {
                "copy" | "new file" | "link" | "restore" | "extract" | "compress" | "edit" => {
                    let abs = std::path::absolute(&b)?;
                    back = Some(trash::trash_at(&self.cfg, &bdir, &bname, &abs)?);
                }
                "move" => self.move_between(id, &b, &a)?,
                "trash" => {
                    let (adir, aname) = open_parent(&a)?;
                    trash::restore(&b, &adir, &aname)?;
                }
                "mkdir" => rfs::unlinkat(&bdir, &bname, AtFlags::REMOVEDIR)?,
                _ => return Err(msg("cannot undo this")),
            }
            if let Some(old) = &extra {
                trash::restore(old, &bdir, &bname)?;
            }
            Ok(back)
        })();
        match r {
            Ok(back) => {
                db(self.db.execute(
                    "UPDATE journal SET state='undone', back=?1, turn=?2 WHERE id=?3",
                    params![back.as_deref().map(blob), turn, id],
                ))?;
                Ok(what)
            }
            Err(e) => {
                self.state(id, "done");
                Err(e)
            }
        }
    }

    /// The exact reverse of `undo_one`. The item must still be as the undo left it.
    fn redo_one(&mut self, id: i64) -> io::Result<String> {
        let row = self.row(id)?;
        if row.kind.starts_with("sort") {
            return self.sort_again(id, None);
        }
        let what = row.words();
        let Row { kind, a, mut b, .. } = row;
        let sig = row.sig.unwrap_or_default();
        match (kind.as_str(), &row.back) {
            ("mkdir", _) => {}
            ("move" | "trash", _) => unchanged(&a, &sig, "redo")?,
            (_, Some(back)) => unchanged(back, &sig, "redo")?,
            _ => return Err(msg("cannot redo this")),
        }
        self.state(id, "redoing");
        let mut old = None;
        let r: io::Result<()> = (|| {
            if kind == "trash" {
                let (adir, aname) = open_parent(&a)?;
                b = trash::trash_at(&self.cfg, &adir, &aname, &std::path::absolute(&a)?)?;
                return Ok(());
            }
            let (bdir, bname) = open_parent(&b)?;
            // It replaced something the first time.
            if row.extra.is_some() && present(&bdir, &bname) {
                let abs = std::path::absolute(&b)?;
                old = Some(trash::trash_at(&self.cfg, &bdir, &bname, &abs)?);
            }
            let r = match (kind.as_str(), &row.back) {
                ("mkdir", _) => {
                    rfs::mkdirat(&bdir, &bname, Mode::from_raw_mode(0o777)).map_err(Into::into)
                }
                ("move", _) => self.move_between(id, &a, &b),
                (_, Some(back)) => trash::restore(back, &bdir, &bname),
                _ => Err(msg("cannot redo this")),
            };
            if let (Err(_), Some(o)) = (&r, old.take_if(|_| r.is_err())) {
                trash::restore(&o, &bdir, &bname)?;
            }
            r
        })();
        match r {
            Ok(()) => {
                db(self.db.execute(
                    "UPDATE journal SET state='done', b=?1, extra=?2, back=NULL, turn=NULL
                     WHERE id=?3",
                    params![blob(&b), old.as_deref().map(blob), id],
                ))?;
                Ok(what)
            }
            Err(e) => {
                self.state(id, "undone");
                Err(e)
            }
        }
    }
}

/// A journal row, as undo and redo need it.
struct Row {
    kind: String,
    a: PathBuf,
    b: PathBuf,
    extra: Option<PathBuf>,
    sig: Option<String>,
    /// Where undo put the item, if it went to the trash.
    back: Option<PathBuf>,
}

impl Row {
    fn words(&self) -> String {
        let (word, p) = match self.kind.as_str() {
            "mkdir" => ("new folder", &self.a),
            "restore" => ("restore", &self.b),
            k => (k, &self.a),
        };
        format!("{word} {}", remote::shown(p))
    }
}

/// An error unless the item is still there and as it was.
fn unchanged(p: &Path, sig: &str, what: &str) -> io::Result<()> {
    let now = split(p).and_then(|(d, n)| tree_sig(&open_dir_path(&d)?, &n));
    match now {
        Ok(now) if now == sig => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(msg(format!(
            "{} is no longer there, so {what} was refused",
            p.display()
        ))),
        _ => Err(msg(format!(
            "{} has changed since, so {what} was refused",
            p.display()
        ))),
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
