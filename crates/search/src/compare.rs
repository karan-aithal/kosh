//! Compares two folders with everything in them, and changes nothing. What could not be looked
//! at is said to be unreadable and never the same, so that nothing is built on a guess.
use crate::{
    copies::{readers, Going},
    drive, is_system,
};
use rustix::{
    fs::{
        fstat, openat, readlinkat, statat, statfs, AtFlags, Dir, FileType, Mode, OFlags, Stat, CWD,
    },
    io::Errno,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Mutex,
    },
};

/// So many differences and files are kept. Reaching it is reported.
const MOST: usize = 1_000_000;
const NOT_YET: &str = "it was not compared";
const MOVED: &str = "it changed while it was compared";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Same,
    Changed,
    OnlyLeft,
    OnlyRight,
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    Link,
    /// A pipe, a socket or a device.
    Special,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub kind: Kind,
    /// Of a folder with everything in it. Not what is allocated, but how long the files are.
    pub size: u64,
    pub mtime: i64,
    /// In a folder, at any depth.
    pub items: u64,
    /// The latest change, in a folder at any depth, in billionths of a second.
    pub latest: i128,
}

impl Side {
    /// How it looks, the way `ops` writes it, to notice later that it changed.
    pub fn sign(&self) -> String {
        let kind = match self.kind {
            Kind::File => 'f',
            Kind::Folder => 'd',
            Kind::Link => 'l',
            Kind::Special => 's',
        };
        format!("{kind}{}:{}:{}", self.size, self.items, self.latest)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Below both folders.
    pub path: PathBuf,
    pub state: State,
    pub left: Option<Side>,
    pub right: Option<Side>,
    /// What is different, or why it could not be compared. Empty if there is nothing to say.
    pub why: String,
}

/// Folders on both sides are not listed, only what is in them. A folder on one side is one entry.
#[derive(Default, Debug)]
pub struct Compared {
    /// Without links in them.
    pub roots: [PathBuf; 2],
    /// Files and folders on each side, at any depth.
    pub items: [u64; 2],
    pub entries: Vec<Entry>,
    /// Files and folders that were seen, those on both sides once.
    pub looked: u64,
    /// Cancelled.
    pub stopped: bool,
    /// There were more than `MOST`.
    pub limited: bool,
    /// Times two seconds apart count as equal, because one side is a FAT drive.
    pub loose: bool,
}

impl Compared {
    /// Not everything was compared.
    pub fn partial(&self) -> bool {
        let bad = |e: &Entry| e.state == State::Unreadable;
        self.stopped || self.limited || self.entries.iter().any(bad)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Copy,
    /// What is there goes to the trash.
    Replace,
    Remove,
}

/// What a one-way sync would do, and what it would leave alone.
#[derive(Default, Debug)]
pub struct Plan {
    /// The numbers of entries. What is removed comes last.
    pub steps: Vec<(u32, Step)>,
    /// Bytes to copy.
    pub size: u64,
    /// Items that would be gone from the side that is changed, those in folders too.
    pub gone: u64,
    /// Left as they are: newer files there, what only that side has, pipes and devices, and what
    /// belongs to this program.
    pub newer: usize,
    pub extra: usize,
    pub special: usize,
    pub own: usize,
    /// Why it must not be done.
    pub stop: Option<String>,
}

/// So much of a folder may go in one sync, in percent.
const MOST_GONE: u64 = 30;

#[derive(Clone, Copy, Debug)]
pub struct How<'a> {
    /// Which side is made like the other: 0 is the left one.
    pub to: usize,
    /// Also remove what the other side does not have.
    pub mirror: bool,
    /// Also replace files that are newer there.
    pub newer: bool,
    /// Folders of this program, which no sync may change.
    pub own: &'a [PathBuf],
}

impl Compared {
    /// Changes nothing. The list is all that would be done.
    pub fn plan(&self, how: &How) -> Plan {
        let mut out = Plan::default();
        let root = &self.roots[how.to];
        // Below the folder, so that not every path has to be put together.
        let below = |o: &PathBuf| o.strip_prefix(root).ok().map(Path::to_owned);
        let own: Vec<_> = how.own.iter().filter_map(below).collect();
        let apart = if self.loose { 2 } else { 0 };
        for (i, e) in self.entries.iter().enumerate() {
            let (from, to) = match how.to {
                0 => (&e.right, &e.left),
                _ => (&e.left, &e.right),
            };
            let folder = |s: &Side| s.kind == Kind::Folder;
            let step = match (from, to) {
                _ if e.state == State::Same || e.state == State::Unreadable => continue,
                (Some(f), _) if f.kind == Kind::Special => {
                    out.special += 1;
                    continue;
                }
                (Some(_), None) => Step::Copy,
                // What is in the folder would be gone.
                (Some(_), Some(t)) if folder(t) && !how.mirror => {
                    out.extra += 1;
                    continue;
                }
                (Some(f), Some(t))
                    if !how.newer
                        && !folder(f)
                        && !folder(t)
                        && t.mtime > f.mtime.saturating_add(apart) =>
                {
                    out.newer += 1;
                    continue;
                }
                (Some(_), Some(_)) => Step::Replace,
                (None, Some(_)) if how.mirror => Step::Remove,
                (None, _) => {
                    out.extra += 1;
                    continue;
                }
            };
            if own
                .iter()
                .any(|o| e.path.starts_with(o) || o.starts_with(&e.path))
            {
                out.own += 1;
                continue;
            }
            if let Some(f) = from {
                out.size += f.size;
            }
            if let Some(t) = to.as_ref().filter(|t| step == Step::Remove || folder(t)) {
                out.gone += t.items + 1;
            }
            out.steps.push((i as u32, step));
        }
        out.steps.sort_by_key(|s| s.1 == Step::Remove);
        let all = self.items[how.to];
        if self.partial() {
            let why = "Not everything could be compared, so nothing is changed";
            out.stop = Some(why.into());
        } else if how.own.iter().any(|o| root.starts_with(o)) {
            out.stop = Some("This folder belongs to this program or to the trash".into());
        } else if out.gone * 100 > all * MOST_GONE {
            out.stop = Some(format!(
                "{} of {all} items would go, more than {MOST_GONE} percent. \
                 Is this the right folder?",
                out.gone
            ));
        }
        out
    }
}

struct Item {
    side: Side,
    /// Which special file it is.
    exact: (FileType, u64),
}

type Listed = BTreeMap<Vec<u8>, Result<Item, String>>;

fn why(e: Errno) -> String {
    match e {
        Errno::ACCESS | Errno::PERM => "you don't have permission to open it".into(),
        Errno::NOENT | Errno::LOOP | Errno::NOTDIR => MOVED.into(),
        e => format!("could not be read: {}", io::Error::from(e)),
    }
}

/// Unfinished work of this program, and what belongs to a drive and not to its owner.
fn left_out(name: &[u8], top: bool) -> bool {
    name.starts_with(b".fm-tmp-")
        || name.starts_with(b".fm-rename-")
        || name == b".Trash"
        || name.starts_with(b".Trash-")
        || top && name == b"lost+found"
}

/// Everything in one folder, or why that can't be said. `all`: nothing is left out.
fn list(path: &Path, top: bool, all: bool, dev: u64, stop: &AtomicBool) -> Result<Listed, Errno> {
    let mut flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    // A folder that was swapped for a link is not followed.
    flags.set(OFlags::NOFOLLOW, !top);
    let fd = openat(CWD, path, flags, Mode::empty())?;
    let mut out = Listed::new();
    for e in Dir::read_from(&fd)? {
        if stop.load(Relaxed) {
            break;
        }
        let e = e?;
        let name = e.file_name().to_bytes();
        if name == b"." || name == b".." || !all && left_out(name, top) {
            continue;
        }
        // Drives that are mounted on demand stay asleep.
        let item = match statat(&fd, name, AtFlags::SYMLINK_NOFOLLOW | AtFlags::NO_AUTOMOUNT) {
            Ok(s) => item(&s, dev),
            Err(Errno::NOENT) => continue,
            Err(e) => Err(why(e)),
        };
        out.insert(name.to_vec(), item);
    }
    Ok(out)
}

fn item(s: &Stat, dev: u64) -> Result<Item, String> {
    let exact = FileType::from_raw_mode(s.st_mode);
    let kind = match exact {
        FileType::RegularFile => Kind::File,
        FileType::Directory if s.st_dev != dev => return Err("it is another drive".into()),
        FileType::Directory => Kind::Folder,
        FileType::Symlink => Kind::Link,
        _ => Kind::Special,
    };
    let side = Side {
        kind,
        size: if kind == Kind::File {
            s.st_size as u64
        } else {
            0
        },
        mtime: s.st_mtime,
        items: 0,
        latest: i128::from(s.st_mtime) * 1_000_000_000 + i128::from(s.st_mtime_nsec),
    };
    Ok(Item {
        side,
        exact: (exact, s.st_rdev),
    })
}

fn word(k: Kind) -> &'static str {
    match k {
        Kind::File => "a file",
        Kind::Folder => "a folder",
        Kind::Link => "a link",
        Kind::Special => "a special file",
    }
}

struct Walk<'a> {
    roots: [&'a Path; 2],
    devs: [u64; 2],
    stop: &'a AtomicBool,
    going: &'a Going,
    most: usize,
    out: Compared,
}

const SIDES: [&str; 2] = ["left", "right"];

impl Walk<'_> {
    fn over(&mut self) -> bool {
        self.out.limited |= self.out.entries.len() >= self.most;
        self.out.limited || self.stop.load(Relaxed)
    }

    fn list(&self, i: usize, below: &Path, all: bool) -> Result<Listed, String> {
        let top = below.as_os_str().is_empty();
        let path = match top {
            true => self.roots[i].to_owned(),
            false => self.roots[i].join(below),
        };
        list(&path, top, all, self.devs[i], self.stop).map_err(why)
    }

    fn add(&mut self, path: PathBuf, state: State, sides: [Option<Side>; 2], why: String) {
        let [left, right] = sides;
        self.out.entries.push(Entry {
            path,
            state,
            left,
            right,
            why,
        });
    }

    fn bad(&mut self, i: usize, path: PathBuf, sides: [Option<Side>; 2], why: &str) {
        let why = format!("On the {}: {why}", SIDES[i]);
        self.add(path, State::Unreadable, sides, why);
    }

    /// How much is in a folder that only one side has. What can't be read in it is listed.
    fn count(&mut self, i: usize, folder: &Path, side: &mut Side) {
        let mut todo = vec![folder.to_owned()];
        while let Some(below) = todo.pop() {
            if self.over() {
                return;
            }
            let all = match self.list(i, &below, true) {
                Ok(all) => all,
                Err(why) => {
                    self.bad(i, below, [None, None], &why);
                    continue;
                }
            };
            for (name, item) in all {
                self.going.looked.fetch_add(1, Relaxed);
                side.items += 1;
                if let Ok(i) = &item {
                    side.latest = side.latest.max(i.side.latest);
                }
                let path = below.join(OsStr::from_bytes(&name));
                match item {
                    Ok(Item { side: s, .. }) if s.kind == Kind::Folder => todo.push(path),
                    Ok(Item { side: s, .. }) => side.size += s.size,
                    Err(why) => self.bad(i, path, [None, None], &why),
                }
            }
        }
    }

    fn links(&self, path: &Path) -> Result<bool, Errno> {
        let target = |i: usize| readlinkat(CWD, self.roots[i].join(path), vec![]);
        Ok(target(0)? == target(1)?)
    }

    /// Everything but the contents of files. Gives those that still have to be read.
    fn run(&mut self, contents: bool, apart: u64) -> Result<Vec<usize>, String> {
        let mut read = vec![];
        let mut todo = vec![PathBuf::new()];
        while let Some(below) = todo.pop() {
            if self.over() {
                break;
            }
            let lists = [0, 1].map(|i| self.list(i, &below, false));
            let [left, mut right] = match lists {
                [Ok(l), Ok(r)] => [l, r],
                [l, r] => {
                    let (i, why) = match (l, r) {
                        (Err(e), _) => (0, e),
                        (_, r) => (1, r.err().unwrap_or_default()),
                    };
                    if below.as_os_str().is_empty() {
                        return Err(format!("{}: {why}", self.roots[i].display()));
                    }
                    self.bad(i, below, [None, None], &why);
                    continue;
                }
            };
            let mut both: Vec<_> = left
                .into_iter()
                .map(|(name, l)| {
                    let r = right.remove(&name);
                    (name, Some(l), r)
                })
                .collect();
            both.extend(right.into_iter().map(|(name, r)| (name, None, Some(r))));
            for (name, l, r) in both {
                if self.over() {
                    break;
                }
                self.going.looked.fetch_add(1, Relaxed);
                let path = below.join(OsStr::from_bytes(&name));
                let (l, r) = match (l.transpose(), r.transpose()) {
                    (Ok(l), Ok(r)) => (l, r),
                    (l, r) => {
                        let (i, why) = match (&l, &r) {
                            (Err(e), _) => (0, e.clone()),
                            (_, Err(e)) => (1, e.clone()),
                            _ => continue,
                        };
                        let side = |x: Result<Option<Item>, String>| Some(x.ok()??.side);
                        self.bad(i, path, [side(l), side(r)], &why);
                        continue;
                    }
                };
                for (n, there) in self.out.items.iter_mut().zip([l.is_some(), r.is_some()]) {
                    *n += u64::from(there);
                }
                let exact = l.as_ref().map(|l| l.exact) == r.as_ref().map(|r| r.exact);
                let mut sides = [l.map(|l| l.side), r.map(|r| r.side)];
                let kinds = [0, 1].map(|i| sides[i].as_ref().map(|s| s.kind));
                if kinds == [Some(Kind::Folder); 2] {
                    todo.push(path);
                    continue;
                }
                for (i, s) in sides.iter_mut().enumerate() {
                    if let Some(s) = s.as_mut().filter(|s| s.kind == Kind::Folder) {
                        self.count(i, &path, s);
                        self.out.items[i] += s.items;
                    }
                }
                let (state, why) = match (&sides, kinds) {
                    ([Some(a), Some(b)], [Some(Kind::File), Some(Kind::File)]) => {
                        if a.size != b.size {
                            (State::Changed, "Another size".into())
                        } else if contents && a.size > 0 {
                            read.push(self.out.entries.len());
                            self.going.all.fetch_add(a.size, Relaxed);
                            (State::Unreadable, NOT_YET.into())
                        } else if !contents && a.mtime.abs_diff(b.mtime) > apart {
                            (State::Changed, "Another time".into())
                        } else {
                            (State::Same, String::new())
                        }
                    }
                    (_, [Some(Kind::Link), Some(Kind::Link)]) => match self.links(&path) {
                        Ok(true) => (State::Same, String::new()),
                        Ok(false) => (State::Changed, "Points elsewhere".into()),
                        Err(e) => (State::Unreadable, why(e)),
                    },
                    (_, [Some(a), Some(b)]) if a == b => match exact {
                        true => (State::Same, String::new()),
                        false => (State::Changed, "Another kind".into()),
                    },
                    (_, [Some(a), Some(b)]) => {
                        let why = format!("Left {}, right {}", word(a), word(b));
                        (State::Changed, why)
                    }
                    (_, [Some(_), None]) => (State::OnlyLeft, String::new()),
                    _ => (State::OnlyRight, String::new()),
                };
                self.add(path, state, sides, why);
            }
        }
        Ok(read)
    }
}

/// Whether two files of this length hold the same. `None` if cancelled.
fn same(
    paths: [PathBuf; 2],
    size: u64,
    stop: &AtomicBool,
    going: &Going,
) -> Result<Option<bool>, String> {
    let say = |i: usize| {
        move |e: io::Error| match e.kind() {
            io::ErrorKind::PermissionDenied => {
                format!("On the {}: you don't have permission to read it", SIDES[i])
            }
            io::ErrorKind::UnexpectedEof | io::ErrorKind::NotFound => MOVED.into(),
            _ => format!("On the {}: could not be read: {e}", SIDES[i]),
        }
    };
    // Not a link, and never waits for the other end of a pipe that took its place.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let open = |i: usize| {
        let f = openat(CWD, &paths[i], flags, Mode::empty()).map_err(|e| say(i)(e.into()))?;
        Ok::<_, String>(File::from(f))
    };
    let is = |i: usize, f: &File| {
        let s = fstat(f).map_err(|e| say(i)(e.into()))?;
        let file = FileType::from_raw_mode(s.st_mode) == FileType::RegularFile;
        let time = (s.st_mtime, s.st_mtime_nsec as i64);
        match file && s.st_size as u64 == size {
            true => Ok((s.st_dev, s.st_ino, time)),
            false => Err(MOVED.to_string()),
        }
    };
    let (mut a, mut b) = (open(0)?, open(1)?);
    let before = (is(0, &a)?, is(1, &b)?);
    let len = size.min(1 << 20) as usize;
    let (mut ba, mut bb) = (vec![0; len], vec![0; len]);
    let (mut left, mut equal) = (size, true);
    while left > 0 && equal {
        if stop.load(Relaxed) {
            return Ok(None);
        }
        let n = left.min(len as u64) as usize;
        a.read_exact(&mut ba[..n]).map_err(say(0))?;
        b.read_exact(&mut bb[..n]).map_err(say(1))?;
        equal = ba[..n] == bb[..n];
        left -= n as u64;
        going.read.fetch_add(n as u64, Relaxed);
    }
    // The rest need not be read.
    going.read.fetch_add(left, Relaxed);
    match before == (is(0, &a)?, is(1, &b)?) {
        true => Ok(Some(equal)),
        false => Err(MOVED.into()),
    }
}

/// By size and time, or by what is in the files; then the time does not matter. Compares until
/// done or cancelled, then gives what it has. Blocks.
pub fn compare(
    left: &Path,
    right: &Path,
    contents: bool,
    stop: &AtomicBool,
    going: &Going,
) -> Result<Compared, String> {
    compare_up_to(MOST, None, [left, right], contents, stop, going)
}

/// `apart`: by how many seconds times may differ, if not to be found out.
#[doc(hidden)]
pub fn compare_up_to(
    most: usize,
    apart: Option<u64>,
    sides: [&Path; 2],
    contents: bool,
    stop: &AtomicBool,
    going: &Going,
) -> Result<Compared, String> {
    let real = |p: &Path| {
        let bad = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => format!("{} is not there", p.display()),
            io::ErrorKind::PermissionDenied => {
                format!("You don't have permission to open {}", p.display())
            }
            _ => format!("{} could not be opened: {e}", p.display()),
        };
        let real = p.canonicalize().map_err(bad)?;
        let m = real.metadata().map_err(bad)?;
        if !m.is_dir() {
            return Err(format!("{} is not a folder", p.display()));
        }
        if is_system(&real) {
            return Err("The system's own folders /proc, /sys and /dev are left alone".into());
        }
        Ok((real, m))
    };
    let ((l, lm), (r, rm)) = (real(sides[0])?, real(sides[1])?);
    if (lm.dev(), lm.ino()) == (rm.dev(), rm.ino()) {
        return Err("Both sides are the same folder".into());
    }
    if l.starts_with(&r) || r.starts_with(&l) {
        return Err("One of the folders is inside the other".into());
    }
    // FAT and exFAT. FAT keeps only every second second.
    let fat =
        |p: &Path| statfs(p).is_ok_and(|s| [0x4d44, 0x2011_bab0].contains(&(s.f_type as u64)));
    let apart = apart.unwrap_or(if fat(&l) || fat(&r) { 2 } else { 0 });
    let mut walk = Walk {
        roots: [&l, &r],
        devs: [lm.dev(), rm.dev()],
        stop,
        going,
        most,
        out: Compared {
            loose: apart > 0,
            roots: [l.clone(), r.clone()],
            ..Compared::default()
        },
    };
    let read = walk.run(contents, apart)?;
    let mut out = walk.out;

    let threads = [&l, &r].map(|p| drive(p, AtFlags::empty()).map_or(1, readers));
    let next = AtomicUsize::new(0);
    let done = Mutex::new(vec![]);
    let one = || {
        while let Some(&i) = read.get(next.fetch_add(1, Relaxed)) {
            let e = &out.entries[i];
            let size = e.left.as_ref().map_or(0, |s| s.size);
            let paths = [l.join(&e.path), r.join(&e.path)];
            let (state, why) = match same(paths, size, stop, going) {
                Ok(Some(true)) => (State::Same, String::new()),
                Ok(Some(false)) => (State::Changed, "Other contents".into()),
                Ok(None) => return,
                Err(why) => (State::Unreadable, why),
            };
            let mut done = done.lock().unwrap_or_else(|e| e.into_inner());
            done.push((i, state, why));
        }
    };
    std::thread::scope(|s| {
        for _ in 0..threads[0].min(threads[1]) {
            s.spawn(one);
        }
    });
    for (i, state, why) in done.into_inner().unwrap_or_else(|e| e.into_inner()) {
        (out.entries[i].state, out.entries[i].why) = (state, why);
    }
    out.entries.sort_by(|a, b| {
        let [a, b] = [a, b].map(|e| e.path.as_os_str().as_bytes());
        listing::natural_cmp(a, b)
    });
    out.looked = going.looked.load(Relaxed);
    out.stopped = stop.load(Relaxed);
    Ok(out)
}
