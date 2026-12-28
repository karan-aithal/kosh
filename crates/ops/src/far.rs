//! Copying and moving to, from and between servers. The rules are those for local files: everything is written into
//! a new folder of our own beside its place, checked, and only then renamed to where it belongs,
//! never over something else. A server has no trash, so what is replaced there is gone.
//!
//! Names and link targets that a server sends are not trusted: `remote` lets only plain names
//! through, and here everything local goes through folder descriptors, never through a link.
use crate::*;
use remote::{Attrs, Kind as Sort, Sftp};
use std::{
    collections::{HashMap, HashSet},
    os::unix::fs::FileExt,
    time::{Duration, Instant},
};

/// Starts the name of our folder on a server. The rest is random: ids of the journal could be
/// the same on two computers.
pub(crate) const STAGE: &str = ".fm-tmp-";
/// How much is read again and compared before going on with a file.
const AGAIN: u64 = 1 << 20;
/// How long a file goes on until what has come is saved for good and written down.
const SAVE_AFTER: Duration = Duration::from_secs(3);

pub(crate) fn is_far(p: &Path) -> bool {
    remote::split(p).is_some()
}

/// Removes our folder from a server. False if that has to wait. Nothing else is ever removed.
pub(crate) fn remove_stage(stage: &Path) -> bool {
    let ours = |n: &OsStr| n.as_bytes().starts_with(STAGE.as_bytes());
    if !stage.file_name().is_some_and(ours) {
        return true; // the action had none
    }
    let never = AtomicBool::new(false);
    let removed = remote::for_copying(stage).and_then(|(files, p)| files.remove(&p, &never));
    removed.map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |()| true)
}

pub(crate) fn taken() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, "that name is already taken")
}

fn not_regular(ctx: &mut Ctx, shown: &Path) {
    let what = remote::shown(shown);
    ctx.warnings
        .push(format!("{what}: not a regular file, skipped"));
    ctx.skipped += 1;
}

pub(crate) fn changed(shown: &Path) -> io::Error {
    msg(format!("{} changed while copying", remote::shown(shown)))
}

/// Reads a local file into `buf`, which must still be that long.
pub(crate) fn give(from: &File, at: u64, buf: &mut [u8], shown: &Path) -> io::Result<()> {
    from.read_exact_at(buf, at).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => changed(shown),
        _ => e,
    })
}

/// The same bytes, or links to the same place? Reads the server's file if the sizes are equal.
fn same(
    ctx: &Ctx,
    near: At,
    files: &Sftp,
    far: &Path,
    a: &Attrs,
    shown: &Path,
) -> io::Result<bool> {
    let Ok(st) = lstat(near.dir, near.name) else {
        return Ok(false);
    };
    match (kind(&st), a.kind()) {
        (FileType::Symlink, Sort::Link) => {
            let to = rfs::readlinkat(near.dir, near.name, Vec::new())?;
            Ok(files.read_link(far, ctx.cancel)?.as_bytes() == to.to_bytes())
        }
        (FileType::RegularFile, Sort::File) if st.st_size as u64 == a.size => {
            let f = open_same(near.dir, near.name, &st, shown)?.0;
            let (mut equal, mut buf) = (true, vec![]);
            let r = files.fetch(far, a, 0, ctx.cancel, |at, data| {
                ctx.check()?;
                buf.resize(data.len(), 0);
                give(&f, at, &mut buf, shown)?;
                equal = buf == data;
                match equal {
                    true => Ok(()),
                    false => Err(msg("")), // enough seen
                }
            });
            match r {
                _ if !equal => Ok(false),
                r => r.map(|()| true),
            }
        }
        _ => Ok(false),
    }
}

/// A move must never bring something onto itself and then remove it. The server can be this
/// computer, or both can share a drive, and names do not tell. So a new folder of our own is made
/// in the destination, and looked for in the source.
fn apart(near: &OwnedFd, files: &Sftp, far: &Path, cancel: &AtomicBool) -> io::Result<()> {
    if files.is_web() {
        return apart_web(files, far, cancel, |n| Ok(present(near, n)));
    }
    let name = format!("{STAGE}{}", random_hex()?);
    rfs::mkdirat(near, &*name, Mode::from_raw_mode(0o700))?;
    let same = files.exists(&far.join(&name), cancel);
    rfs::unlinkat(near, &*name, AtFlags::REMOVEDIR)?;
    match same? {
        true => Err(same_place()),
        false => Ok(()),
    }
}

/// As `apart`, the other way round: made in the source, a folder over WebDAV, and looked for in the
/// destination. Such a server can go on for minutes with what it knew of a folder, so it would not
/// see what we made there. If nothing can be made in it, nothing could be taken away either.
fn apart_web(
    from: &Sftp,
    dir: &Path,
    cancel: &AtomicBool,
    seen: impl FnOnce(&OsStr) -> io::Result<bool>,
) -> io::Result<()> {
    let name = format!("{STAGE}{}", random_hex()?);
    let there = dir.join(&name);
    from.make_dir(&there, 0o700, cancel)?;
    let same = seen(OsStr::new(&name));
    let folder = Attrs {
        mode: Some(0o040_700),
        ..Attrs::default()
    };
    from.remove_same(&[(there, folder)], &AtomicBool::new(false))?;
    match same? {
        true => Err(same_place()),
        false => Ok(()),
    }
}

/// As `apart`, with the destination `into` on a server.
fn apart_far(ctx: &Ctx, from: &Folder, files: &Sftp, into: &Path) -> io::Result<()> {
    if let Folder::Far(source, dir) = from {
        if source.is_web() {
            let seen = |n: &OsStr| files.exists(&into.join(n), ctx.cancel);
            return apart_web(source, dir, ctx.cancel, seen);
        }
    }
    let name = format!("{STAGE}{}", random_hex()?);
    let there = into.join(&name);
    files.make_dir(&there, 0o700, ctx.cancel)?;
    let same = from.has(OsStr::new(&name), ctx.cancel);
    let folder = Attrs {
        mode: Some(0o040_700),
        ..Attrs::default()
    };
    files.remove_same(&[(there, folder)], &AtomicBool::new(false))?;
    match same? {
        true => Err(same_place()),
        false => Ok(()),
    }
}

fn same_place() -> io::Error {
    msg("it is the same folder on both sides, so nothing was moved")
}

/// Our own folder turned up in what we read: the destination lies in the source.
fn not_ours(name: &OsStr, stage: Option<&OsStr>) -> io::Result<()> {
    match Some(name) == stage {
        true => Err(msg("a folder cannot go into itself")),
        false => Ok(()),
    }
}

// ---- from a server ---------------------------------------------------------

/// As `place`, with the source on a server.
fn down(
    ctx: &mut Ctx,
    files: &Sftp,
    from: &Path,
    a: &Attrs,
    dst: At,
    shown: &Path,
    depth: u32,
) -> io::Result<Option<OsString>> {
    let placed = down_one(ctx, files, from, a, dst, shown, depth)?;
    if ctx.moving && placed.is_some() {
        ctx.brought.push((from.to_owned(), *a));
    }
    Ok(placed)
}

fn down_one(
    ctx: &mut Ctx,
    files: &Sftp,
    from: &Path,
    a: &Attrs,
    dst: At,
    shown: &Path,
    depth: u32,
) -> io::Result<Option<OsString>> {
    ctx.check()?;
    if a.kind() == Sort::Other {
        not_regular(ctx, shown);
        return Ok(None);
    }
    if ctx.policy() == Policy::Merge
        && a.kind() == Sort::Folder
        && lstat(dst.dir, dst.name).is_ok_and(|s| kind_is_dir(&s))
    {
        ctx.undoable = false;
        let into = open_dir_at(dst.dir, dst.name)?;
        if ctx.moving {
            apart(&into, files, from, ctx.cancel)?;
        }
        down_children(ctx, files, from, &into, shown, depth)?;
        sync(&into);
        return Ok(Some(dst.name.to_owned()));
    }
    if let Some(there) = nothing_to_get(ctx, files, from, a, dst, shown)? {
        return Ok(there);
    }
    let stage = ctx.stage_file()?.0;
    let entry = part::entry(shown);
    let there = ctx.resumed.then(|| lstat(&stage, &entry).ok()).flatten();
    let go_on = there.as_ref().is_some_and(|s| match a.kind() {
        Sort::Folder => kind_is_dir(s),
        Sort::File => ctx.is_part(shown) && kind(s) == FileType::RegularFile,
        _ => false,
    });
    if there.is_some() && !go_on {
        remove_at(&stage, &entry)?;
    }
    let made = match a.kind() {
        Sort::Folder => {
            // The rights of others are limited by the system, as for every new folder.
            let mode = a.mode.unwrap_or(0o755) & 0o777 | 0o700;
            if !go_on {
                rfs::mkdirat(&stage, &entry, Mode::from_raw_mode(mode))?;
            }
            let into = open_dir_at(&stage, &entry)?;
            let outer = std::mem::replace(&mut ctx.staged, true);
            let filled = down_children(ctx, files, from, &into, shown, depth);
            ctx.staged = outer;
            filled.map(|()| {
                if !outer {
                    sync(&into); // before it can be seen
                }
                into
            })
        }
        Sort::Link => files.read_link(from, ctx.cancel).and_then(|to| {
            rfs::symlinkat(&*to, &stage, &entry)?;
            stage.try_clone()
        }),
        _ => down_file(ctx, files, from, a, &stage, &entry, shown).map(OwnedFd::from),
    };
    let made = match made {
        Ok(m) => m,
        Err(e) => {
            if !ctx.keeps(&e) {
                let _ = remove_at(&stage, &entry);
            }
            return Err(e);
        }
    };
    let from = At {
        dir: &stage,
        name: &entry,
    };
    let placed = settle(ctx, from, dst, shown, depth)?;
    if placed.is_some() && a.kind() == Sort::Folder {
        rfs::futimens(&made, &mtime(a))?; // last: filling it changed it
        sync(&made);
    }
    Ok(placed)
}

/// As `nothing_to_do`, with the source on a server.
fn nothing_to_get(
    ctx: &mut Ctx,
    files: &Sftp,
    from: &Path,
    a: &Attrs,
    dst: At,
    shown: &Path,
) -> io::Result<Option<Option<OsString>>> {
    if ctx.policy() == Policy::Merge
        && a.kind() != Sort::Folder
        && same(ctx, dst, files, from, a, shown)?
    {
        return Ok(Some(Some(dst.name.to_owned())));
    }
    if ctx.policy() == Policy::Skip && present(dst.dir, dst.name) {
        ctx.skip(shown);
        return Ok(Some(None));
    }
    Ok(None)
}

/// `down` for many small files of one folder. Those that came before an error get their names all
/// the same: if the connection was lost, the next try does not fetch them again.
fn down_small(
    ctx: &mut Ctx,
    files: &Sftp,
    from: &Path,
    into: &OwnedFd,
    shown: &Path,
    depth: u32,
    all: &mut Vec<(OsString, Attrs)>,
) -> io::Result<()> {
    if all.is_empty() {
        return Ok(());
    }
    let stage = ctx.stage_file()?.0;
    let entry = |n: &OsStr| part::entry(&shown.join(n));
    if ctx.resumed {
        for (n, _) in all.iter().filter(|(n, _)| present(&stage, &entry(n))) {
            remove_at(&stage, &entry(n))?;
        }
    }
    let (halt, moved) = (ctx.halt(), &ctx.bytes.moved);
    ctx.starts(all.iter().map(|(_, a)| a.size).sum());
    let done = many::at_once(all, |_, (n, a)| {
        halt.check()?;
        let how =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mode = Mode::from_raw_mode(a.mode.unwrap_or(0o644) & 0o777);
        let to = File::from(rfs::openat(&stage, entry(n), how, mode)?);
        files.fetch(&from.join(n), a, 0, halt.cancel, |at, data| {
            halt.check()?;
            to.write_all_at(data, at)?;
            moved.fetch_add(data.len() as u64, Ordering::Relaxed);
            Ok(())
        })?;
        finish(to, a).map(drop)
    });
    let mut failed = None;
    for ((n, a), r) in all.drain(..).zip(done) {
        if let Err(e) = r {
            failed.get_or_insert(e);
            continue;
        }
        let ready = At {
            dir: &stage,
            name: &entry(&n),
        };
        let to = At {
            dir: into,
            name: &n,
        };
        let placed = settle(ctx, ready, to, &shown.join(&n), depth)?;
        if ctx.moving && placed.is_some() {
            ctx.brought.push((from.join(&n), a));
        }
    }
    if let Some(e) = failed {
        sync(into);
        return Err(e);
    }
    Ok(())
}

/// `down` for the item itself. A move then removes what was brought, and only that: what changed
/// or was added on the server meanwhile stays there.
fn bring(
    ctx: &mut Ctx,
    files: &Sftp,
    from: &Path,
    a: &Attrs,
    dst: At,
    shown: &Path,
) -> io::Result<Option<OsString>> {
    if ctx.moving {
        ctx.stage_file()?; // makes our folder
        let ours = ctx.stage.as_ref().map(|s| from.with_file_name(&s.1));
        if ours.map_or(Ok(false), |o| files.exists(&o, ctx.cancel))? {
            return Err(same_place());
        }
        if files.is_web() {
            let above = from.parent().unwrap_or(from);
            apart_web(files, above, ctx.cancel, |n| Ok(present(dst.dir, n)))?;
        }
    }
    let placed = down(ctx, files, from, a, dst, shown, 0)?;
    if ctx.moving && placed.is_some() {
        ctx.undoable = false;
        if ctx.skipped > 0 {
            kept(ctx, shown);
        } else if let Err(e) = files.remove_same(&ctx.brought, ctx.cancel) {
            left_behind(ctx, shown, &e);
        }
    }
    Ok(placed)
}

fn mtime(a: &Attrs) -> Timestamps {
    let t = Timespec {
        tv_sec: a.mtime as _,
        tv_nsec: 0,
    };
    Timestamps {
        last_access: t,
        last_modification: t,
    }
}

fn down_file(
    ctx: &mut Ctx,
    files: &Sftp,
    from: &Path,
    a: &Attrs,
    stage: &OwnedFd,
    entry: &OsStr,
    shown: &Path,
) -> io::Result<File> {
    let how = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mode = a.mode.unwrap_or(0o644) & 0o777;
    let was_part = ctx.is_part(shown);
    let sig = format!("{}:{}", a.size, a.mtime);
    if let Some(safe) = ctx.go_on(shown, &sig) {
        if let Some(to) = reopen(stage, entry, safe)? {
            if down_from(ctx, files, from, a, &to, safe, shown, &sig)? {
                // It had to be writable to go on.
                let now = rfs::fstat(&to)?.st_mode;
                rfs::fchmod(&to, Mode::from_raw_mode(now & mode))?;
                return finish(to, a);
            }
        }
        ctx.start_over(shown, "could not go on where it stopped");
    }
    if was_part && present(stage, entry) {
        remove_at(stage, entry)?;
    }
    let new = how | OFlags::CREATE | OFlags::EXCL;
    let to = File::from(rfs::openat(stage, entry, new, Mode::from_raw_mode(mode))?);
    down_from(ctx, files, from, a, &to, 0, shown, &sig)?;
    finish(to, a)
}

/// The half file of the last try, cut to what is known to be good. `None` if it is not that.
fn reopen(stage: &OwnedFd, entry: &OsStr, safe: u64) -> io::Result<Option<File>> {
    let Ok(st) = lstat(stage, entry) else {
        return Ok(None);
    };
    let good = kind(&st) == FileType::RegularFile && st.st_uid == ctx_uid();
    if !good || (st.st_size as u64) < safe {
        return Ok(None);
    }
    // In our own folder, which nobody else can enter.
    let mode = Mode::from_raw_mode(st.st_mode & 0o777 | 0o600);
    rfs::chmodat(stage, entry, mode, AtFlags::empty())?;
    let how = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let to = File::from(rfs::openat(stage, entry, how, Mode::empty())?);
    to.set_len(safe)?;
    Ok(Some(to))
}

/// Fills a file from `safe` on. False if what is before does not match.
#[allow(clippy::too_many_arguments)]
fn down_from(
    ctx: &Ctx,
    files: &Sftp,
    from: &Path,
    a: &Attrs,
    to: &File,
    safe: u64,
    shown: &Path,
    sig: &str,
) -> io::Result<bool> {
    let start = safe.saturating_sub(AGAIN);
    ctx.starts(a.size);
    ctx.moved(start as usize);
    let (mut upto, mut saved, mut when) = (start, safe, Instant::now());
    let (mut equal, mut buf) = (true, vec![]);
    let r = files.fetch(from, a, start, ctx.cancel, |at, data| {
        ctx.check()?;
        let known = safe.saturating_sub(at).min(data.len() as u64) as usize;
        if known > 0 {
            buf.resize(known, 0);
            to.read_exact_at(&mut buf, at)?;
            if buf != data[..known] {
                equal = false;
                return Err(msg("")); // enough seen
            }
        }
        to.write_all_at(&data[known..], at + known as u64)?;
        ctx.moved(data.len());
        if at == upto {
            upto += data.len() as u64;
        }
        if upto >= saved + remote::SAVE_EVERY.load(Ordering::Relaxed)
            || (upto > saved && when.elapsed() > SAVE_AFTER)
        {
            to.sync_data()?;
            ctx.save(shown, sig, upto);
            (saved, when) = (upto, Instant::now());
        }
        Ok(())
    });
    match r {
        _ if !equal => Ok(false),
        Err(e) => {
            if ctx.keeps(&e) && upto > saved && to.sync_data().is_ok() {
                ctx.save(shown, sig, upto);
            }
            Err(e)
        }
        Ok(()) => Ok(true),
    }
}

fn finish(to: File, a: &Attrs) -> io::Result<File> {
    if to.metadata()?.len() != a.size {
        return Err(msg("not all of it arrived"));
    }
    rfs::futimens(&to, &mtime(a))?;
    to.sync_all()?;
    Ok(to)
}

fn down_children(
    ctx: &mut Ctx,
    files: &Sftp,
    from: &Path,
    into: &OwnedFd,
    shown: &Path,
    depth: u32,
) -> io::Result<()> {
    let all = files.list(from, ctx.cancel)?;
    let have = match ctx.resumed && ctx.staged {
        true => tidy_near(into, &all)?,
        false => HashSet::new(),
    };
    let mut small = vec![];
    for (n, a) in all {
        not_ours(&n, ctx.stage.as_ref().map(|s| &*s.1))?;
        if have.contains(&n) {
            ctx.check()?;
            let from = from.join(&n);
            if a.kind() == Sort::Folder {
                let into = open_dir_at(into, &n)?;
                down_children(ctx, files, &from, &into, &shown.join(&n), depth + 1)?;
                rfs::futimens(&into, &mtime(&a))?;
                sync(&into);
            }
            if ctx.moving {
                ctx.brought.push((from, a));
            }
            continue;
        }
        let to = At {
            dir: into,
            name: &n,
        };
        let (there, shown_n) = (from.join(&n), shown.join(&n));
        if a.kind() != Sort::File
            || !many::is_small(a.size)
            || files.is_web()
            || ctx.is_part(&shown_n)
        {
            down(ctx, files, &there, &a, to, &shown_n, depth + 1)?;
            continue;
        }
        ctx.check()?;
        match nothing_to_get(ctx, files, &there, &a, to, &shown_n)? {
            None => small.push((n, a)),
            Some(Some(_)) if ctx.moving => ctx.brought.push((there, a)),
            Some(_) => {}
        }
        if small.len() == many::MOST {
            down_small(ctx, files, from, into, shown, depth + 1, &mut small)?;
        }
    }
    down_small(ctx, files, from, into, shown, depth + 1, &mut small)
}

/// What an earlier try has already put into a folder of ours. It gets there only when it is
/// complete. Whatever does not look like the original any more is removed from our folder.
fn tidy_near(into: &OwnedFd, all: &[(OsString, Attrs)]) -> io::Result<HashSet<OsString>> {
    let want: HashMap<_, _> = all.iter().map(|(n, a)| (n, a)).collect();
    let mut have = HashSet::new();
    for (n, _) in names_in(into)? {
        let st = lstat(into, &n)?;
        let good = want.get(&n).is_some_and(|a| match a.kind() {
            Sort::Folder => kind_is_dir(&st),
            Sort::File => {
                kind(&st) == FileType::RegularFile
                    && (st.st_size as u64, st.st_mtime as i64) == (a.size, a.mtime)
            }
            _ => false,
        });
        match good {
            true => drop(have.insert(n)),
            false => remove_at(into, &n)?,
        }
    }
    Ok(have)
}

// ---- to a server -----------------------------------------------------------

/// Where uploads are put together.
struct Yard<'a> {
    files: &'a Sftp,
    stage: PathBuf,
    made: bool,
    /// More sessions for small files, once there are many.
    more: Option<Vec<Sftp>>,
}

impl Yard<'_> {
    fn open(&mut self, cancel: &AtomicBool) -> io::Result<()> {
        if self.made {
            return Ok(());
        }
        // Set first: if the answer gets lost, the folder may be there all the same.
        self.made = true;
        self.files.make_dir(&self.stage, 0o700, cancel)
    }
}

/// What goes to a server: something here, or on a server too, which can be the same one. Two
/// servers know nothing of each other, so then every byte comes here and goes out again. Nothing
/// of it is written to a drive here.
enum Src<'a> {
    Near(At<'a>),
    Far(&'a Sftp, PathBuf, Attrs),
}

/// An opened folder of a source.
enum Folder<'a> {
    Near(OwnedFd),
    Far(&'a Sftp, &'a Path),
}

/// Fills the buffer with what stands at this place of the source.
type Give<'a> = Box<dyn FnMut(u64, &mut [u8]) -> io::Result<()> + 'a>;

/// A file of a source.
struct Content<'a> {
    /// Changes when the file does.
    sig: String,
    /// To be read in order from this place on.
    open: Box<dyn Fn(u64) -> io::Result<Give<'a>> + 'a>,
}

impl<'a> Src<'a> {
    fn name(&self) -> &OsStr {
        match self {
            Src::Near(at) => at.name,
            Src::Far(_, p, _) => p.file_name().unwrap_or_default(),
        }
    }

    /// A folder must be the one we looked at.
    fn folder(&self, st: Option<&Stat>, shown: &Path) -> io::Result<Folder<'_>> {
        match (self, st) {
            (Src::Near(at), Some(st)) => open_checked(*at, st, shown).map(Folder::Near),
            (Src::Near(at), None) => open_dir_at(at.dir, at.name).map(Folder::Near),
            (Src::Far(files, p, _), _) => Ok(Folder::Far(files, p)),
        }
    }

    fn link(&self, cancel: &AtomicBool) -> io::Result<OsString> {
        match self {
            Src::Near(at) => {
                let to = rfs::readlinkat(at.dir, at.name, Vec::new())?;
                Ok(OsString::from_vec(to.into_bytes()))
            }
            Src::Far(files, p, _) => files.read_link(p, cancel),
        }
    }

    /// As `same`, also between two servers.
    fn is_same(
        &self,
        ctx: &Ctx,
        files: &Sftp,
        to: &Path,
        a: &Attrs,
        shown: &Path,
    ) -> io::Result<bool> {
        let (from, p, was) = match self {
            Src::Near(at) => return same(ctx, *at, files, to, a, shown),
            Src::Far(from, p, was) => (*from, p, was),
        };
        match (was.kind(), a.kind()) {
            (Sort::Link, Sort::Link) => {
                Ok(from.read_link(p, ctx.cancel)? == files.read_link(to, ctx.cancel)?)
            }
            (Sort::File, Sort::File) if was.size == a.size => {
                let mut give = (far_content(from, p, was, ctx.cancel, shown).open)(0)?;
                let (mut equal, mut buf) = (true, vec![]);
                let r = files.fetch(to, a, 0, ctx.cancel, |at, data| {
                    ctx.check()?;
                    buf.resize(data.len(), 0);
                    give(at, &mut buf)?;
                    equal = buf == data;
                    match equal {
                        true => Ok(()),
                        false => Err(msg("")), // enough seen
                    }
                });
                match r {
                    _ if !equal => Ok(false),
                    r => r.map(|()| true),
                }
            }
            _ => Ok(false),
        }
    }
}

impl Folder<'_> {
    fn names(&self, cancel: &AtomicBool) -> io::Result<Vec<(OsString, Option<Attrs>)>> {
        match self {
            Folder::Near(fd) => {
                let all = names_in(fd)?.into_iter();
                Ok(all.map(|(n, _)| (n, None)).collect())
            }
            Folder::Far(files, p) => {
                let all = files.list(p, cancel)?.into_iter();
                Ok(all.map(|(n, a)| (n, Some(a))).collect())
            }
        }
    }

    fn has(&self, name: &OsStr, cancel: &AtomicBool) -> io::Result<bool> {
        match self {
            Folder::Near(fd) => Ok(present(fd, name)),
            Folder::Far(files, p) => files.exists(&p.join(name), cancel),
        }
    }
}

fn near_attrs(st: &Stat) -> Attrs {
    Attrs {
        size: st.st_size as u64,
        mode: Some(st.st_mode),
        mtime: st.st_mtime,
        owner: None,
    }
}

fn far_content<'a>(
    files: &'a Sftp,
    p: &'a Path,
    a: &Attrs,
    cancel: &'a AtomicBool,
    shown: &'a Path,
) -> Content<'a> {
    let size = a.size;
    let open = move |start| {
        let (mut from, mut next) = (files.reader_from(p, size, start, cancel)?, start);
        let give = move |at: u64, buf: &mut [u8]| {
            if at != next {
                return Err(msg("read out of order"));
            }
            next += buf.len() as u64;
            from.read_exact(buf).map_err(|e| match e.kind() {
                io::ErrorKind::UnexpectedEof => changed(shown),
                _ => e,
            })
        };
        Ok(Box::new(give) as Give)
    };
    Content {
        sig: format!("{}:{}", a.size, a.mtime),
        open: Box::new(open),
    }
}

/// As `place`, with the destination `into` on a server.
fn up(
    ctx: &mut Ctx,
    yard: &mut Yard,
    src: &Src,
    into: &Path,
    shown: &Path,
) -> io::Result<Option<OsString>> {
    let placed = up_one(ctx, yard, src, into, shown)?;
    if let (Src::Far(_, p, a), true) = (src, ctx.moving && placed.is_some()) {
        ctx.brought.push((p.clone(), *a));
    }
    Ok(placed)
}

fn up_one(
    ctx: &mut Ctx,
    yard: &mut Yard,
    src: &Src,
    into: &Path,
    shown: &Path,
) -> io::Result<Option<OsString>> {
    ctx.check()?;
    let files = yard.files;
    let (st, like) = match src {
        Src::Near(at) => {
            let st = lstat(at.dir, at.name)?;
            (Some(st), near_attrs(&st))
        }
        Src::Far(_, _, a) => (None, Attrs { owner: None, ..*a }),
    };
    let sort = like.kind();
    let folder = sort == Sort::Folder;
    // WebDAV knows no links.
    if sort == Sort::Other || (sort == Sort::Link && files.is_web()) {
        not_regular(ctx, shown);
        return Ok(None);
    }
    let to = into.join(src.name());
    if !ctx.staged && matches!(ctx.policy, Policy::Skip | Policy::Merge) {
        let old = match files.stat(&to, ctx.cancel) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            r => Some(r?),
        };
        match old {
            Some(_) if ctx.policy == Policy::Skip => {
                ctx.skip(shown);
                return Ok(None);
            }
            Some(a) if folder && a.kind() == Sort::Folder => {
                let from = src.folder(st.as_ref(), shown)?;
                if ctx.moving {
                    apart_far(ctx, &from, files, &to)?;
                }
                up_children(ctx, yard, &from, &to, shown, &HashSet::new())?;
                return Ok(Some(src.name().to_owned()));
            }
            Some(a) if !folder && src.is_same(ctx, files, &to, &a, shown)? => {
                return Ok(Some(src.name().to_owned()));
            }
            _ => {}
        }
    }
    yard.open(ctx.cancel)?;
    // In a folder that is itself still being filled, straight to its place: that saves two
    // answers of the server for each file. A name it takes for another one is an error.
    let staged = ctx.staged;
    let entry = if staged {
        to
    } else {
        yard.stage.join(part::entry(shown))
    };
    // Something an earlier try left. In a folder being filled only the half file can be there.
    let half = ctx.is_part(shown);
    let mut there = None;
    if ctx.resumed && (!staged || folder || half) {
        there = match files.stat(&entry, ctx.cancel) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            r => Some(r?.kind()),
        };
        let good = match sort {
            Sort::Folder => there == Some(Sort::Folder),
            _ => half && sort == Sort::File && there == Some(Sort::File),
        };
        if there.is_some() && !good {
            files.remove(&entry, ctx.cancel)?;
            there = None;
        }
    }
    match sort {
        Sort::Link => files.make_link(&src.link(ctx.cancel)?, &entry, ctx.cancel)?,
        Sort::Folder => {
            let from = src.folder(st.as_ref(), shown)?;
            let have = match there {
                Some(_) => tidy_far(ctx, files, &from, &entry, shown)?,
                None => {
                    let mode = like.mode.unwrap_or(0o755) | 0o700;
                    files.make_dir(&entry, mode, ctx.cancel)?;
                    HashSet::new()
                }
            };
            let outer = std::mem::replace(&mut ctx.staged, true);
            let filled = up_children(ctx, yard, &from, &entry, shown, &have);
            ctx.staged = outer;
            filled?;
            // Not worth failing for. Some servers do not let it be set.
            let _ = files.set_time(&entry, like.mtime, ctx.cancel);
        }
        _ => {
            let there = there.is_some();
            let timed = match (src, st) {
                (Src::Near(at), Some(st)) => {
                    let (from, now) = open_same(at.dir, at.name, &st, shown)?;
                    let like = near_attrs(&now);
                    let content = Content {
                        sig: format!("{}:{}:{}", now.st_size, now.st_mtime, now.st_mtime_nsec),
                        open: Box::new(|_| {
                            Ok(Box::new(|at, buf: &mut [u8]| give(&from, at, buf, shown)))
                        }),
                    };
                    let timed = up_file(ctx, files, &content, &like, &entry, there, shown)?;
                    let after = rfs::fstat(&from)?;
                    let looks = |s: &Stat| (s.st_size, s.st_mtime, s.st_mtime_nsec);
                    if looks(&after) != looks(&now) || looks(&now) != looks(&st) {
                        return Err(changed(shown));
                    }
                    timed
                }
                (Src::Far(source, p, a), _) => {
                    let content = far_content(source, p, a, ctx.cancel, shown);
                    let timed = up_file(ctx, files, &content, &like, &entry, there, shown)?;
                    let now = source.stat(p, ctx.cancel)?;
                    let looks = |a: &Attrs| (a.kind(), a.size, a.mtime);
                    if looks(&now) != looks(a) {
                        return Err(changed(shown));
                    }
                    timed
                }
                _ => return Err(changed(shown)),
            };
            if !timed {
                ctx.untimed.push(shown.to_owned());
            }
        }
    }
    if staged {
        return Ok(Some(src.name().to_owned()));
    }
    settle_far(ctx, files, &entry, into, src.name(), folder, shown)
}

/// Renames something on a server to where it belongs, by the rules for names that are taken.
fn settle_far(
    ctx: &mut Ctx,
    files: &Sftp,
    entry: &Path,
    into: &Path,
    wanted: &OsStr,
    folder: bool,
    shown: &Path,
) -> io::Result<Option<OsString>> {
    let (mut name, mut k) = (wanted.to_owned(), 1);
    loop {
        ctx.check()?;
        let to = into.join(&name);
        if files.rename(entry, &to, ctx.cancel)? {
            return Ok(Some(name));
        }
        match ctx.policy {
            Policy::Skip => {
                ctx.skip(shown);
                return Ok(None);
            }
            Policy::KeepBoth | Policy::Merge => {
                name = keep_name(wanted, k);
                k += 1;
            }
            Policy::Replace if folder => {
                return Err(msg(
                    "a folder on a server is not replaced, because it could not be brought back",
                ));
            }
            Policy::Replace => {
                files.replace(entry, &to, ctx.cancel)?;
                return Ok(Some(name));
            }
        }
    }
}

/// The contents of one file. `there`: the half of it from the last try is.
fn up_file(
    ctx: &mut Ctx,
    files: &Sftp,
    from: &Content,
    like: &Attrs,
    entry: &Path,
    there: bool,
    shown: &Path,
) -> io::Result<bool> {
    let sig = &from.sig;
    let mut start = 0;
    if let Some(safe) = ctx.go_on(shown, sig) {
        match there && matches(ctx, files, from, like, entry, safe)? {
            true => start = safe,
            false => ctx.start_over(shown, "could not go on where it stopped"),
        }
    }
    if there && start == 0 {
        files.remove(entry, ctx.cancel)?;
    }
    ctx.starts(like.size);
    ctx.moved(start as usize);
    let saved = std::cell::Cell::new(start);
    let mut give = (from.open)(start)?;
    let r = files.send(
        entry,
        like,
        start,
        ctx.cancel,
        |at, buf| {
            ctx.check()?;
            // Stopped in the middle, it looks as if the file had ended.
            give(at, buf).map_err(|e| ctx.check().err().unwrap_or(e))?;
            ctx.moved(buf.len());
            Ok(())
        },
        |upto| {
            ctx.save(shown, sig, upto);
            saved.set(upto);
        },
    );
    if r.as_ref().is_err_and(|e| ctx.keeps(e)) {
        // Also if it is nothing: then this one is not taken for complete the next time.
        ctx.save(shown, sig, saved.get());
    }
    let timed = r?;
    if start > 0 {
        // It had to be writable to go on.
        let is = files.stat(entry, ctx.cancel)?.mode.unwrap_or(0) & 0o777;
        let want = is & like.mode.unwrap_or(0o777);
        if is != want {
            let r = files.set_modes(&[(entry.to_owned(), want)], ctx.cancel);
            r.into_iter().try_for_each(|r| r.map(drop))?;
        }
    }
    Ok(timed)
}

/// Can the half file on the server go on from `safe`? The end of it is compared.
fn matches(
    ctx: &Ctx,
    files: &Sftp,
    from: &Content,
    like: &Attrs,
    entry: &Path,
    safe: u64,
) -> io::Result<bool> {
    let a = files.stat(entry, ctx.cancel)?;
    if a.size < safe || a.size > like.size {
        return Ok(false);
    }
    let mode = a.mode.unwrap_or(0o600) & 0o777;
    if mode & 0o600 != 0o600 {
        let r = files.set_modes(&[(entry.to_owned(), mode | 0o600)], ctx.cancel);
        r.into_iter().try_for_each(|r| r.map(drop))?;
    }
    let start = safe.saturating_sub(AGAIN);
    let mut here = vec![0; (safe - start) as usize];
    (from.open)(start)?(start, &mut here).map_err(|e| ctx.check().err().unwrap_or(e))?;
    Ok(files.part(entry, start, here.len(), ctx.cancel)? == here)
}

/// As `tidy_near`, in our folder on a server. The half file stays too, but is not in the answer.
fn tidy_far(
    ctx: &Ctx,
    files: &Sftp,
    from: &Folder,
    into: &Path,
    shown: &Path,
) -> io::Result<HashSet<OsString>> {
    let mut have = HashSet::new();
    let all: HashMap<_, _> = from.names(ctx.cancel)?.into_iter().collect();
    for (n, a) in files.list(into, ctx.cancel)? {
        let was = match from {
            Folder::Near(fd) => lstat(fd, &n).ok().map(|st| near_attrs(&st)),
            Folder::Far(..) => all.get(&n).copied().flatten(),
        };
        let half = ctx.is_part(&shown.join(&n));
        let good = was.is_some_and(|was| match was.kind() {
            Sort::Folder => a.kind() == Sort::Folder,
            Sort::File => {
                let same = (a.size, a.mtime) == (was.size, was.mtime);
                a.kind() == Sort::File && (half || same)
            }
            _ => false,
        });
        if !good {
            files.remove(&into.join(&n), ctx.cancel)?;
        } else if a.kind() == Sort::File && !half {
            have.insert(n);
        }
    }
    Ok(have)
}

/// `up` for the item itself. A move then removes the original: by the rules for local files, or
/// as `bring` does.
fn send(
    ctx: &mut Ctx,
    yard: &mut Yard,
    src: &Src,
    into: &Path,
    shown: &Path,
) -> io::Result<Option<OsString>> {
    if !ctx.moving {
        return up(ctx, yard, src, into, shown);
    }
    let before = match src {
        Src::Near(at) => {
            may_remove_from(at.dir)?;
            tree_sig(at.dir, at.name)?
        }
        Src::Far(..) => String::new(),
    };
    yard.open(ctx.cancel)?;
    let ours = yard.stage.file_name().unwrap_or_default();
    let here = match src {
        Src::Near(at) => present(at.dir, ours),
        Src::Far(files, p, _) => files.exists(&p.with_file_name(ours), ctx.cancel)?,
    };
    if here {
        return Err(same_place());
    }
    if let Src::Far(files, p, a) = src {
        if let Some(placed) = move_there(ctx, yard, files, p, a, into, shown)? {
            return Ok(placed);
        }
        if files.is_web() && !std::ptr::eq(*files, yard.files) {
            let above = p.parent().unwrap_or(p);
            let seen = |n: &OsStr| yard.files.exists(&into.join(n), ctx.cancel);
            apart_web(files, above, ctx.cancel, seen)?;
        }
    }
    let placed = up(ctx, yard, src, into, shown)?;
    match src {
        _ if placed.is_none() => {}
        Src::Near(at) => take_away(ctx, *at, &before, shown)?,
        Src::Far(..) if ctx.skipped > 0 => kept(ctx, shown),
        Src::Far(files, ..) => {
            if let Err(e) = files.remove_same(&ctx.brought, ctx.cancel) {
                left_behind(ctx, shown, &e);
            }
        }
    }
    Ok(placed)
}

/// On one and the same server a move is only a new name. `None` if it has to be done by copying:
/// between servers, between drives of a server, and into a folder that is there.
fn move_there(
    ctx: &mut Ctx,
    yard: &Yard,
    from: &Sftp,
    p: &Path,
    a: &Attrs,
    into: &Path,
    shown: &Path,
) -> io::Result<Option<Option<OsString>>> {
    // One session, so one server for certain.
    if !std::ptr::eq(from, yard.files) || a.kind() == Sort::Other {
        return Ok(None);
    }
    let name = p.file_name().unwrap_or_default();
    let taken = from.exists(&into.join(name), ctx.cancel)?;
    if ctx.policy == Policy::Merge && taken {
        return Ok(None);
    }
    let folder = a.kind() == Sort::Folder;
    match settle_far(ctx, from, p, into, name, folder, shown) {
        Ok(placed) => Ok(Some(placed)),
        // Copying it would come to the same end.
        Err(e) if folder && taken => Err(e),
        // The server does not say why. If it still can't be done, copying says it.
        Err(e) if e.kind() == io::ErrorKind::Other && from.exists(p, ctx.cancel)? => Ok(None),
        Err(e) => Err(e),
    }
}

/// The folder we are about to read must be the one we looked at.
fn open_checked(src: At, st: &Stat, shown: &Path) -> io::Result<OwnedFd> {
    let fd = open_dir_at(src.dir, src.name)?;
    match ino(&rfs::fstat(&fd)?) == ino(st) {
        true => Ok(fd),
        false => Err(changed(shown)),
    }
}

fn up_children(
    ctx: &mut Ctx,
    yard: &mut Yard,
    from: &Folder,
    into: &Path,
    shown: &Path,
    have: &HashSet<OsString>,
) -> io::Result<()> {
    let mut small = vec![];
    for (n, a) in from.names(ctx.cancel)? {
        not_ours(&n, yard.stage.file_name())?;
        // ponytail: between two servers, over WebDAV and into a folder that is there it goes one
        // after the other.
        if let (Folder::Near(dir), true) = (from, ctx.staged && !yard.files.is_web()) {
            let st = lstat(dir, &n)?;
            if kind(&st) == FileType::RegularFile
                && many::is_small(st.st_size as u64)
                && !ctx.is_part(&shown.join(&n))
            {
                if !have.contains(&n) {
                    small.push((n, st));
                }
                if small.len() == many::MOST {
                    up_small(ctx, yard, dir, into, shown, &mut small)?;
                }
                continue;
            }
        }
        let src = match (from, a) {
            (Folder::Far(files, p), Some(a)) => Src::Far(files, p.join(&n), a),
            (Folder::Near(dir), _) => Src::Near(At { dir, name: &n }),
            _ => continue,
        };
        if !have.contains(&n) {
            up(ctx, yard, &src, into, &shown.join(&n))?;
        } else if let (Src::Far(_, p, a), true) = (src, ctx.moving) {
            ctx.brought.push((p, a));
        }
    }
    match from {
        Folder::Near(dir) => up_small(ctx, yard, dir, into, shown, &mut small),
        Folder::Far(..) => Ok(()),
    }
}

/// `up` for many small files of a folder here, into a folder that is still being filled.
fn up_small(
    ctx: &mut Ctx,
    yard: &mut Yard,
    dir: &OwnedFd,
    into: &Path,
    shown: &Path,
    all: &mut Vec<(OsString, Stat)>,
) -> io::Result<()> {
    if all.is_empty() {
        return Ok(());
    }
    if all.len() > 8 && yard.more.is_none() {
        yard.more = Some(many::sessions(yard.files));
    }
    let more = yard.more.as_deref().unwrap_or_default();
    let (halt, moved) = (ctx.halt(), &ctx.bytes.moved);
    ctx.starts(all.iter().map(|(_, st)| st.st_size as u64).sum());
    let done = many::at_once(all, |k, (n, st)| {
        halt.check()?;
        let shown = shown.join(n);
        let (from, now) = open_same(dir, n, st, &shown)?;
        let files = match more {
            [] => yard.files,
            more => &more[k % more.len()],
        };
        let timed =
            files.send_small(&into.join(n), &near_attrs(&now), halt.cancel, |at, buf| {
                halt.check()?;
                give(&from, at, buf, &shown).map_err(|e| halt.check().err().unwrap_or(e))?;
                moved.fetch_add(buf.len() as u64, Ordering::Relaxed);
                Ok(())
            })?;
        let after = rfs::fstat(&from)?;
        let looks = |s: &Stat| (s.st_size, s.st_mtime, s.st_mtime_nsec);
        match looks(&after) == looks(&now) && looks(&now) == looks(st) {
            true => Ok(timed),
            false => Err(changed(&shown)),
        }
    });
    let mut failed = None;
    for ((n, _), r) in all.drain(..).zip(done) {
        match r {
            Ok(true) => {}
            Ok(false) => ctx.untimed.push(shown.join(n)),
            Err(e) => drop(failed.get_or_insert(e)),
        }
    }
    let Some(e) = failed else { return Ok(()) };
    if !part::lost(&e) {
        // Our folder is removed next, over the first session. The others may still be busy with
        // the last requests, so an answer is waited for.
        for m in more {
            let _ = m.real(Path::new("."), &AtomicBool::new(false));
        }
    }
    Err(e)
}

// ---- permissions -----------------------------------------------------------

/// As `count`, on a server. It does not say what belongs to someone else.
pub(crate) fn count_far(
    paths: &[PathBuf],
    cancel: &AtomicBool,
    tell: &mut dyn FnMut(&Count),
) -> Count {
    let last = std::cell::RefCell::new((Count::default(), tell));
    let words = |n: remote::Inside| Count {
        files: n.files - n.links - n.special,
        folders: n.folders,
        links: n.links,
        special: n.special,
        unread: n.unread,
        bytes: n.bytes,
        ..Count::default()
    };
    let r = remote::count(paths, cancel, |n| {
        let (last, tell) = &mut *last.borrow_mut();
        *last = words(n);
        tell(last);
    });
    match r {
        Ok(n) => words(n),
        Err(_) => {
            let mut c = last.into_inner().0;
            c.unread += 1;
            c
        }
    }
}

const RWX: u32 = 0o777;

/// As `perms::change_one`, for an item of a server.
pub(crate) fn change_modes(
    p: &Path,
    how: Change,
    inside: bool,
    cancel: &AtomicBool,
    out: &mut Changed,
) {
    let found = remote::for_copying(p).and_then(|(files, p)| {
        not_the_top(&p)?;
        let a = files.stat(&p, cancel)?;
        Ok((files, p, a))
    });
    match found {
        Ok((files, p, a)) => change_each(&files, vec![(p, a)], how, inside, cancel, out),
        Err(e) => out.fail(&e),
    }
}

fn change_each(
    files: &Sftp,
    items: Vec<(PathBuf, Attrs)>,
    how: Change,
    inside: bool,
    cancel: &AtomicBool,
    out: &mut Changed,
) {
    let tally = |out: &mut Changed, want: u32, r: io::Result<u32>| match r {
        Ok(now) if now & RWX == want & RWX => out.done += 1,
        Ok(_) => out.ignored += 1,
        Err(e) => out.fail(&e),
    };
    let (mut now, mut enter) = (vec![], vec![]);
    for (p, a) in items {
        let folder = a.kind() == Sort::Folder;
        if !folder && a.kind() != Sort::File {
            continue; // a link has no permissions of its own
        }
        let Some(old) = a.mode.map(|m| m & 0o7777) else {
            out.fail(&msg("the server does not say what permissions it has"));
            continue;
        };
        let new = (old | how.set) & !how.clear;
        if folder && inside {
            enter.push((p, old, new));
        } else if new == old {
            out.same += 1;
        } else {
            now.push((p, new));
        }
    }
    // In parts, so that stopping takes effect soon.
    for some in now.chunks(256) {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        for ((_, want), r) in some.iter().zip(files.set_modes(some, cancel)) {
            tally(out, *want, r);
        }
    }
    let one = |p: &Path, mode| {
        let r = files.set_modes(&[(p.to_owned(), mode)], cancel).pop();
        r.unwrap_or_else(|| Err(msg("no answer")))
    };
    for (p, old, new) in enter {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        // Permissions are added before going in and taken away after, so the way in stays open.
        let first = old | how.set;
        let mut last = Ok(old);
        if first != old {
            last = one(&p, first);
            if let Err(e) = last {
                out.fail(&e);
                continue;
            }
        }
        match files.list(&p, cancel) {
            Err(e) => out.fail(&e),
            Ok(all) => {
                let all = all.into_iter().map(|(n, a)| (p.join(n), a));
                let (folders, others): (Vec<_>, Vec<_>) =
                    all.partition(|i| i.1.kind() == Sort::Folder);
                // Files keep their own "run" permission, as here.
                let keep = Change {
                    set: how.set & !0o111,
                    clear: how.clear & !0o111,
                };
                change_each(files, others, keep, true, cancel, out);
                change_each(files, folders, how, true, cancel, out);
            }
        }
        if new != first {
            last = one(&p, new);
        }
        match new == old {
            true if last.is_ok() => out.same += 1,
            _ => tally(out, new, last),
        }
    }
}

/// Refuses the top of a server, which no action here may touch.
pub(crate) fn not_the_top(there: &Path) -> io::Result<()> {
    match there.file_name() {
        Some(_) => Ok(()),
        None => Err(msg("that is the whole server")),
    }
}

/// Without any server on purpose: a mistake here must not be able to delete something.
#[test]
fn the_top_is_refused() {
    let web = remote::Address::parse("web").unwrap();
    for p in ["/", "", "/..", "/a/..", "/a/../.."] {
        let (_, there) = remote::split(&remote::at(&web, Path::new(p))).unwrap();
        assert!(not_the_top(&there).is_err(), "{p:?}");
    }
    assert!(not_the_top(Path::new("/a")).is_ok());
}

impl Ops {
    /// One short change on a server. `to` is the item it makes or removes.
    fn change_far(
        &mut self,
        kind: &str,
        from: &Path,
        to: &Path,
        f: impl FnOnce(&Sftp, &Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let (files, there) = remote::find(to)?;
        not_the_top(&there)?;
        let id = self.begin(kind, from, to, to.parent().unwrap_or(to))?;
        let r = f(&files, &there);
        match r {
            Ok(()) => self.finish(id, to, None, None),
            Err(_) => {
                self.state(id, "failed");
                r
            }
        }
    }

    pub(crate) fn rename_far(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let never = AtomicBool::new(false);
        let old = remote::find(from)?.1;
        not_the_top(&old)?;
        self.change_far("move", from, to, |files, to| {
            match files.rename(&old, to, &never)? {
                true => Ok(()),
                false => Err(taken()),
            }
        })
    }

    /// A new folder, or a new, empty file. The server limits the rights as it always does.
    pub(crate) fn make_far(&mut self, kind: &str, p: &Path) -> io::Result<()> {
        let never = AtomicBool::new(false);
        self.change_far(kind, p, p, |files, p| {
            let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
            let empty = Attrs {
                size: 0,
                mode: Some(0o666),
                mtime: now as i64,
                owner: None,
            };
            let made = match kind {
                "mkdir" => files.make_dir(p, 0o777, &never),
                _ => files
                    .send(p, &empty, 0, &never, |_, _| Ok(()), |_| ())
                    .map(drop),
            };
            // The server only says that it did not work.
            made.map_err(|e| match files.exists(p, &never) {
                Ok(true) => taken(),
                _ => e,
            })
        })
    }

    /// Permanent, with everything inside. Cancelling leaves what was not deleted yet.
    pub(crate) fn delete_far(&mut self, p: &Path, cancel: &AtomicBool) -> io::Result<()> {
        // It can take long, so not in the way of browsing.
        let files = remote::for_copying(p)?.0;
        self.change_far("delete", p, p, |_, p| files.remove(p, cancel))
    }

    /// As `transfer`, when one side is on a server.
    pub(crate) fn transfer_far(
        &mut self,
        kind: &str,
        src: &Path,
        dst_dir: &Path,
        policy: Policy,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        match is_far(dst_dir) {
            true => self.upload(kind, src, dst_dir, policy, cancel),
            false => self.download(kind, src, dst_dir, policy, cancel),
        }
    }

    fn download(
        &mut self,
        kind: &str,
        src: &Path,
        dst_dir: &Path,
        policy: Policy,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        let (files, from) = remote::for_copying(src)?;
        let name = from.file_name().ok_or_else(|| msg("no file name"))?;
        let dst_fd = open_dir_path(dst_dir)?;
        let a = files.stat(&from, cancel)?;
        let target = dst_dir.join(name);
        let mut found = None;
        while let Some(left) = self.left(kind, src)? {
            let prefix = format!("{STAGE}{}-", left.id);
            let names = names_in(&dst_fd)?.into_iter().map(|n| n.0);
            let mut ours = names.filter(|n| {
                n.as_bytes().starts_with(prefix.as_bytes())
                    && lstat(&dst_fd, n).is_ok_and(|s| kind_is_dir(&s) && s.st_uid == ctx_uid())
            });
            if let Some(old) = ours.next() {
                found = Some((left, old));
                break;
            }
            self.give_up(&left);
        }
        let id = self.begin(kind, src, &target, dst_dir)?;
        let mut ctx = self.ctx(id, &dst_fd, policy, cancel)?;
        if let Some((left, old)) = found {
            // Its name says to which action it belongs.
            let name = OsString::from(format!("{STAGE}{id}-{}", random_hex()?));
            rename_noreplace(&dst_fd, &old, &dst_fd, &name)?;
            ctx.stage = Some((open_dir_at(&dst_fd, &name)?, name));
            (ctx.part, ctx.resumed) = (left.part, true);
            self.state(left.id, "aborted");
        } else {
            ctx.forget();
        }
        let dst = At { dir: &dst_fd, name };
        ctx.moving = kind == "move";
        let r = bring(&mut ctx, &files, &from, &a, dst, &target);
        self.conclude(ctx, r, dst_dir, &target)
    }

    fn upload(
        &mut self,
        kind: &str,
        src: &Path,
        dst_dir: &Path,
        policy: Policy,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        let (files, into) = remote::for_copying(dst_dir)?;
        let source = match is_far(src) {
            true => Some(remote::for_copying(src)?),
            false => None,
        };
        let (src_dir, name) = match &source {
            None => open_parent(src)?,
            Some((_, p)) => {
                let name = p
                    .file_name()
                    .ok_or_else(|| msg("that is the whole server"))?;
                (open_dir_path(Path::new("/"))?, name.to_owned()) // not used
            }
        };
        let from = match &source {
            None => Src::Near(At {
                dir: &src_dir,
                name: &name,
            }),
            Some((files, p)) => Src::Far(files, p.clone(), files.stat(p, cancel)?),
        };
        if source.is_none() {
            lstat(&src_dir, &name)?;
        }
        let target = dst_dir.join(&name);
        let stage = format!("{STAGE}{}", random_hex()?);
        let mut found = None;
        while let Some(left) = self.left(kind, src)? {
            let old = left.stage.file_name().and_then(OsStr::to_str);
            let old = old.filter(|o| o.starts_with(STAGE) && left.stage.parent() == Some(dst_dir));
            let there = match old.map(|o| files.stat(&into.join(o), cancel)) {
                Some(Err(e)) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                Some(Ok(a)) => a.kind() == Sort::Folder && files.saves(),
                _ => false,
            };
            if let Some(old) = old.filter(|_| there) {
                let old = into.join(old);
                found = Some((left, old));
                break;
            }
            self.give_up(&left);
        }
        let id = self.begin(kind, src, &target, &dst_dir.join(&stage))?;
        // Its folder is never used: nothing is staged on this side.
        let mut ctx = self.ctx(id, &src_dir, policy, cancel)?;
        let mut yard = Yard {
            files: &files,
            stage: into.join(&stage),
            made: false,
            more: None,
        };
        if let Some((left, old)) = found {
            // A new name, because the server may still be busy with the last requests of the lost
            // connection. They would remove or rename something in the folder of the old name.
            let moved = files.rename(&old, &yard.stage, cancel);
            if let Err(e) = moved.and_then(|m| if m { Ok(()) } else { Err(taken()) }) {
                let kept = ctx.keeps(&e);
                return Err(self.failed(id, kept, true, e));
            }
            yard.made = true;
            (ctx.part, ctx.resumed) = (left.part, true);
            self.state(left.id, "aborted");
        } else {
            ctx.forget();
        }
        ctx.moving = kind == "move";
        let r = send(&mut ctx, &mut yard, &from, &into, &target);
        let kept = yard.made && files.saves() && r.as_ref().is_err_and(|e| ctx.keeps(e));
        let clean = !kept && (!yard.made || remove_stage(&dst_dir.join(&stage)));
        let mut warnings = ctx.warnings;
        match ctx.untimed.as_slice() {
            [] => {}
            [one] => warnings.push(format!(
                "{}: the server did not keep its time",
                remote::shown(one)
            )),
            all => warnings.push(format!(
                "The server did not keep the times of {} files",
                all.len()
            )),
        }
        match r {
            Ok(placed) => {
                if !clean {
                    self.sweep_later(id);
                    warnings.push(format!(
                        "The empty folder {stage} is still on the server. It goes away when you connect"
                    ));
                }
                let dest = placed.map(|n| dst_dir.join(n));
                self.finish(id, dest.as_deref().unwrap_or(&target), None, None)?;
                if dest.is_none() {
                    self.state(id, "skipped");
                }
                Ok(Report { dest, warnings })
            }
            Err(e) => Err(self.failed(id, kept, clean, e)),
        }
    }
}
