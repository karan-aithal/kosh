//! How much room everything below a folder takes on its drive, counted as `du -x` does: what is
//! allocated, the folders themselves too, a file with several names once, and one drive only.
use crate::{copies::readers, drive, MOST_LISTED};
use rustix::{
    fd::OwnedFd,
    fs::{fstat, openat, statat, AtFlags, Dir, FileType, Mode, OFlags, Stat, CWD},
    io::Errno,
};
use std::{
    collections::HashSet,
    ffi::OsStr,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Condvar, Mutex, MutexGuard,
    },
    time::Duration,
};

/// So many files and folders are kept by name. Files beyond it only count for their folder.
const MOST: usize = 3_000_000;

/// To be read while it runs.
#[derive(Default)]
pub struct Counted {
    pub items: AtomicU64,
    pub size: AtomicU64,
}

pub struct Node {
    pub name: Box<[u8]>,
    pub parent: u32,
    /// Where what is in it is in `Usage::order`.
    first: u32,
    count: u32,
    /// With everything in it.
    pub size: u64,
    /// Files and folders in it, at any depth.
    pub items: u32,
    pub is_dir: bool,
    /// Another name of a file that counts elsewhere already.
    pub again: bool,
}

#[derive(Default)]
pub struct Usage {
    /// The first is the folder itself. Folders come before what is in them.
    pub nodes: Vec<Node>,
    order: Vec<u32>,
    /// Cancelled: only a part was counted.
    pub stopped: bool,
    /// Some files are not listed by name, but they are counted.
    pub folded: bool,
    /// Folders on which another drive is mounted. They don't count.
    pub other_drives: usize,
    /// Places that could not be counted, and the first of them.
    pub skipped: usize,
    pub list: Vec<(PathBuf, String)>,
}

impl Usage {
    /// What is in this folder, the largest first.
    pub fn children(&self, id: u32) -> &[u32] {
        let n = &self.nodes[id as usize];
        &self.order[n.first as usize..(n.first + n.count) as usize]
    }

    /// This one, then the folder it is in, and so on up to the folder that was counted.
    pub fn up(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        let parent = |id: &u32| (*id != 0).then(|| self.nodes[*id as usize].parent);
        std::iter::successors(Some(id), parent)
    }

    /// Below the folder that was counted.
    pub fn path(&self, id: u32) -> PathBuf {
        let mut ids: Vec<u32> = self.up(id).filter(|i| *i != 0).collect();
        ids.reverse();
        let names = ids.iter().map(|i| &*self.nodes[*i as usize].name);
        names.map(OsStr::from_bytes).collect()
    }

    /// Not everything was counted, so it is more than this.
    pub fn partial(&self) -> bool {
        self.stopped || self.skipped > 0
    }
}

#[derive(Default)]
struct Work {
    out: Usage,
    todo: Vec<(u32, PathBuf)>,
    /// How many threads are in a folder, and may find more.
    busy: usize,
    /// Files with several names that were counted.
    linked: HashSet<u64>,
}

impl Work {
    fn skip(&mut self, path: PathBuf, why: String) {
        self.out.skipped += 1;
        if self.out.list.len() < MOST_LISTED {
            self.out.list.push((path, why));
        }
    }
}

struct New {
    name: Box<[u8]>,
    size: u64,
    is_dir: bool,
    /// The number of a file with several names.
    linked: Option<u64>,
}

fn allocated(s: &Stat) -> u64 {
    s.st_blocks as u64 * 512
}

fn why(e: Errno) -> String {
    match e {
        Errno::ACCESS | Errno::PERM => "you don't have permission to open it".into(),
        e => format!("could not be read: {}", io::Error::from(e)),
    }
}

fn open(path: &Path, root: bool) -> Result<OwnedFd, Errno> {
    let mut flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    // A folder that was swapped for a link is not followed.
    flags.set(OFlags::NOFOLLOW, !root);
    openat(CWD, path, flags, Mode::empty())
}

/// What is in one folder, how many other drives, and what could not be read.
type Inside = (Vec<New>, usize, Vec<(PathBuf, String)>);

fn read(path: &Path, id: u32, dev: u64, stop: &AtomicBool, going: &Counted) -> Inside {
    let (mut new, mut away, mut bad) = (vec![], 0, vec![]);
    let opened = open(path, id == 0).and_then(|fd| {
        let same = fstat(&fd)?.st_dev == dev;
        Ok((Dir::read_from(&fd)?, fd, same))
    });
    let (dir, fd) = match opened {
        Ok((dir, fd, true)) => (dir, fd),
        Ok(_) => return (new, 1, bad),
        Err(Errno::NOENT) => return (new, away, bad),
        Err(e) => return (new, away, vec![(path.to_owned(), why(e))]),
    };
    for e in dir {
        if stop.load(Relaxed) {
            break;
        }
        let e = match e {
            Ok(e) => e,
            Err(e) => {
                bad.push((path.to_owned(), why(e)));
                break;
            }
        };
        let name = e.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        // Drives that are mounted on demand stay asleep.
        let s = match statat(&fd, name, AtFlags::SYMLINK_NOFOLLOW | AtFlags::NO_AUTOMOUNT) {
            Ok(s) => s,
            Err(Errno::NOENT) => continue,
            Err(e) => {
                bad.push((path.join(OsStr::from_bytes(name)), why(e)));
                continue;
            }
        };
        let is_dir = FileType::from_raw_mode(s.st_mode) == FileType::Directory;
        if is_dir && s.st_dev != dev {
            away += 1;
            continue;
        }
        going.items.fetch_add(1, Relaxed);
        new.push(New {
            name: name.into(),
            size: allocated(&s),
            is_dir,
            linked: (!is_dir && s.st_nlink > 1).then_some(s.st_ino),
        });
    }
    (new, away, bad)
}

/// Counts until done or cancelled, then gives what it has. Blocks.
pub fn usage(root: &Path, stop: &AtomicBool, going: &Counted) -> Result<Usage, String> {
    up_to(MOST, root, stop, going)
}

#[doc(hidden)]
pub fn up_to(
    most: usize,
    root: &Path,
    stop: &AtomicBool,
    going: &Counted,
) -> Result<Usage, String> {
    let bad = |e: Errno| format!("{}: {}", root.display(), why(e));
    let about = open(root, true).and_then(fstat).map_err(bad)?;
    let threads = drive(root, AtFlags::empty()).map_or(1, readers);
    let mut work = Work::default();
    work.out.nodes.push(Node {
        name: Box::default(),
        parent: 0,
        first: 0,
        count: 0,
        size: allocated(&about),
        items: 0,
        is_dir: true,
        again: false,
    });
    work.todo.push((0, root.to_owned()));
    let (work, more) = (Mutex::new(work), Condvar::new());
    let lock = || work.lock().unwrap_or_else(|e| e.into_inner());
    // `None` once there is nothing left, or nobody wants it.
    let next = || {
        let mut w: MutexGuard<Work> = lock();
        loop {
            if stop.load(Relaxed) {
                return None;
            }
            if let Some(t) = w.todo.pop() {
                w.busy += 1;
                return Some(t);
            }
            if w.busy == 0 {
                more.notify_all();
                return None;
            }
            let wait = more.wait_timeout(w, Duration::from_millis(100));
            w = wait.unwrap_or_else(|e| e.into_inner()).0;
        }
    };
    let one = || {
        while let Some((id, path)) = next() {
            let (new, away, bad) = read(&path, id, about.st_dev, stop, going);
            let mut w = lock();
            w.busy -= 1;
            w.out.other_drives += away;
            bad.into_iter().for_each(|(p, why)| w.skip(p, why));
            let first = w.out.nodes.len();
            let fold = first + new.len() > most;
            for n in new {
                let again = n.linked.is_some_and(|i| !w.linked.insert(i));
                let size = if again { 0 } else { n.size };
                going.size.fetch_add(size, Relaxed);
                if fold && !n.is_dir {
                    w.out.folded = true;
                    let folder = &mut w.out.nodes[id as usize];
                    folder.size += size;
                    folder.items += 1;
                    continue;
                }
                if n.is_dir {
                    let at = w.out.nodes.len() as u32;
                    w.todo.push((at, path.join(OsStr::from_bytes(&n.name))));
                }
                w.out.nodes.push(Node {
                    name: n.name,
                    parent: id,
                    first: 0,
                    count: 0,
                    size,
                    items: 0,
                    is_dir: n.is_dir,
                    again,
                });
            }
            let count = w.out.nodes.len() - first;
            let folder = &mut w.out.nodes[id as usize];
            (folder.first, folder.count) = (first as u32, count as u32);
            more.notify_all();
        }
    };
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(one);
        }
    });

    let mut out = work.into_inner().unwrap_or_else(|e| e.into_inner()).out;
    out.stopped = stop.load(Relaxed);
    // A folder has a lower number than what is in it, so from the end everything is whole.
    for i in (1..out.nodes.len()).rev() {
        let (parent, size, items) = {
            let n = &out.nodes[i];
            (n.parent as usize, n.size, n.items)
        };
        out.nodes[parent].size += size;
        out.nodes[parent].items += items + 1;
    }
    out.order = (0..out.nodes.len() as u32).collect();
    let nodes = &out.nodes;
    for n in nodes.iter().filter(|n| n.count > 1) {
        out.order[n.first as usize..(n.first + n.count) as usize].sort_by(|a, b| {
            let (a, b) = (&nodes[*a as usize], &nodes[*b as usize]);
            let names = || listing::natural_cmp(&a.name, &b.name);
            b.size.cmp(&a.size).then_with(names)
        });
    }
    Ok(out)
}
