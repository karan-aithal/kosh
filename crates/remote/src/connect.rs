//! One shared connection to a server: a running `ssh` that others can join through its socket.
//!
//! Each connection has a thread, which waits for `ssh` and for the questions it asks. The
//! folder of the sockets can only be entered by this user.
use crate::{hosts, question::plain, Address, Question, ASK};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    process::{
        kill_process_group, pidfd_open, waitid, Pid, PidfdFlags, Signal, WaitId, WaitIdOptions,
    },
};
use std::{
    ffi::OsString,
    fs, io,
    io::{Read, Write},
    net::Shutdown,
    os::unix::{
        fs::DirBuilderExt,
        net::{UnixListener, UnixStream},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub enum Event {
    /// The number is given again when the question is over. Then which `ssh` asks: there is one for
    /// each server on the way, and they can ask the same.
    Ask(u64, u32, Question, Reply),
    /// Answered, or nobody waits for the answer any more.
    Over(u64),
    /// Signed in.
    Ready(Way),
    /// Always the last one.
    Ended(End),
}

/// How to get to the files.
pub enum Way {
    /// The socket others join through.
    Ssh(PathBuf),
    Files(Box<crate::Sftp>),
}

#[derive(Debug, PartialEq)]
pub enum End {
    /// By the user.
    Stopped,
    /// Was ready before. With the last words of `ssh`.
    Lost(String),
    Failed(Failure),
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    NoSuchName,
    /// Refused or timed out.
    NoAnswer,
    ChangedKey,
    /// Unknown, and the user's settings forbid asking.
    UnknownKey,
    /// The ways of signing in that the server allows.
    Refused(String),
    /// Anything else.
    Other(String),
}

/// Where the answer goes. Dropped without one, nothing was answered.
pub struct Reply(pub(crate) UnixStream);

impl Reply {
    /// The text is not kept.
    pub fn answer(mut self, text: &str) -> io::Result<()> {
        let mut all = Zeroizing::new(Vec::with_capacity(text.len() + 1));
        all.push(b'=');
        all.extend_from_slice(text.as_bytes());
        self.0.write_all(&all)
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// Ends when dropped.
pub struct Connection {
    /// The thread sees it close.
    pub(crate) stop: UnixStream,
    pub(crate) thread: JoinHandle<()>,
}

impl Connection {
    /// Ends all of them, and waits a moment for it.
    pub fn finish(all: Vec<Connection>) {
        let threads: Vec<_> = all.into_iter().map(|c| (drop(c.stop), c.thread)).collect();
        let until = Instant::now() + Duration::from_millis(1500);
        while threads.iter().any(|t| !t.1.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Starts connecting. `helper` is the program `askpass`, `config` is read in place of the usual
/// settings. `tell` is called from the connection's own thread.
pub fn connect(
    to: &Address,
    config: Option<PathBuf>,
    helper: PathBuf,
    mut tell: impl FnMut(Event) + Send + 'static,
) -> io::Result<Connection> {
    if to.is_web() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    crate::no_dumps()?;
    let (mine, stop) = UnixStream::pair()?;
    let to = to.clone();
    let thread = std::thread::Builder::new()
        .name("connection".into())
        .spawn(move || {
            let end = run(&to, config.as_deref(), &helper, &stop, &mut tell);
            let other = |e: io::Error| End::Failed(Failure::Other(e.to_string()));
            tell(Event::Ended(end.unwrap_or_else(other)));
        })?;
    Ok(Connection { stop: mine, thread })
}

/// A folder of its own for one connection. Its path must stay short: sockets allow 108 bytes.
struct Private(PathBuf);

impl Private {
    fn new() -> io::Result<Private> {
        let base = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty());
        let base = base.map_or_else(std::env::temp_dir, PathBuf::from);
        let mut n = 0;
        loop {
            let d = base.join(format!("fm-{}-{n}", std::process::id()));
            // Fails if anything is there, a link too.
            match fs::DirBuilder::new().mode(0o700).create(&d) {
                Ok(()) => return Ok(Private(d)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 10_000 => n += 1,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        for f in ["ask", "ssh"] {
            let _ = fs::remove_file(self.0.join(f));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

/// Fixed whatever the user's settings say. None of them makes `ssh` less strict.
const ALWAYS: &[&str] = &[
    "ControlMaster=yes",
    "ControlPersist=no",
    "ForkAfterAuthentication=no",
    "ForwardAgent=no",
    "ForwardX11=no",
    "ClearAllForwardings=yes",
    "Tunnel=no",
    "PermitLocalCommand=no",
    "RemoteCommand=none",
    // Questions come to us, and so do the reasons for a failure.
    "BatchMode=no",
    "LogLevel=INFO",
    // Only a key the user agreed to is written to `known_hosts`.
    "UpdateHostKeys=no",
    "ConnectTimeout=20",
    "ServerAliveInterval=15",
    "ServerAliveCountMax=3",
];

/// For an `ssh` that joins the connection behind this socket. Only ever through the socket: by
/// itself it would make a new connection if that one has gone, and ask again.
pub fn joining(socket: &Path) -> Vec<OsString> {
    let words = "-F none -o ControlMaster=no -o BatchMode=yes -o ProxyCommand=false -S";
    let words = words.split(' ').map(OsString::from);
    words.chain([socket.into()]).collect()
}

/// The same for a terminal. `run` is a command for the shell there, in place of a plain sign-in.
pub fn terminal(socket: &Path, run: Option<OsString>) -> Vec<OsString> {
    // The language as Ubuntu's own settings send it, and no keys that `ssh` takes for itself:
    // a pasted text could hold them.
    let more = "-tt -e none -o SendEnv=LANG -o SendEnv=LC_* -- server";
    let more = more.split(' ').map(OsString::from);
    joining(socket).into_iter().chain(more).chain(run).collect()
}

/// `ssh` and all it started. Gone when dropped.
struct Running {
    child: Child,
    pid: Pid,
}

impl Running {
    /// Waits up to a second, then uses force. `Child` still holds the number, so it cannot
    /// belong to another program.
    fn end(&mut self) {
        let _ = kill_process_group(self.pid, Signal::TERM);
        let until = Instant::now() + Duration::from_secs(1);
        while !self.gone() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = kill_process_group(self.pid, Signal::KILL);
    }

    /// Without collecting it.
    fn gone(&self) -> bool {
        let how = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        !matches!(waitid(WaitId::Pid(self.pid), how), Ok(None))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.end();
        let _ = self.child.wait();
    }
}

fn run(
    to: &Address,
    config: Option<&Path>,
    helper: &Path,
    stop: &UnixStream,
    tell: &mut dyn FnMut(Event),
) -> io::Result<End> {
    if !helper.is_file() {
        return Err(io::Error::other(
            "the program “askpass” is missing beside the file manager",
        ));
    }
    let strict = hosts::settings(to, config)?.strict;
    let dir = Private::new()?;
    let (ask, socket) = (dir.0.join("ask"), dir.0.join("ssh"));
    let listener = UnixListener::bind(&ask)?;
    listener.set_nonblocking(true)?;

    // If this program is killed, `setpriv` has arranged that `ssh` goes too. In a session of its
    // own it has no terminal to ask on.
    let mut c = Command::new("setpriv");
    c.args(["--pdeathsig", "TERM", "setsid", "ssh"]);
    if let Some(f) = config {
        c.arg("-F").arg(f);
    }
    for o in ALWAYS {
        c.args(["-o", o]);
    }
    let key = if strict { "yes" } else { "ask" };
    c.args(["-o", &format!("StrictHostKeyChecking={key}"), "-o"]);
    let mut path = OsString::from("ControlPath=");
    path.push(&socket);
    c.arg(path).args(["-T", "-N"]).args(to.args());
    c.env("LC_ALL", "C")
        .env("SSH_ASKPASS", helper)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env(ASK, &ask);
    c.stdin(Stdio::null()).stdout(Stdio::null());
    let child = c.stderr(Stdio::piped()).spawn()?;
    let pid = Pid::from_child(&child);
    let mut ssh = Running { child, pid };
    let exit = pidfd_open(pid, PidfdFlags::empty())?;
    let Some(mut errors) = ssh.child.stderr.take() else {
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    rustix::io::ioctl_fionbio(&errors, true)?;

    let mut said = vec![];
    let mut open = true; // `errors` has not ended
    let mut ready = false;
    let mut next = 0;
    let mut asking: Vec<(u64, UnixStream)> = vec![];
    loop {
        let none = PollFlags::empty();
        let mut fds = vec![
            PollFd::new(stop, PollFlags::IN),
            PollFd::new(&exit, PollFlags::IN),
            PollFd::new(&listener, PollFlags::IN),
        ];
        // Only the end of the other side is of interest; it is always reported.
        fds.extend(asking.iter().map(|(_, s)| PollFd::new(s, none)));
        if open {
            fds.push(PollFd::new(&errors, PollFlags::IN));
        }
        // `ssh` makes its socket when the sign-in is done, and says so nowhere else.
        let soon = Timespec {
            tv_sec: 0,
            tv_nsec: 50_000_000,
        };
        match poll(&mut fds, (!ready).then_some(&soon)) {
            Err(rustix::io::Errno::INTR) => continue,
            r => r?,
        };
        let on: Vec<bool> = fds.iter().map(|f| !f.revents().is_empty()).collect();
        drop(fds);
        if on[0] {
            return Ok(End::Stopped);
        }
        if open {
            open = read_some(&mut errors, &mut said)?;
        }
        let mut i = 2;
        asking.retain(|(n, _)| {
            i += 1;
            if on[i] {
                tell(Event::Over(*n));
            }
            !on[i]
        });
        if on[2] {
            if let Ok((s, _)) = listener.accept() {
                if let Ok((from, question, reply)) = hear(&s) {
                    next += 1;
                    asking.push((next, s));
                    tell(Event::Ask(next, from, question, reply));
                }
            }
        }
        if !ready && socket.exists() {
            ready = true;
            tell(Event::Ready(Way::Ssh(socket.clone())));
        }
        if on[1] {
            ssh.end();
            let _ = read_some(&mut errors, &mut said);
            let said = plain(&String::from_utf8_lossy(&said));
            let killed = ssh
                .child
                .wait()?
                .signal()
                .map(|s| format!("ssh was ended by signal {s}"));
            return Ok(match ready {
                true => End::Lost(killed.unwrap_or_else(|| last(&said))),
                false => End::Failed(killed.map_or_else(|| reason(&said), Failure::Other)),
            });
        }
    }
}

/// Takes what is there and keeps the end of it. `false` if no more will come.
fn read_some(from: &mut impl Read, said: &mut Vec<u8>) -> io::Result<bool> {
    let mut buf = [0; 4096];
    // A bounded number of times: a server may write its banner without end.
    for _ in 0..16 {
        match from.read(&mut buf) {
            Ok(0) => return Ok(false),
            Ok(n) => said.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    said.drain(..said.len().saturating_sub(16 << 10));
    Ok(true)
}

fn hear(s: &UnixStream) -> io::Result<(u32, Question, Reply)> {
    s.set_nonblocking(false)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut all = vec![];
    s.take(64 << 10).read_to_end(&mut all)?;
    let all = String::from_utf8_lossy(&all);
    let mut parts = all.splitn(3, '\n');
    let mut part = || parts.next().ok_or(io::ErrorKind::InvalidData);
    let (from, hint, text) = (part()?, part()?, part()?);
    let from = from.parse().map_err(|_| io::ErrorKind::InvalidData)?;
    Ok((from, Question::read(hint, text), Reply(s.try_clone()?)))
}

fn last(said: &str) -> String {
    let line = said.lines().map(str::trim).rfind(|l| !l.is_empty());
    line.unwrap_or("ssh gave no reason").into()
}

/// Read from the end: what a server writes on the way in stands before it.
fn reason(said: &str) -> Failure {
    for l in said.lines().rev() {
        if l.contains(": Permission denied (") {
            let ways = l.rsplit_once('(').map_or("", |(_, w)| w);
            return Failure::Refused(ways.trim().trim_end_matches([')', '.']).into());
        }
        if l.contains("Could not resolve hostname") {
            return Failure::NoSuchName;
        }
        if l.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
            return Failure::ChangedKey;
        }
        if l.contains("and you have requested strict checking") && l.starts_with("No ") {
            return Failure::UnknownKey;
        }
        let silent = [
            "refused",
            "timed out",
            "No route to host",
            "Network is unreachable",
        ];
        if l.starts_with("ssh: connect to host") && silent.iter().any(|s| l.contains(s)) {
            return Failure::NoAnswer;
        }
        // Before any sign-in: it is just starting, or takes no more visitors.
        if l.starts_with("Connection timed out during banner exchange")
            || l.starts_with("kex_exchange_identification: ")
        {
            return Failure::NoAnswer;
        }
    }
    Failure::Other(last(said))
}
