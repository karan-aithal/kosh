//! Finds files with the same contents below a folder. Only files of equal size are read: first
//! the beginning, and what is still alike then to the end. It says what is alike and nothing more:
//! `ops::Ops::trash_copy` compares again before anything is removed.
use crate::{drive, is_system, trouble, MOST_LISTED};
use blake3::{Hash, Hasher};
use ignore::WalkState;
use rustix::fs::{fstat, openat, AtFlags, Mode, OFlags, Stat, CWD};
use std::{
    cmp::Reverse,
    collections::HashMap,
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
        Mutex,
    },
};

/// The beginning of a file. Most that differ do so there.
const HEAD: u64 = 64 << 10;
/// Files that are remembered while looking. Reaching it is reported.
const MOST: usize = 1_000_000;
/// Copies in here belong to programs, which would miss them.
pub const LEFT_OUT: [&str; 2] = [".git", "node_modules"];

pub struct Ask {
    pub root: PathBuf,
    pub hidden: bool,
    /// Smaller files are left out, and empty ones always.
    pub least: u64,
    /// What is in the trash is gone already.
    pub trash: PathBuf,
}

/// To be read while it runs.
#[derive(Default)]
pub struct Going {
    pub looked: AtomicU64,
    /// Bytes that have to be read, as far as is known, and those that were.
    pub all: AtomicU64,
    pub read: AtomicU64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Copy {
    /// Below the folder.
    pub path: PathBuf,
    pub mtime: i64,
    /// It has other names (hard links), so removing this one frees nothing.
    pub linked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Of each file.
    pub size: u64,
    /// At least two.
    pub files: Vec<Copy>,
}

impl Group {
    /// What would be free if one stayed.
    pub fn spare(&self) -> u64 {
        let own = self.files.iter().filter(|f| !f.linked).count();
        self.size * own.min(self.files.len() - 1) as u64
    }
}

#[derive(Default, Debug)]
pub struct Copies {
    /// Those that free the most come first.
    pub groups: Vec<Group>,
    pub looked: u64,
    /// Cancelled: there may be more groups, and more files in these.
    pub stopped: bool,
    /// There were more than `MOST` files.
    pub limited: bool,
    /// Places and files that could not be read, and the first of them.
    pub skipped: usize,
    pub list: Vec<(PathBuf, String)>,
}

/// What a file was like when it was found.
struct Seen {
    path: Vec<u8>,
    size: u64,
    ino: u64,
    time: (i64, i64),
    linked: bool,
}

impl Seen {
    fn is(&self, s: &Stat) -> bool {
        let time = (s.st_mtime, s.st_mtime_nsec as i64);
        (self.ino, self.size, self.time) == (s.st_ino, s.st_size as u64, time)
    }
}

#[derive(Default)]
struct Trouble(Mutex<(usize, Vec<(PathBuf, String)>)>);

impl Trouble {
    fn add(&self, path: PathBuf, why: String) {
        let mut t = self.0.lock().unwrap_or_else(|e| e.into_inner());
        t.0 += 1;
        if t.1.len() < MOST_LISTED {
            t.1.push((path, why));
        }
    }
}

fn changed() -> io::Error {
    io::Error::other("it changed while it was read")
}

/// Of the first `most` bytes. `None` if cancelled.
fn hash(
    root: &Path,
    f: &Seen,
    most: u64,
    stop: &AtomicBool,
    going: &Going,
) -> io::Result<Option<Hash>> {
    // Not a link, and never waits for the other end of a pipe that took its place.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let path = root.join(OsStr::from_bytes(&f.path));
    let mut file = File::from(openat(CWD, &path, flags, Mode::empty())?);
    if !f.is(&fstat(&file)?) {
        return Err(changed());
    }
    let mut hasher = Hasher::new();
    let mut buf = vec![0; f.size.min(most).min(1 << 20) as usize];
    let mut left = f.size.min(most);
    while left > 0 {
        if stop.load(Relaxed) {
            return Ok(None);
        }
        let part = left.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..part])?;
        if n == 0 {
            return Err(changed());
        }
        hasher.update(&buf[..n]);
        left -= n as u64;
        going.read.fetch_add(n as u64, Relaxed);
    }
    match f.is(&fstat(&file)?) {
        true => Ok(Some(hasher.finalize())),
        false => Err(changed()),
    }
}

/// On a drive with a turning disk several readers only get in each other's way.
pub(crate) fn readers((major, minor): (u32, u32)) -> usize {
    let at = format!("/sys/dev/block/{major}:{minor}");
    // A partition has it one level up.
    let turns = ["queue/rotational", "../queue/rotational"]
        .iter()
        .find_map(|p| std::fs::read(Path::new(&at).join(p)).ok());
    match turns {
        Some(t) if t.starts_with(b"1") => 1,
        _ => std::thread::available_parallelism().map_or(2, |n| n.get().min(4)),
    }
}

/// Hashes these files, some at the same time. Those that can't be read are missing after it.
fn hashes(
    files: &[usize],
    seen: &[Seen],
    threads: usize,
    one: impl Fn(&Seen) -> Option<Hash> + Sync,
) -> Vec<(usize, Hash)> {
    let next = AtomicUsize::new(0);
    let out = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(&i) = files.get(next.fetch_add(1, Relaxed)) {
                    if let Some(h) = one(&seen[i]) {
                        out.lock().unwrap_or_else(|e| e.into_inner()).push((i, h));
                    }
                }
            });
        }
    });
    out.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// Looks until done or cancelled, then gives what it has. Blocks.
pub fn copies(ask: &Ask, stop: &AtomicBool, going: &Going) -> Result<Copies, String> {
    let root = &ask.root;
    if is_system(root) {
        return Err("The system's own folders /proc, /sys and /dev are left alone".into());
    }
    let home = drive(root, AtFlags::empty())
        .map_err(|e| format!("{} could not be opened: {e}", root.display()))?;
    let threads = readers(home);
    let (bad, limited) = (Trouble::default(), AtomicBool::new(false));
    let seen = Mutex::new(vec![]);
    let look = |entry: Result<ignore::DirEntry, ignore::Error>| {
        if stop.load(Relaxed) || limited.load(Relaxed) {
            return WalkState::Quit;
        }
        let e = match entry {
            Ok(e) => e,
            Err(e) => {
                if let Some((path, why)) = trouble(&e) {
                    bad.add(path.unwrap_or_else(|| root.clone()), why);
                }
                return WalkState::Continue;
            }
        };
        if e.depth() == 0 {
            return WalkState::Continue;
        }
        let (name, path) = (e.file_name().as_bytes(), e.path());
        // Unfinished work of this program, and the trash of other drives.
        let own = name.starts_with(b".fm-") || name.starts_with(b".Trash");
        if own || !ask.hidden && name.first() == Some(&b'.') {
            return WalkState::Skip;
        }
        let kind = e.file_type();
        if kind.is_some_and(|t| t.is_dir()) {
            let left_out = LEFT_OUT.iter().any(|x| x.as_bytes() == name);
            if left_out || path == ask.trash || is_system(path) {
                return WalkState::Skip;
            }
            if drive(path, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|d| d != home) {
                bad.add(path.to_owned(), "is another drive".into());
                return WalkState::Skip;
            }
            return WalkState::Continue;
        }
        if !kind.is_some_and(|t| t.is_file()) {
            return WalkState::Continue;
        }
        going.looked.fetch_add(1, Relaxed);
        // Gone since its name was read: no longer a file here.
        let Ok(m) = path.symlink_metadata() else {
            return WalkState::Continue;
        };
        if m.is_file() && m.size() >= ask.least.max(1) {
            let below = path.strip_prefix(root).unwrap_or(path);
            let new = Seen {
                path: below.as_os_str().as_bytes().to_vec(),
                size: m.size(),
                ino: m.ino(),
                time: (m.mtime(), m.mtime_nsec()),
                linked: m.nlink() > 1,
            };
            let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
            if seen.len() == MOST {
                limited.store(true, Relaxed);
                return WalkState::Quit;
            }
            seen.push(new);
        }
        WalkState::Continue
    };
    ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .follow_links(false)
        .threads(threads.max(2))
        .build_parallel()
        .run(|| Box::new(look));

    let mut seen = seen.into_inner().unwrap_or_else(|e| e.into_inner());
    // Of one file with several names only one is kept.
    seen.sort_unstable_by(|a, b| {
        let key = |s: &Seen| (Reverse(s.size), s.ino);
        key(a)
            .cmp(&key(b))
            .then_with(|| listing::natural_cmp(&a.path, &b.path))
    });
    seen.dedup_by_key(|s| s.ino);
    // Now those of one size are next to each other, the largest first.
    let mut wanted = vec![];
    let mut at = 0;
    for same in seen.chunk_by(|a, b| a.size == b.size) {
        if same.len() > 1 {
            wanted.extend(at..at + same.len());
        }
        at += same.len();
    }
    let read = |f: &Seen, most: u64| {
        hash(root, f, most, stop, going).unwrap_or_else(|e| {
            if e.kind() != io::ErrorKind::NotFound {
                let why = match e.kind() {
                    io::ErrorKind::PermissionDenied => {
                        "you don't have permission to read it".into()
                    }
                    _ => e.to_string(),
                };
                bad.add(root.join(OsStr::from_bytes(&f.path)), why);
            }
            None
        })
    };
    let bytes = |all: &[usize], most: u64| all.iter().map(|&i| seen[i].size.min(most)).sum::<u64>();
    let mut groups: Vec<Vec<usize>> = vec![];
    let mut alike = |hashes: Vec<(usize, Hash)>, longer: &dyn Fn(u64) -> bool| {
        let mut by: HashMap<(u64, Hash), Vec<usize>> = HashMap::new();
        for (i, h) in hashes {
            by.entry((seen[i].size, h)).or_default().push(i);
        }
        let mut more = vec![];
        for ((size, _), all) in by {
            match longer(size) {
                _ if all.len() < 2 => {}
                true => more.extend(all),
                false => groups.push(all),
            }
        }
        // The largest first again.
        more.sort_unstable();
        more
    };
    going.all.store(bytes(&wanted, HEAD), Relaxed);
    let heads = hashes(&wanted, &seen, threads, |f| read(f, HEAD));
    let longer = alike(heads, &|size| size > HEAD);
    if !stop.load(Relaxed) {
        going.all.fetch_add(bytes(&longer, u64::MAX), Relaxed);
        let whole = hashes(&longer, &seen, threads, |f| read(f, u64::MAX));
        alike(whole, &|_| false);
    }

    let mut groups: Vec<Group> = groups
        .into_iter()
        .map(|all| {
            let mut files: Vec<&Seen> = all.iter().map(|&i| &seen[i]).collect();
            files.sort_by(|a, b| listing::natural_cmp(&a.path, &b.path));
            Group {
                size: files[0].size,
                files: files
                    .into_iter()
                    .map(|f| Copy {
                        path: OsStr::from_bytes(&f.path).into(),
                        mtime: f.time.0,
                        linked: f.linked,
                    })
                    .collect(),
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        let key = |g: &Group| (Reverse(g.spare()), Reverse(g.size));
        let path = |g: &Group| g.files[0].path.clone();
        key(a).cmp(&key(b)).then_with(|| path(a).cmp(&path(b)))
    });
    let (skipped, list) = bad.0.into_inner().unwrap_or_else(|e| e.into_inner());
    Ok(Copies {
        groups,
        looked: going.looked.load(Relaxed),
        stopped: stop.load(Relaxed),
        limited: limited.load(Relaxed),
        skipped,
        list,
    })
}
