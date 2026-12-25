//! Reading files that may be made to attack the program that reads them.
//!
//! `text` starts the program `worker` for one file, inside bubblewrap: it sees itself, the C
//! library and nothing else, no other file, no network, no other process. The file arrives open,
//! as its input. Before it looks at the file the worker gives up everything it does not need
//! (`inside`). What it answers is not trusted either.
//!
//! The box and the lock are also used by the helper that suggests folders, see `classify`.
mod inside;
pub use inside::{close_from, lock, serve, Answer, Limits};

use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    io::Errno,
};
use std::{
    ffi::OsStr,
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Longer files are not read.
pub const MOST_INPUT: u64 = 50_000_000;
/// To be raised whenever the text of a document comes out differently: texts are kept.
pub const TEXTS: u32 = 1;
/// Bytes of an answer of `facts`.
const MOST_FACTS: u32 = 8192;
/// The name in the box of a font for the letters in drawings.
#[doc(hidden)]
pub const FONT: &str = "/font";
/// The first of these that is there.
const FONTS: [&str; 5] = [
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
];
/// Bytes in front of the points of a picture.
#[doc(hidden)]
pub const HEAD: usize = 20;
/// The longest a file may take.
pub const MOST_TIME: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// Nothing was read: it is never done without the sandbox.
    NoSandbox(String),
    Stopped,
    TooLarge,
    TooSlow,
    /// It crashed, was stopped by its limits, or did something forbidden.
    Crashed,
    /// It answered nonsense.
    Nonsense,
    /// What the worker says about the file, as in "is damaged".
    Refused(String),
}

/// To be read after the name of the file.
impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Trouble::NoSandbox(why) => {
                write!(
                    f,
                    "was not read, because the safety sandbox isn't working: {why}"
                )
            }
            Trouble::Stopped => write!(f, "was not read to its end"),
            Trouble::TooLarge => write!(f, "is larger than {} MB", MOST_INPUT / 1_000_000),
            Trouble::TooSlow => write!(
                f,
                "took longer than {} seconds to read",
                MOST_TIME.as_secs()
            ),
            Trouble::Crashed | Trouble::Nonsense => {
                write!(f, "could not be read: it is damaged or too complicated")
            }
            Trouble::Refused(why) => write!(f, "{}", why.escape_debug()),
        }
    }
}

/// The text of a document, at most `most` bytes, and whether there was more.
/// `file` has to be open for reading only. Blocks.
pub fn text(
    worker: &Path,
    file: File,
    most: u32,
    cancel: &dyn Fn() -> bool,
) -> Result<(String, bool), Trouble> {
    if file.metadata().is_ok_and(|m| m.len() > MOST_INPUT) {
        return Err(Trouble::TooLarge);
    }
    let job = ["text".to_owned(), most.to_string()];
    let (text, cut) = ask(worker, &[], &job, file, most, MOST_TIME, cancel)?;
    let text = String::from_utf8(text).map_err(|_| Trouble::Nonsense)?;
    Ok((text, cut))
}

/// What a picture or a piece of music says about itself. Written by strangers, like its file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// It names the camera it was made with.
    pub camera: bool,
    pub year: Option<u16>,
    /// Width and height.
    pub size: Option<(u32, u32)>,
    /// Of the whole album, if it says so. Empty if not there, as is the album.
    pub artist: String,
    pub album: String,
}

/// Reads at most `most` bytes from the start of the file: these things are at the front.
/// `file` has to be open for reading only. Blocks.
pub fn facts(
    worker: &Path,
    file: File,
    most: u64,
    cancel: &dyn Fn() -> bool,
) -> Result<Facts, Trouble> {
    let job = ["facts".to_owned(), most.to_string()];
    let (answer, _) = ask(worker, &[], &job, file, MOST_FACTS, MOST_TIME, cancel)?;
    let answer = String::from_utf8(answer).map_err(|_| Trouble::Nonsense)?;
    let mut f = Facts::default();
    for line in answer.lines() {
        match line.split_once(' ').ok_or(Trouble::Nonsense)? {
            ("camera", _) => f.camera = true,
            ("year", y) => f.year = y.parse().ok(),
            ("size", s) => {
                let s = s.split_once(' ');
                f.size = s.and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
            }
            ("artist", a) => f.artist = a.into(),
            ("album", a) => f.album = a.into(),
            _ => return Err(Trouble::Nonsense),
        }
    }
    Ok(f)
}

/// A picture, made small enough by the worker.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// Width and height in the file, and of this one.
    pub full: (u32, u32),
    pub size: (u32, u32),
    /// Not 0 if it is the first of an animation. Of a PDF file, how many pages it has.
    pub more: u32,
    /// Four bytes for each point: red, green, blue, and how solid it is.
    pub points: Vec<u8>,
}

/// What `picture` and `page` read.
#[doc(hidden)]
pub fn answer(full: (u32, u32), size: (u32, u32), more: u32, points: &[u8]) -> Answer {
    let head = [full.0, full.1, size.0, size.1, more];
    let head = head.iter().flat_map(|n| n.to_le_bytes());
    Ok((head.chain(points.iter().copied()).collect(), false))
}

/// Unpacks a picture. No side of what comes back is longer than `side`.
/// `file` has to be open for reading only. Blocks.
pub fn picture(
    worker: &Path,
    file: File,
    side: u16,
    cancel: &dyn Fn() -> bool,
) -> Result<Picture, Trouble> {
    let font = FONTS.iter().map(Path::new).find(|f| f.is_file());
    let files: Vec<_> = font.into_iter().map(|f| (f, FONT)).collect();
    let job = ["picture".to_owned(), side.to_string()];
    drawn(worker, &files, &job, file, side, cancel)
}

/// Draws one page of a PDF file, the first is 0. Also says how many there are.
/// Otherwise like `picture`.
pub fn page(
    worker: &Path,
    file: File,
    which: u32,
    side: u16,
    cancel: &dyn Fn() -> bool,
) -> Result<(Picture, u32), Trouble> {
    let job = ["page".to_owned(), which.to_string(), side.to_string()];
    let p = drawn(worker, &[], &job, file, side, cancel)?;
    match p.more {
        count if count > which => Ok((p, count)),
        _ => Err(Trouble::Nonsense),
    }
}

fn drawn(
    worker: &Path,
    files: &[(&Path, &str)],
    job: &[String],
    file: File,
    side: u16,
    cancel: &dyn Fn() -> bool,
) -> Result<Picture, Trouble> {
    if file.metadata().is_ok_and(|m| m.len() > MOST_INPUT) {
        return Err(Trouble::TooLarge);
    }
    let most = u32::from(side).pow(2).saturating_mul(4);
    let most = most.saturating_add(HEAD as u32);
    let (mut points, _) = ask(worker, files, job, file, most, MOST_TIME, cancel)?;
    let head = points.split_off(points.len().min(HEAD));
    let head = std::mem::replace(&mut points, head);
    let numbers: Vec<u32> = head
        .as_chunks()
        .0
        .iter()
        .map(|n| u32::from_le_bytes(*n))
        .collect();
    let [fw, fh, w, h, more] = numbers[..] else {
        return Err(Trouble::Nonsense);
    };
    // Whoever draws it relies on this.
    let fits = |n: u32| (1..=u32::from(side)).contains(&n);
    let sane = fits(w) && fits(h) && points.len() as u64 == u64::from(w) * u64::from(h) * 4;
    if !sane || fw == 0 || fh == 0 {
        return Err(Trouble::Nonsense);
    }
    Ok(Picture {
        full: (fw, fh),
        size: (w, h),
        more,
        points,
    })
}

/// Where the program is when it was built or installed beside this one.
pub fn beside() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("worker"))
}

/// A program in its box. It ends when this is dropped.
pub struct Ended(pub Child);
impl Drop for Ended {
    fn drop(&mut self) {
        // Bubblewrap takes what is inside with it.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[doc(hidden)]
pub fn ask(
    worker: &Path,
    files: &[(&Path, &str)],
    job: &[String],
    file: File,
    most: u32,
    time: Duration,
    cancel: &dyn Fn() -> bool,
) -> Result<(Vec<u8>, bool), Trouble> {
    let no = |why: String| Trouble::NoSandbox(why);
    // Pipes and devices could keep it waiting, and are no documents.
    let m = file
        .metadata()
        .map_err(|e| Trouble::Refused(e.to_string()))?;
    if !m.is_file() {
        return Err(Trouble::Refused("is not a regular file".into()));
    }
    let end = Instant::now() + time;
    let mut child = boxed(worker, files, job)?
        .stdin(file)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| no(format!("bubblewrap could not be started: {e}")))?;
    let mut out = child.stdout.take().ok_or_else(|| no("no pipe".into()))?;
    let _ended = Ended(child);

    let mut got: Vec<u8> = vec![];
    let mut part = vec![0; 64 << 10];
    loop {
        if cancel() {
            return Err(Trouble::Stopped);
        }
        if Instant::now() >= end {
            return Err(Trouble::TooSlow);
        }
        // "R" once it is locked in, then the kind of answer, its length, and the answer.
        if let [_, kind, a, b, c, d, rest @ ..] = got.as_slice() {
            let len = u32::from_le_bytes([*a, *b, *c, *d]);
            // Before room is made for it.
            if len > most.max(inside::MOST_REASON) {
                return Err(Trouble::Nonsense);
            }
            if let Some(answer) = rest.get(..len as usize) {
                return match (kind, String::from_utf8(answer.to_vec())) {
                    (0 | 1, _) if len <= most => Ok((answer.to_vec(), *kind == 1)),
                    (2, Ok(why)) if len <= inside::MOST_REASON => Err(Trouble::Refused(why)),
                    _ => Err(Trouble::Nonsense),
                };
            }
        }
        // Short waits, so that a cancel is noticed.
        let wait = Timespec {
            tv_sec: 0,
            tv_nsec: 20_000_000,
        };
        match poll(&mut [PollFd::new(&out, PollFlags::IN)], Some(&wait)) {
            Ok(0) | Err(Errno::INTR) => continue,
            Ok(_) => {}
            Err(e) => return Err(no(e.to_string())),
        }
        let n = out.read(&mut part).map_err(|_| Trouble::Crashed)?;
        if n == 0 {
            return Err(match got.first() {
                None => no("it did not start".into()),
                Some(_) => Trouble::Crashed,
            });
        }
        got.extend_from_slice(&part[..n]);
        if got[0] != b'R' {
            return Err(Trouble::Nonsense);
        }
    }
}

/// Bubblewrap with an empty world in which there is only this program, what it is linked to, and
/// these files, for reading only and with other names.
pub fn boxed(program: &Path, files: &[(&Path, &str)], job: &[String]) -> Result<Command, Trouble> {
    let missing = |what: &str| Trouble::NoSandbox(format!("{what} was not found"));
    if !program.is_file() {
        return Err(missing("a part of this program"));
    }
    // This program uses the same C library, so its own memory map says where it is.
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let libc = maps
        .lines()
        .filter_map(|l| l.find('/').map(|i| Path::new(&l[i..])))
        .find(|p| p.file_name() == Some(OsStr::new("libc.so.6")))
        .ok_or_else(|| missing("the C library"))?;
    // The place of the loader is written in every program.
    let loader = match std::env::consts::ARCH {
        "x86_64" => "/lib64/ld-linux-x86-64.so.2",
        "aarch64" => "/lib/ld-linux-aarch64.so.1",
        _ => return Err(missing("support for this processor")),
    };
    let mut c = Command::new("bwrap");
    c.args(["--unshare-all", "--die-with-parent", "--new-session"]);
    c.args(["--cap-drop", "ALL", "--clearenv", "--chdir", "/"]);
    for lib in ["libc.so.6", "libm.so.6", "libgcc_s.so.1"] {
        let lib = libc.with_file_name(lib);
        c.arg("--ro-bind-try").arg(&lib).arg(&lib);
    }
    c.args(["--ro-bind", loader, loader]);
    c.arg("--ro-bind").arg(program).arg("/worker");
    for (from, to) in files {
        c.arg("--ro-bind").arg(from).arg(to);
    }
    c.args(["--remount-ro", "/", "--", "/worker"]).args(job);
    Ok(c)
}
