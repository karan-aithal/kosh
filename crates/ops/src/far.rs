//! Copying and moving to and from a server. The rules are those for local files: everything is written into
//! a new folder of our own beside its place, checked, and only then renamed to where it belongs,
//! never over something else. A server has no trash, so what is replaced there is gone.
//!
//! Names and link targets that a server sends are not trusted: `remote` lets only plain names
//! through, and here everything local goes through folder descriptors, never through a link.
use crate::*;
use remote::{Attrs, Kind as Sort, Sftp};
use std::os::unix::fs::FileExt;

/// Starts the name of our folder on a server. The rest is random: ids of the journal could be
/// the same on two computers.
const STAGE: &str = ".fm-tmp-";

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

fn taken() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, "that name is already taken")
}

fn not_regular(ctx: &mut Ctx, shown: &Path) {
    let what = remote::shown(shown);
    ctx.warnings
        .push(format!("{what}: not a regular file, skipped"));
    ctx.skipped += 1;
}

fn changed(shown: &Path) -> io::Error {
    msg(format!("{} changed while copying", remote::shown(shown)))
}

/// Reads a local file into `buf`, which must still be that long.
fn give(from: &File, at: u64, buf: &mut [u8], shown: &Path) -> io::Result<()> {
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
            let r = files.fetch(far, a, ctx.cancel, |at, data| {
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
fn apart(ctx: &Ctx, near: &OwnedFd, files: &Sftp, far: &Path, up: bool) -> io::Result<()> {
    let name = format!("{STAGE}{}", random_hex()?);
    let there = far.join(&name);
    let same = if up {
        files.make_dir(&there, 0o700, ctx.cancel)?;
        let same = present(near, OsStr::new(&name));
        let folder = Attrs {
            mode: Some(0o040_700),
            ..Attrs::default()
        };
        files.remove_same(&[(there, folder)], &AtomicBool::new(false))?;
        same
    } else {
        rfs::mkdirat(near, &*name, Mode::from_raw_mode(0o700))?;
        let same = files.exists(&there, ctx.cancel);
        rfs::unlinkat(near, &*name, AtFlags::REMOVEDIR)?;
        same?
    };
    if same {
        return Err(same_place());
    }
    Ok(())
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
    if ctx.policy() == Policy::Merge {
        if a.kind() == Sort::Folder {
            if lstat(dst.dir, dst.name).is_ok_and(|s| kind_is_dir(&s)) {
                ctx.undoable = false;
                let into = open_dir_at(dst.dir, dst.name)?;
                if ctx.moving {
                    apart(ctx, &into, files, from, false)?;
                }
                down_children(ctx, files, from, &into, shown, depth)?;
                sync(&into);
                return Ok(Some(dst.name.to_owned()));
            }
        } else if same(ctx, dst, files, from, a, shown)? {
            return Ok(Some(dst.name.to_owned()));
        }
    }
    if ctx.policy() == Policy::Skip && present(dst.dir, dst.name) {
        ctx.skipped += 1;
        return Ok(None);
    }
    let (stage, entry) = ctx.stage_file()?;
    let made = match a.kind() {
        Sort::Folder => {
            // The rights of others are limited by the system, as for every new folder.
            let mode = a.mode.unwrap_or(0o755) & 0o777 | 0o700;
            rfs::mkdirat(&stage, &entry, Mode::from_raw_mode(mode))?;
            let into = open_dir_at(&stage, &entry)?;
            let outer = std::mem::replace(&mut ctx.staged, true);
            let filled = down_children(ctx, files, from, &into, shown, depth);
            ctx.staged = outer;
            filled.map(|()| into)
        }
        Sort::Link => files.read_link(from, ctx.cancel).and_then(|to| {
            rfs::symlinkat(&*to, &stage, &entry)?;
            stage.try_clone()
        }),
        _ => down_file(ctx, files, from, a, &stage, &entry).map(OwnedFd::from),
    };
    let made = match made {
        Ok(m) => m,
        Err(e) => {
            let _ = remove_at(&stage, &entry);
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
    ctx: &Ctx,
    files: &Sftp,
    from: &Path,
    a: &Attrs,
    stage: &OwnedFd,
    entry: &OsStr,
) -> io::Result<File> {
    let how = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mode = Mode::from_raw_mode(a.mode.unwrap_or(0o644) & 0o777);
    let to = File::from(rfs::openat(stage, entry, how, mode)?);
    ctx.starts(a.size);
    files.fetch(from, a, ctx.cancel, |at, data| {
        ctx.check()?;
        to.write_all_at(data, at)?;
        ctx.moved(data.len());
        Ok(())
    })?;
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
    for (n, a) in files.list(from, ctx.cancel)? {
        not_ours(&n, ctx.stage.as_ref().map(|s| &*s.1))?;
        let to = At {
            dir: into,
            name: &n,
        };
        down(
            ctx,
            files,
            &from.join(&n),
            &a,
            to,
            &shown.join(&n),
            depth + 1,
        )?;
    }
    Ok(())
}

// ---- to a server -----------------------------------------------------------

/// Where uploads are put together.
struct Yard<'a> {
    files: &'a Sftp,
    stage: PathBuf,
    made: bool,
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

/// As `place`, with the destination `into` on a server.
fn up(
    ctx: &mut Ctx,
    yard: &mut Yard,
    src: At,
    into: &Path,
    shown: &Path,
) -> io::Result<Option<OsString>> {
    ctx.check()?;
    let files = yard.files;
    let st = lstat(src.dir, src.name)?;
    let sort = kind(&st);
    let folder = sort == FileType::Directory;
    if !folder && !matches!(sort, FileType::RegularFile | FileType::Symlink) {
        not_regular(ctx, shown);
        return Ok(None);
    }
    let to = into.join(src.name);
    if !ctx.staged && matches!(ctx.policy, Policy::Skip | Policy::Merge) {
        let old = match files.stat(&to, ctx.cancel) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            r => Some(r?),
        };
        match old {
            Some(_) if ctx.policy == Policy::Skip => {
                ctx.skipped += 1;
                return Ok(None);
            }
            Some(a) if folder && a.kind() == Sort::Folder => {
                let from = open_checked(src, &st, shown)?;
                if ctx.moving {
                    apart(ctx, &from, files, &to, true)?;
                }
                up_children(ctx, yard, &from, &to, shown)?;
                return Ok(Some(src.name.to_owned()));
            }
            Some(a) if !folder && same(ctx, src, files, &to, &a, shown)? => {
                return Ok(Some(src.name.to_owned()));
            }
            _ => {}
        }
    }
    yard.open(ctx.cancel)?;
    // In a folder that is itself still being filled, straight to its place: that saves two
    // answers of the server for each file. A name it takes for another one is an error.
    // ponytail: one file after the other, each waits twice; several at once if small files
    // to distant servers turn out too slow.
    let staged = ctx.staged;
    let entry = if staged {
        to
    } else {
        ctx.n += 1;
        yard.stage.join(ctx.n.to_string())
    };
    let like = Attrs {
        size: st.st_size as u64,
        mode: Some(st.st_mode),
        mtime: st.st_mtime as i64,
        owner: None,
    };
    match sort {
        FileType::Symlink => {
            let to = rfs::readlinkat(src.dir, src.name, Vec::new())?;
            files.make_link(OsStr::from_bytes(to.to_bytes()), &entry, ctx.cancel)?;
        }
        FileType::Directory => {
            let from = open_checked(src, &st, shown)?;
            files.make_dir(&entry, st.st_mode | 0o700, ctx.cancel)?;
            let outer = std::mem::replace(&mut ctx.staged, true);
            let filled = up_children(ctx, yard, &from, &entry, shown);
            ctx.staged = outer;
            filled?;
            // Not worth failing for. Some servers do not let it be set.
            let _ = files.set_time(&entry, like.mtime, ctx.cancel);
        }
        _ => {
            let (from, now) = open_same(src.dir, src.name, &st, shown)?;
            ctx.starts(like.size);
            let timed = files.send(&entry, &like, ctx.cancel, |at, buf| {
                ctx.check()?;
                give(&from, at, buf, shown)?;
                ctx.moved(buf.len());
                Ok(())
            })?;
            let after = rfs::fstat(&from)?;
            let looks = |s: &Stat| (s.st_size, s.st_mtime, s.st_mtime_nsec);
            if looks(&after) != looks(&now) || looks(&now) != looks(&st) {
                return Err(changed(shown));
            }
            if !timed {
                let what = remote::shown(shown);
                ctx.warnings
                    .push(format!("{what}: the server did not keep its time"));
            }
        }
    }
    if staged {
        return Ok(Some(src.name.to_owned()));
    }
    let (mut name, mut k) = (src.name.to_owned(), 1);
    loop {
        ctx.check()?;
        let to = into.join(&name);
        if files.rename(&entry, &to, ctx.cancel)? {
            return Ok(Some(name));
        }
        match ctx.policy {
            Policy::Skip => {
                ctx.skipped += 1;
                return Ok(None);
            }
            Policy::KeepBoth | Policy::Merge => {
                name = keep_name(src.name, k);
                k += 1;
            }
            Policy::Replace if folder => {
                return Err(msg(
                    "a folder on a server is not replaced, because it could not be brought back",
                ));
            }
            Policy::Replace => {
                files.replace(&entry, &to, ctx.cancel)?;
                return Ok(Some(name));
            }
        }
    }
}

/// `up` for the item itself. A move then removes the original by the rules for local files.
fn send(
    ctx: &mut Ctx,
    yard: &mut Yard,
    src: At,
    into: &Path,
    shown: &Path,
) -> io::Result<Option<OsString>> {
    if !ctx.moving {
        return up(ctx, yard, src, into, shown);
    }
    may_remove_from(src.dir)?;
    let before = tree_sig(src.dir, src.name)?;
    yard.open(ctx.cancel)?;
    if yard.stage.file_name().is_some_and(|n| present(src.dir, n)) {
        return Err(same_place());
    }
    let placed = up(ctx, yard, src, into, shown)?;
    if placed.is_some() {
        take_away(ctx, src, &before, shown)?;
    }
    Ok(placed)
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
    from: &OwnedFd,
    into: &Path,
    shown: &Path,
) -> io::Result<()> {
    for (n, _) in names_in(from)? {
        not_ours(&n, yard.stage.file_name())?;
        let src = At {
            dir: from,
            name: &n,
        };
        up(ctx, yard, src, into, &shown.join(&n))?;
    }
    Ok(())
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
fn not_the_top(there: &Path) -> io::Result<()> {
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
                _ => files.send(p, &empty, &never, |_, _| Ok(())).map(drop),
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
        match (is_far(src), is_far(dst_dir)) {
            (true, true) => Err(msg(format!("a {kind} between servers isn't built yet"))),
            (true, false) => self.download(kind, src, dst_dir, policy, cancel),
            _ => self.upload(kind, src, dst_dir, policy, cancel),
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
        let id = self.begin(kind, src, &target, dst_dir)?;
        let mut ctx = self.ctx(id, &dst_fd, policy, cancel)?;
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
        let (src_dir, name) = open_parent(src)?;
        lstat(&src_dir, &name)?;
        let target = dst_dir.join(&name);
        let stage = format!("{STAGE}{}", random_hex()?);
        let id = self.begin(kind, src, &target, &dst_dir.join(&stage))?;
        // Its folder is never used: nothing is staged on this side.
        let mut ctx = self.ctx(id, &src_dir, policy, cancel)?;
        let mut yard = Yard {
            files: &files,
            stage: into.join(&stage),
            made: false,
        };
        let from = At {
            dir: &src_dir,
            name: &name,
        };
        ctx.moving = kind == "move";
        let r = send(&mut ctx, &mut yard, from, &into, &target);
        let clean = !yard.made || remove_stage(&dst_dir.join(&stage));
        let mut warnings = ctx.warnings;
        match r {
            Ok(placed) => {
                if !clean {
                    warnings.push(format!(
                        "The folder {stage} could not be removed from the server"
                    ));
                }
                let dest = placed.map(|n| dst_dir.join(n));
                self.finish(id, dest.as_deref().unwrap_or(&target), None, None)?;
                if dest.is_none() {
                    self.state(id, "skipped");
                }
                Ok(Report { dest, warnings })
            }
            Err(e) => {
                self.state(id, if clean { "failed" } else { "litter" });
                Err(e)
            }
        }
    }
}
