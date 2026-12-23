//! Reading files that may be made to attack the program that reads them.
//!
//! `text` starts the program `worker` for one file, inside bubblewrap: it sees itself, the C
//! library and nothing else, no other file, no network, no other process. The file arrives open,
//! as its input. Before it looks at the file the worker gives up everything it does not need
//! (`inside`). What it answers is not trusted either.
mod inside;
pub use inside::{serve, Answer};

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
    let job = ["text".to_owned(), most.to_string()];
    let (text, cut) = ask(worker, &job, file, most, MOST_TIME, cancel)?;
    let text = String::from_utf8(text).map_err(|_| Trouble::Nonsense)?;
    Ok((text, cut))
}

/// Where the program is when it was built or installed beside this one.
pub fn beside() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("worker"))
}

/// Ends with the worker, however `ask` ends.
struct Ended(Child);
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
    if m.len() > MOST_INPUT {
        return Err(Trouble::TooLarge);
    }
    let end = Instant::now() + time;
    let mut child = command(worker, job)?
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

/// Bubblewrap with an empty world in which there is only the worker and what it is linked to.
fn command(worker: &Path, job: &[String]) -> Result<Command, Trouble> {
    let missing = |what: &str| Trouble::NoSandbox(format!("{what} was not found"));
    if !worker.is_file() {
        return Err(missing("the program that reads documents"));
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
    c.arg("--ro-bind").arg(worker).arg("/worker");
    c.args(["--remount-ro", "/", "--", "/worker"]).args(job);
    Ok(c)
}
