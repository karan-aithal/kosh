//! Keeps the text of documents, so that the next search need not take them apart again.
//! Each document has one file in a folder of its own, named after everything that tells whether
//! it is still the same. Whatever goes wrong here only means that the document is read again.
use rustix::fs::fstatvfs;
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Unset, as in tests, nothing is kept.
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// In bytes on the drive. 0 is off.
static MOST: AtomicU64 = AtomicU64::new(0);
/// What may still be written before old texts have to go, and the limit that was reckoned with.
/// Held while the folder is changed.
static ROOM: Mutex<(u64, u64)> = Mutex::new((0, 0));
/// A file changed again so soon could keep its time: drives count in up to 2 seconds.
const SETTLED: Duration = Duration::from_secs(3);
/// Before the text: whether some is missing, and a sum over both.
const HEAD: usize = 9;

/// Where to keep texts and how much. Does not wait; `tidy_texts` makes it true for what is there.
pub fn keep_texts(dir: PathBuf, most: u64) {
    let _ = DIR.set(dir);
    MOST.store(most, Relaxed);
}

/// Removes the oldest texts above the limit, or all of them if none are to be kept.
pub fn tidy_texts() -> io::Result<()> {
    remove(MOST.load(Relaxed))
}

pub fn clear_texts() -> io::Result<()> {
    remove(0)
}

/// How much is kept, in bytes on the drive.
pub fn kept_texts() -> io::Result<u64> {
    Ok(DIR
        .get()
        .map_or(Ok(vec![]), |d| all(d))?
        .iter()
        .map(|f| f.1)
        .sum())
}

fn remove(most: u64) -> io::Result<()> {
    let mut room = ROOM.lock().unwrap_or_else(|e| e.into_inner());
    *room = (0, 0);
    DIR.get().map_or(Ok(()), |d| trim(d, most, 0).map(drop))
}

fn on_drive(len: u64) -> u64 {
    len.max(1).next_multiple_of(4096)
}

/// When it was last used, its size, and where it is.
fn all(dir: &Path) -> io::Result<Vec<(SystemTime, u64, PathBuf)>> {
    let mut found = vec![];
    let files = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
        r => r?,
    };
    for f in files {
        let f = f?;
        match f.metadata() {
            Ok(m) if m.is_file() => found.push((m.modified()?, on_drive(m.len()), f.path())),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(found)
}

/// Makes room for `need` bytes and returns how much is free with them in place. When something
/// has to go, a tenth goes, so that this does not happen for each file.
fn trim(dir: &Path, most: u64, need: u64) -> io::Result<u64> {
    let mut files = all(dir)?;
    let mut sum = need + files.iter().map(|f| f.1).sum::<u64>();
    if sum > most {
        files.sort_unstable();
        for (_, size, path) in files {
            if sum <= most - most / 10 {
                break;
            }
            fs::remove_file(path)?;
            sum -= size;
        }
    }
    Ok(most.saturating_sub(sum))
}

/// The name under which the text of this very content is kept.
pub(crate) fn name(file: &File) -> Option<String> {
    if MOST.load(Relaxed) == 0 {
        return None;
    }
    let m = file.metadata().ok()?;
    // Unlike the number of the device, this stays with most drives when they are plugged in again.
    let drive = match fstatvfs(file).ok()?.f_fsid {
        0 => format!("d{:x}", m.dev()),
        id => format!("{id:x}"),
    };
    Some(format!(
        "{}-{drive}-{:x}-{:x}-{}.{}-{}.{}",
        worker::TEXTS,
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    ))
}

fn sum(cut: u8, text: &[u8]) -> [u8; 8] {
    let mut h = DefaultHasher::new();
    (cut, text).hash(&mut h);
    h.finish().to_le_bytes()
}

/// The text, and whether some of it is missing.
pub(crate) fn get(name: &str, most: u32) -> Option<(String, bool)> {
    let f = File::open(DIR.get()?.join(name)).ok()?;
    let mut all = vec![];
    let limit = u64::from(most) + HEAD as u64;
    (&f).take(limit).read_to_end(&mut all).ok()?;
    let (head, text) = all.split_at_checked(HEAD)?;
    // Half written when the power went, for one.
    if head[1..] != sum(head[0], text) {
        return None;
    }
    let _ = f.set_modified(SystemTime::now()); // the ones not used for longest go first
    let cut = head[0] != 0;
    all.drain(..HEAD);
    Some((String::from_utf8(all).ok()?, cut))
}

/// `file` is the document, still open. `name` is from before it was read.
pub(crate) fn put(file: &File, name: &str, text: &str, cut: bool) {
    let settled = || {
        let m = file.metadata().ok()?;
        let last = Duration::from_secs(m.mtime().max(m.ctime()).try_into().ok()?);
        let age = SystemTime::now().duration_since(UNIX_EPOCH + last).ok()?;
        Some(age > SETTLED)
    };
    // Changed while it was read, or perhaps right after without a trace.
    if settled() != Some(true) || self::name(file).as_deref() != Some(name) {
        return;
    }
    if let Some(dir) = DIR.get() {
        let _ = write(dir, name, text, cut.into());
    }
}

fn write(dir: &Path, name: &str, text: &str, cut: u8) -> io::Result<()> {
    let mut room = ROOM.lock().unwrap_or_else(|e| e.into_inner());
    // Only now: it may have been switched off and cleared meanwhile.
    let most = MOST.load(Relaxed);
    let need = on_drive((HEAD + text.len()) as u64);
    if need > most / 2 {
        return Ok(());
    }
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let left = match *room {
        (left, m) if m == most && left >= need => left - need,
        _ => trim(dir, most, need)?,
    };
    *room = (left, most);
    let tmp = dir.join("new");
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    let done = f
        .write_all(&[cut])
        .and_then(|()| f.write_all(&sum(cut, text.as_bytes())))
        .and_then(|()| f.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&tmp, dir.join(name)));
    if done.is_err() {
        let _ = fs::remove_file(&tmp); // a full drive, for one
    }
    done
}
