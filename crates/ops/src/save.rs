//! Saving a text that was changed here. The new one is written completely beside the old, then
//! the two change places in one step, so the file is never missing and never half. If it is not
//! what was read any more, nothing is saved. The old one goes to the trash, for undo.
use super::*;

/// Can a changed copy take the place of this file without anything being lost but the old text?
pub fn may_edit(file: &File) -> io::Result<()> {
    allowed(&rfs::fstat(file)?)
}

fn allowed(st: &Stat) -> io::Result<()> {
    Err(msg(if kind(st) != FileType::RegularFile {
        "it is not an ordinary file"
    } else if st.st_mode & 0o200 == 0 {
        "it is read-only"
    } else if st.st_uid != ctx_uid() {
        "it belongs to another user, and a changed copy would be yours"
    } else if st.st_nlink > 1 {
        "it has a second name on this drive, which would keep the old text"
    } else {
        return Ok(());
    }))
}

fn changed() -> io::Error {
    // The kind tells the window to offer reading it again.
    let why = "another program has changed it since it was opened";
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// What differs when somebody has written to it or put another in its place.
fn version(st: &Stat) -> (Ino, i64, i64, i64) {
    (ino(st), st.st_mtime, st.st_mtime_nsec as i64, st.st_size)
}

impl Ops {
    /// Puts `new` into the file, if it still has `old` in it. An error of the kind `InvalidData`
    /// says that it has not. `file` may not be a link.
    pub fn save(&mut self, file: &Path, old: &[u8], new: &[u8]) -> io::Result<Report> {
        if far::is_far(file) {
            return Err(msg("files of a server are saved in another way"));
        }
        let (dir, name) = open_parent(file)?;
        let folder = file.parent().unwrap_or(Path::new("."));
        let id = self.begin("edit", file, file, folder)?;
        let never = AtomicBool::new(false);
        let mut ctx = self.ctx(id, &dir, Policy::Replace, &never)?;
        let r = swap(
            &mut ctx,
            At {
                dir: &dir,
                name: &name,
            },
            file,
            old,
            new,
        );
        self.conclude(ctx, r.map(|()| Some(name)), folder, file)
    }
}

fn swap(ctx: &mut Ctx, at: At, shown: &Path, old: &[u8], new: &[u8]) -> io::Result<()> {
    let At { dir, name } = at;
    let st = lstat(dir, name)?;
    allowed(&st)?;
    // An error that is not the system's own: another file is there since a moment ago.
    let same = open_same(dir, name, &st, shown);
    let (from, before) = same.map_err(|e| match e.raw_os_error() {
        None => changed(),
        Some(_) => e,
    })?;
    let mut now = vec![];
    (&from).take(old.len() as u64 + 1).read_to_end(&mut now)?;
    if now != old {
        return Err(changed());
    }
    let (stage, _) = ctx.stage_file()?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
    // Under its own name, because it goes to the trash from there.
    let to = rfs::openat(
        &stage,
        name,
        flags | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?;
    let mut to = File::from(to);
    to.write_all(new)?;
    if rfs::fstat(&to)?.st_gid != before.st_gid {
        rfs::fchown(
            &to,
            None,
            Some(rustix::process::Gid::from_raw(before.st_gid)),
        )?;
    }
    copy_xattrs(&from, &to, shown, &mut ctx.warnings);
    rfs::fchmod(&to, Mode::from_raw_mode(before.st_mode & 0o777))?;
    to.sync_all()?;
    let mine = version(&rfs::fstat(&to)?);

    let exchange = || rfs::renameat_with(&stage, name, dir, name, rfs::RenameFlags::EXCHANGE);
    match exchange() {
        Ok(()) => {}
        // Some drives can't. There it is missing for a moment.
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
            if version(&lstat(dir, name)?) != version(&before) {
                return Err(changed());
            }
            let r = settle(ctx, At { dir: &stage, name }, at, shown, 0);
            if let (Err(_), Some(old)) = (&r, ctx.replaced.take_if(|_| r.is_err())) {
                trash::restore(&old, dir, name)?;
            }
            return r.map(drop);
        }
        Err(e) => return Err(e.into()),
    }
    // Somebody may have been faster in the last moment. Then theirs goes back.
    let mut theirs = version(&lstat(&stage, name)?);
    if theirs != version(&before) {
        // And if they are faster again, the newest of theirs has to end up in the folder.
        let mut old = mine;
        loop {
            exchange()?;
            let out = version(&lstat(&stage, name)?);
            if out == old {
                return Err(changed());
            }
            old = std::mem::replace(&mut theirs, out);
        }
    }
    sync(dir);
    match trash::trash_at(ctx.cfg, &stage, name, &std::path::absolute(shown)?) {
        Ok(old) => ctx.replaced = Some(old),
        Err(e) => {
            ctx.undoable = false;
            ctx.warnings
                .push(format!("The old text was not kept: {}", why(&e)));
        }
    }
    Ok(())
}
