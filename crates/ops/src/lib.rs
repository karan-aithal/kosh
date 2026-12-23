//! File operations that never lose data: safe copy, move, rename, trash, undo.
//!
//! Every action writes its intent to a SQLite journal first and its result
//! after. Data is copied into a hidden staging folder next to the destination,
//! synced, then renamed into place with `RENAME_NOREPLACE`, so a crash leaves
//! either nothing new or a complete file, and the source is never removed
//! before the copy is verified. Recovery on start only deletes its own staging
//! folders.
use rusqlite::{params, Connection};
use rustix::fs::{self as rfs, AtFlags, RenameFlags, Timespec, Timestamps, CWD};
use rustix::io::Errno;
use std::{
    ffi::{CString, OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

mod trash;
pub use trash::TrashCfg;

/// What to do when the destination name is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Skip,
    KeepBoth,
    /// The old file goes to the trash, never straight to oblivion.
    Replace,
    /// Folder onto folder: combine them. Files inside that collide are kept both.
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
    /// Actions started between `begin_batch` and `end_batch` undo together.
    batch: Option<i64>,
}

struct Ctx<'a> {
    n: u32,
    stage: PathBuf,
    policy: Policy,
    cancel: &'a AtomicBool,
    cfg: &'a TrashCfg,
    warnings: Vec<String>,
    undoable: bool,
    replaced: Option<PathBuf>,
    skipped: u32,
}

fn other<E: std::error::Error + Send + Sync + 'static>(e: E) -> io::Error {
    io::Error::other(e)
}
fn msg(m: impl Into<String>) -> io::Error {
    io::Error::other(m.into())
}

pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    rfs::renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

fn sync_dir(p: &Path) {
    if let Ok(d) = File::open(p) {
        let _ = d.sync_all();
    }
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}
fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// "name.txt" -> "name (copy).txt" -> "name (copy 2).txt"
fn keep_name(p: &Path, k: u32) -> PathBuf {
    let name = p.file_name().unwrap_or_default().as_bytes();
    let dot = name.iter().rposition(|&b| b == b'.').filter(|&i| i > 0);
    let (stem, ext) = dot.map_or((name, &b""[..]), |i| name.split_at(i));
    let mut out = stem.to_vec();
    if k <= 1 {
        out.extend_from_slice(b" (copy)");
    } else {
        out.extend_from_slice(format!(" (copy {k})").as_bytes());
    }
    out.extend_from_slice(ext);
    p.with_file_name(OsString::from_vec(out))
}

/// A fingerprint used to notice that something changed since we looked.
fn tree_sig(p: &Path) -> io::Result<String> {
    let md = fs::symlink_metadata(p)?;
    let t = md.file_type();
    if t.is_symlink() {
        return Ok(format!("l{}", fs::read_link(p)?.display()));
    }
    if !t.is_dir() {
        return Ok(format!("f{}:{}:{}", md.len(), md.mtime(), md.mtime_nsec()));
    }
    fn walk(p: &Path, acc: &mut (u64, u64, i128)) -> io::Result<()> {
        for e in fs::read_dir(p)? {
            let e = e?;
            let m = e.metadata()?;
            acc.0 += 1;
            acc.1 += m.len();
            acc.2 = acc
                .2
                .max(i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()));
            if m.is_dir() {
                walk(&e.path(), acc)?;
            }
        }
        Ok(())
    }
    let mut acc = (0, 0, 0);
    walk(p, &mut acc)?;
    Ok(format!("d{}:{}:{}", acc.0, acc.1, acc.2))
}

fn remove_tree(p: &Path) -> io::Result<()> {
    if is_real_dir(p) {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

impl Ctx<'_> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
        } else {
            Ok(())
        }
    }
    fn stage_file(&mut self) -> io::Result<PathBuf> {
        match fs::DirBuilder::new().mode(0o700).create(&self.stage) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        self.n += 1;
        Ok(self.stage.join(self.n.to_string()))
    }
    /// Old item goes to the trash. Only a top-level replace can be undone.
    fn trash_old(&mut self, target: &Path, depth: u32) -> io::Result<()> {
        let t = trash::trash_file(self.cfg, target)?;
        if depth == 0 {
            self.replaced = Some(t);
        } else {
            self.undoable = false;
        }
        Ok(())
    }
}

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

fn copy_xattrs(src: &Path, dst: &Path, ctx: &mut Ctx) {
    let mut list = vec![0u8; 65536];
    let Ok(n) = rfs::listxattr(src, &mut list) else {
        return;
    };
    for name in list[..n].split(|&b| b == 0).filter(|n| !n.is_empty()) {
        let Ok(c) = CString::new(name) else { continue };
        let mut val = vec![0u8; 65536];
        let r = rfs::getxattr(src, &c, &mut val)
            .and_then(|l| rfs::setxattr(dst, &c, &val[..l], rfs::XattrFlags::empty()));
        if let Err(e) = r {
            ctx.warnings.push(format!(
                "{}: could not keep attribute {}: {e}",
                src.display(),
                String::from_utf8_lossy(name)
            ));
        }
    }
}

fn times(md: &fs::Metadata) -> Timestamps {
    Timestamps {
        last_access: Timespec {
            tv_sec: md.atime(),
            tv_nsec: md.atime_nsec() as _,
        },
        last_modification: Timespec {
            tv_sec: md.mtime(),
            tv_nsec: md.mtime_nsec() as _,
        },
    }
}

/// Writes a complete, synced copy of `src` into the staging folder.
fn write_stage(ctx: &mut Ctx, src: &Path, md: &fs::Metadata) -> io::Result<PathBuf> {
    let tmp = ctx.stage_file()?;
    let r = (|| -> io::Result<()> {
        if md.file_type().is_symlink() {
            return std::os::unix::fs::symlink(fs::read_link(src)?, &tmp);
        }
        let s = File::open(src)?;
        let d = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let copied = copy_data(&s, &d, md.len(), ctx)?;
        if copied != s.metadata()?.len() || copied != d.metadata()?.len() {
            return Err(msg(format!("{} changed while copying", src.display())));
        }
        copy_xattrs(src, &tmp, ctx);
        d.set_permissions(fs::Permissions::from_mode(md.mode() & 0o7777))?;
        rfs::futimens(&d, &times(md))?;
        d.sync_all()
    })();
    match r {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Copies one item (file, symlink or folder tree) to `dst`, applying the policy.
fn place(ctx: &mut Ctx, src: &Path, dst: &Path, depth: u32) -> io::Result<Option<PathBuf>> {
    ctx.check()?;
    let md = fs::symlink_metadata(src)?;
    let t = md.file_type();
    if t.is_dir() {
        place_dir(ctx, src, &md, dst, depth)
    } else if t.is_file() || t.is_symlink() {
        place_file(ctx, src, &md, dst, depth)
    } else {
        ctx.warnings
            .push(format!("{}: not a regular file, skipped", src.display()));
        ctx.skipped += 1;
        Ok(None)
    }
}

fn place_file(
    ctx: &mut Ctx,
    src: &Path,
    md: &fs::Metadata,
    dst: &Path,
    depth: u32,
) -> io::Result<Option<PathBuf>> {
    let policy = if ctx.policy == Policy::Merge {
        Policy::KeepBoth
    } else {
        ctx.policy
    };
    if policy == Policy::Skip && exists(dst) {
        ctx.skipped += 1;
        return Ok(None);
    }
    let tmp = write_stage(ctx, src, md)?;
    let mut target = dst.to_owned();
    let mut k = 1;
    let r = loop {
        match rename_noreplace(&tmp, &target) {
            Ok(()) => {
                if let Some(p) = target.parent() {
                    sync_dir(p);
                }
                break Ok(Some(target));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => match policy {
                Policy::Skip => {
                    ctx.skipped += 1;
                    break Ok(None);
                }
                Policy::KeepBoth | Policy::Merge => {
                    target = keep_name(dst, k);
                    k += 1;
                }
                Policy::Replace => {
                    if let Err(e) = ctx.trash_old(&target, depth) {
                        break Err(e);
                    }
                }
            },
            Err(e) => break Err(e),
        }
    };
    if !matches!(r, Ok(Some(_))) {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn place_dir(
    ctx: &mut Ctx,
    src: &Path,
    md: &fs::Metadata,
    dst: &Path,
    depth: u32,
) -> io::Result<Option<PathBuf>> {
    let mut target = dst.to_owned();
    let mut k = 1;
    let created = loop {
        match fs::DirBuilder::new().mode(0o700).create(&target) {
            Ok(()) => break true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => match ctx.policy {
                Policy::Merge if is_real_dir(&target) => {
                    ctx.undoable = false;
                    break false;
                }
                Policy::Skip => {
                    ctx.skipped += 1;
                    return Ok(None);
                }
                Policy::KeepBoth | Policy::Merge => {
                    target = keep_name(dst, k);
                    k += 1;
                }
                Policy::Replace => ctx.trash_old(&target, depth)?,
            },
            Err(e) => return Err(e),
        }
    };
    for e in fs::read_dir(src)? {
        let e = e?;
        place(ctx, &e.path(), &target.join(e.file_name()), depth + 1)?;
    }
    if created {
        // Metadata last: a read-only source folder must not block its own contents.
        fs::set_permissions(&target, fs::Permissions::from_mode(md.mode() & 0o7777))?;
        copy_xattrs(src, &target, ctx);
        rfs::utimensat(CWD, &target, &times(md), AtFlags::empty())?;
        sync_dir(&target);
    }
    if let Some(p) = target.parent() {
        sync_dir(p);
    }
    Ok(Some(target))
}

/// Moves one item: a rename when possible, else copy, verify, then delete.
fn move_item(ctx: &mut Ctx, src: &Path, dst: &Path) -> io::Result<Option<PathBuf>> {
    let before = tree_sig(src)?;
    let mut target = dst.to_owned();
    let mut k = 1;
    loop {
        match rename_noreplace(src, &target) {
            Ok(()) => {
                for p in [target.parent(), src.parent()].into_iter().flatten() {
                    sync_dir(p);
                }
                return Ok(Some(target));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => match ctx.policy {
                Policy::Merge if is_real_dir(src) && is_real_dir(&target) => break,
                Policy::KeepBoth | Policy::Merge => {
                    target = keep_name(dst, k);
                    k += 1;
                }
                Policy::Skip => {
                    ctx.skipped += 1;
                    return Ok(None);
                }
                Policy::Replace => ctx.trash_old(&target, 0)?,
            },
            Err(e) if e.raw_os_error() == Some(Errno::XDEV.raw_os_error()) => break,
            Err(e) => return Err(e),
        }
    }
    let Some(dest) = place(ctx, src, dst, 0)? else {
        return Ok(None);
    };
    if ctx.skipped == 0 && tree_sig(src)? == before {
        remove_tree(src)?;
        if let Some(p) = src.parent() {
            sync_dir(p);
        }
    } else {
        ctx.undoable = false;
        ctx.warnings.push(format!(
            "{}: copied, but the original was kept because it changed or parts were skipped",
            src.display()
        ));
    }
    Ok(Some(dest))
}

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
        let conn = db(Connection::open(db_path))?;
        db(conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS journal(
               id INTEGER PRIMARY KEY, kind TEXT NOT NULL, a BLOB, b BLOB, extra BLOB,
               stage BLOB, sig TEXT, state TEXT NOT NULL);",
        ))?;
        let _ = conn.execute("ALTER TABLE journal ADD COLUMN grp INTEGER", []); // older journals
        let mut ops = Ops {
            db: conn,
            cfg,
            batch: None,
        };
        let notes = ops.recover()?;
        Ok((ops, notes))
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
            if let Some(s) = stage {
                let _ = fs::remove_dir_all(path(s).join(format!(".fm-tmp-{id}")));
            }
            let (a, b) = (path(a), path(b));
            if kind == "move" && exists(&a) && exists(&b) {
                notes.push(format!(
                    "An interrupted move left both {} and {}. Both were kept; check them.",
                    a.display(),
                    b.display()
                ));
            } else if state == "intent" {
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
            "INSERT INTO journal(kind,a,b,stage,state,grp) VALUES(?1,?2,?3,?4,'intent',?5)",
            params![kind, blob(a), blob(b), blob(stage_dir), self.batch],
        ))?;
        let id = self.db.last_insert_rowid();
        if self.batch.is_none() {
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
        stage_dir: &Path,
    ) -> io::Result<()> {
        let _ = fs::remove_dir_all(stage_dir.join(format!(".fm-tmp-{id}")));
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

    fn ctx<'a>(&'a self, id: i64, dir: &Path, policy: Policy, cancel: &'a AtomicBool) -> Ctx<'a> {
        Ctx {
            n: 0,
            stage: dir.join(format!(".fm-tmp-{id}")),
            policy,
            cancel,
            cfg: &self.cfg,
            warnings: Vec::new(),
            undoable: true,
            replaced: None,
            skipped: 0,
        }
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
        let name = src.file_name().ok_or_else(|| msg("no file name"))?;
        let target = dst_dir.join(name);
        let real_dir = fs::canonicalize(dst_dir)?;
        let real_src = fs::canonicalize(src.parent().unwrap_or(Path::new("/")))?.join(name);
        let same = real_dir.join(name) == real_src;
        if is_real_dir(src) && real_dir.starts_with(&real_src) && (kind == "move" || !same) {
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
        let id = self.begin(kind, src, &target, dst_dir)?;
        let mut ctx = self.ctx(id, dst_dir, policy, cancel);
        let r = if kind == "copy" {
            place(&mut ctx, src, &target, 0)
        } else {
            move_item(&mut ctx, src, &target)
        };
        let (undoable, replaced, warnings) = (ctx.undoable, ctx.replaced.take(), ctx.warnings);
        match r {
            Ok(Some(dest)) => {
                let sig = if undoable { tree_sig(&dest).ok() } else { None };
                self.finish(id, &dest, sig, replaced.as_deref(), dst_dir)?;
                Ok(Report {
                    dest: Some(dest),
                    warnings,
                })
            }
            Ok(None) => {
                self.finish(id, &target, None, None, dst_dir)?;
                self.state(id, "skipped");
                Ok(Report {
                    dest: None,
                    warnings,
                })
            }
            Err(e) => {
                let _ = fs::remove_dir_all(dst_dir.join(format!(".fm-tmp-{id}")));
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    pub fn rename(&mut self, from: &Path, new_name: &OsStr) -> io::Result<PathBuf> {
        let n = new_name.as_bytes();
        if n.is_empty() || n == b"." || n == b".." || n.contains(&b'/') || n.contains(&0) {
            return Err(msg("that is not a valid name"));
        }
        let dir = from.parent().ok_or_else(|| msg("no parent folder"))?;
        let to = dir.join(new_name);
        let id = self.begin("move", from, &to, dir)?;
        match rename_noreplace(from, &to) {
            Ok(()) => {
                sync_dir(dir);
                self.finish(id, &to, tree_sig(&to).ok(), None, dir)?;
                Ok(to)
            }
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    pub fn mkdir(&mut self, parent: &Path, name: &OsStr) -> io::Result<PathBuf> {
        let n = name.as_bytes();
        if n.is_empty() || n == b"." || n == b".." || n.contains(&b'/') || n.contains(&0) {
            return Err(msg("that is not a valid name"));
        }
        let p = parent.join(name);
        let id = self.begin("mkdir", &p, &p, parent)?;
        match fs::create_dir(&p) {
            Ok(()) => {
                sync_dir(parent);
                self.finish(id, &p, tree_sig(&p).ok(), None, parent)?;
                Ok(p)
            }
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    pub fn trash(&mut self, p: &Path) -> io::Result<PathBuf> {
        let dir = p.parent().unwrap_or(Path::new("/"));
        let id = self.begin("trash", p, p, dir)?;
        match trash::trash_file(&self.cfg, p) {
            Ok(t) => {
                self.finish(id, &t, tree_sig(&t).ok(), None, dir)?;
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
        let dir = p.parent().unwrap_or(Path::new("/"));
        let id = self.begin("delete", p, p, dir)?;
        match remove_tree(p) {
            Ok(()) => self.finish(id, p, None, None, dir),
            Err(e) => {
                self.state(id, "failed");
                Err(e)
            }
        }
    }

    /// Everything done until `end_batch` is undone by one undo.
    pub fn begin_batch(&mut self) {
        let next: i64 = self
            .db
            .query_row("SELECT COALESCE(MAX(id),0)+1000000 FROM journal", [], |r| {
                r.get(0)
            })
            .unwrap_or(1_000_000);
        self.batch = Some(next);
    }
    pub fn end_batch(&mut self) {
        self.batch = None;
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
        if tree_sig(subject).ok().as_deref() != Some(&sig) {
            return Err(msg(format!(
                "{} has changed since, so undo was refused",
                subject.display()
            )));
        }
        self.state(id, "undoing");
        let cancel = AtomicBool::new(false);
        let r: io::Result<()> = (|| {
            match kind.as_str() {
                "copy" => {
                    trash::trash_file(&self.cfg, &b)?;
                }
                "move" => {
                    if exists(&a) {
                        return Err(msg(format!("{} is occupied again", a.display())));
                    }
                    let mut ctx = self.ctx(
                        id,
                        a.parent().unwrap_or(Path::new("/")),
                        Policy::Skip,
                        &cancel,
                    );
                    let moved = move_item(&mut ctx, &b, &a);
                    let _ = fs::remove_dir_all(&ctx.stage);
                    if moved?.is_none() {
                        return Err(msg("could not move it back"));
                    }
                }
                "trash" => return trash::restore(&b, &a),
                "mkdir" => return fs::remove_dir(&a),
                _ => return Err(msg("cannot undo this")),
            }
            if let Some(old) = &extra {
                trash::restore(old, &b)?;
            }
            Ok(())
        })();
        match r {
            Ok(()) => {
                self.state(id, "undone");
                Ok(format!("undid {kind} of {}", a.display()))
            }
            Err(e) => {
                self.state(id, "done");
                Err(e)
            }
        }
    }
}
