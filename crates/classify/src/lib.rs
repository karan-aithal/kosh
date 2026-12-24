//! Suggests folders for documents the rules cannot place, by their text.
//!
//! The work is done by a program of its own, `classify`, in the same box as the one that reads
//! documents: no network, no file but the two of the model, no other program. It is told what the
//! folders are for, with texts of files the user put there, and then the text of one file at a time. All it can answer is the number of a
//! folder and a score. Whatever a text talks it into, there are no other words to say it with.
//!
//! This knows nothing of files on the drive, and nothing here can move one: the app asks, and the
//! user decides.
pub mod model;
pub mod ollama;

use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    io::Errno,
};
use std::{
    ffi::OsStr,
    fmt,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, ChildStdout, Stdio},
    time::{Duration, Instant},
};

/// Names of the model's files in the box.
pub const TOKENIZER: &str = "/tokenizer.json";
pub const TABLE: &str = "/model.safetensors";
/// Bytes of the text of one file.
pub const MOST_TEXT: usize = 4000;
pub const MOST_FOLDERS: usize = 1000;
/// Of all folders together.
pub const MOST_EXAMPLES: usize = 10_000;
/// The closest examples of a folder that count. With fewer, each still counts as one of so many:
/// a single one would mislead as often as it helps.
pub const CLOSEST: usize = 3;
/// Instead of the number of a folder: none of them.
pub const NONE: u32 = u32::MAX;
/// How alike a text and a folder have to be, from 0 to 1. Below it the helper answers `NONE`.
// ponytail: this and `LEAD` come from 92 made-up files. To be set from the owner's labels.
pub const ALIKE: f32 = 0.25;
/// How far the best folder has to be ahead of the next one. That is the score.
pub const LEAD: f32 = 0.07;

/// Loading takes about a second, and longer from a slow drive.
const START: Duration = Duration::from_secs(60);
const ANSWER: Duration = Duration::from_secs(10);

/// The only thing the helper can say about a file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Verdict {
    pub category: usize,
    pub score: f32,
}

/// Anything odd means "not sure".
pub fn accept(v: Option<Verdict>, categories: usize, threshold: f32) -> Option<usize> {
    v.filter(|v| {
        v.category < categories && v.score.is_finite() && v.score >= threshold && v.score <= 1.0
    })
    .map(|v| v.category)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    Stopped,
    /// It is never done without the sandbox.
    NoSandbox(String),
    /// Its files can't be used.
    Model,
    TooSlow,
    /// It crashed, was stopped by its limits, or did something forbidden.
    Crashed,
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Trouble::Stopped => write!(f, "it was stopped"),
            Trouble::NoSandbox(why) => write!(f, "the safety sandbox isn't working: {why}"),
            Trouble::Model => write!(f, "its files are damaged. Delete it and download it again"),
            Trouble::TooSlow => write!(f, "it took too long"),
            Trouble::Crashed => write!(f, "it broke off"),
        }
    }
}

/// What the helper is told about a file.
pub fn describe(name: &OsStr, folder: &OsStr, words: &str) -> String {
    let name = Path::new(name).file_stem().unwrap_or(name);
    let name = name.to_string_lossy().replace(['_', '-'], " ");
    format!("{name} | {} | {words}", folder.to_string_lossy())
}

fn cut(text: &str) -> &str {
    &text[..text.floor_char_boundary(MOST_TEXT)]
}

/// Its length, then itself.
fn parcel(text: &str) -> impl Iterator<Item = u8> + '_ {
    let text = cut(text);
    let len = text.len() as u32;
    len.to_le_bytes().into_iter().chain(text.bytes())
}

/// In the helper, before anything else: opens the two files of the model, and then gives up all
/// rights but to read the first of them, to compute and to answer.
#[doc(hidden)]
pub fn lock_in() -> Result<(&'static File, Vec<u8>), Box<dyn std::error::Error>> {
    worker::close_from(3)?;
    // The table comes first, so it is the one that stays open.
    // Never closed: the lock forbids that as well.
    let table = Box::leak(Box::new(File::open(TABLE)?));
    let tokenizer = fs::read(TOKENIZER)?;
    rustix::process::nice(19)?;
    worker::lock(&worker::Limits {
        memory: 1 << 30,
        seconds: 3600,
        kept: 1,
    })?;
    Ok((table, tokenizer))
}

/// The helper at work. It ends when this is dropped.
pub struct Helper {
    to: ChildStdin,
    from: ChildStdout,
    _ended: worker::Ended,
}

/// Where the program is when it was built or installed beside this one.
pub fn beside() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("classify"))
}

impl Helper {
    /// `folders` says for each what belongs in it, `examples` are texts of files with the number
    /// of the folder they belong in; `model` is the folder with its files. Blocks.
    pub fn start(
        program: &Path,
        model: &Path,
        folders: &[String],
        examples: &[(usize, String)],
        stop: &dyn Fn() -> bool,
    ) -> Result<Helper, Trouble> {
        let no = |e: String| Trouble::NoSandbox(e);
        let (tokenizer, table) = (model.join(&TOKENIZER[1..]), model.join(&TABLE[1..]));
        let files = [(&*tokenizer, TOKENIZER), (&*table, TABLE)];
        let mut child = worker::boxed(program, &files, &["serve".into()])
            .map_err(|e| match e {
                worker::Trouble::NoSandbox(why) => no(why),
                _ => Trouble::Crashed,
            })?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| no(format!("bubblewrap could not be started: {e}")))?;
        let pipes = (child.stdin.take(), child.stdout.take());
        let _ended = worker::Ended(child);
        let (Some(to), Some(from)) = pipes else {
            return Err(no("no pipe".into()));
        };
        // So that it can't keep this program waiting by not listening.
        fcntl_getfl(&to)
            .and_then(|f| fcntl_setfl(&to, f | OFlags::NONBLOCK))
            .map_err(|e| no(e.to_string()))?;
        let mut h = Helper { to, from, _ended };
        // First a sign that it is locked in, then one that the model works.
        match h.exchange(&[], START, stop) {
            Ok([b'R']) => {}
            Err(Trouble::Crashed) => return Err(no("it did not start".into())),
            Ok(_) => return Err(Trouble::Crashed),
            Err(e) => return Err(e),
        }
        let folders = &folders[..folders.len().min(MOST_FOLDERS)];
        let mut all = (folders.len() as u32).to_le_bytes().to_vec();
        all.extend(folders.iter().flat_map(|f| parcel(f)));
        let examples = &examples[..examples.len().min(MOST_EXAMPLES)];
        all.extend((examples.len() as u32).to_le_bytes());
        for (folder, text) in examples {
            all.extend((*folder as u32).to_le_bytes());
            all.extend(parcel(text));
        }
        match h.exchange(&all, START, stop)? {
            [b'M'] => Ok(h),
            [b'D'] => Err(Trouble::Model),
            _ => Err(Trouble::Crashed),
        }
    }

    /// Which folder this text is most like. After an error the helper is of no more use. Blocks.
    pub fn ask(&mut self, text: &str, stop: &dyn Fn() -> bool) -> Result<Option<Verdict>, Trouble> {
        let text: Vec<u8> = parcel(text).collect();
        let [a, b, c, d, score @ ..] = self.exchange::<8>(&text, ANSWER, stop)?;
        Ok(match u32::from_le_bytes([a, b, c, d]) {
            NONE => None,
            n => Some(Verdict {
                category: n as usize,
                score: f32::from_le_bytes(score),
            }),
        })
    }

    /// Sends this, and waits for an answer of exactly `N` bytes.
    fn exchange<const N: usize>(
        &mut self,
        mut out: &[u8],
        time: Duration,
        stop: &dyn Fn() -> bool,
    ) -> Result<[u8; N], Trouble> {
        let end = Instant::now() + time;
        let mut got = vec![];
        loop {
            if stop() {
                return Err(Trouble::Stopped);
            }
            if Instant::now() >= end {
                return Err(Trouble::TooSlow);
            }
            // Short waits, so that a stop is noticed.
            let wait = Timespec {
                tv_sec: 0,
                tv_nsec: 20_000_000,
            };
            let mut both = vec![PollFd::new(&self.from, PollFlags::IN)];
            if !out.is_empty() {
                both.push(PollFd::new(&self.to, PollFlags::OUT));
            }
            match poll(&mut both, Some(&wait)) {
                Ok(0) | Err(Errno::INTR) => continue,
                Ok(_) => {}
                Err(_) => return Err(Trouble::Crashed),
            }
            let answers = !both[0].revents().is_empty();
            if both.get(1).is_some_and(|p| !p.revents().is_empty()) {
                match self.to.write(out) {
                    Ok(n) => out = &out[n..],
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                    Err(_) => return Err(Trouble::Crashed),
                }
            }
            if answers {
                // One more than it should be, to notice it.
                let mut part = vec![0; N + 1 - got.len()];
                match self.from.read(&mut part) {
                    Ok(0) | Err(_) => return Err(Trouble::Crashed),
                    Ok(n) => got.extend_from_slice(&part[..n]),
                }
                if got.len() > N {
                    return Err(Trouble::Crashed);
                }
                if let Ok(all) = <[u8; N]>::try_from(&got[..]) {
                    return Ok(all);
                }
            }
        }
    }
}
