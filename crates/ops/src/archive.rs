//! Unpacking archives into a new folder, and packing files into a new ZIP or TAR file.
//!
//! The worker unpacks in its sandbox and sends one piece after the other. Its names, sizes and
//! order are believed as little as the archive itself. All is written into staging first, so a
//! folder appears whole or not at all, and only below a folder that is held open: no `..`, no
//! link and nothing that changes meanwhile leads out of it.
use crate::{
    io_err, kind, kind_is_dir, lstat, msg, names_in, open_dir_at, open_dir_path, open_parent,
    open_same, settle, valid_name, At, Ctx, Ops, Policy, Report, DIR,
};
use rustix::{
    fd::OwnedFd,
    fs::{self as rfs, AtFlags, FileType, Mode, OFlags, ResolveFlags, Timespec, Timestamps},
    io::Errno,
};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufWriter, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use worker::{
    archive::{stem, Piece, Time, Wanted},
    Trouble,
};

/// Unpacking stops when it goes beyond one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Files and folders.
    pub entries: u64,
    pub bytes: u64,
    /// How many times larger than the archive. Below `SMALL` it does not matter.
    pub ratio: u64,
}
impl Default for Limits {
    fn default() -> Limits {
        Limits {
            entries: 100_000,
            bytes: 10_000_000_000,
            ratio: 100,
        }
    }
}
const SMALL: u64 = 100_000_000;
/// Things left out that are named. The others are counted.
const MOST_NAMED: usize = 200;
const BELOW: ResolveFlags = ResolveFlags::BENEATH.union(ResolveFlags::NO_SYMLINKS);

/// What the queue keeps for a job: the limits, then the wanted names.
pub(crate) fn write_how(l: &Limits, wanted: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let first = format!("{} {} {}", l.entries, l.bytes, l.ratio);
    let mut all = vec![first.into_bytes()];
    all.extend_from_slice(wanted);
    all
}
pub(crate) fn read_how(how: &[Vec<u8>]) -> io::Result<(Limits, Wanted)> {
    let numbers = how.first().and_then(|f| str::from_utf8(f).ok());
    let numbers: Option<Vec<u64>> =
        numbers.and_then(|n| n.split(' ').map(|n| n.parse().ok()).collect());
    let Some([entries, bytes, ratio]) = numbers.as_deref() else {
        return Err(msg("the queue entry is damaged"));
    };
    let limits = Limits {
        entries: *entries,
        bytes: *bytes,
        ratio: *ratio,
    };
    Ok((limits, Wanted::new(how[1..].iter().cloned())))
}

/// The parts of a name in an archive, or what is wrong with it.
fn parts(name: &[u8]) -> Result<Vec<&[u8]>, &'static str> {
    if name.starts_with(b"/") {
        return Err("has a path from the root of the drive");
    }
    if name.contains(&0) {
        return Err("has a name that is not valid");
    }
    let parts = name.split(|b| *b == b'/');
    let parts: Vec<_> = parts.filter(|p| !matches!(*p, b"" | b".")).collect();
    if parts.contains(&&b".."[..]) {
        return Err("would leave the folder");
    }
    Ok(parts)
}

/// Is it the fault of this one name, so that the others can go on?
fn of_the_name(e: &io::Error) -> Option<&'static str> {
    Some(match Errno::from_io_error(e)? {
        Errno::EXIST => "is there twice, only the first was kept",
        Errno::NOTDIR | Errno::ISDIR => "is both a file and a folder",
        Errno::INVAL | Errno::ILSEQ | Errno::NAMETOOLONG => "has a name this drive can't store",
        Errno::LOOP | Errno::XDEV => "would leave the folder",
        _ => return None,
    })
}

struct Writing {
    file: File,
    name: Vec<u8>,
    time: Time,
}

struct Unpacking<'a> {
    root: OwnedFd,
    limits: Limits,
    wanted: &'a Wanted,
    /// Bytes the archive has.
    packed: u64,
    /// Bytes that may be written before the drive is too full.
    room: u64,
    /// The folder of the last file: often also that of the next.
    last: Option<(Vec<u8>, OwnedFd)>,
    open: Option<Writing>,
    /// What comes now belongs to a file that is left out.
    skipping: bool,
    entries: u64,
    bytes: u64,
    /// Files and folders that are there now.
    made: u64,
    left: Vec<String>,
    more_left: u64,
}

impl Unpacking<'_> {
    fn leave(&mut self, name: &[u8], why: &str) {
        if self.left.len() < MOST_NAMED {
            let name = String::from_utf8_lossy(name);
            self.left.push(format!("“{}” {why}", name.escape_debug()));
        } else {
            self.more_left += 1;
        }
    }

    fn count(&mut self) -> io::Result<()> {
        self.entries += 1;
        if self.entries > self.limits.entries {
            return Err(io_err(format!(
                "it has more than {} files and folders. To allow more, choose what to extract",
                self.limits.entries
            )));
        }
        Ok(())
    }

    /// The folder with these parts, made if it is not there.
    fn folder(&mut self, parts: &[&[u8]]) -> io::Result<OwnedFd> {
        let path = parts.join(&b'/');
        if let Some((last, fd)) = &self.last {
            if *last == path {
                return fd.try_clone();
            }
        }
        let Some((name, above)) = parts.split_last() else {
            return self.root.try_clone();
        };
        let look = |root: &OwnedFd| {
            let path = OsStr::from_bytes(&path);
            rfs::openat2(root, path, DIR | OFlags::NOFOLLOW, Mode::empty(), BELOW)
        };
        let there = look(&self.root);
        let fd = match there {
            Err(Errno::NOENT) => {
                // It has no line of its own in the archive, but takes room on the drive.
                self.count()?;
                let above = self.folder(above)?;
                self.make(&above, name, 0o777)?;
                look(&self.root)?
            }
            r => r?,
        };
        self.last = Some((path, fd.try_clone()?));
        Ok(fd)
    }

    fn make(&mut self, above: &OwnedFd, name: &[u8], mode: u32) -> io::Result<()> {
        // The owner has to be able to fill it.
        let mode = Mode::from_raw_mode(mode & 0o777 | 0o700);
        match rfs::mkdirat(above, OsStr::from_bytes(name), mode) {
            Ok(()) => self.made += 1,
            Err(Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    /// Opens the new file, or says why it is left out.
    fn start(&mut self, name: &[u8], mode: Option<u32>) -> io::Result<File> {
        let all = parts(name).map_err(msg)?;
        let Some((last, above)) = all.split_last() else {
            return Err(msg("has no name"));
        };
        let above = self.folder(above)?;
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
        // Never setuid, setgid or sticky.
        let mode = Mode::from_raw_mode(mode.unwrap_or(0o666) & 0o777 | 0o400);
        let last = OsStr::from_bytes(last);
        let flags = flags | OFlags::CLOEXEC;
        Ok(rfs::openat2(&above, last, flags, mode, BELOW)?.into())
    }

    /// Errors end it all. What is wrong with one file is written down.
    fn piece(&mut self, p: Piece) -> io::Result<()> {
        match p {
            Piece::Folder { name, .. } | Piece::File { name, .. } if !self.wanted.has(name) => {
                self.skipping = matches!(p, Piece::File { .. });
            }
            Piece::Folder { name, mode } => {
                self.count()?;
                let made = parts(name).map_err(msg).and_then(|all| {
                    let Some((last, above)) = all.split_last() else {
                        return Ok(()); // "./"
                    };
                    let fd = self.folder(above)?;
                    self.make(&fd, last, mode.unwrap_or(0o777))?;
                    // Is it a folder?
                    self.folder(&all).map(drop)
                });
                self.or_leave(name, made)?;
            }
            Piece::File { name, mode, time } => {
                self.count()?;
                let file = self.start(name, mode);
                self.skipping = true;
                if let Some(file) = self.or_leave(name, file)? {
                    self.skipping = false;
                    let name = name.to_vec();
                    self.open = Some(Writing { file, name, time });
                }
            }
            Piece::Bytes(b) => {
                if self.skipping {
                    return Ok(());
                }
                self.bytes += b.len() as u64;
                self.check_size()?;
                let w = self.open.as_mut().ok_or_else(|| msg("nonsense"))?;
                w.file.write_all(b)?;
            }
            Piece::Whole => {
                self.skipping = false;
                if let Some(w) = self.open.take() {
                    self.made += 1;
                    // A drive that can't store this time has no less of the file.
                    if let Some(t) = seconds(w.time) {
                        let t = Timespec {
                            tv_sec: t,
                            tv_nsec: 0,
                        };
                        let both = Timestamps {
                            last_access: t,
                            last_modification: t,
                        };
                        let _ = rfs::futimens(&w.file, &both);
                    }
                }
            }
            Piece::Left { name, why } => {
                let skipped = std::mem::take(&mut self.skipping);
                // Not the half of a file. Its name was good, or it would not be open.
                if let Some(w) = self.open.take() {
                    drop(w.file);
                    let all = parts(&w.name).map_err(msg)?;
                    if let Some((last, above)) = all.split_last() {
                        let above = self.folder(above)?;
                        rfs::unlinkat(&above, OsStr::from_bytes(last), AtFlags::empty())?;
                    }
                    self.leave(&w.name, why.text());
                } else if !skipped && self.wanted.has(name) {
                    self.count()?;
                    self.leave(name, why.text());
                }
            }
            Piece::Broken(why) => {
                // `why` is made to be read after the name of the archive.
                self.left
                    .push(format!("The archive {}", why.escape_debug()));
            }
            Piece::At(_) => {}
        }
        Ok(())
    }

    fn or_leave<T>(&mut self, name: &[u8], r: io::Result<T>) -> io::Result<Option<T>> {
        let e = match r {
            Ok(t) => return Ok(Some(t)),
            Err(e) => e,
        };
        // Beyond a limit it does not go on with the next.
        if self.entries > self.limits.entries {
            return Err(e);
        }
        let own = e.raw_os_error().is_none().then(|| e.to_string());
        match of_the_name(&e).map(String::from).or(own) {
            Some(why) => self.leave(name, &why),
            None => return Err(e),
        }
        Ok(None)
    }

    fn check_size(&self) -> io::Result<()> {
        let gb = |n: u64| format!("{:.1} GB", n as f64 / 1e9);
        let why = if self.bytes > self.room {
            format!("it would fill the drive: {} may be used", gb(self.room))
        } else if self.bytes > self.limits.bytes {
            format!(
                "it unpacks to more than {}. To allow more, choose what to extract",
                gb(self.limits.bytes)
            )
        } else if self.bytes > SMALL && self.bytes / self.limits.ratio.max(1) > self.packed {
            format!(
                "it unpacks to more than {} times its size, as files do that are made to fill \
                 a drive. To allow more, choose what to extract",
                self.limits.ratio
            )
        } else {
            return Ok(());
        };
        Err(io_err(why))
    }
}

/// Seconds since 1970 in UTC.
fn seconds(t: Time) -> Option<i64> {
    match t {
        Time::Unknown => None,
        Time::Unix(t) => Some(t),
        Time::Wall(t) => {
            let wall = jiff::Timestamp::from_second(t).ok()?;
            let wall = jiff::tz::TimeZone::UTC.to_datetime(wall);
            let here = wall.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?;
            Some(here.timestamp().as_second())
        }
    }
}

impl Ops {
    /// Which program unpacks. Usually the one beside this one.
    pub fn set_worker(&mut self, worker: PathBuf) {
        self.worker = Some(worker);
    }

    /// Unpacks into a new folder in `dst` that is named after the archive.
    pub fn extract(
        &mut self,
        archive: &Path,
        dst: &Path,
        limits: Limits,
        wanted: &Wanted,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        let worker = self.worker.clone().or_else(worker::beside);
        let worker = worker.ok_or_else(|| msg("a part of this program was not found"))?;
        let (above, name) = open_parent(archive)?;
        let (file, facts) = open_same(&above, &name, &lstat(&above, &name)?, archive)?;
        let folder = stem(name.as_bytes()).unwrap_or(name.as_bytes());
        let folder = OsStr::from_bytes(folder);
        let dst_fd = open_dir_path(dst)?;
        let target = dst.join(folder);
        let id = self.begin("extract", archive, &target, dst)?;
        let mut ctx = self.ctx(id, &dst_fd, Policy::KeepBoth, cancel)?;
        let r = unpack(
            &mut ctx,
            &worker,
            (file, facts.st_size as u64),
            (&dst_fd, folder, &target),
            limits,
            wanted,
        );
        self.conclude(ctx, r, dst, &target)
    }

    /// Packs these items of a folder into a new file in the same folder. Its name says how:
    /// ".tar" or ZIP.
    pub fn compress(
        &mut self,
        dir: &Path,
        names: &[OsString],
        archive: &OsStr,
        cancel: &AtomicBool,
    ) -> io::Result<Report> {
        valid_name(archive)?;
        let dir_fd = open_dir_path(dir)?;
        let target = dir.join(archive);
        let first = names.first().ok_or_else(|| msg("nothing was chosen"))?;
        let id = self.begin("compress", &dir.join(first), &target, dir)?;
        let mut ctx = self.ctx(id, &dir_fd, Policy::KeepBoth, cancel)?;
        let r = pack(&mut ctx, &dir_fd, names, archive, &target);
        self.conclude(ctx, r, dir, &target)
    }
}

fn unpack(
    ctx: &mut Ctx,
    worker: &Path,
    (file, packed): (File, u64),
    (dst, folder, shown): (&OwnedFd, &OsStr, &Path),
    limits: Limits,
    wanted: &Wanted,
) -> io::Result<Option<OsString>> {
    let (stage, entry) = ctx.stage_file()?;
    rfs::mkdirat(&stage, &entry, Mode::from_raw_mode(0o777))?;
    let root = open_dir_at(&stage, &entry)?;
    let space = rfs::fstatvfs(&root)?;
    let mut u = Unpacking {
        root,
        limits,
        wanted,
        packed,
        room: (space.f_bavail.saturating_mul(space.f_frsize) / 10).saturating_mul(9),
        last: None,
        open: None,
        skipping: false,
        entries: 0,
        bytes: 0,
        made: 0,
        left: vec![],
        more_left: 0,
    };
    ctx.starts(packed);
    let mut failed = None;
    let stop = || ctx.cancel.load(Ordering::Relaxed);
    let r = worker::archive::unpack(worker, file, wanted, &stop, &mut |p| {
        if let Piece::At(n) = p {
            ctx.bytes.moved.store(n.min(packed), Ordering::Relaxed);
        }
        let r = ctx.check().and_then(|()| u.piece(p));
        r.map_err(|e| failed = Some(e)).is_ok()
    });
    ctx.check()?;
    if let Some(e) = failed {
        return Err(e);
    }
    r.map_err(|t| match t {
        Trouble::NoSandbox(why) => io_err(format!(
            "nothing was unpacked, because the safety sandbox isn't working: {why}"
        )),
        t => io_err(format!("the archive {t}")),
    })?;
    let Unpacking {
        root,
        made,
        mut left,
        more_left,
        ..
    } = u;
    if made == 0 {
        return Err(io_err(match left.first() {
            Some(why) if left.len() == 1 => why.clone(),
            Some(why) => format!("nothing could be extracted: {why}, and others"),
            None if wanted.is_all() => "the archive is empty".into(),
            None => "what was chosen is not in the archive any more".into(),
        }));
    }
    if more_left > 0 {
        left.push(format!("{more_left} more were left out"));
    }
    ctx.warnings.append(&mut left);
    // All at once: for each file alone it would take much longer.
    rfs::syncfs(&root)?;
    // "photos.zip" with everything in a folder "photos" would become "photos/photos".
    let inside = names_in(&root)?;
    let from = match inside.as_slice() {
        [(name, kind)] if name == folder && *kind == FileType::Directory => At { dir: &root, name },
        _ => At {
            dir: &stage,
            name: &entry,
        },
    };
    let to = At {
        dir: dst,
        name: folder,
    };
    settle(ctx, from, to, shown, 0)
}

// ---- packing ----------------------------------------------------------------

enum Pack {
    Zip(Box<zip::ZipWriter<BufWriter<File>>>),
    Tar(Box<tar::Builder<BufWriter<File>>>),
}

/// The bytes of a file, never more than there were at first.
struct Source<'a, 'b> {
    file: io::Take<File>,
    ctx: &'a Ctx<'b>,
    read: u64,
}
impl Read for Source<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.ctx.check()?;
        let n = self.file.read(buf)?;
        self.read += n as u64;
        self.ctx.moved(n);
        Ok(n)
    }
}

fn zip_err(e: zip::result::ZipError) -> io::Error {
    match e {
        zip::result::ZipError::Io(e) => e,
        e => io_err(e.to_string()),
    }
}

/// Text, or a word on what else to do.
fn as_text(name: &[u8]) -> io::Result<&str> {
    str::from_utf8(name).map_err(|_| {
        let name = String::from_utf8_lossy(name);
        io_err(format!(
            "“{}” has a name or leads to one that a ZIP file can't keep. Choose TAR",
            name.escape_debug()
        ))
    })
}

fn pack(
    ctx: &mut Ctx,
    dir: &OwnedFd,
    names: &[OsString],
    archive: &OsStr,
    shown: &Path,
) -> io::Result<Option<OsString>> {
    let mut size = 0;
    for n in names {
        valid_name(n)?;
        size += size_of(ctx, dir, n)?;
    }
    ctx.starts(size);
    let (stage, entry) = ctx.stage_file()?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
    let flags = flags | OFlags::CLOEXEC;
    let file: File = rfs::openat(&stage, &entry, flags, Mode::from_raw_mode(0o666))?.into();
    let file = BufWriter::with_capacity(256 << 10, file);
    let mut pack = match archive.as_bytes().to_ascii_lowercase().ends_with(b".tar") {
        true => Pack::Tar(Box::new(tar::Builder::new(file))),
        false => Pack::Zip(Box::new(zip::ZipWriter::new(file))),
    };
    for n in names {
        add(ctx, &mut pack, dir, n, n.as_bytes())?;
    }
    let file = match pack {
        Pack::Zip(z) => z.finish().map_err(zip_err)?,
        Pack::Tar(t) => t.into_inner()?,
    };
    file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    let from = At {
        dir: &stage,
        name: &entry,
    };
    let to = At { dir, name: archive };
    settle(ctx, from, to, shown, 0)
}

/// Only for how far it is.
fn size_of(ctx: &Ctx, dir: &OwnedFd, name: &OsStr) -> io::Result<u64> {
    ctx.check()?;
    let st = lstat(dir, name)?;
    if !kind_is_dir(&st) {
        return Ok(match kind(&st) {
            FileType::RegularFile => st.st_size as u64,
            _ => 0,
        });
    }
    let fd = open_dir_at(dir, name)?;
    let all = names_in(&fd)?;
    all.iter().map(|(n, _)| size_of(ctx, &fd, n)).sum()
}

fn add(ctx: &mut Ctx, pack: &mut Pack, dir: &OwnedFd, name: &OsStr, path: &[u8]) -> io::Result<()> {
    ctx.check()?;
    let st = lstat(dir, name)?;
    let mode = st.st_mode & 0o777;
    let time = jiff::Timestamp::from_second(st.st_mtime)
        .ok()
        .map(|t| jiff::tz::TimeZone::system().to_datetime(t))
        .and_then(|t| {
            let [mo, d, h, mi, s] = [t.month(), t.day(), t.hour(), t.minute(), t.second()]
                .map(|n| u8::try_from(n).unwrap_or(0));
            zip::DateTime::from_date_and_time(u16::try_from(t.year()).ok()?, mo, d, h, mi, s).ok()
        });
    let how = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(time.unwrap_or_default())
        .unix_permissions(mode)
        // Some way below 4 GB: what can't be packed becomes a little larger.
        .large_file(st.st_size > 4_000_000_000);
    let mut header = tar::Header::new_gnu();
    header.set_mode(mode);
    header.set_mtime(u64::try_from(st.st_mtime).unwrap_or(0));
    header.set_size(0);
    let as_path = Path::new(OsStr::from_bytes(path));
    match kind(&st) {
        FileType::Directory => {
            let fd = open_dir_at(dir, name)?;
            match pack {
                Pack::Zip(z) => z.add_directory(as_text(path)?, how).map_err(zip_err)?,
                Pack::Tar(t) => {
                    header.set_entry_type(tar::EntryType::Directory);
                    let path = [path, b"/"].concat();
                    t.append_data(&mut header, OsStr::from_bytes(&path), io::empty())?;
                }
            }
            let mut all = names_in(&fd)?;
            all.sort_by(|a, b| a.0.cmp(&b.0));
            for (n, _) in all {
                let path = [path, b"/", n.as_bytes()].concat();
                add(ctx, pack, &fd, &n, &path)?;
            }
        }
        FileType::Symlink => {
            // As a link: where it leads can be anywhere.
            let to = rfs::readlinkat(dir, name, Vec::new())?.into_bytes();
            match pack {
                Pack::Zip(z) => {
                    let to = as_text(&to)?;
                    z.add_symlink(as_text(path)?, to, how).map_err(zip_err)?;
                }
                Pack::Tar(t) => {
                    header.set_entry_type(tar::EntryType::Symlink);
                    let to = OsString::from_vec(to);
                    t.append_link(&mut header, as_path, to)?;
                }
            }
        }
        FileType::RegularFile => {
            let (file, now) = open_same(dir, name, &st, as_path)?;
            let size = now.st_size as u64;
            let mut from = Source {
                file: file.try_clone()?.take(size),
                ctx,
                read: 0,
            };
            match pack {
                Pack::Zip(z) => {
                    z.start_file(as_text(path)?, how).map_err(zip_err)?;
                    io::copy(&mut from, z)?;
                }
                Pack::Tar(t) => {
                    header.set_entry_type(tar::EntryType::Regular);
                    header.set_size(size);
                    t.append_data(&mut header, as_path, &mut from)?;
                }
            }
            let after = rfs::fstat(&file)?;
            let same = (after.st_mtime, after.st_mtime_nsec) == (now.st_mtime, now.st_mtime_nsec);
            if from.read != size || !same {
                let what = remote::shown(as_path);
                return Err(io_err(format!("{what} changed while it was read")));
            }
        }
        _ => {
            ctx.warnings.push(format!(
                "“{}” is not a file, a folder or a link, and was left out",
                String::from_utf8_lossy(path).escape_debug()
            ));
        }
    }
    Ok(())
}
