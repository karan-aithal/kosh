//! Answers the questions of SFTP by asking a server with WebDAV, inside this program. So all that
//! works with the files of a server works with both kinds.
//!
//! So far it only looks and reads. Whatever would change something is refused here, so nothing
//! that forgets to ask can do harm.
use super::*;
use crate::{
    dav::{failed, look, Item},
    hosts::escape,
    http::{Fault, Head, Line, Site},
};
use gio::prelude::*;
use std::{collections::VecDeque, os::unix::net::UnixStream, sync::Condvar, time::Instant};

/// Lines to the server for one session, as web browsers have them.
const LINES: usize = 4;
/// In one answer. Kept well below what a packet may have.
const ROWS: usize = 500;
const FULL: usize = 200 << 10;
/// Folders, and files, open at once. The oldest is given up: nobody waits for it any more.
const MOST_OPEN: usize = 256;
/// In one answer. The session is told no limit, so nobody asks for more than `CHUNK`.
const MOST_READ: usize = 256 << 10;
/// How long a line is kept for a file that nobody goes on reading.
const IDLE: Duration = Duration::from_secs(2);
/// To open a file for reading, and for nothing else.
const READ_ONLY: u32 = 1;

/// One end of the talk with ourselves. When it is dropped, the other end sees it.
struct Half(UnixStream);

impl Write for Half {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Half {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

/// Each with its number, and the rows that were not fetched yet.
type Folders = Vec<(u32, std::vec::IntoIter<Item>)>;

/// An open file. The questions about it are answered one after the other, by whoever has it.
struct Reading {
    n: u32,
    path: Vec<u8>,
    /// As it was when it was opened.
    size: u64,
    now: Mutex<Now>,
    more: Condvar,
}

struct Now {
    asked: VecDeque<(u32, What)>,
    /// Somebody answers them.
    busy: bool,
    closed: bool,
    /// For the first question how it looks, if that comes before any other.
    fresh: Option<Item>,
    /// What the server calls this version of the file.
    tag: Option<String>,
}

#[derive(Clone, Copy)]
enum What {
    Look,
    Read(u64, usize),
}

impl Reading {
    fn close(&self) {
        let mut now = lock(&self.now);
        now.closed = true;
        now.asked.clear();
        self.more.notify_all();
    }

    /// The next question, if it goes on at this place. Waits a moment for it.
    fn goes_on(&self, at: u64) -> Option<(u32, usize)> {
        let until = Instant::now() + IDLE;
        let mut now = lock(&self.now);
        loop {
            match now.asked.front() {
                _ if now.closed => return None,
                Some(&(id, What::Read(a, n))) if a == at => {
                    now.asked.pop_front();
                    return Some((id, n));
                }
                Some(_) => return None,
                None => {}
            }
            let left = until.checked_duration_since(Instant::now())?;
            let r = self.more.wait_timeout(now, left);
            now = r.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Whether this answer is about the file that was opened, and where in it that begins.
    fn begins(&self, head: &Head, at: u64) -> io::Result<u64> {
        let number = |t: &str| t.trim().parse::<u64>().map_err(|_| odd());
        let (from, all) = match head.status {
            // It gives all of it, whatever was asked for.
            200 => (0, head.get("content-length").map(number).transpose()?),
            206 => {
                let r = head
                    .get("content-range")
                    .and_then(|r| r.strip_prefix("bytes "));
                let (r, all) = r.and_then(|r| r.split_once('/')).ok_or_else(odd)?;
                let from = number(r.split_once('-').ok_or_else(odd)?.0)?;
                let all = Some(all).filter(|a| *a != "*").map(number);
                if from != at {
                    return Err(odd());
                }
                (from, all.transpose()?)
            }
            _ => return Err(failed(head)),
        };
        let mut now = lock(&self.now);
        let tag = head.get("etag").map(str::to_owned);
        let other = now.tag.is_some() && tag.is_some() && now.tag != tag;
        if other || all.is_some_and(|a| a != self.size) {
            return Err(transfer::changed());
        }
        now.tag = now.tag.take().or(tag);
        Ok(from)
    }
}

/// What is left to do for one of the lines.
enum Job {
    Ask(u32, u8, Vec<u8>),
    Read(Arc<Reading>),
}

struct Talk {
    to: Mutex<UnixStream>,
    folders: Mutex<Folders>,
    files: Mutex<Vec<Arc<Reading>>>,
    last: AtomicU32,
}

fn row(b: Body, i: &Item) -> Body {
    // It says nothing about permissions. These are the usual ones, for the copies made here.
    let kind = if i.folder { 0o040_755 } else { 0o100_644 };
    let t = i.mtime.clamp(0, u32::MAX.into()) as u32;
    b.u32(1 | 4 | 8).u64(i.size).u32(kind).u32(t).u32(t)
}

fn said(code: u32, why: &str) -> (u8, Body) {
    (kind::STATUS, Body::default().u32(code).text(why).text(""))
}

fn no(e: &io::Error) -> (u8, Body) {
    let code = match e.kind() {
        io::ErrorKind::NotFound => 2,
        io::ErrorKind::PermissionDenied => 3,
        io::ErrorKind::NotConnected => 6,
        _ => 7,
    };
    said(code, &e.to_string())
}

impl Talk {
    fn answer(&self, id: u32, (kind, body): (u8, Body)) {
        if let Ok(h) = head(kind, id, &body.0) {
            let mut to = lock(&self.to);
            // If it fails, nobody is there any more.
            let _ = to.write_all(&h).and_then(|()| to.write_all(&body.0));
        }
    }

    /// Some rows of an open folder.
    fn rows(&self, handle: &[u8]) -> (u8, Body) {
        let mut all = lock(&self.folders);
        let open = all.iter_mut().find(|f| f.0.to_be_bytes() == handle);
        let (mut n, mut rows) = (0, Body::default());
        for i in open.into_iter().flat_map(|f| f.1.by_ref()) {
            // Longer than any file system takes, so it could not be used anyway.
            if i.name.len() > 4096 {
                continue;
            }
            rows = row(rows.text(&i.name).text(""), &i);
            n += 1;
            if n as usize == ROWS || rows.0.len() > FULL {
                break;
            }
        }
        if n == 0 {
            return said(1, "");
        }
        let mut all = Body::default().u32(n);
        all.0.append(&mut rows.0);
        (kind::NAME, all)
    }

    fn opened(&self, path: &[u8], item: Item) -> Body {
        let n = self.last.fetch_add(1, Ordering::Relaxed);
        let f = Arc::new(Reading {
            n,
            path: path.to_vec(),
            size: item.size,
            now: Mutex::new(Now {
                asked: VecDeque::new(),
                busy: false,
                closed: false,
                fresh: Some(item),
                tag: None,
            }),
            more: Condvar::new(),
        });
        let mut all = lock(&self.files);
        if all.len() >= MOST_OPEN {
            all.remove(0).close();
        }
        all.push(f);
        Body::default().text(n.to_be_bytes())
    }

    /// Notes a question about an open file. Gives the file if nobody answers for it yet.
    fn note(&self, handle: &[u8], id: u32, what: What) -> io::Result<Option<Arc<Reading>>> {
        let all = lock(&self.files);
        let f = all.iter().find(|f| f.n.to_be_bytes() == handle);
        let f = f.ok_or_else(|| io::Error::other("this file is not open any more"))?;
        let mut now = lock(&f.now);
        now.asked.push_back((id, what));
        f.more.notify_all();
        Ok((!std::mem::replace(&mut now.busy, true)).then(|| f.clone()))
    }

    /// Answers what is asked about a file, until there is nothing more.
    fn file(&self, line: &mut Line, site: &Site, f: &Reading) {
        loop {
            let (id, what, fresh) = {
                let mut now = lock(&f.now);
                let Some((id, what)) = now.asked.pop_front() else {
                    now.busy = false;
                    return;
                };
                (id, what, now.fresh.take())
            };
            match (what, fresh) {
                (What::Look, Some(i)) => self.answer(id, (kind::ATTRS, row(Body::default(), &i))),
                (What::Look, None) => {
                    let r = self.ask(line, site, kind::FSTAT, &f.path);
                    self.answer(id, r.unwrap_or_else(|e| no(&e)));
                }
                (What::Read(at, n), _) => self.content(line, site, f, (id, at, n)),
            }
        }
    }

    /// Gives the content from one place on, for as long as the questions follow each other.
    fn content(&self, line: &mut Line, site: &Site, f: &Reading, first: (u32, u64, usize)) {
        let path = format!("{}{}", site.base, escape(&f.path));
        let (mut asked, mut buf, mut again) = (Some(first), vec![], false);
        while let Some((id, start, _)) = asked {
            if start >= f.size {
                // Whether it has grown is seen when it is looked at again.
                return self.answer(id, said(1, ""));
            }
            let range = match start {
                0 => String::new(),
                _ => format!("Range: bytes={start}-\r\n"),
            };
            let mut heard = false;
            let r = line.ask(site, "GET", &path, &range, "", |head, body| {
                heard = true;
                let mut skip = start - f.begins(head, start)?;
                while skip > 0 && !lock(&f.now).closed {
                    let n = io::copy(&mut body.take(skip.min(1 << 20)), &mut io::sink())?;
                    skip -= n;
                    if n == 0 {
                        return Err(transfer::changed());
                    }
                }
                while let Some((id, at, n)) = asked {
                    buf.clear();
                    body.take(n.min(MOST_READ) as u64).read_to_end(&mut buf)?;
                    asked = None;
                    if buf.is_empty() {
                        self.answer(id, said(1, ""));
                        break;
                    }
                    self.answer(id, (kind::DATA, Body::default().text(&buf)));
                    let next = at + buf.len() as u64;
                    asked = f.goes_on(next).map(|(id, n)| (id, next, n));
                }
                Ok(())
            });
            let (Err(e), Some((id, at, _))) = (r, asked) else {
                return;
            };
            let silent = !matches!(e, Fault::Other(_));
            let e = io::Error::from(e);
            if e.kind() != io::ErrorKind::ConnectionAborted {
                return self.answer(id, no(&e));
            }
            // Goes on from there on a new line, unless nothing came the last time either.
            if at == start && (again || silent) {
                if heard {
                    return self.answer(id, no(&e)); // only this file can't be had
                }
                site.lost();
                let e = io::Error::new(io::ErrorKind::NotConnected, e.to_string());
                return self.answer(id, no(&e));
            }
            again = at == start;
        }
    }

    /// What needs the server.
    fn ask(&self, line: &mut Line, site: &Site, kind: u8, path: &[u8]) -> io::Result<(u8, Body)> {
        let (item, inside) = look(line, site, path, kind == kind::OPENDIR)?;
        if kind != kind::OPENDIR {
            if kind != kind::OPEN {
                return Ok((kind::ATTRS, row(Body::default(), &item)));
            }
            // Many servers would give a page about it.
            if item.folder {
                return Err(io::Error::other("this is a folder, not a file"));
            }
            return Ok((kind::HANDLE, self.opened(path, item)));
        }
        if !item.folder {
            return Err(io::Error::other("this is not a folder"));
        }
        let n = self.last.fetch_add(1, Ordering::Relaxed);
        let mut all = lock(&self.folders);
        if all.len() >= MOST_OPEN {
            all.remove(0);
        }
        all.push((n, inside.into_iter()));
        Ok((kind::HANDLE, Body::default().text(n.to_be_bytes())))
    }
}

/// The path without `.` and `..`, never above the folder that is offered.
fn clean(path: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = vec![];
    for p in path.split(|b| *b == b'/') {
        match p {
            b"" | b"." => {}
            b".." => drop(parts.pop()),
            p => parts.push(p),
        }
    }
    [b"/", &parts.join(&b'/')[..]].concat()
}

/// Until the other end has gone.
fn serve(mut from: UnixStream, talk: &Arc<Talk>, site: &Arc<Site>) {
    let (jobs, wait) = channel::<Job>();
    let (wait, stop) = (Arc::new(Mutex::new(wait)), gio::Cancellable::new());
    for _ in 0..LINES {
        let (wait, stop) = (wait.clone(), stop.clone());
        let (talk, site) = (talk.clone(), site.clone());
        let work = move || {
            let mut line = Line::new(stop);
            loop {
                let next = lock(&wait).recv();
                match next {
                    Ok(Job::Ask(id, kind, path)) => {
                        let r = talk.ask(&mut line, &site, kind, &path);
                        talk.answer(id, r.unwrap_or_else(|e| no(&e)));
                    }
                    Ok(Job::Read(f)) => talk.file(&mut line, &site, &f),
                    Err(_) => return,
                }
            }
        };
        let name = std::thread::Builder::new().name("webdav".into());
        if name.spawn(work).is_err() {
            break; // the others do it; without any, nothing can be sent, and that is said
        }
    }
    drop(wait);
    while let Ok((kind, body)) = read_packet(&mut from) {
        let mut p = Parts(&body);
        let Ok(id) = p.u32() else { break };
        if kind == kind::INIT {
            // Here the number is the version.
            talk.answer(id, (kind::VERSION, Body::default()));
            continue;
        }
        let what = p.text().unwrap_or_default();
        let reads = kind == kind::OPEN && p.u32().is_ok_and(|how| how == READ_ONLY);
        let answer = match kind {
            kind::OPENDIR | kind::STAT | kind::LSTAT | kind::OPEN
                if kind != kind::OPEN || reads =>
            {
                match jobs.send(Job::Ask(id, kind, clean(what))) {
                    Ok(()) => continue,
                    Err(_) => no(&gone()),
                }
            }
            kind::READ | kind::FSTAT => {
                let asked = match kind {
                    kind::READ => (|| {
                        let at = u64::from(p.u32()?) << 32 | u64::from(p.u32()?);
                        Ok(What::Read(at, p.u32()? as usize))
                    })(),
                    _ => Ok(What::Look),
                };
                match asked.and_then(|a| talk.note(what, id, a)) {
                    Ok(None) => continue,
                    Ok(Some(f)) => match jobs.send(Job::Read(f)) {
                        Ok(()) => continue,
                        Err(_) => no(&gone()),
                    },
                    Err(e) => no(&e),
                }
            }
            kind::REALPATH => {
                let one = Body::default().u32(1).text(clean(what)).text("").u32(0);
                (kind::NAME, one)
            }
            kind::READDIR => talk.rows(what),
            kind::CLOSE => {
                lock(&talk.folders).retain(|f| f.0.to_be_bytes() != what);
                lock(&talk.files).retain(|f| {
                    let other = f.n.to_be_bytes() != what;
                    if !other {
                        f.close();
                    }
                    other
                });
                said(0, "")
            }
            _ => said(7, "this is not built yet for WebDAV"),
        };
        talk.answer(id, answer);
    }
    stop.cancel();
    lock(&talk.files).drain(..).for_each(|f| f.close());
}

impl Sftp {
    /// The files of a server with WebDAV, where the user has signed in.
    pub(crate) fn web(site: Arc<Site>) -> io::Result<Sftp> {
        Sftp::begin(Arc::new(move || {
            let (ours, theirs) = UnixStream::pair()?;
            let (from, site) = (ours.try_clone()?, site.clone());
            let talk = Arc::new(Talk {
                to: Mutex::new(theirs.try_clone()?),
                folders: Mutex::default(),
                files: Mutex::default(),
                last: AtomicU32::new(0),
            });
            std::thread::Builder::new()
                .name("webdav-talk".into())
                .spawn(move || serve(theirs, &talk, &site))?;
            Ok(Ends {
                to: Box::new(Half(ours)),
                from: Box::new(from),
                child: None,
            })
        }))
    }
}

#[test]
fn never_above_the_offered_folder() {
    for (path, want) in [
        (".", "/"),
        ("/", "/"),
        ("/a//b/", "/a/b"),
        ("/a/./../../b", "/b"),
        ("/../..", "/"),
    ] {
        assert_eq!(clean(path.as_bytes()), want.as_bytes());
    }
}
