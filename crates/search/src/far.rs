//! Searching a folder of a server. Its names are compared here, as those of this computer are,
//! so both find the same. Only a text inside files is looked for by the server itself.
use crate::{
    gather,
    inside::{is_document, Inside, Look, FAR_DOCUMENT, MOST_BYTES, TOO_LARGE},
    is_system,
    limits::Limits,
    End, Found, Matcher, Progress, Query, Report,
};
use listing::Listing;
use remote::{Step, Walk};
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc, Mutex, PoisonError,
    },
    time::Duration,
};

/// The path on the server and, for the row, the one below the folder, the size and the time.
type File = (PathBuf, (Vec<u8>, u64, i64));

/// Files read at the same time if the server can't search in them.
const READERS: usize = 4;

pub(crate) struct Asked<'a> {
    pub q: &'a Query,
    /// None: any name.
    pub wanted: Option<Matcher>,
    pub inside: Option<Inside>,
    pub limits: Limits,
}

pub(crate) fn run(
    most: usize,
    root: &Path,
    asked: Asked,
    cancel: &AtomicBool,
    progress: &Progress,
    mut emit: impl FnMut(Listing) -> bool,
) -> Result<Report, String> {
    let Asked {
        q,
        wanted,
        inside,
        limits,
    } = asked;
    let failed = |e: std::io::Error| format!("{} could not be opened: {e}", remote::shown(root));
    let (files, at) = remote::find(root).map_err(failed)?;
    if is_system(&at) {
        return Err("The system's own folders /proc, /sys and /dev are not searched".into());
    }
    files.can_open(&at, cancel).map_err(failed)?;
    let how = Walk {
        subfolders: q.subfolders,
        hidden: q.hidden,
        other_drives: q.other_drives,
        excluded: &q.excluded,
    };
    let (looked, fetched) = (&progress.looked, &progress.fetched);
    let (hidden, not_text) = (AtomicU64::new(0), AtomicU64::new(0));
    // Set when enough was found too, which `cancel` must not be.
    let (stop, over) = (AtomicBool::new(false), AtomicBool::new(false));
    let (tx, rx) = mpsc::sync_channel::<Found>(4096);
    // Files to look into, with what is shown about them.
    let (to_read, files_to_read) = mpsc::sync_channel::<File>(4096);
    let skipped = |tx: &mpsc::SyncSender<Found>, path: &[u8], why: &str| {
        // Joining nothing would add a slash.
        let path = match path {
            b"" => root.to_owned(),
            p => root.join(OsStr::from_bytes(p)),
        };
        tx.send(Found::Skipped(path, why.into())).is_ok()
    };
    let cut_off = |tx: &mpsc::SyncSender<Found>, r: std::io::Result<()>| {
        if let Err(e) = r {
            skipped(tx, b"", &format!("could not be searched to its end: {e}"));
        }
    };

    let walk = |tx: mpsc::SyncSender<Found>, to_read: mpsc::SyncSender<_>| {
        let each = |step: Step| {
            let (path, is_dir, is_file, size, mtime) = match step {
                Step::Skipped(path, why) => return skipped(&tx, path, why),
                Step::Item {
                    path,
                    is_dir,
                    is_file,
                    size,
                    mtime,
                } => (path, is_dir, is_file, size, mtime),
            };
            let name = path.rsplit(|b| *b == b'/').next().unwrap_or_default();
            if !q.hidden && name.first() == Some(&b'.') {
                hidden.fetch_add(1, Relaxed);
                return true;
            }
            let fits = limits.name(name, is_dir, is_file) && limits.fits(size, mtime);
            if !q.inside {
                looked.fetch_add(1, Relaxed);
                let hit = fits && wanted.as_ref().is_none_or(|w| w.matches(name));
                let found = || Found::Hit(path.to_vec(), is_dir, size, mtime);
                return !hit || tx.send(found()).is_ok();
            }
            if !fits || !is_file {
                return true;
            }
            let full = at.join(OsStr::from_bytes(path));
            if is_document(&full) {
                return skipped(&tx, path, FAR_DOCUMENT);
            }
            if size > MOST_BYTES {
                return skipped(&tx, path, TOO_LARGE);
            }
            to_read.send((full, (path.to_vec(), size, mtime))).is_ok()
        };
        cut_off(&tx, files.walk(&at, &how, &stop, &each));
    };

    // By the server. A regular expression may mean something else to it.
    let by_server = |tx: mpsc::SyncSender<Found>, all| {
        let each = |(path, size, mtime): (Vec<u8>, u64, i64), has: Option<bool>| {
            let Some(has) = has else {
                return skipped(&tx, &path, "could not be read by the server");
            };
            looked.fetch_add(1, Relaxed);
            !has || tx.send(Found::Hit(path, false, size, mtime)).is_ok()
        };
        cut_off(&tx, files.matching((&q.text, q.case), all, &stop, &each));
    };
    // Browsing does not wait behind files that are read from here.
    let reading = remote::for_copying(root).map_or_else(|_| files.clone(), |f| f.0);
    let by_us =
        |tx: mpsc::SyncSender<Found>, all: &Mutex<mpsc::Receiver<File>>, mut inside: Inside| loop {
            let next = all.lock().unwrap_or_else(PoisonError::into_inner).recv();
            let Ok((full, (path, size, mtime))) = next else {
                return;
            };
            let found = inside.look_far((&reading, &full), &stop, fetched);
            // What came of a file that was not read to its end does not count.
            if stop.load(Relaxed) {
                return;
            }
            match &found {
                Look::Hit | Look::Nothing => looked.fetch_add(1, Relaxed),
                Look::NotText => not_text.fetch_add(1, Relaxed),
                Look::NoFile | Look::Skipped(_) => 0,
            };
            let go_on = match found {
                Look::Hit => tx.send(Found::Hit(path, false, size, mtime)).is_ok(),
                Look::Skipped(why) => skipped(&tx, &path, &why),
                _ => true,
            };
            if !go_on {
                return;
            }
        };

    let got = std::thread::scope(|s| {
        s.spawn(|| {
            while !over.load(Relaxed) && !stop.load(Relaxed) {
                stop.fetch_or(cancel.load(Relaxed), Relaxed);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let (walk, by_server, by_us) = (&walk, &by_server, &by_us);
        if let Some(inside) = inside {
            let (tx, files, stop) = (tx.clone(), &files, &stop);
            s.spawn(move || {
                if !q.regex && files.has_grep(stop) {
                    return by_server(tx, files_to_read);
                }
                let all = Mutex::new(files_to_read);
                std::thread::scope(|s| {
                    for _ in 0..READERS {
                        let (tx, all, inside) = (tx.clone(), &all, inside.clone());
                        s.spawn(move || by_us(tx, all, inside));
                    }
                });
            });
        }
        s.spawn(move || walk(tx, to_read));
        let got = gather(most, 0, rx, || !cancel.load(Relaxed), &mut emit);
        stop.store(true, Relaxed);
        over.store(true, Relaxed);
        got
    });
    let end = match () {
        () if got.limited => End::Limited,
        () if cancel.load(Relaxed) => End::Stopped,
        () if got.skipped > 0 => End::Partial,
        () => End::Complete,
    };
    Ok(Report {
        end,
        hits: got.all.total(),
        looked: looked.load(Relaxed),
        not_text: not_text.load(Relaxed),
        hidden: hidden.load(Relaxed),
        skipped: got.skipped,
        list: got.list,
        made: None,
        from_list: false,
    })
}
