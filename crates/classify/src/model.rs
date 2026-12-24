//! The language model: fetched once, when the user presses a button, and never by itself.
//! The system's `curl` does it, so its encryption is kept up to date by the system. What arrives
//! has to have the size and the SHA-256 written here, else it is thrown away. Until then it has
//! another name, so a file with the right name is a whole one.
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fs::statvfs,
};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{self, Read, Seek, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    time::Duration,
};

pub const NAME: &str = "potion-multilingual-128M";
pub const SOURCE: &str = "huggingface.co/minishlab/potion-multilingual-128M";
pub const LICENCE: &str = "MIT";
const REVISION: &str = "73908c3438cf03b6a01bcb9611d62b23d0726f08";
/// Stays free on the drive.
const SPARE: u64 = 200 << 20;

struct Piece {
    name: &'static str,
    size: u64,
    sha256: &'static str,
}

const PIECES: [Piece; 2] = [
    Piece {
        name: "tokenizer.json",
        size: 18_616_131,
        sha256: "19f1909063da3cfe3bd83a782381f040dccea475f4816de11116444a73e1b6a1",
    },
    Piece {
        name: "model.safetensors",
        size: 512_361_560,
        sha256: "14b5eb39cb4ce5666da8ad1f3dc6be4346e9b2d601c073302fa0a31bf7943397",
    },
];

/// Of all files together.
pub fn size() -> u64 {
    PIECES.iter().map(|p| p.size).sum()
}

/// Where this model is kept, below the folder for all of them. Another revision is another one.
pub fn folder(models: &Path) -> PathBuf {
    models.join(format!("{NAME}-{}", &REVISION[..8]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    Ready,
    /// So many bytes are here. Can be none.
    Missing(u64),
}

/// By names and sizes, so it is quick.
pub fn stand(dir: &Path) -> Stand {
    stand_of(dir, &PIECES)
}

fn part(dir: &Path, p: &Piece) -> PathBuf {
    dir.join(format!("{}.part", p.name))
}

fn is_whole(dir: &Path, p: &Piece) -> bool {
    fs::metadata(dir.join(p.name)).is_ok_and(|m| m.is_file() && m.len() == p.size)
}

fn stand_of(dir: &Path, all: &[Piece]) -> Stand {
    if all.iter().all(|p| is_whole(dir, p)) {
        return Stand::Ready;
    }
    let here = all.iter().map(|p| match is_whole(dir, p) {
        true => p.size,
        false => fs::metadata(part(dir, p)).map_or(0, |m| m.len().min(p.size)),
    });
    Stand::Missing(here.sum())
}

#[derive(Debug)]
pub enum Trouble {
    Stopped,
    NoCurl,
    /// So many bytes have to be free.
    Space(u64),
    /// Not the file that is written here.
    Altered,
    /// In the words of `curl`.
    Net(String),
    /// Another window of the program is at it.
    Busy,
    Io(io::Error),
}

impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Trouble {
        Trouble::Io(e)
    }
}

impl Trouble {
    pub fn text(&self) -> String {
        match self {
            Trouble::Stopped => "Stopped. What has arrived is kept.".into(),
            Trouble::NoCurl => {
                "The program “curl” is missing. Install it with: sudo apt install curl".into()
            }
            Trouble::Space(n) => {
                let mb = n.div_ceil(1_000_000);
                format!("There is not enough room. {mb} MB have to be free.")
            }
            Trouble::Altered => {
                "What arrived is not the expected file, so it was thrown away.".into()
            }
            Trouble::Net(why) => format!("It broke off. What has arrived is kept. {why}"),
            Trouble::Busy => "Another window is busy with it.".into(),
            Trouble::Io(e) => format!("It could not be saved: {e}"),
        }
    }
}

/// One program at a time. Free again when the file is closed, also after a crash.
fn lock(dir: &Path) -> Result<File, Trouble> {
    let f = File::create(dir.join("lock"))?;
    // A program that this one is just starting holds a copy of it for a moment.
    for _ in 0..10 {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    Err(Trouble::Busy)
}

/// Fetches what is missing, and goes on where it broke off. Blocks for long. `seen` is the
/// number of bytes that are here.
pub fn fetch(dir: &Path, stop: &AtomicBool, seen: &AtomicU64) -> Result<(), Trouble> {
    let from = format!("https://{SOURCE}/resolve/{REVISION}");
    fetch_all(&from, dir, &PIECES, stop, seen)
}

fn fetch_all(
    from: &str,
    dir: &Path,
    all: &[Piece],
    stop: &AtomicBool,
    seen: &AtomicU64,
) -> Result<(), Trouble> {
    let mut b = DirBuilder::new();
    b.recursive(true).mode(0o700).create(dir)?;
    let _lock = lock(dir)?;
    if let Stand::Missing(have) = stand_of(dir, all) {
        let need = all.iter().map(|p| p.size).sum::<u64>() - have + SPARE;
        let on = statvfs(dir).map_err(io::Error::from)?;
        if on.f_bavail.saturating_mul(on.f_frsize) < need {
            return Err(Trouble::Space(need));
        }
    }
    let mut before = 0;
    for p in all {
        if !is_whole(dir, p) {
            get(from, dir, p, stop, |have| {
                seen.store(before + have, Relaxed);
            })?;
        }
        before += p.size;
        seen.store(before, Relaxed);
    }
    Ok(())
}

/// A file on its way.
struct Coming<F> {
    file: File,
    hash: Sha256,
    have: u64,
    tell: F,
}

impl<F: Fn(u64)> Coming<F> {
    fn count(&mut self, bytes: &[u8]) {
        self.hash.update(bytes);
        self.have += bytes.len() as u64;
        (self.tell)(self.have);
    }

    fn start_over(&mut self) -> io::Result<()> {
        self.file.set_len(0)?;
        self.file.rewind()?;
        (self.hash, self.have) = (Sha256::new(), 0);
        (self.tell)(0);
        Ok(())
    }
}

fn get(
    from: &str,
    dir: &Path,
    p: &Piece,
    stop: &AtomicBool,
    tell: impl Fn(u64),
) -> Result<(), Trouble> {
    let half = part(dir, p);
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    let mut c = Coming {
        file: o.open(&half)?,
        hash: Sha256::new(),
        have: 0,
        tell,
    };
    // What came before is read again: the sum is over the whole file.
    let mut buf = vec![0; 1 << 16];
    loop {
        if stop.load(Relaxed) {
            return Err(Trouble::Stopped);
        }
        match c.file.read(&mut buf)? {
            0 => break,
            n => c.count(&buf[..n]),
        }
    }
    if c.have > p.size {
        c.start_over()?;
    }
    let url = format!("{from}/{}", p.name);
    let mut right = true;
    if c.have < p.size {
        right = load(&url, p.size, &mut c, stop)?;
    }
    let got = c.hash.finalize();
    let got = got.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    if !right || got != p.sha256 {
        fs::remove_file(&half)?;
        return Err(Trouble::Altered);
    }
    c.file.sync_all()?;
    fs::rename(&half, dir.join(p.name))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

/// The rest of the file, up to `size`. False if there is more than that.
fn load<F: Fn(u64)>(
    url: &str,
    size: u64,
    c: &mut Coming<F>,
    stop: &AtomicBool,
) -> Result<bool, Trouble> {
    // Tests have a server of their own, without encryption.
    let only = if cfg!(test) { "=http" } else { "=https" };
    let mut cmd = Command::new("curl");
    // First of all: no settings of the user. No time limit, but it has to move.
    cmd.args(["-q", "--silent", "--show-error", "--fail", "--location"]);
    // What has arrived is not held back.
    cmd.arg("--no-buffer");
    cmd.args(["--proto", only, "--proto-redir", only, "--max-redirs", "5"]);
    cmd.args(["--connect-timeout", "20", "--speed-limit", "1000"]);
    cmd.args(["--speed-time", "60", "--continue-at", &c.have.to_string()]);
    cmd.args(["--", url])
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    let run = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = run.map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Trouble::NoCurl,
        _ => e.into(),
    })?;
    let done = take(&mut child, size, c, stop);
    if !matches!(done, Ok(true)) {
        let _ = child.kill();
    }
    let out = child.wait_with_output()?;
    if !done? {
        return Ok(false);
    }
    match out.status.code() {
        Some(0) if c.have == size => Ok(true),
        Some(0) => Err(Trouble::Net("The server sent too little.".into())),
        // It can't go on in the middle.
        Some(33) if c.have > 0 => {
            c.start_over()?;
            load(url, size, c, stop)
        }
        _ => {
            let why = String::from_utf8_lossy(&out.stderr);
            let why = why.trim().chars().filter(|c| !c.is_control());
            Err(Trouble::Net(why.take(200).collect()))
        }
    }
}

/// Everything `curl` gives, into the file. False if it is too much.
fn take<F: Fn(u64)>(
    child: &mut Child,
    size: u64,
    c: &mut Coming<F>,
    stop: &AtomicBool,
) -> Result<bool, Trouble> {
    let from = child.stdout.take();
    let mut from = from.ok_or(io::Error::from(io::ErrorKind::BrokenPipe))?;
    let mut buf = vec![0; 1 << 16];
    let wait = Timespec {
        tv_sec: 0,
        tv_nsec: 200_000_000,
    };
    loop {
        // Also while nothing comes.
        if stop.load(Relaxed) {
            return Err(Trouble::Stopped);
        }
        let mut one = [PollFd::new(&from, PollFlags::IN)];
        match poll(&mut one, Some(&wait)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => continue,
            r => r.map_err(io::Error::from)?,
        };
        let n = match from.read(&mut buf)? {
            0 => return Ok(true),
            n => n,
        };
        if c.have + n as u64 > size {
            return Ok(false);
        }
        c.file.write_all(&buf[..n])?;
        c.count(&buf[..n]);
    }
}

/// Takes the model away again: its own files, by name, and the folder if nothing else is in it.
pub fn remove(dir: &Path) -> Result<(), Trouble> {
    remove_all(dir, &PIECES)
}

fn remove_all(dir: &Path, all: &[Piece]) -> Result<(), Trouble> {
    let _lock = lock(dir)?;
    let own = all.iter().flat_map(|p| [dir.join(p.name), part(dir, p)]);
    for f in own.chain([dir.join("lock")]) {
        match fs::remove_file(f) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    match fs::remove_dir(dir) {
        Err(e) if e.kind() != io::ErrorKind::DirectoryNotEmpty => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
