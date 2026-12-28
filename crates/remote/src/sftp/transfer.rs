//! The contents of files, and what is needed to put them in place on a server.
//!
//! Nothing here replaces a file, except `replace` and `overwrite`. Setting `stop` ends each call with an error
//! of the kind `Interrupted`.
use super::*;
use std::{
    collections::VecDeque, ffi::OsString, os::unix::ffi::OsStringExt, sync::atomic::AtomicU64,
    time::Instant,
};

/// What every server takes in one request.
pub(super) const CHUNK: usize = 32 << 10;
/// Below the 256 KB that a packet of OpenSSH may have, with room for the rest of it.
const MOST_CHUNK: u64 = 255 << 10;
/// Bytes under way at once. More than the 2 MB that `ssh` itself lets through.
pub(super) const UNDER_WAY: usize = 4 << 20;
/// Folders in folders. A made-up tree could go on for ever.
const DEEPEST: usize = 1000;

/// After so many bytes of a file it is saved for good, so that it could go on from there. A
/// variable only for the tests.
pub static SAVE_EVERY: AtomicU64 = AtomicU64::new(64 << 20);
const SAVE_AFTER: Duration = Duration::from_secs(3);

/// To open a file for writing.
const WRITE: u32 = 0x02;
/// Create, and only if there is none.
const NEW: u32 = WRITE | 0x08 | 0x20;

const FSYNC: &[u8] = b"fsync@openssh.com";
const REPLACE: &[u8] = b"posix-rename@openssh.com";
/// Changes a link itself, never what it leads to.
const LSETSTAT: &[u8] = b"lsetstat@openssh.com";
const LIMITS: &[u8] = b"limits@openssh.com";
/// Only `web` has it, which is no real server. As a request it is `replace`.
pub(super) const WEB: &[u8] = b"webdav";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    Link,
    /// A device, a pipe or a socket.
    Other,
}

impl Attrs {
    pub fn kind(&self) -> Kind {
        match self.mode.map(|m| m & 0o170_000) {
            None | Some(0 | 0o100_000) => Kind::File,
            Some(0o040_000) => Kind::Folder,
            Some(0o120_000) => Kind::Link,
            _ => Kind::Other,
        }
    }
}

pub(super) fn changed() -> io::Error {
    io::Error::other("it changed on the server while it was copied")
}

fn answer(from: &Receiver<Answer>, stop: &AtomicBool) -> io::Result<Answer> {
    wait(from, stop)?.ok_or_else(|| io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
}

/// Waits for a plain "done".
fn done(from: &Receiver<Answer>, stop: &AtomicBool) -> io::Result<()> {
    let a = answer(from, stop)?;
    match a.kind == kind::STATUS && status(&a.body)? {
        true => Ok(()),
        false => Err(odd()),
    }
}

fn attrs(from: &Receiver<Answer>, stop: &AtomicBool) -> io::Result<Attrs> {
    Parts(&answer(from, stop)?.expect(kind::ATTRS)?).attrs()
}

fn bytes(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

/// Seconds as the protocol has them: up to the year 2106.
fn seconds(t: i64) -> u32 {
    t.clamp(0, u32::MAX.into()) as u32
}

impl Sftp {
    /// The session for copying, opened when it is first needed.
    pub(super) fn second(&self) -> io::Result<Arc<Sftp>> {
        let mut second = lock(&self.second);
        if let Some(s) = second.as_ref().filter(|s| lock(&s.waiting).is_some()) {
            return Ok(s.clone());
        }
        let mut s = Sftp::begin(self.start.clone())?;
        if s.has(LIMITS) {
            let a = s.ask(kind::EXTENDED, &[LIMITS])?;
            let a = answer(&a, &AtomicBool::new(false))?.expect(kind::EXTENDED_REPLY)?;
            let mut p = Parts(&a);
            let mut size =
                || -> io::Result<u64> { Ok(u64::from(p.u32()?) << 32 | u64::from(p.u32()?)) };
            let (_packet, read, write) = (size()?, size()?, size()?);
            // 0 stands for "not said".
            let fit = |n: u64| {
                if n == 0 {
                    CHUNK
                } else {
                    n.min(MOST_CHUNK) as usize
                }
            };
            s.chunk = (fit(read), fit(write));
        }
        let s = Arc::new(s);
        *second = Some(s.clone());
        Ok(s)
    }

    fn has(&self, extra: &[u8]) -> bool {
        self.extras.iter().any(|e| e == extra)
    }

    /// One request that is answered with "done".
    fn act(&self, kind: u8, body: Body, stop: &AtomicBool) -> io::Result<()> {
        done(&self.ask_with(kind, body)?, stop)
    }

    /// About the item itself, not what a link leads to.
    pub fn stat(&self, path: &Path, stop: &AtomicBool) -> io::Result<Attrs> {
        attrs(&self.ask(kind::LSTAT, &[bytes(path)])?, stop)
    }

    pub fn exists(&self, path: &Path, stop: &AtomicBool) -> io::Result<bool> {
        match self.stat(path, stop) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// What is in a folder. Only names that can be names.
    pub fn list(&self, path: &Path, stop: &AtomicBool) -> io::Result<Vec<(OsString, Attrs)>> {
        if path.components().count() > DEEPEST {
            return Err(io::Error::other("the folders are nested too deeply"));
        }
        let all = self.entries(path, stop, |_| {})?;
        let all = all.ok_or_else(|| io::Error::new(io::ErrorKind::Interrupted, "cancelled"))?;
        let named = |e: Entry| (OsString::from_vec(e.name), e.attrs);
        Ok(all.into_iter().map(named).collect())
    }

    /// Where a link leads. It can be any text, also one that does harm if followed.
    pub fn read_link(&self, path: &Path, stop: &AtomicBool) -> io::Result<OsString> {
        let a = answer(&self.ask(kind::READLINK, &[bytes(path)])?, stop)?.expect(kind::NAME)?;
        let mut p = Parts(&a);
        p.u32()?;
        match p.text()? {
            b"" => Err(odd()),
            t if t.contains(&0) => Err(odd()),
            t => Ok(OsString::from_vec(t.to_vec())),
        }
    }

    /// The path without links on the way, and not a link itself if the server follows the last one.
    pub fn real(&self, path: &Path, stop: &AtomicBool) -> io::Result<PathBuf> {
        let a = answer(&self.ask(kind::REALPATH, &[bytes(path)])?, stop)?.expect(kind::NAME)?;
        let mut p = Parts(&a);
        p.u32()?;
        let real = Path::new(OsStr::from_bytes(p.text()?));
        match real.is_absolute() && !bytes(real).contains(&0) {
            true => Ok(real.to_owned()),
            false => Err(odd()),
        }
    }

    /// Fails if the user may not write to this file. Nothing is written.
    pub fn may_write(&self, path: &Path, stop: &AtomicBool) -> io::Result<()> {
        let how = Body::default().text(bytes(path)).u32(WRITE).u32(0);
        let opened = answer(&self.ask_with(kind::OPEN, how)?, stop)?.expect(kind::HANDLE)?;
        self.act(
            kind::CLOSE,
            Body::default().text(Parts(&opened).text()?),
            stop,
        )
    }

    /// Over WebDAV: no links, no permissions, and it may show a folder as it was a while ago.
    pub fn is_web(&self) -> bool {
        self.has(WEB)
    }

    /// Can `replace` work?
    pub fn replaces(&self) -> bool {
        self.has(REPLACE) || self.is_web()
    }

    /// Can the server be told to save a file for good?
    pub fn saves(&self) -> bool {
        self.has(FSYNC)
    }

    /// `n` bytes from the middle of a file. An error if there are fewer.
    pub fn part(&self, path: &Path, at: u64, n: usize, stop: &AtomicBool) -> io::Result<Vec<u8>> {
        let how = Body::default().text(bytes(path)).u32(1).u32(0);
        let opened = answer(&self.ask_with(kind::OPEN, how)?, stop)?.expect(kind::HANDLE)?;
        let handle = Parts(&opened).text()?;
        let r = (|| {
            let size = |done: usize| (n - done).min(self.chunk.0);
            let asked: Vec<_> = (0..n)
                .step_by(self.chunk.0)
                .map(|done| {
                    let what = Body::default().text(handle).u64(at + done as u64);
                    self.ask_with(kind::READ, what.u32(size(done) as u32))
                })
                .collect::<io::Result<_>>()?;
            let mut all = Vec::with_capacity(n);
            for a in asked {
                let want = size(all.len());
                let a = answer(&a, stop)?.expect(kind::DATA)?;
                let data = Parts(&a).text()?;
                if data.len() != want {
                    return Err(changed());
                }
                all.extend_from_slice(data);
            }
            Ok(all)
        })();
        let _ = self.ask(kind::CLOSE, &[handle]);
        r
    }

    /// Reads a file that looked like `was`, from `start` to its end. The parts go to `take` with
    /// their places, not always in order. An error unless exactly that file arrived.
    pub fn fetch(
        &self,
        path: &Path,
        was: &Attrs,
        start: u64,
        stop: &AtomicBool,
        mut take: impl FnMut(u64, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        const READ: u32 = 1;
        let how = Body::default().text(bytes(path)).u32(READ).u32(0);
        let opened = answer(&self.ask_with(kind::OPEN, how)?, stop)?.expect(kind::HANDLE)?;
        let handle = Parts(&opened).text()?;
        let read = |at: u64, n: usize| {
            let what = Body::default().text(handle).u64(at).u32(n as u32);
            Ok::<_, io::Error>((at, n, self.ask_with(kind::READ, what)?))
        };
        let r = (|| {
            let before = self.ask(kind::FSTAT, &[handle])?;
            let (mut asked, mut next, mut after) = (VecDeque::new(), start, None);
            let most = UNDER_WAY / self.chunk.0;
            loop {
                while after.is_none() && asked.len() < most {
                    if next < was.size {
                        let n = (was.size - next).min(self.chunk.0 as u64);
                        asked.push_back(read(next, n as usize)?);
                        next += n;
                    } else {
                        // Nothing may come after the end.
                        asked.push_back(read(next, 1)?);
                        after = Some(self.ask(kind::FSTAT, &[handle])?);
                    }
                }
                let Some((at, n, a)) = asked.pop_front() else {
                    break;
                };
                let a = answer(&a, stop)?;
                if a.kind == kind::STATUS {
                    match status(&a.body)? {
                        false if at == was.size => continue,
                        false => return Err(changed()),
                        true => return Err(odd()),
                    }
                }
                let a = a.expect(kind::DATA)?;
                let data = Parts(&a).text()?;
                if data.is_empty() || data.len() > n {
                    return Err(odd());
                }
                if at == was.size {
                    return Err(changed());
                }
                take(at, data)?;
                if data.len() < n {
                    asked.push_front(read(at + data.len() as u64, n - data.len())?);
                }
            }
            for a in [Some(before), after].into_iter().flatten() {
                let now = attrs(&a, stop)?;
                if (now.size, now.mtime) != (was.size, was.mtime) || now.kind() != Kind::File {
                    return Err(changed());
                }
            }
            Ok(())
        })();
        let _ = self.ask(kind::CLOSE, &[handle]);
        r
    }

    /// Writes a new file of `size` bytes, which `give` fills in, and has the server save it for
    /// good if it can. False if the server did not take the time of the file. With a `start` it
    /// goes on with a file that is there. `saved` hears up to where it is saved already.
    pub fn send(
        &self,
        path: &Path,
        like: &Attrs,
        start: u64,
        stop: &AtomicBool,
        give: impl FnMut(u64, &mut [u8]) -> io::Result<()>,
        saved: impl FnMut(u64),
    ) -> io::Result<bool> {
        let how = if start == 0 { NEW } else { WRITE };
        self.write(path, like, start, how, false, stop, give, saved)
    }

    /// As `send`, for a small file that may be sent beside others. It gets its time only after the
    /// server has said that it is saved. So if the connection is lost, the time tells which are.
    pub fn send_small(
        &self,
        path: &Path,
        like: &Attrs,
        stop: &AtomicBool,
        give: impl FnMut(u64, &mut [u8]) -> io::Result<()>,
    ) -> io::Result<bool> {
        self.write(path, like, 0, NEW, true, stop, give, |_| ())
    }

    /// As `send`, into a file that is there. It keeps its owner and permissions, but until this
    /// is done it is neither the old one nor the new one.
    pub fn overwrite(
        &self,
        path: &Path,
        like: &Attrs,
        stop: &AtomicBool,
        give: impl FnMut(u64, &mut [u8]) -> io::Result<()>,
    ) -> io::Result<bool> {
        const EMPTY: u32 = 0x10;
        self.write(path, like, 0, WRITE | EMPTY, false, stop, give, |_| ())
    }

    #[allow(clippy::too_many_arguments)]
    fn write(
        &self,
        path: &Path,
        like: &Attrs,
        start: u64,
        how: u32,
        time_last: bool,
        stop: &AtomicBool,
        mut give: impl FnMut(u64, &mut [u8]) -> io::Result<()>,
        mut tell: impl FnMut(u64),
    ) -> io::Result<bool> {
        let mode = like.mode.unwrap_or(0o644) & 0o777;
        let how = Body::default().text(bytes(path)).u32(how);
        let t = seconds(like.mtime);
        let how = match start {
            // It has to be told the size before the first byte.
            0 if self.is_web() => how.u32(1 | 4 | 8).u64(like.size).u32(mode).u32(t).u32(t),
            0 => how.u32(4).u32(mode),
            _ => how.u32(0),
        };
        let opened = answer(&self.ask_with(kind::OPEN, how)?, stop)?.expect(kind::HANDLE)?;
        let handle = Parts(&opened).text()?;
        let saved = |a: &Receiver<Answer>| {
            done(a, stop).map_err(|e| match e.kind() {
                io::ErrorKind::Other => {
                    io::Error::other(format!("couldn't save it, the drive may be full; {e}"))
                }
                _ => e,
            })
        };
        let mut open = true;
        // The answers to come, and for a request to save, up to where that was.
        let mut asked = VecDeque::<(Receiver<Answer>, Option<u64>)>::new();
        let r = (|| {
            let mut at = start;
            let (mut last, mut when) = (start, Instant::now());
            // They come in the order of the requests, so all before it was written too.
            let mut check = |(a, upto): &(Receiver<Answer>, Option<u64>)| {
                saved(a)?;
                upto.iter().for_each(|u| tell(*u));
                Ok::<_, io::Error>(())
            };
            let most = UNDER_WAY / self.chunk.1;
            let mut buf = vec![0; self.chunk.1];
            while at < like.size {
                let n = (like.size - at).min(buf.len() as u64) as usize;
                give(at, &mut buf[..n])?;
                let what = Body::default().text(handle).u64(at).text(&buf[..n]);
                asked.push_back((self.ask_with(kind::WRITE, what)?, None));
                at += n as u64;
                let due =
                    at - last >= SAVE_EVERY.load(Ordering::Relaxed) || when.elapsed() > SAVE_AFTER;
                if due && self.has(FSYNC) {
                    let a = self.ask(kind::EXTENDED, &[FSYNC, handle])?;
                    asked.push_back((a, Some(at)));
                    (last, when) = (at, Instant::now());
                }
                while asked.len() >= most {
                    asked.pop_front().map_or(Ok(()), |a| check(&a))?;
                }
            }
            if self.has(FSYNC) {
                asked.push_back((self.ask(kind::EXTENDED, &[FSYNC, handle])?, None));
            }
            if time_last {
                asked.drain(..).try_for_each(|a| check(&a))?;
            }
            let what = Body::default().text(handle).u32(8).u32(t).u32(t);
            let timed = self.ask_with(kind::FSETSTAT, what)?;
            let now = self.ask(kind::FSTAT, &[handle])?;
            open = false;
            let closed = self.ask(kind::CLOSE, &[handle])?;
            asked.drain(..).try_for_each(|a| check(&a))?;
            let timed = match done(&timed, stop) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
                r => r.is_ok(),
            };
            let now = attrs(&now, stop)?;
            saved(&closed)?; // some servers write only now
            match now.size == like.size {
                true => Ok(timed),
                false => Err(io::Error::other("not all of it arrived on the server")),
            }
        })();
        if open {
            let _ = self.ask(kind::CLOSE, &[handle]);
        }
        if r.as_ref()
            .is_err_and(|e: &io::Error| e.kind() == io::ErrorKind::NotConnected)
        {
            // What the server had still answered counts.
            for (a, upto) in asked {
                let Ok(a) = a.recv_timeout(Duration::from_secs(1)) else {
                    break;
                };
                if a.kind != kind::STATUS || !status(&a.body).unwrap_or(false) {
                    break;
                }
                upto.iter().for_each(|u| tell(*u));
            }
        }
        r
    }

    pub fn make_dir(&self, path: &Path, mode: u32, stop: &AtomicBool) -> io::Result<()> {
        let how = Body::default().text(bytes(path)).u32(4).u32(mode & 0o777);
        self.act(kind::MKDIR, how, stop)
    }

    pub fn make_link(&self, to: &OsStr, path: &Path, stop: &AtomicBool) -> io::Result<()> {
        // In this order. The standard has it the other way round, OpenSSH and all who follow
        // it do not.
        let how = Body::default().text(to.as_bytes()).text(bytes(path));
        self.act(kind::SYMLINK, how, stop)
    }

    pub fn set_time(&self, path: &Path, mtime: i64, stop: &AtomicBool) -> io::Result<()> {
        let t = seconds(mtime);
        let how = Body::default().text(bytes(path)).u32(8).u32(t).u32(t);
        self.act(kind::SETSTAT, how, stop)
    }

    /// Sets the permissions of files and folders, never through a link. Gives those that each
    /// has afterwards.
    pub fn set_modes(&self, all: &[(PathBuf, u32)], stop: &AtomicBool) -> Vec<io::Result<u32>> {
        let mut out = vec![];
        for some in all.chunks(AT_ONCE) {
            let ask = |(p, mode): &(PathBuf, u32)| {
                let how = Body::default().text(LSETSTAT).text(bytes(p));
                let set = self.ask_with(kind::EXTENDED, how.u32(4).u32(mode & 0o7777))?;
                Ok((set, self.ask(kind::LSTAT, &[bytes(p)])?))
            };
            let asked: Vec<Option<io::Result<_>>> = some
                .iter()
                .map(|i| self.has(LSETSTAT).then(|| ask(i)))
                .collect();
            for ((p, mode), a) in some.iter().zip(asked) {
                let r = a.map(|a| {
                    let (set, now) = a?;
                    done(&set, stop)?;
                    attrs(&now, stop)
                });
                let r = match r {
                    // Servers on an older system have the addition, but it always fails.
                    None => self.set_mode(p, *mode, stop),
                    Some(Err(e)) if e.kind() == io::ErrorKind::Other => {
                        self.set_mode(p, *mode, stop)
                    }
                    Some(r) => r,
                };
                out.push(r.and_then(|a| a.mode.ok_or_else(odd)));
            }
        }
        out
    }

    /// The plain way, which follows links.
    // ponytail: only the look just before protects from a link, and it waits three times for
    // each item. SFTP has nothing better for such servers.
    fn set_mode(&self, p: &Path, mode: u32, stop: &AtomicBool) -> io::Result<Attrs> {
        if !matches!(self.stat(p, stop)?.kind(), Kind::File | Kind::Folder) {
            return Err(io::Error::other("it is no file or folder any more"));
        }
        let how = Body::default().text(bytes(p)).u32(4).u32(mode & 0o7777);
        self.act(kind::SETSTAT, how, stop)?;
        self.stat(p, stop)
    }

    /// Fails if `to` is taken. `Ok(false)` says that this was the reason.
    pub fn rename(&self, from: &Path, to: &Path, stop: &AtomicBool) -> io::Result<bool> {
        // ponytail: the standard says the server refuses a taken name, and OpenSSH does. For one
        // that does not, only this look before protects the file there.
        if self.exists(to, stop)? {
            return Ok(false);
        }
        let how = Body::default().text(bytes(from)).text(bytes(to));
        match self.act(kind::RENAME, how, stop) {
            Ok(()) => Ok(true),
            Err(_) if self.exists(to, stop)? && self.exists(from, stop)? => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Puts a file in the place of another, which is gone for good. In one step, so there is
    /// always one of the two; but not over WebDAV, where a server may remove the old one first.
    /// If it stops then, the new one is still where it was.
    pub fn replace(&self, from: &Path, to: &Path, stop: &AtomicBool) -> io::Result<()> {
        let what = if self.is_web() { WEB } else { REPLACE };
        if !self.has(what) {
            let why = "this server can't replace a file safely; delete the old one first";
            return Err(io::Error::other(why));
        }
        let how = Body::default().text(what).text(bytes(from)).text(bytes(to));
        self.act(kind::EXTENDED, how, stop)
    }

    /// Deletes for good, with everything inside. Links are not followed.
    pub fn remove(&self, path: &Path, stop: &AtomicBool) -> io::Result<()> {
        if self.stat(path, stop)?.kind() != Kind::Folder {
            return self.act(kind::REMOVE, Body::default().text(bytes(path)), stop);
        }
        let (folders, files): (Vec<_>, Vec<_>) = self
            .list(path, stop)?
            .into_iter()
            .partition(|(_, a)| a.kind() == Kind::Folder);
        for some in files.chunks(AT_ONCE) {
            let one = |(n, _): &(OsString, Attrs)| self.ask(kind::REMOVE, &[bytes(&path.join(n))]);
            let asked: Vec<_> = some.iter().map(one).collect::<io::Result<_>>()?;
            asked.iter().try_for_each(|a| done(a, stop))?;
        }
        for (n, _) in folders {
            self.remove(&path.join(n), stop)?;
        }
        self.act(kind::RMDIR, Body::default().text(bytes(path)), stop)
    }

    /// Deletes for good, but only what still looks as given. `seen` has the inside of a folder
    /// before the folder. What changed or is new stays, with the folders it is in. Goes on after
    /// an error and gives the first one.
    pub fn remove_same(&self, seen: &[(PathBuf, Attrs)], stop: &AtomicBool) -> io::Result<()> {
        let is_folder = |i: &(PathBuf, Attrs)| i.1.kind() == Kind::Folder;
        let mut first = None;
        let mut note = |r: io::Result<()>| match r {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()), // gone already
            r => {
                first = first.take().or(r.err());
                Ok(())
            }
        };
        for alike in seen.chunk_by(|a, b| is_folder(a) == is_folder(b)) {
            if is_folder(&alike[0]) {
                for (p, _) in alike {
                    // A server never removes a folder that has something in it.
                    let r = self.act(kind::RMDIR, Body::default().text(bytes(p)), stop);
                    note(r.map_err(|e| match e.kind() {
                        io::ErrorKind::Other => {
                            io::Error::other(format!("a folder may have something new in it; {e}"))
                        }
                        _ => e,
                    }))?;
                }
                continue;
            }
            for some in alike.chunks(AT_ONCE) {
                let ask = |k: u8, p: &Path| self.ask(k, &[bytes(p)]);
                let now: Vec<_> = some.iter().map(|(p, _)| ask(kind::LSTAT, p)).collect();
                let mut asked = vec![];
                for ((p, was), now) in some.iter().zip(now) {
                    let looks = |a: &Attrs| (a.kind(), a.size, a.mtime);
                    match now.and_then(|n| attrs(&n, stop)) {
                        Ok(a) if looks(&a) == looks(was) => asked.push(ask(kind::REMOVE, p)),
                        Ok(_) => note(Err(io::Error::other("something in it changed meanwhile")))?,
                        Err(e) => note(Err(e))?,
                    }
                }
                for a in asked {
                    note(a.and_then(|a| done(&a, stop)))?;
                }
            }
        }
        first.map_or(Ok(()), Err)
    }
}

/// What some items are and contain.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Inside {
    /// Everything that is no folder. Links are counted, not followed.
    pub files: u64,
    /// How many of these are links, and how many are devices, pipes or sockets.
    pub links: u64,
    pub special: u64,
    pub folders: u64,
    /// In ordinary files.
    pub bytes: u64,
    /// Folders that could not be read.
    pub unread: u64,
}

/// Counts items of a server and all they contain. `tell` hears about it after each folder.
pub fn count(paths: &[PathBuf], stop: &AtomicBool, tell: impl Fn(Inside)) -> io::Result<Inside> {
    // ponytail: folder after folder, each waits twice; several at once if that is too slow.
    let mut n = Inside::default();
    for p in paths {
        let (files, path) = super::for_copying(p)?;
        let mut todo = vec![(path.clone(), files.stat(&path, stop)?)];
        while let Some((path, a)) = todo.pop() {
            if a.kind() != Kind::Folder {
                n.files += 1;
                match a.kind() {
                    Kind::Link => n.links += 1,
                    Kind::Other => n.special += 1,
                    _ => n.bytes += a.size,
                }
                continue;
            }
            n.folders += 1;
            match files.list(&path, stop) {
                Ok(all) => todo.extend(all.into_iter().map(|(name, a)| (path.join(name), a))),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => n.unread += 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {} // gone meanwhile
                Err(e) => return Err(e),
            }
            tell(n);
        }
    }
    Ok(n)
}
