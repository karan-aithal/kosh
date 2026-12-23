//! A list of all names on a drive, so that a search has something to show at once. It is only
//! ever as good as on the day it was made: `up_to` still goes through the drive itself, and
//! what it finds there takes the place of what came from here.
use crate::{drive, is_system};
use rustix::fs::{fstatvfs, AtFlags};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Arc, Mutex, MutexGuard, OnceLock,
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// Unset, as in tests, there are no lists.
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// The first line of a list. After it, for each folder: its path below the drive, and for each
/// thing in it a letter for what it is and its name. A zero byte ends each of them, because
/// names can hold anything else, and one more ends the folder.
const FIRST: &str = "names of files 1";

/// For tests: a folder that counts as a drive of its own.
#[doc(hidden)]
pub static TEST_DRIVE: OnceLock<PathBuf> = OnceLock::new();

struct Job {
    names: AtomicU64,
    stop: AtomicBool,
}
/// The lists being made. Held while a list is put in place or removed.
static JOBS: Mutex<Vec<(String, Arc<Job>)>> = Mutex::new(Vec::new());
fn jobs() -> MutexGuard<'static, Vec<(String, Arc<Job>)>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where to keep the lists. Drives without one are searched as always.
pub fn keep_lists(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// A drive as it is mounted now.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub root: PathBuf,
    /// Its own number, which it keeps when it is plugged in again.
    id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    /// So many names so far.
    pub making: Option<u64>,
    /// When it was made, in seconds since 1970, and its size in bytes.
    pub made: Option<(i64, u64)>,
}

impl Drive {
    /// The one a file or folder is on. `None` if it could not be told from another one later.
    pub fn of(path: &Path) -> Option<Drive> {
        let path = fs::canonicalize(path).ok()?;
        if let Some(root) = TEST_DRIVE.get().filter(|t| path.starts_with(t)) {
            return Some(Drive {
                root: root.clone(),
                id: "test".into(),
            });
        }
        let on = |p: &Path| drive(p, AtFlags::SYMLINK_NOFOLLOW).ok();
        let this = on(&path)?;
        let same = path.ancestors().take_while(|a| on(a) == Some(this));
        let root = same.last()?.to_owned();
        let file = File::open(&root).ok()?;
        let dev = file.metadata().ok()?.dev();
        let known = fs::read_dir("/dev/disk/by-uuid").into_iter().flatten();
        let uuid = known.flatten().find_map(|e| {
            let is = fs::metadata(e.path()).ok()?.rdev() == dev;
            is.then(|| e.file_name().into_string().ok())?
        });
        let id = match (uuid, this.0, fstatvfs(&file).ok()?.f_fsid) {
            (Some(u), ..) => u,
            // No device of its own, as with btrfs. Its number is made of the drive's, then.
            (None, 0, n) if n != 0 => format!("f{n:x}"),
            _ => return None,
        };
        Some(Drive { root, id })
    }

    fn file(&self) -> Option<PathBuf> {
        // The number of a drive is data from outside.
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        let ok = self.id.bytes().all(plain) && !self.id.is_empty();
        DIR.get().filter(|_| ok).map(|d| d.join(&self.id))
    }

    pub fn state(&self) -> State {
        let of = |f: PathBuf| Some((open(&f)?.1, fs::metadata(f).ok()?.len()));
        let jobs = jobs();
        let job = jobs.iter().find(|j| j.0 == self.id);
        State {
            making: job.map(|j| j.1.names.load(Relaxed)),
            made: self.file().and_then(of),
        }
    }

    /// Goes through the whole drive. The old list stays until the new one is complete.
    /// Does nothing if one is being made already.
    pub fn make_list(&self) -> io::Result<()> {
        let to = self
            .file()
            .ok_or_else(|| io::Error::other("this drive has no usable number"))?;
        let job = Arc::new(Job {
            names: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        {
            let mut jobs = jobs();
            if jobs.iter().any(|j| j.0 == self.id) {
                return Ok(());
            }
            jobs.push((self.id.clone(), job.clone()));
        }
        let new = to.with_file_name(format!("{}.new", self.id));
        let done = self.write(&new, &job);
        let mut jobs = jobs();
        jobs.retain(|j| !Arc::ptr_eq(&j.1, &job));
        let done = done.and_then(|()| match job.stop.load(Relaxed) {
            true => fs::remove_file(&new),
            false => fs::rename(&new, &to),
        });
        if done.is_err() {
            let _ = fs::remove_file(&new);
        }
        done
    }

    /// Also stops one that is being made.
    pub fn remove_list(&self) -> io::Result<()> {
        let mut jobs = jobs();
        if let Some(i) = jobs.iter().position(|j| j.0 == self.id) {
            jobs.remove(i).1.stop.store(true, Relaxed);
        }
        match self.file().map(fs::remove_file) {
            Some(Err(e)) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn write(&self, new: &Path, job: &Job) -> io::Result<()> {
        if let Some(dir) = new.parent() {
            DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        let _ = fs::remove_file(new); // from when the power went, perhaps
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(new)?;
        let mut out = BufWriter::with_capacity(1 << 18, file);
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_secs());
        write!(out, "{FIRST}\n{now}\n")?;
        let home = drive(&self.root, AtFlags::empty())?;
        let mut left = vec![PathBuf::new()];
        while let Some(below) = left.pop() {
            let all = match fs::read_dir(self.root.join(&below)) {
                Err(e) if below.as_os_str().is_empty() => return Err(e),
                // The search itself comes here again and says so.
                Err(_) => continue,
                Ok(all) => all,
            };
            out.write_all(below.as_os_str().as_bytes())?;
            out.write_all(&[0])?;
            for e in all.map_while(Result::ok) {
                if job.stop.load(Relaxed) {
                    return Ok(());
                }
                let name = e.file_name();
                let letter = match e.file_type() {
                    Ok(t) if t.is_dir() => {
                        let path = e.path();
                        let here = drive(&path, AtFlags::SYMLINK_NOFOLLOW);
                        if here.is_ok_and(|d| d == home) && !is_system(&path) {
                            left.push(below.join(&name));
                        }
                        b'd'
                    }
                    Ok(t) if t.is_file() => b'f',
                    _ => b'o',
                };
                out.write_all(&[letter])?;
                out.write_all(name.as_bytes())?;
                out.write_all(&[0])?;
                job.names.fetch_add(1, Relaxed);
            }
            out.write_all(&[0])?;
        }
        // Unplugged meanwhile, it would seem to be nearly empty.
        if Drive::of(&self.root).as_ref() != Some(self) {
            return Err(io::Error::other("the drive is not there any more"));
        }
        out.into_inner()?.sync_all()
    }
}

/// The list, and when it was made.
fn open(file: &Path) -> Option<(BufReader<File>, i64)> {
    let mut r = BufReader::with_capacity(1 << 18, File::open(file).ok()?);
    let (mut first, mut made) = (vec![], vec![]);
    r.read_until(b'\n', &mut first).ok()?;
    r.read_until(b'\n', &mut made).ok()?;
    let made = std::str::from_utf8(&made).ok()?.trim_end().parse().ok()?;
    (first.trim_ascii_end() == FIRST.as_bytes()).then_some((r, made))
}

/// What the list of a drive has below one folder.
pub(crate) struct Below {
    from: BufReader<File>,
    /// The folder, as a path below the drive.
    folder: Vec<u8>,
    pub made: i64,
}

impl Below {
    pub fn new(folder: &Path) -> Option<Below> {
        DIR.get()?;
        let drive = Drive::of(folder)?;
        let (from, made) = open(&drive.file()?)?;
        let folder = fs::canonicalize(folder).ok()?;
        let folder = folder.strip_prefix(&drive.root).ok()?;
        Some(Below {
            from,
            folder: folder.as_os_str().as_bytes().to_vec(),
            made,
        })
    }

    /// Gives `each` the path below the folder, where the name begins in it, and whether it is a
    /// folder or a file, until that returns false. `enter` is asked for each folder on the way.
    pub fn read(
        mut self,
        enter: impl Fn(&[u8]) -> bool,
        mut each: impl FnMut(&[u8], usize, bool, bool) -> bool,
    ) -> io::Result<()> {
        let (mut path, mut one) = (vec![], vec![]);
        loop {
            path.clear();
            if self.from.read_until(0, &mut path)? == 0 {
                return Ok(());
            }
            path.pop();
            let below = match path.strip_prefix(self.folder.as_slice()) {
                Some(rest) if self.folder.is_empty() || rest.is_empty() => Some(rest),
                Some(rest) => rest.strip_prefix(b"/"),
                None => None,
            };
            let below = below.filter(|b| b.is_empty() || b.split(|c| *c == b'/').all(&enter));
            let mut whole = below.unwrap_or_default().to_vec();
            if !whole.is_empty() {
                whole.push(b'/');
            }
            let at = whole.len();
            loop {
                one.clear();
                self.from.read_until(0, &mut one)?;
                // The end of this folder, or of a list that is damaged.
                let [letter, name @ .., 0] = one.as_slice() else {
                    break;
                };
                if below.is_some() {
                    whole.extend_from_slice(name);
                    if !each(&whole, at, *letter == b'd', *letter == b'f') {
                        return Ok(());
                    }
                    whole.resize(at, 0);
                }
            }
        }
    }
}
