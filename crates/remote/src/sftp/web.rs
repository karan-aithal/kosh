//! Answers the questions of SFTP by asking a server with WebDAV, inside this program. So all that
//! works with the files of a server works with both kinds.
//!
//! So far it only looks. Whatever would read or change a file is refused here, so nothing that
//! forgets to ask can do harm.
use super::*;
use crate::{
    dav::{look, Item},
    http::{Line, Site},
};
use gio::prelude::*;
use std::os::unix::net::UnixStream;

/// Lines to the server for one session, as web browsers have them.
const LINES: usize = 4;
/// In one answer. Kept well below what a packet may have.
const ROWS: usize = 500;
const FULL: usize = 200 << 10;
/// Folders being read at once. The oldest is given up: nobody waits for it any more.
const MOST_OPEN: usize = 256;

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

struct Talk {
    to: Mutex<UnixStream>,
    folders: Mutex<Folders>,
    last: AtomicU32,
}

fn row(b: Body, i: &Item) -> Body {
    let kind = if i.folder { 0o040_000 } else { 0o100_000 };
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

    /// What needs the server.
    fn ask(&self, line: &mut Line, site: &Site, kind: u8, path: &[u8]) -> io::Result<(u8, Body)> {
        let (item, inside) = look(line, site, path, kind == kind::OPENDIR)?;
        if kind != kind::OPENDIR {
            return Ok((kind::ATTRS, row(Body::default(), &item)));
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
    let (jobs, wait) = channel::<(u32, u8, Vec<u8>)>();
    let (wait, stop) = (Arc::new(Mutex::new(wait)), gio::Cancellable::new());
    for _ in 0..LINES {
        let (wait, stop) = (wait.clone(), stop.clone());
        let (talk, site) = (talk.clone(), site.clone());
        let work = move || {
            let mut line = Line::new(stop);
            loop {
                let next = lock(&wait).recv();
                let Ok((id, kind, path)) = next else { return };
                let r = talk.ask(&mut line, &site, kind, &path);
                talk.answer(id, r.unwrap_or_else(|e| no(&e)));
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
        let answer = match kind {
            kind::OPENDIR | kind::STAT | kind::LSTAT => match jobs.send((id, kind, clean(what))) {
                Ok(()) => continue,
                Err(_) => no(&gone()),
            },
            kind::REALPATH => {
                let one = Body::default().u32(1).text(clean(what)).text("").u32(0);
                (kind::NAME, one)
            }
            kind::READDIR => talk.rows(what),
            kind::CLOSE => {
                lock(&talk.folders).retain(|f| f.0.to_be_bytes() != what);
                said(0, "")
            }
            _ => said(7, "this is not built yet for WebDAV"),
        };
        talk.answer(id, answer);
    }
    stop.cancel();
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
