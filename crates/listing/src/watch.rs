//! Live folder changes through inotify.
//!
//! One inotify instance and one thread serve the whole process: the kernel
//! allows only 128 instances per user by default and other programs use them,
//! so one per tab would soon fail. Each watched folder is a watch on that
//! instance; several tabs on the same folder share it.
//!
//! A burst of events becomes one batch after a short quiet moment, each touched
//! name is looked up again, and ready-made deltas are handed over.
//!
//! Access and open events are not watched at all: listing a folder opens it,
//! and watching that would make the listing trigger its own refresh.
use crate::Delta;
use rustix::{
    event::{poll, PollFd, PollFlags},
    fd::OwnedFd,
    fs::{
        self,
        inotify::{self, CreateFlags, ReadFlags, WatchFlags},
        AtFlags, FileType, StatxFlags, Timespec, CWD,
    },
    io::Errno,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    io,
    mem::MaybeUninit,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant},
};

/// More touched names than this in one batch: re-reading beats thousands of inserts.
const RELOAD_ABOVE: usize = 2000;
const QUIET: Duration = Duration::from_millis(40);
const MAX_WAIT: Duration = Duration::from_millis(250);

type Send_ = Box<dyn FnMut(Vec<Delta>) -> bool + Send>;

struct Sub {
    id: u64,
    send: Send_,
}
struct Entry {
    dir: PathBuf,
    subs: Vec<Sub>,
}
#[derive(Default)]
struct State {
    wds: HashMap<i32, Entry>,
    next_id: u64,
}
struct Hub {
    ino: OwnedFd,
    state: Mutex<State>,
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static HUB: Mutex<Option<Arc<Hub>>> = Mutex::new(None);

fn hub() -> io::Result<Arc<Hub>> {
    let mut g = HUB.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(h) = &*g {
        return Ok(h.clone());
    }
    // A failure (limit reached) is not cached: it may work later.
    let ino = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    let h = Arc::new(Hub {
        ino,
        state: Mutex::new(State::default()),
    });
    let t = h.clone();
    thread::Builder::new()
        .name("fm-inotify".into())
        .spawn(move || run(&t))?;
    *g = Some(h.clone());
    Ok(h)
}

/// Dropping it stops the updates for that folder.
pub struct Watch {
    hub: Arc<Hub>,
    wd: i32,
    id: u64,
    over: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        let (hub, wd, id) = (self.hub.clone(), self.wd, self.id);
        // The kernel lets this wait while another watch begins: 35 ms if that is on a folder of
        // half a million files. Whoever drops this may be the thread of the window. Without a
        // thread, `run` clears up with the next event.
        let _ = thread::Builder::new().spawn(move || {
            let mut st = lock(&hub.state);
            if let Some(e) = st.wds.get_mut(&wd) {
                e.subs.retain(|s| s.id != id);
                if e.subs.is_empty() {
                    st.wds.remove(&wd);
                    let _ = inotify::remove_watch(&hub.ino, wd);
                }
            }
        });
    }
}

/// Looks a name up afresh. `None` means it is gone.
pub fn stat_name(dir: &Path, name: &[u8]) -> Option<Delta> {
    let st = fs::statx(
        CWD,
        dir.join(OsStr::from_bytes(name)),
        AtFlags::SYMLINK_NOFOLLOW,
        StatxFlags::SIZE | StatxFlags::MTIME | StatxFlags::TYPE,
    )
    .ok()?;
    Some(Delta::Upsert {
        name: name.to_vec(),
        is_dir: FileType::from_raw_mode(st.stx_mode.into()) == FileType::Directory,
        size: st.stx_size,
        mtime: st.stx_mtime.tv_sec,
    })
}

/// Starts watching `dir`. `send` gets each batch and returns false when nobody
/// is listening any more (the watch then ends at the next batch).
pub fn watch(
    dir: &Path,
    mut send: impl FnMut(Vec<Delta>) -> bool + Send + 'static,
) -> io::Result<Watch> {
    let hub = hub()?;
    let over = Arc::new(AtomicBool::new(false));
    let ended = over.clone();
    // Held from here on: the kernel gives the same folder the same watch, and one that is just
    // being dropped must not take it away before this one is noted down.
    let mut st = lock(&hub.state);
    let wd = inotify::add_watch(
        &hub.ino,
        dir,
        WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF
            | WatchFlags::ONLYDIR,
    )?;
    st.next_id += 1;
    let id = st.next_id;
    st.wds
        .entry(wd)
        .or_insert_with(|| Entry {
            dir: dir.to_owned(),
            subs: vec![],
        })
        .subs
        .push(Sub {
            id,
            send: Box::new(move |b| !ended.load(Ordering::Relaxed) && send(b)),
        });
    drop(st);
    Ok(Watch { hub, wd, id, over })
}

struct Pending {
    names: HashSet<Vec<u8>>,
    reload: bool,
    /// The kernel dropped the watch.
    ended: bool,
    first: Instant,
    last: Instant,
}

fn run(hub: &Hub) {
    let mut buf = vec![MaybeUninit::<u8>::uninit(); 64 * 1024];
    let mut pending: HashMap<i32, Pending> = HashMap::new();
    loop {
        // Sleep until something happens: zero CPU while idle.
        let now = Instant::now();
        let wait = pending
            .values()
            .map(|p| {
                (p.last + QUIET)
                    .min(p.first + MAX_WAIT)
                    .saturating_duration_since(now)
            })
            .min();
        let ts = wait.map(|d| Timespec {
            tv_sec: d.as_secs() as _,
            tv_nsec: d.subsec_nanos() as _,
        });
        let mut fds = [PollFd::new(&hub.ino, PollFlags::IN)];
        match poll(&mut fds, ts.as_ref()) {
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(_) => return,
        }
        let now = Instant::now();
        let mut reader = inotify::Reader::new(&hub.ino, &mut buf);
        loop {
            match reader.next() {
                Ok(ev) => {
                    let f = ev.events();
                    let p = pending.entry(ev.wd()).or_insert(Pending {
                        names: HashSet::new(),
                        reload: false,
                        ended: false,
                        first: now,
                        last: now,
                    });
                    p.last = now;
                    if f.intersects(
                        ReadFlags::QUEUE_OVERFLOW
                            | ReadFlags::DELETE_SELF
                            | ReadFlags::MOVE_SELF
                            | ReadFlags::UNMOUNT,
                    ) {
                        p.reload = true;
                    }
                    if let Some(n) = ev.file_name() {
                        let n = n.to_bytes();
                        // Our own staging folders come and go; nobody wants to see them.
                        if !n.starts_with(b".fm-tmp-") {
                            p.names.insert(n.to_vec());
                        }
                    }
                    if f.contains(ReadFlags::IGNORED) {
                        // The folder is gone. Tell the listeners first, then forget it.
                        p.reload = true;
                        p.ended = true;
                    }
                }
                Err(Errno::AGAIN) => break,
                Err(_) => return,
            }
        }
        let now = Instant::now();
        let due: Vec<i32> = pending
            .iter()
            .filter(|(_, p)| now >= p.last + QUIET || now >= p.first + MAX_WAIT)
            .map(|(w, _)| *w)
            .collect();
        for wd in due {
            let Some(p) = pending.remove(&wd) else {
                continue;
            };
            // Look names up without holding the lock; add/remove must not wait on disk.
            let Some(dir) = lock(&hub.state).wds.get(&wd).map(|e| e.dir.clone()) else {
                continue;
            };
            let batch = if p.reload || p.names.len() > RELOAD_ABOVE {
                vec![Delta::Reload]
            } else {
                p.names
                    .into_iter()
                    .map(|n| stat_name(&dir, &n).unwrap_or(Delta::Remove(n)))
                    .collect()
            };
            if batch.is_empty() {
                continue;
            }
            let mut st = lock(&hub.state);
            if let Some(e) = st.wds.get_mut(&wd) {
                e.subs.retain_mut(|s| (s.send)(batch.clone()));
                if p.ended {
                    st.wds.remove(&wd);
                } else if e.subs.is_empty() {
                    st.wds.remove(&wd);
                    let _ = inotify::remove_watch(&hub.ino, wd);
                }
            }
        }
    }
}
