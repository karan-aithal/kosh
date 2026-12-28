//! Files of a server, over a connection that is already there.
//!
//! This speaks version 3 of SFTP, which is what OpenSSH and nearly every other server offer.
//! Names are bytes. Everything the server sends is treated as if it wanted to do harm: lengths
//! are checked before anything is reserved, and a name that is not a plain name is left out.
use crate::{place, Address};
use listing::Listing;
pub use search::{Reader, Step, Walk};
use std::{
    collections::HashMap,
    ffi::OsStr,
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{channel, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};
pub use transfer::{count, Inside, Kind, SAVE_EVERY};

mod search;
mod transfer;
mod web;

/// Requests under way at once, so a distant server is not waited for after each.
const AT_ONCE: usize = 32;
/// OpenSSH sends at most 256 KB.
const MOST_BYTES: u32 = 1 << 20;
const MOST_ROWS: usize = 5_000_000;
/// Folders kept in memory for each server, to be shown at once when opened again.
const KEPT: usize = 16;

mod kind {
    pub const INIT: u8 = 1;
    pub const VERSION: u8 = 2;
    pub const OPEN: u8 = 3;
    pub const CLOSE: u8 = 4;
    pub const READ: u8 = 5;
    pub const WRITE: u8 = 6;
    pub const LSTAT: u8 = 7;
    pub const FSTAT: u8 = 8;
    pub const SETSTAT: u8 = 9;
    pub const FSETSTAT: u8 = 10;
    pub const OPENDIR: u8 = 11;
    pub const READDIR: u8 = 12;
    pub const REMOVE: u8 = 13;
    pub const MKDIR: u8 = 14;
    pub const RMDIR: u8 = 15;
    pub const REALPATH: u8 = 16;
    pub const STAT: u8 = 17;
    pub const RENAME: u8 = 18;
    pub const READLINK: u8 = 19;
    pub const SYMLINK: u8 = 20;
    pub const STATUS: u8 = 101;
    pub const HANDLE: u8 = 102;
    pub const DATA: u8 = 103;
    pub const NAME: u8 = 104;
    pub const ATTRS: u8 = 105;
    pub const EXTENDED: u8 = 200;
    pub const EXTENDED_REPLY: u8 = 201;
}

struct Answer {
    kind: u8,
    body: Vec<u8>,
}

/// `None` once the server has gone.
type Waiting = Mutex<Option<HashMap<u32, Sender<Answer>>>>;
/// Both directions of a session, and the program at the other end if there is one.
struct Ends {
    to: Box<dyn Write + Send>,
    from: Box<dyn Read + Send>,
    child: Option<Child>,
}
/// Starts one more session with the same server.
type Start = Arc<dyn Fn() -> io::Result<Ends> + Send + Sync>;

pub struct Sftp {
    child: Option<Child>,
    to: Mutex<Box<dyn Write + Send>>,
    waiting: Arc<Waiting>,
    next: AtomicU32,
    /// Where the user starts on this server.
    pub home: PathBuf,
    kept: Mutex<Vec<(PathBuf, Listing)>>,
    /// Additions to the protocol that the server has.
    extras: Vec<Vec<u8>>,
    /// The most bytes to read and to write with one request.
    chunk: (usize, usize),
    start: Start,
    /// A session of its own for copying, so that browsing does not wait behind it.
    second: Mutex<Option<Arc<Sftp>>>,
    tools: search::Tools,
}

impl Drop for Sftp {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn odd() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "the server sent something that makes no sense",
    )
}

/// Takes a packet apart. Never reads beyond its end.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or_else(odd)?;
        self.0 = b;
        Ok(a)
    }
    fn u32(&mut self) -> io::Result<u32> {
        let b = self.take(4)?.try_into().map_err(|_| odd())?;
        Ok(u32::from_be_bytes(b))
    }
    fn text(&mut self) -> io::Result<&'a [u8]> {
        let n = self.u32()?;
        self.take(n as usize)
    }
    fn attrs(&mut self) -> io::Result<Attrs> {
        let has = self.u32()?;
        let mut a = Attrs::default();
        if has & 1 != 0 {
            a.size = u64::from(self.u32()?) << 32 | u64::from(self.u32()?);
        }
        if has & 2 != 0 {
            a.owner = Some((self.u32()?, self.u32()?));
        }
        if has & 4 != 0 {
            a.mode = Some(self.u32()?);
        }
        if has & 8 != 0 {
            self.u32()?;
            a.mtime = i64::from(self.u32()?);
        }
        if has & 0x8000_0000 != 0 {
            for _ in 0..self.u32()? {
                self.text()?;
                self.text()?;
            }
        }
        Ok(a)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Attrs {
    pub size: u64,
    /// With the kind of file, as in `st_mode`. Some servers do not say.
    pub mode: Option<u32>,
    pub mtime: i64,
    /// The numbers of user and group. They mean something only on the server.
    pub owner: Option<(u32, u32)>,
}

impl Attrs {
    fn is_dir(&self) -> bool {
        self.mode.is_some_and(|m| m & 0o170_000 == 0o040_000)
    }
}

/// What follows the number of a request.
#[derive(Default)]
struct Body(Vec<u8>);

impl Body {
    fn text(mut self, t: impl AsRef<[u8]>) -> Self {
        let t = t.as_ref();
        self.0.extend((t.len() as u32).to_be_bytes());
        self.0.extend_from_slice(t);
        self
    }
    fn u32(mut self, n: u32) -> Self {
        self.0.extend(n.to_be_bytes());
        self
    }
    fn u64(mut self, n: u64) -> Self {
        self.0.extend(n.to_be_bytes());
        self
    }
}

/// Everything but the body: its length, the kind and the number.
fn head(kind: u8, id: u32, body: &[u8]) -> io::Result<[u8; 9]> {
    let n = u32::try_from(body.len() + 5).map_err(io::Error::other)?;
    let mut h = [0; 9];
    h[..4].copy_from_slice(&n.to_be_bytes());
    h[4] = kind;
    h[5..].copy_from_slice(&id.to_be_bytes());
    Ok(h)
}

/// The names of the additions, from the first answer.
fn extras(first: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let mut p = Parts(first);
    p.u32()?;
    let mut all = vec![];
    while !p.0.is_empty() {
        all.push(p.text()?.to_vec());
        p.text()?;
    }
    Ok(all)
}

fn read_packet(from: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let n = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    if !(1..=MOST_BYTES).contains(&n) {
        return Err(odd());
    }
    let mut body = vec![0; n as usize - 1];
    from.read_exact(&mut body)?;
    Ok((head[4], body))
}

/// Hands each answer to whoever asked, until the server has gone.
fn sort_answers(mut from: impl Read, waiting: &Waiting) {
    while let Ok((kind, body)) = read_packet(&mut from) {
        let mut p = Parts(&body);
        let Ok(id) = p.u32() else { break };
        let body = p.0.to_vec();
        let asked = lock(waiting).as_mut().and_then(|w| w.remove(&id));
        // Nobody waits any more after a folder was left.
        if let Some(a) = asked {
            let _ = a.send(Answer { kind, body });
        }
    }
    lock(waiting).take();
}

/// The end of a folder is `Ok(false)`, success is `Ok(true)`.
fn status(body: &[u8]) -> io::Result<bool> {
    let mut p = Parts(body);
    let code = p.u32()?;
    let said = p.text().map(String::from_utf8_lossy).unwrap_or_default();
    Err(match code {
        0 => return Ok(true),
        1 => return Ok(false),
        2 => io::Error::new(io::ErrorKind::NotFound, "it is not there any more"),
        3 => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "you don't have permission on the server",
        ),
        // Our own words, see `web`. No server sends these numbers: they mean that there is none.
        6 => io::Error::new(io::ErrorKind::NotConnected, said.into_owned()),
        7 => io::Error::other(said.into_owned()),
        _ => {
            let said: String = crate::question::plain(&said).chars().take(200).collect();
            io::Error::other(format!("the server says: {said}"))
        }
    })
}

impl Answer {
    fn expect(self, kind: u8) -> io::Result<Vec<u8>> {
        match self.kind {
            k if k == kind => Ok(self.body),
            kind::STATUS => Err(status(&self.body).err().unwrap_or_else(odd)),
            _ => Err(odd()),
        }
    }
}

fn gone() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "the connection has ended")
}

/// Waits for an answer. `None` if `stop` was set meanwhile.
fn wait(from: &Receiver<Answer>, stop: &AtomicBool) -> io::Result<Option<Answer>> {
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match from.recv_timeout(Duration::from_millis(50)) {
            Ok(a) => return Ok(Some(a)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(gone()),
        }
    }
}

/// A folder can hold it: not empty, not a step elsewhere.
fn is_name(n: &[u8]) -> bool {
    !matches!(n, b"" | b"." | b"..") && !n.contains(&b'/') && !n.contains(&0)
}

struct Entry {
    name: Vec<u8>,
    attrs: Attrs,
}

fn entries(body: &[u8], into: &mut Vec<Entry>) -> io::Result<()> {
    let mut p = Parts(body);
    let n = p.u32()?;
    if n == 0 {
        return Err(odd()); // could go on for ever
    }
    for _ in 0..n {
        let (name, _long, attrs) = (p.text()?, p.text()?, p.attrs()?);
        if is_name(name) {
            let name = name.to_vec();
            into.push(Entry { name, attrs });
        } else if name != b"." && name != b".." {
            let name = String::from_utf8_lossy(name);
            eprintln!("left out, not a possible name: {:?}", name);
        }
    }
    match into.len() {
        ..=MOST_ROWS => Ok(()),
        _ => Err(io::Error::other("the folder is too large")),
    }
}

fn rows(all: &[Entry]) -> Listing {
    let mut l = Listing::default();
    for e in all {
        let a = e.attrs;
        l.push(&e.name, a.is_dir(), a.size, a.mtime);
    }
    l.sort_by_name();
    l
}

impl Sftp {
    /// Joins the connection behind this socket. May take a while.
    pub fn open(socket: &Path) -> io::Result<Sftp> {
        let ssh = |socket: &Path| {
            let mut c = Command::new("ssh");
            c.args(crate::joining(socket)).arg("-T").env("LC_ALL", "C");
            c
        };
        let (one, other) = (socket.to_owned(), socket.to_owned());
        let files = Sftp::over(move || {
            let mut c = ssh(&one);
            c.args(["-s", "--", "server", "sftp"]);
            c
        })?;
        Ok(files.with_shell(move |what| {
            let mut c = ssh(&other);
            c.args(["--", "server", what]);
            c
        }))
    }

    /// Speaks with a program that answers as an SFTP server on its output.
    pub fn over(start: impl Fn() -> Command + Send + Sync + 'static) -> io::Result<Sftp> {
        Sftp::begin(Arc::new(move || {
            let mut c = start();
            c.stdin(Stdio::piped()).stdout(Stdio::piped());
            let mut child = c.stderr(Stdio::null()).spawn()?;
            let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
                return Err(io::ErrorKind::BrokenPipe.into());
            };
            Ok(Ends {
                to: Box::new(to),
                from: Box::new(from),
                child: Some(child),
            })
        }))
    }

    fn begin(start: Start) -> io::Result<Sftp> {
        let Ends {
            to,
            mut from,
            child,
        } = start()?;
        let mut s = Sftp {
            child,
            to: Mutex::new(to),
            waiting: Arc::new(Mutex::new(Some(HashMap::new()))),
            next: AtomicU32::new(0),
            home: "/".into(),
            kept: Mutex::default(),
            extras: vec![],
            chunk: (transfer::CHUNK, transfer::CHUNK),
            start,
            second: Mutex::default(),
            tools: search::Tools::default(),
        };
        // Here the number is the version, not that of a question.
        lock(&s.to).write_all(&head(kind::INIT, 3, &[])?)?;
        let (tx, first) = channel();
        let waiting = s.waiting.clone();
        std::thread::Builder::new()
            .name("sftp".into())
            .spawn(move || {
                if let Ok((kind::VERSION, body)) = read_packet(&mut from) {
                    let _ = tx.send(body);
                    sort_answers(from, &waiting);
                }
            })?;
        let first = first.recv_timeout(Duration::from_secs(20));
        s.extras = extras(&first.map_err(|_| io::ErrorKind::Unsupported)?)?;
        let home = s.ask(kind::REALPATH, &[b"."])?;
        let never = AtomicBool::new(false);
        let home = wait(&home, &never)?.ok_or_else(gone)?.expect(kind::NAME)?;
        let mut p = Parts(&home);
        p.u32()?;
        let home = Path::new(OsStr::from_bytes(p.text()?));
        if home.is_absolute() {
            s.home = home.to_owned();
        }
        Ok(s)
    }

    /// One more session with the same server.
    pub fn another(&self) -> io::Result<Sftp> {
        Sftp::begin(self.start.clone())
    }

    fn ask(&self, kind: u8, texts: &[&[u8]]) -> io::Result<Receiver<Answer>> {
        self.ask_with(kind, texts.iter().fold(Body::default(), |b, t| b.text(t)))
    }

    fn ask_with(&self, kind: u8, body: Body) -> io::Result<Receiver<Answer>> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let head = head(kind, id, &body.0)?;
        let (tx, rx) = channel();
        lock(&self.waiting)
            .as_mut()
            .ok_or_else(gone)?
            .insert(id, tx);
        let mut to = lock(&self.to);
        let sent = to.write_all(&head).and_then(|()| to.write_all(&body.0));
        sent.map_err(|_| gone())?;
        Ok(rx)
    }

    /// All entries, `None` if stopped. `first` gets those of the first answer.
    fn entries(
        &self,
        path: &Path,
        stop: &AtomicBool,
        first: impl FnOnce(&[Entry]),
    ) -> io::Result<Option<Vec<Entry>>> {
        let opened = self.ask(kind::OPENDIR, &[path.as_os_str().as_bytes()])?;
        let Some(opened) = wait(&opened, stop)? else {
            return Ok(None);
        };
        let opened = opened.expect(kind::HANDLE)?;
        let handle = Parts(&opened).text()?;
        let mut all = vec![];
        let mut first = Some(first);
        let read = (|| {
            let mut asked = std::collections::VecDeque::new();
            let mut more = true;
            loop {
                while more && asked.len() < AT_ONCE {
                    asked.push_back(self.ask(kind::READDIR, &[handle])?);
                }
                // Also what comes after the end: some servers answer out of order.
                let Some(next) = asked.pop_front() else {
                    return Ok(true);
                };
                let Some(answer) = wait(&next, stop)? else {
                    return Ok(false);
                };
                if answer.kind == kind::STATUS {
                    if status(&answer.body)? {
                        return Err(odd());
                    }
                    more = false;
                    continue;
                }
                entries(&answer.expect(kind::NAME)?, &mut all)?;
                if let Some(f) = first.take_if(|_| !all.is_empty()) {
                    f(&all);
                }
            }
        })();
        let _ = self.ask(kind::CLOSE, &[handle]);
        Ok(read?.then_some(all))
    }

    /// Follows links.
    fn follow(&self, path: &Path) -> io::Result<Attrs> {
        let a = self.ask(kind::STAT, &[path.as_os_str().as_bytes()])?;
        let a = wait(&a, &AtomicBool::new(false))?.ok_or_else(gone)?;
        Parts(&a.expect(kind::ATTRS)?).attrs()
    }

    fn read(
        &self,
        path: &Path,
        stop: &AtomicBool,
        mut emit: impl FnMut(Listing) -> bool,
    ) -> io::Result<bool> {
        let kept = lock(&self.kept)
            .iter()
            .find(|k| k.0 == path)
            .map(|k| k.1.clone());
        let known = kept.is_some();
        let mut wanted = kept.is_none_or(&mut emit);
        // Part of the folder must not take the place of all of it.
        let first = |some: &[Entry]| {
            if !known {
                wanted = emit(rows(some));
            }
        };
        let Some(all) = self.entries(path, stop, first)? else {
            return Ok(false);
        };
        if !wanted {
            return Ok(false);
        }
        let all = rows(&all);
        let mut kept = lock(&self.kept);
        kept.retain(|k| k.0 != path);
        if all.total() <= 100_000 {
            kept.insert(0, (path.to_owned(), all.clone()));
            kept.truncate(KEPT);
        }
        drop(kept);
        Ok(emit(all))
    }
}

static OPEN: Mutex<Vec<(Address, Arc<Sftp>)>> = Mutex::new(vec![]);

/// Makes the files of a server reachable, or unreachable again.
pub fn set_open(server: &Address, files: Option<Arc<Sftp>>) {
    let mut all = lock(&OPEN);
    all.retain(|o| o.0 != *server);
    all.extend(files.map(|f| (server.clone(), f)));
}

/// The servers whose files can be reached now.
pub(crate) fn all_open() -> Vec<Address> {
    lock(&OPEN).iter().map(|o| o.0.clone()).collect()
}

pub fn is_open(server: &Address) -> bool {
    lock(&OPEN).iter().any(|o| o.0 == *server)
}

/// The server of a path as [`place::at`] makes it, and the path there.
pub fn find(path: &Path) -> io::Result<(Arc<Sftp>, PathBuf)> {
    let (server, path) = place::split(path).ok_or(io::ErrorKind::InvalidInput)?;
    let all = lock(&OPEN);
    let files = all.iter().find(|o| o.0 == server).ok_or_else(|| {
        let why = format!("not connected to {server}");
        io::Error::new(io::ErrorKind::NotConnected, why)
    })?;
    Ok((files.1.clone(), path))
}

/// Reads a folder of a server. As `listing::read_streaming`: some rows at once, then all of
/// them, `Ok(false)` if stopped.
pub fn read(path: &Path, stop: &AtomicBool, emit: impl FnMut(Listing) -> bool) -> io::Result<bool> {
    let (files, path) = find(path)?;
    files.read(&path, stop, emit)
}

/// The files of the server of this path for copying, and the path there.
pub fn for_copying(path: &Path) -> io::Result<(Arc<Sftp>, PathBuf)> {
    let (files, path) = find(path)?;
    // Some servers allow only one session.
    Ok((files.second().unwrap_or(files), path))
}

/// Which of these are on their server, and whether they are folders themselves.
pub fn there(paths: &[PathBuf]) -> io::Result<Vec<Option<bool>>> {
    let mut found = vec![];
    for some in paths.chunks(AT_ONCE) {
        let mut asked = vec![];
        for p in some {
            let (files, path) = find(p)?;
            asked.push(files.ask(kind::LSTAT, &[path.as_os_str().as_bytes()])?);
        }
        for a in asked {
            let a = wait(&a, &AtomicBool::new(false))?.ok_or_else(gone)?;
            found.push(match a.expect(kind::ATTRS) {
                Ok(a) => Some(Parts(&a).attrs()?.is_dir()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            });
        }
    }
    Ok(found)
}

/// The size of a file on its server. `None` for a folder. Links are followed.
pub fn size(path: &Path) -> io::Result<Option<u64>> {
    let (files, path) = find(path)?;
    let a = files.follow(&path)?;
    Ok((!a.is_dir()).then_some(a.size))
}

/// Whether this is a folder on its server, or a link to one.
pub fn is_dir(path: &Path) -> io::Result<bool> {
    Ok(size(path)?.is_none())
}

#[test]
fn a_hostile_server() {
    let text = |t: &[u8]| [&(t.len() as u32).to_be_bytes()[..], t].concat();
    let entry = |name: &[u8]| [text(name), text(b"long"), vec![0, 0, 0, 0]].concat();
    let names = |n: u32, all: &[&[u8]]| {
        let all: Vec<u8> = all.iter().flat_map(|e| entry(e)).collect();
        [&n.to_be_bytes()[..], &all].concat()
    };
    let bad: [&[u8]; 8] = [
        b"../../x", b"/etc/x", b"", b".", b"..", b"a/b", b"a\0b", b"/",
    ];
    let good: [&[u8]; 4] = [b"$(touch x)", b"-rf", b"a\nb", b"\xff"];
    let mut all = vec![];
    entries(&names(12, &[&bad[..], &good[..]].concat()), &mut all).unwrap();
    let left: Vec<&[u8]> = all.iter().map(|e| &e.name[..]).collect();
    assert_eq!(left, good);
    // Says it sends more than it does, or nothing at all.
    let full = names(1, &[b"name"]);
    for cut in 0..full.len() {
        assert!(entries(&full[..cut], &mut vec![]).is_err(), "{cut}");
    }
    assert!(entries(&names(u32::MAX, &[b"a"]), &mut vec![]).is_err());
    assert!(entries(&names(0, &[]), &mut vec![]).is_err());
    let endless = [&0x8000_0000u32.to_be_bytes()[..], &[0xff; 4]].concat();
    assert!(Parts(&endless).attrs().is_err());
    for head in [[0, 0, 0, 0, 1], [0xff, 0xff, 0xff, 0xff, 1]] {
        assert_eq!(
            read_packet(&mut &head[..]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
