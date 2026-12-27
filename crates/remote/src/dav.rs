//! Folders over WebDAV: what a server answers, and signing in.
use crate::{
    connect::{Connection, End, Event, Failure, Reply, Way},
    hosts::{escape, unescape},
    http::{lock, odd, Fault, Head, Line, Site},
    question::plain,
    Address, Question, Sftp,
};
use gio::prelude::*;
use quick_xml::{
    events::Event as Xml,
    name::{Namespace, ResolveResult},
    NsReader,
};
use rustix::event::{poll, PollFd, PollFlags};
use std::{
    fs, io,
    io::{BufReader, Read, Write},
    os::unix::{fs::OpenOptionsExt, net::UnixStream},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use zeroize::Zeroizing;

/// Of one answer about a folder. Enough for some hundred thousand files.
// ponytail: all of a folder is taken in before the first row is shown, and a larger one is an
// error. WebDAV has no way to ask for a part.
const MOST: u64 = 256 << 20;
const MOST_TEXT: usize = 64 << 10;
const DEEPEST: usize = 64;

/// What is asked about each item.
const ASK: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:propfind xmlns:D=\"DAV:\"><D:prop>\
                   <D:resourcetype/><D:getcontentlength/><D:getlastmodified/></D:prop></D:propfind>";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Item {
    /// Bytes, because a server may hold any. It can also be no possible name.
    pub name: Vec<u8>,
    pub folder: bool,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Clone, Copy, PartialEq)]
enum El {
    Response,
    Href,
    Propstat,
    Status,
    Prop,
    Type,
    Collection,
    Size,
    Time,
    Other,
}

fn element(space: ResolveResult, name: &str) -> El {
    if space != ResolveResult::Bound(Namespace("DAV:")) {
        return El::Other;
    }
    match name {
        "response" => El::Response,
        "href" => El::Href,
        "propstat" => El::Propstat,
        "status" => El::Status,
        "prop" => El::Prop,
        "resourcetype" => El::Type,
        "collection" => El::Collection,
        "getcontentlength" => El::Size,
        "getlastmodified" => El::Time,
        _ => El::Other,
    }
}

/// `&amp;` and its like. A server can't make up its own.
fn sign(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let n = name.strip_prefix('#')?;
            let n = match n.strip_prefix('x') {
                Some(h) => u32::from_str_radix(h, 16),
                None => n.parse(),
            };
            char::from_u32(n.ok()?)?
        }
    })
}

/// The parts of the path in an address, decoded.
fn steps(href: &str) -> Vec<Vec<u8>> {
    let path = match href.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("", |i| &rest[i..]),
        None => href,
    };
    let parts = path.split('/').filter(|p| !p.is_empty());
    parts.map(unescape).collect()
}

/// The item that was asked for, and what is in it. `asked` is its whole path, as in an address.
pub(crate) fn read(from: impl Read, asked: &str) -> io::Result<(Item, Vec<Item>)> {
    let asked = steps(asked);
    let mut from = from.take(MOST);
    let mut xml = NsReader::from_reader(BufReader::new(&mut from));
    xml.config_mut().expand_empty_elements = true;
    let (mut buf, mut text) = (vec![], String::new());
    let mut path: Vec<El> = vec![];
    let (mut href, mut item, mut part) = (None, None, Item::default());
    let (mut good, mut itself, mut inside) = (false, None, vec![]);
    loop {
        buf.clear();
        let (space, event) = match xml.read_resolved_event_into(&mut buf) {
            Ok(e) => e,
            Err(quick_xml::Error::Io(e)) => return Err(io::Error::new(e.kind(), e.to_string())),
            Err(_) => break,
        };
        match event {
            Xml::Start(e) => {
                let el = element(space, e.local_name().as_ref());
                match el {
                    El::Response => (href, item) = (None, None),
                    El::Propstat => (good, part) = (false, Item::default()),
                    El::Collection if path.ends_with(&[El::Prop, El::Type]) => part.folder = true,
                    _ => {}
                }
                text.clear();
                path.push(el);
                if path.len() > DEEPEST {
                    return Err(odd());
                }
            }
            Xml::Text(t) => text += &t.xml10_content(),
            Xml::CData(t) => text += &t.into_inner(),
            Xml::GeneralRef(r) => text.push(sign(&r.into_inner()).ok_or_else(odd)?),
            Xml::End(_) => {
                let el = path.pop().ok_or_else(odd)?;
                let t = text.trim();
                match (path.last(), el) {
                    (Some(El::Response), El::Href) => href = href.or(Some(steps(t))),
                    (Some(El::Propstat), El::Status) => good = t.split(' ').nth(1) == Some("200"),
                    (Some(El::Prop), El::Size) => part.size = t.parse().unwrap_or(0),
                    (Some(El::Prop), El::Time) => {
                        let when = jiff::fmt::rfc2822::parse(t);
                        part.mtime = when.map_or(0, |t| t.timestamp().as_second());
                    }
                    (Some(El::Response), El::Propstat) if good => item = Some(part.clone()),
                    (_, El::Response) => {
                        if let (Some(at), Some(mut i)) = (href.take(), item.take()) {
                            if at == asked {
                                itself = Some(i);
                            } else if let Some((name, above)) = at.split_last() {
                                if above == asked {
                                    i.name.clone_from(name);
                                    inside.push(i);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                text.clear();
            }
            Xml::Eof if path.is_empty() => {
                // Without it the answer is about something else, and an empty folder a lie.
                let elsewhere = "the server's answer is about another place than was asked for";
                return Ok((itself.ok_or_else(|| io::Error::other(elsewhere))?, inside));
            }
            Xml::Eof => break,
            _ => {}
        }
        if text.len() > MOST_TEXT {
            return Err(odd());
        }
    }
    drop(xml);
    Err(match from.limit() {
        0 => io::Error::other("the folder is too large"),
        _ => odd(),
    })
}

/// What a status means that is not the answer hoped for.
pub(crate) fn failed(head: &Head) -> io::Error {
    let (kind, why) = match head.status {
        401 => (
            io::ErrorKind::Other,
            "the server wants you to sign in again; disconnect and connect again",
        ),
        403 => (io::ErrorKind::PermissionDenied, "you don't have permission"),
        404 | 410 => (io::ErrorKind::NotFound, "it is not there any more"),
        409 => (
            io::ErrorKind::Other,
            "the folder it belongs in is not there",
        ),
        412 => (
            io::ErrorKind::Other,
            "something with that name is there already",
        ),
        413 => (io::ErrorKind::Other, "it is too large for this server"),
        423 => (io::ErrorKind::Other, "it is locked"),
        507 => (io::ErrorKind::Other, "the server has no space left"),
        429 | 503 => (
            io::ErrorKind::Other,
            "the server is too busy, try again later",
        ),
        s => return io::Error::other(format!("the server answered with the number {s}")),
    };
    io::Error::new(kind, why)
}

const LOOK: &str = "Content-Type: application/xml; charset=utf-8\r\nDepth: ";

/// Asks about an item, and with `inside` also about what is in it. `path` starts with `/`.
pub(crate) fn look(
    line: &mut Line,
    site: &Site,
    path: &[u8],
    inside: bool,
) -> Result<(Item, Vec<Item>), Fault> {
    let mut at = format!("{}{}", site.base, escape(path));
    if inside && !at.ends_with('/') {
        at.push('/');
    }
    let more = format!("{LOOK}{}\r\n", u8::from(inside));
    // Some servers want a slash at the end of a folder, and nobody knows yet that it is one.
    for _ in 0..2 {
        let r = line.ask(site, "PROPFIND", &at, &more, ASK, |head, body| {
            if head.status == 207 {
                return read(body, &at).map(Some);
            }
            let to = head.get("location").unwrap_or_default();
            let slash = (300..400).contains(&head.status) && !at.ends_with('/');
            if slash && to.ends_with('/') && steps(to) == steps(&at) {
                return Ok(None);
            }
            Err(failed(head))
        });
        match r? {
            Some(found) => return Ok(found),
            None => at.push('/'),
        }
    }
    Err(odd().into())
}

/// How the server took the first question.
enum First {
    Good,
    /// The ways of signing in that it names.
    SignIn(Vec<String>),
    Bad(String),
}

fn first(line: &mut Line, site: &Site) -> Result<First, Fault> {
    let at = format!("{}/", site.base);
    let more = format!("{LOOK}0\r\n");
    line.ask(site, "PROPFIND", &at, &more, ASK, |head, body| {
        Ok(match head.status {
            207 => match read(body, &at)?.0.folder {
                true => First::Good,
                false => First::Bad("this address is that of a file, not of a folder".into()),
            },
            401 => {
                let way = |w: &str| w.split(' ').next().unwrap_or_default().to_owned();
                First::SignIn(head.all("www-authenticate").map(way).collect())
            }
            // Never followed: the password would go there too.
            300..400 => {
                let to = head.get("location").unwrap_or_default();
                let to: String = plain(to).chars().take(300).collect();
                First::Bad(format!(
                    "the server sends you to another address. If you trust it, add that one: {to}"
                ))
            }
            404 | 410 => First::Bad("there is no such folder on the server".into()),
            403 => First::Bad("the server doesn't let you in there".into()),
            200..300 | 400 | 405 | 501 => First::Bad(
                "there is no WebDAV at this address. The settings of the server say which one it \
                 is; with Nextcloud it ends in /remote.php/dav/files/ and your name"
                    .into(),
            ),
            _ => First::Bad(failed(head).to_string()),
        })
    })
}

/// The certificates the user agreed to: a server and a fingerprint on each line.
struct Known(PathBuf);

impl Known {
    fn lines(&self) -> io::Result<String> {
        match fs::read_to_string(&self.0) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            r => r,
        }
    }

    fn get(&self, name: &str) -> io::Result<Option<String>> {
        let all = self.lines()?;
        let mut found = all.lines().filter_map(|l| l.split_once(' '));
        Ok(found.find(|l| l.0 == name).map(|l| l.1.to_owned()))
    }

    fn put(&self, name: &str, fingerprint: &str) -> io::Result<()> {
        let old = self.lines()?;
        let others = |l: &&str| l.split_once(' ').is_none_or(|l| l.0 != name);
        let others = old.lines().filter(others).map(|l| format!("{l}\n"));
        let all = others.collect::<String>() + &format!("{name} {fingerprint}\n");
        if let Some(d) = self.0.parent() {
            fs::create_dir_all(d)?;
        }
        let new = self.0.with_extension(format!("{}.new", std::process::id()));
        let _ = fs::remove_file(&new); // of a crash
        let mut how = fs::OpenOptions::new();
        let mut f = how.write(true).create_new(true).mode(0o600).open(&new)?;
        f.write_all(all.as_bytes())?;
        f.sync_all()?;
        fs::rename(new, &self.0)
    }
}

/// Starts connecting to a server with WebDAV. `known` is the file of certificates that the user
/// agreed to. Otherwise as [`crate::connect`].
pub fn connect_web(
    to: &Address,
    known: PathBuf,
    mut tell: impl FnMut(Event) + Send + 'static,
) -> io::Result<Connection> {
    crate::no_dumps()?;
    let (mine, stop) = UnixStream::pair()?;
    let to = to.clone();
    let thread = std::thread::Builder::new()
        .name("connection".into())
        .spawn(move || {
            let end = run(&to, &Known(known), &stop, &mut tell);
            tell(Event::Ended(end.unwrap_or_else(|f| match f {
                Fault::Stopped => End::Stopped,
                Fault::NoSuchName => End::Failed(Failure::NoSuchName),
                Fault::NoAnswer => End::Failed(Failure::NoAnswer),
                f => End::Failed(Failure::Other(io::Error::from(f).to_string())),
            })));
        })?;
    Ok(Connection { stop: mine, thread })
}

/// Waits for one of these to have something, or to be closed.
fn wait(all: &[&UnixStream]) -> io::Result<Vec<bool>> {
    let mut fds: Vec<_> = all.iter().map(|s| PollFd::new(*s, PollFlags::IN)).collect();
    loop {
        match poll(&mut fds, None) {
            Err(rustix::io::Errno::INTR) => {}
            r => {
                r?;
                return Ok(fds.iter().map(|f| !f.revents().is_empty()).collect());
            }
        }
    }
}

/// Asks the user. Without an answer it is over.
fn ask(
    n: &mut u64,
    q: Question,
    stop: &UnixStream,
    tell: &mut dyn FnMut(Event),
) -> Result<Zeroizing<String>, Fault> {
    let (mut mine, theirs) = UnixStream::pair()?;
    *n += 1;
    tell(Event::Ask(*n, 0, q, Reply(theirs)));
    if wait(&[stop, &mine])?[0] {
        return Err(Fault::Stopped);
    }
    // Long enough at once, so that no copy stays behind.
    let mut all = Zeroizing::new(Vec::with_capacity(64 << 10));
    mine.set_read_timeout(Some(Duration::from_secs(2)))?;
    Read::by_ref(&mut mine)
        .take(64 << 10)
        .read_to_end(&mut all)?;
    tell(Event::Over(*n));
    let text = std::str::from_utf8(&all).ok();
    let text = text.and_then(|t| t.strip_prefix('='));
    let text = text.ok_or_else(|| io::Error::other("the question was not answered"))?;
    Ok(Zeroizing::new(text.to_owned()))
}

fn run(
    to: &Address,
    known: &Known,
    stop: &UnixStream,
    tell: &mut dyn FnMut(Event),
) -> Result<End, Fault> {
    let site = Site::new(to).ok_or_else(odd)?;
    let before = known.get(&site.name())?;
    lock(&site.trusted).clone_from(&before);
    let cancel = gio::Cancellable::new();
    let (watched, c) = (stop.try_clone()?, cancel.clone());
    // What the network does can be ended only from outside. Ends itself with the `Connection`.
    std::thread::Builder::new()
        .name("connection-end".into())
        .spawn(move || {
            let _ = wait(&[&watched]);
            c.cancel();
        })?;
    let user = to.names().0;
    let mut line = Line::new(cancel);
    let (mut n, mut tries) = (0, 0);
    loop {
        let bad = |why: String| Ok(End::Failed(Failure::Other(why)));
        match first(&mut line, &site) {
            Ok(First::Good) => break,
            Ok(First::Bad(why)) => return bad(why),
            Ok(First::SignIn(ways)) => {
                if !ways.iter().any(|w| w.eq_ignore_ascii_case("basic")) {
                    let ways: String = plain(&ways.join(", ")).chars().take(100).collect();
                    return bad(format!(
                        "it wants a way of signing in that is not built yet: {ways}"
                    ));
                }
                let Some(user) = &user else {
                    return bad(
                        "it wants you to sign in. Add the server again with your user \
                                name in front, as in davs://name@example.org"
                            .into(),
                    );
                };
                // More could lock the account.
                if tries == 3 {
                    return Ok(End::Failed(Failure::Refused("password".into())));
                }
                tries += 1;
                let q = Question::Password(format!("{user}@{}", site.host));
                site.sign_in(user, &ask(&mut n, q, stop, tell)?);
            }
            Err(Fault::Certificate(d)) => {
                let q = Question::Certificate {
                    host: site.name(),
                    why: d.why,
                    fingerprint: d.fingerprint.clone(),
                    changed: before.is_some(),
                };
                if *ask(&mut n, q, stop, tell)? != "yes" {
                    return Ok(End::Stopped);
                }
                known.put(&site.name(), &d.fingerprint)?;
                *lock(&site.trusted) = Some(d.fingerprint);
            }
            Err(f) => return Err(f),
        }
    }
    let (mut heard, gone) = UnixStream::pair()?;
    *lock(&site.gone) = Some(gone);
    let files = Sftp::web(Arc::new(site))?;
    tell(Event::Ready(Way::Files(Box::new(files))));
    // ponytail: that the server is gone is only noticed when a file is being read. When looking at
    // a folder the question fails, and the next one is tried again.
    if !wait(&[stop, &heard])?[0] && heard.read(&mut [0])? > 0 {
        return Ok(End::Lost("the server doesn't answer".into()));
    }
    wait(&[stop])?;
    Ok(End::Stopped)
}

#[test]
fn a_hostile_answer() {
    let all = |inside: &str| {
        let text = format!("<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" xmlns:x=\"urn:x\">{inside}</d:multistatus>");
        read(text.as_bytes(), "/dav/a%20b/")
    };
    let one = |href: &str, prop: &str| {
        format!("<d:response><d:href>{href}</d:href><d:propstat><d:prop>{prop}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><d:getcontentlength>99</d:getcontentlength></d:prop><d:status>HTTP/1.1 404 No</d:status></d:propstat></d:response>")
    };
    let folder = "<d:resourcetype><d:collection/></d:resourcetype>";
    let itself = one("/dav/a%20b/", folder);
    let file = "<d:resourcetype/><d:getcontentlength>12</d:getcontentlength><d:getlastmodified>Sun, 06 Nov 1994 08:49:37 GMT</d:getlastmodified>";
    let good = [
        itself.clone(),
        one("/dav/a%20b/x&amp;y%2520.txt", file),
        one("https://h:1/dav/a%20b/%FF%0A/", folder),
        // Not the kind that is meant.
        one(
            "/dav/a%20b/no",
            "<x:resourcetype><x:collection/></x:resourcetype><x:getcontentlength>7</x:getcontentlength>",
        ),
        // Elsewhere: above, below, beside, on the way.
        one("/etc/passwd", file),
        one("/dav/a%20b/c/d", file),
        one("/dav", folder),
        one("/dav/other/x", file),
        one("/dav/a%20b/../x", file),
        "<d:response><d:href>/dav/a%20b/gone</d:href><d:status>HTTP/1.1 404 No</d:status></d:response>".into(),
        // Not a possible name. Left out where names are taken in, see `sftp`.
        one("/dav/a%20b/..", folder),
        one("/dav/a%20b/a%2Fb", file),
    ];
    let (me, inside) = all(&good.concat()).unwrap();
    assert!(me.folder);
    let item = |name: &[u8], folder, size, mtime| Item {
        name: name.into(),
        folder,
        size,
        mtime,
    };
    assert_eq!(
        inside,
        [
            item(b"x&y%20.txt", false, 12, 784_111_777),
            item(b"\xff\n", true, 0, 0),
            item(b"no", false, 0, 0),
            item(b"..", true, 0, 0),
            item(b"a/b", false, 12, 784_111_777),
        ]
    );
    // An answer about something else is no empty folder.
    for bad in [
        "",
        "&me;",
        &one("/elsewhere/", folder),
        &one("/dav/a%20b/x", file),
    ] {
        assert!(all(bad).is_err(), "{bad}");
    }
    assert!(all(&(itself.clone() + "&me;")).is_err());
    assert!(all(&(itself.clone() + &"<a>".repeat(100))).is_err());
    let long = one(&"x".repeat(MOST_TEXT + 1), file);
    assert!(all(&(itself.clone() + &long)).is_err());
    // Cut off anywhere.
    let whole = format!("<d:multistatus xmlns:d=\"DAV:\">{itself}</d:multistatus>");
    for n in 0..whole.len() {
        assert!(read(&whole.as_bytes()[..n], "/dav/a%20b/").is_err(), "{n}");
    }
    assert!(read(whole.as_bytes(), "/dav/a b").is_ok());
    // Texts that stand for other texts, each longer than the one before.
    let bomb = format!("<!DOCTYPE a [<!ENTITY a \"aaaa\"><!ENTITY b \"&a;&a;\">]><d:multistatus xmlns:d=\"DAV:\">{itself}&b;</d:multistatus>");
    assert!(read(bomb.as_bytes(), "/dav/a%20b/").is_err());
}
