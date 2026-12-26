//! Finds files by name or by what is in them, below a folder. No GTK here, so it can be tested alone.
//! The hits are handed over as a `Listing` whose names are paths below that folder.
mod compare;
mod copies;
mod far;
mod inside;
mod limits;
mod list;
mod memory;
mod name;
mod pick;
mod usage;
#[doc(hidden)]
pub use compare::compare_up_to;
pub use compare::{compare, Compared, Entry, How, Kind, Plan, Side, State as Compare, Step};
pub use copies::{copies, Ask, Copies, Copy, Going, Group, LEFT_OUT};
pub use inside::{document, is_document, lines, Line};
use inside::{Inside, Look};
pub use limits::Filter;
#[doc(hidden)]
pub use list::TEST_DRIVE;
pub use list::{keep_lists, Drive, State};
pub use memory::{clear_texts, keep_texts, kept_texts, tidy_texts};
pub use name::Matcher;
pub use pick::{best, Pick};
#[doc(hidden)]
pub use usage::up_to as usage_up_to;
pub use usage::{usage, Counted, Node, Usage};

use ignore::WalkState;
use listing::Listing;
use rustix::fs::{statx, AtFlags, StatxFlags, CWD};
use std::{
    ffi::OsStr,
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

/// More than anyone reads. Reaching it is always reported.
pub const MOST_HITS: usize = 100_000;
/// Places that could not be searched are all counted, but only so many are listed.
const MOST_LISTED: usize = 1000;
/// From the list of names on a drive. Each is looked at, which a slow drive takes time for.
const MOST_AT_ONCE: usize = 10_000;
/// Not files on a drive, and endless in part.
const SYSTEM: [&str; 3] = ["/proc", "/sys", "/dev"];

#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub text: String,
    /// Look for the text inside files, not in names.
    pub inside: bool,
    pub regex: bool,
    /// Upper and lower case are different.
    pub case: bool,
    /// "é" and "e" are different.
    pub accents: bool,
    pub subfolders: bool,
    pub hidden: bool,
    /// Also go into drives mounted below the folder.
    pub other_drives: bool,
    /// Folders with these names are not entered.
    pub excluded: Vec<String>,
    /// One of `listing::kinds`, or empty for all. The ones below are what the user typed, and
    /// empty if nothing.
    pub kind: String,
    /// "pdf, txt"
    pub endings: String,
    /// "10 MB"
    pub least: String,
    pub most: String,
    /// "2026-12-31" or "7 days"
    pub since: String,
    pub until: String,
}

impl Query {
    /// There is something to look for. Without a name, a kind or a date is enough.
    pub fn asks(&self) -> bool {
        !self.text.is_empty() || !self.inside && self.limited()
    }

    fn limited(&self) -> bool {
        let all = [
            &self.kind,
            &self.endings,
            &self.least,
            &self.most,
            &self.since,
            &self.until,
        ];
        all.iter().any(|t| !t.trim().is_empty())
    }
}

impl Default for Query {
    fn default() -> Self {
        Query {
            text: String::new(),
            inside: false,
            regex: false,
            case: false,
            accents: false,
            subfolders: true,
            hidden: false,
            other_drives: false,
            excluded: vec![".git".into(), "node_modules".into()],
            kind: String::new(),
            endings: String::new(),
            least: String::new(),
            most: String::new(),
            since: String::new(),
            until: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Complete,
    /// Cancelled.
    Stopped,
    /// `MOST_HITS` was reached.
    Limited,
    /// Some places could not be searched.
    Partial,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub end: End,
    pub hits: usize,
    /// Files and folders whose name was compared, or files that were read.
    pub looked: u64,
    /// Files that were passed over because they hold no text.
    pub not_text: u64,
    /// Hidden files and folders passed over. What is inside them is not counted.
    pub hidden: u64,
    pub skipped: usize,
    /// The first of the skipped places, and why.
    pub list: Vec<(PathBuf, String)>,
    /// When the list of names on this drive was made, if there is one.
    pub made: Option<i64>,
    /// It was stopped so early that what was shown last still comes from that list.
    pub from_list: bool,
}

/// To be read while a search runs.
#[derive(Debug, Default)]
pub struct Progress {
    pub looked: AtomicU64,
    /// When the list was made that the hits come from which were shown last. 0 if they were
    /// found on the drive just now.
    pub list_made: AtomicI64,
    /// Bytes of files that came from a server to be read here.
    pub fetched: AtomicU64,
}

enum Found {
    Hit(Vec<u8>, bool, u64, i64),
    Skipped(PathBuf, String),
}

/// The drive a path is on. Asks for what is known already, so that a server that is gone does
/// not hold up the search, and does not wake drives that are mounted on demand.
fn drive(p: &Path, flags: AtFlags) -> io::Result<(u32, u32)> {
    let flags = flags | AtFlags::NO_AUTOMOUNT | AtFlags::STATX_DONT_SYNC;
    let s = statx(CWD, p, flags, StatxFlags::empty())?;
    Ok((s.stx_dev_major, s.stx_dev_minor))
}

fn is_system(p: &Path) -> bool {
    SYSTEM.iter().any(|s| p.starts_with(s))
}

/// Searches until done, cancelled or full. Blocks; all its threads have ended when it returns.
/// `emit` gets everything found so far, sorted, again and again; false stops the search.
/// With a list of the names on this drive its hits come first, and those found on the drive take
/// their place.
pub fn find(
    root: &Path,
    q: &Query,
    cancel: &AtomicBool,
    progress: &Progress,
    emit: impl FnMut(Listing) -> bool,
) -> Result<Report, String> {
    up_to(MOST_HITS, root, q, cancel, progress, emit)
}

/// Everything below a folder, for `best`: what `find` would go through, up to `most` names.
/// Those from a list may be gone and have no size and time.
pub fn everything(
    most: usize,
    root: &Path,
    hidden: bool,
    cancel: &AtomicBool,
    progress: &Progress,
    emit: impl FnMut(Listing) -> bool,
) -> Result<Report, String> {
    // An empty regular expression fits every name.
    let q = Query {
        regex: true,
        hidden,
        ..Query::default()
    };
    run(most, false, root, &q, cancel, progress, emit)
}

#[doc(hidden)]
pub fn up_to(
    most: usize,
    root: &Path,
    q: &Query,
    cancel: &AtomicBool,
    progress: &Progress,
    emit: impl FnMut(Listing) -> bool,
) -> Result<Report, String> {
    run(most, true, root, q, cancel, progress, emit)
}

/// What `gather` has collected.
#[derive(Default)]
struct Got {
    all: Listing,
    skipped: usize,
    list: Vec<(PathBuf, String)>,
    limited: bool,
    /// Nobody wants more.
    unwanted: bool,
}

/// Collects until `rx` ends or there are `most`, and shows it now and then. Fewer than `least`
/// are not shown, except at the end if `whole` says that it is one.
fn gather(
    most: usize,
    least: usize,
    rx: mpsc::Receiver<Found>,
    whole: impl Fn() -> bool,
    emit: &mut impl FnMut(Listing) -> bool,
) -> Got {
    let mut got = Got::default();
    let mut shown = None;
    // The first hits at once, then more and more seldom: each time all are sorted.
    let mut gap = Duration::from_millis(100);
    let mut due = Instant::now() + gap;
    let mut done = false;
    while !done {
        let all = &mut got.all;
        match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
            Ok(Found::Hit(name, is_dir, size, mtime)) => {
                // Checked before adding, so a search with exactly this many is complete.
                if all.total() == most || !all.push(&name, is_dir, size, mtime) {
                    (got.limited, done) = (true, true);
                } else if all.total() == 1 {
                    due = due.min(Instant::now() + Duration::from_millis(16));
                }
            }
            Ok(Found::Skipped(path, why)) => {
                got.skipped += 1;
                if got.list.len() < MOST_LISTED {
                    got.list.push((path, why));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => done = true,
        }
        if done || Instant::now() >= due {
            let n = got.all.total();
            if shown != Some(n) && (n >= least || done && whole()) {
                shown = Some(n);
                let mut now = got.all.clone();
                now.sort_by_name();
                got.unwanted = !emit(now);
                done |= got.unwanted;
            }
            due = Instant::now() + gap;
            gap = (gap * 2).min(Duration::from_secs(2));
        }
    }
    got
}

/// `check`: hits from a list are looked up on the drive.
fn run(
    most: usize,
    check: bool,
    root: &Path,
    q: &Query,
    cancel: &AtomicBool,
    progress: &Progress,
    mut emit: impl FnMut(Listing) -> bool,
) -> Result<Report, String> {
    let looked = &progress.looked;
    // Exactly one of the two.
    let wanted = (!q.inside).then(|| Matcher::new(q)).transpose()?;
    let inside = q.inside.then(|| Inside::new(q, false)).transpose()?;
    let limits = limits::Limits::new(q, &jiff::ZonedDateTime::now())?;
    let any_name = q.text.is_empty() && q.asks();
    if remote::split(root).is_some() {
        let asked = far::Asked {
            q,
            wanted: wanted.filter(|_| !any_name),
            inside,
            limits,
        };
        return far::run(most, root, asked, cancel, progress, emit);
    }
    if is_system(root) {
        return Err("The system's own folders /proc, /sys and /dev are not searched".into());
    }
    let home = drive(root, AtFlags::empty())
        .map_err(|e| format!("{} could not be opened: {e}", root.display()))?;
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    let walk = ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .follow_links(false)
        .max_depth((!q.subfolders).then_some(1))
        .threads(threads)
        .build_parallel();
    let stop = AtomicBool::new(false);
    let (hidden, not_text) = (AtomicU64::new(0), AtomicU64::new(0));
    // Bounded: finding never runs far ahead of collecting.
    let (tx, rx) = mpsc::sync_channel::<Found>(4096);

    let look = |entry: Result<ignore::DirEntry, ignore::Error>,
                inside: Option<&mut Inside>,
                tx: &mpsc::SyncSender<Found>| {
        if cancel.load(Relaxed) || stop.load(Relaxed) {
            return WalkState::Quit;
        }
        let tell = |f, then| tx.send(f).map_or(WalkState::Quit, |()| then);
        let e = match entry {
            Ok(e) => e,
            Err(e) => {
                let Some((path, why)) = trouble(&e) else {
                    return WalkState::Continue;
                };
                let path = path.unwrap_or_else(|| root.to_owned());
                return tell(Found::Skipped(path, why), WalkState::Continue);
            }
        };
        if e.depth() == 0 {
            return WalkState::Continue;
        }
        let (name, path) = (e.file_name().as_bytes(), e.path());
        if !q.hidden && name.first() == Some(&b'.') {
            hidden.fetch_add(1, Relaxed);
            return WalkState::Skip;
        }
        let is_dir = e.file_type().is_some_and(|t| t.is_dir());
        let is_file = e.file_type().is_some_and(|t| t.is_file());
        let fits = limits.name(name, is_dir, is_file);
        let hit = match inside {
            None => {
                looked.fetch_add(1, Relaxed);
                fits && (any_name || wanted.as_ref().is_some_and(|w| w.matches(name)))
            }
            Some(inside) if fits && is_file => {
                // Before reading: this is what makes a search with limits quick.
                if limits.needs_file() && !path.symlink_metadata().is_ok_and(|m| limits.file(&m)) {
                    return WalkState::Continue;
                }
                let found = inside.look(path, [cancel, &stop]);
                // Also what came of a file that was not read to its end does not count.
                if cancel.load(Relaxed) || stop.load(Relaxed) {
                    return WalkState::Quit;
                }
                match &found {
                    Look::Hit | Look::Nothing => looked.fetch_add(1, Relaxed),
                    Look::NotText => not_text.fetch_add(1, Relaxed),
                    Look::NoFile | Look::Skipped(_) => 0,
                };
                if let Look::Skipped(why) = found {
                    return tell(Found::Skipped(path.to_owned(), why), WalkState::Continue);
                }
                found == Look::Hit
            }
            Some(_) => false,
        };
        if hit {
            // Gone since its name was read: not a hit any more.
            if let Some(m) = path.symlink_metadata().ok().filter(|m| limits.file(m)) {
                let below = path.strip_prefix(root).unwrap_or(path);
                let below = below.as_os_str().as_bytes().to_vec();
                if tx
                    .send(Found::Hit(below, is_dir, m.size(), m.mtime()))
                    .is_err()
                {
                    return WalkState::Quit;
                }
            }
        }
        if !is_dir || !q.subfolders {
            return WalkState::Continue;
        }
        if q.excluded.iter().any(|x| x.as_bytes() == name) {
            return WalkState::Skip;
        }
        let why = if is_system(path) {
            "belongs to the system"
        } else if !q.other_drives && drive(path, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|d| d != home)
        {
            "is another drive"
        } else {
            return WalkState::Continue;
        };
        tell(Found::Skipped(path.to_owned(), why.into()), WalkState::Skip)
    };

    // Reading text takes far longer than finding the files, and a list knows only one drive.
    let list = (!q.inside && !q.other_drives && q.subfolders).then(|| list::Below::new(root));
    let list = list.flatten();
    let made = list.as_ref().map(|l| l.made);
    let from_list = |list: list::Below, walked: &AtomicBool, tx: mpsc::SyncSender<Found>| {
        let seen = |name: &[u8]| q.hidden || name.first() != Some(&b'.');
        let enter = |name: &[u8]| seen(name) && !q.excluded.iter().any(|x| x.as_bytes() == name);
        let each = |path: &[u8], at: usize, is_dir, is_file| {
            if [cancel, &stop, walked].iter().any(|s| s.load(Relaxed)) {
                return false;
            }
            let name = &path[at..];
            let wanted = any_name || wanted.as_ref().is_some_and(|w| w.matches(name));
            if !seen(name) || !limits.name(name, is_dir, is_file) || !wanted {
                return true;
            }
            let hit = match check {
                false => Some((is_dir, 0, 0)),
                true => {
                    let m = root.join(OsStr::from_bytes(path)).symlink_metadata().ok();
                    let m = m.filter(|m| limits.file(m) && m.is_dir() == is_dir);
                    m.map(|m| (is_dir, m.size(), m.mtime()))
                }
            };
            let send = |(d, s, t)| tx.send(Found::Hit(path.to_vec(), d, s, t)).is_ok();
            hit.is_none_or(send)
        };
        // Damaged or not: the drive itself has the last word.
        let _ = list.read(enter, each);
    };

    let walked = AtomicBool::new(false);
    let mut early = Got::default();
    let got = std::thread::scope(|s| {
        let look = &look;
        let walked = &walked;
        s.spawn(move || {
            walk.run(|| {
                let (tx, mut inside) = (tx.clone(), inside.clone());
                Box::new(move |e| look(e, inside.as_mut(), &tx))
            });
            walked.store(true, Relaxed);
        });
        if let Some(list) = list {
            let (tx, rx) = mpsc::sync_channel::<Found>(4096);
            s.spawn(move || from_list(list, walked, tx));
            let most = if check { most.min(MOST_AT_ONCE) } else { most };
            let mut show = |l: Listing| {
                progress.list_made.store(made.unwrap_or(0), Relaxed);
                emit(l)
            };
            early = gather(most, 1, rx, || false, &mut show);
        }
        let mut show = |l: Listing| {
            progress.list_made.store(0, Relaxed);
            emit(l)
        };
        let whole = || !cancel.load(Relaxed);
        let got = match early.unwanted {
            true => Got::default(),
            false => gather(most, early.all.total(), rx, whole, &mut show),
        };
        // Also when a thread waits for room in the channel: without a receiver it gives up.
        stop.store(true, Relaxed);
        got
    });
    let from_list = progress.list_made.load(Relaxed) != 0;
    let shown = if from_list { &early.all } else { &got.all };
    let end = match () {
        () if got.limited => End::Limited,
        () if cancel.load(Relaxed) => End::Stopped,
        () if got.skipped > 0 => End::Partial,
        () => End::Complete,
    };
    Ok(Report {
        end,
        hits: shown.total(),
        looked: looked.load(Relaxed),
        not_text: not_text.load(Relaxed),
        hidden: hidden.load(Relaxed),
        skipped: got.skipped,
        list: got.list,
        made,
        from_list,
    })
}

/// Where and why something could not be read. `None` if it is simply gone by now.
fn trouble(e: &ignore::Error) -> Option<(Option<PathBuf>, String)> {
    let mut at = None;
    let mut inner = e;
    loop {
        inner = match inner {
            ignore::Error::WithPath { path, err } => {
                at = Some(path.clone());
                err
            }
            ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => err,
            _ => break,
        };
    }
    let why = match e.io_error().map(io::Error::kind) {
        Some(io::ErrorKind::NotFound) => return None,
        Some(io::ErrorKind::PermissionDenied) => "you don't have permission to open it".into(),
        _ => format!("could not be read: {inner}"),
    };
    Some((at, why))
}
