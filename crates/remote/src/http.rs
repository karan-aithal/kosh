//! Speaks HTTP/1.1 with one server, over the system's own TLS (GIO). Only what WebDAV needs. The
//! server is not trusted: what it sends is measured, and it can't send anybody elsewhere.
use gio::prelude::*;
use std::{
    cell::RefCell,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    rc::Rc,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// Seconds without a sign of life.
const CONNECT: u32 = 20;
/// Some servers think for long about a large folder.
const SILENT: u32 = 120;
/// The same after a change: some put a large file together before they answer.
const SILENT_AFTER: u32 = 600;
/// Servers close a line that was not used for some seconds. A change is not sent on one that old.
const FRESH: Duration = Duration::from_secs(2);
const MOST_LINE: u64 = 16 << 10;
const MOST_LINES: usize = 200;
const BROKE_OFF: &str = "the server broke off in the middle";

/// Where the server is, and what it is told and trusted with.
pub(crate) struct Site {
    tls: bool,
    pub host: String,
    port: u16,
    /// Comes before every path, already as in an address.
    pub base: String,
    /// The line that signs in.
    sign: Mutex<Option<Zeroizing<String>>>,
    /// The certificate that the user agreed to, if the system does not trust it.
    pub trusted: Mutex<Option<String>>,
    /// Hears that the server is gone, see `lost`.
    pub gone: Mutex<Option<UnixStream>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A certificate the system does not trust.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Doubt {
    pub fingerprint: String,
    pub why: String,
}

#[derive(Debug)]
pub(crate) enum Fault {
    Certificate(Doubt),
    NoSuchName,
    NoAnswer,
    Stopped,
    Other(io::Error),
}

impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Fault {
        Fault::Other(e)
    }
}

impl From<glib::Error> for Fault {
    fn from(e: glib::Error) -> Fault {
        use gio::IOErrorEnum::*;
        if e.matches(gio::ResolverError::NotFound)
            || e.matches(gio::ResolverError::TemporaryFailure)
        {
            return Fault::NoSuchName;
        }
        match e.kind::<gio::IOErrorEnum>() {
            Some(Cancelled) => Fault::Stopped,
            Some(ConnectionRefused | TimedOut | HostUnreachable | NetworkUnreachable) => {
                Fault::NoAnswer
            }
            _ => Fault::Other(aborted(e.message())),
        }
    }
}

impl From<Fault> for io::Error {
    fn from(f: Fault) -> io::Error {
        match f {
            Fault::Certificate(_) => {
                io::Error::other("its certificate has changed; disconnect and connect again")
            }
            Fault::NoSuchName => aborted("the server can't be found; is there a network?"),
            Fault::NoAnswer => aborted("the server doesn't answer"),
            Fault::Stopped => io::ErrorKind::Interrupted.into(),
            Fault::Other(e) => e,
        }
    }
}

/// It is the network or the server that failed, not the question.
fn aborted(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, why)
}

pub(crate) fn odd() -> io::Error {
    io::Error::other("the server sent something that makes no sense")
}

/// Text for the start of a request. No copy is left in memory.
fn base64(bytes: &[u8]) -> Zeroizing<String> {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Zeroizing::new(String::with_capacity(bytes.len().div_ceil(3) * 4));
    for three in bytes.chunks(3) {
        let n = (0..3).fold(0, |n, i| {
            n << 8 | usize::from(three.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            out.push(match i <= three.len() {
                true => SIGNS[n >> (18 - 6 * i) & 63].into(),
                false => '=',
            });
        }
    }
    out
}

impl Site {
    pub fn new(to: &crate::Address) -> Option<Site> {
        let (tls, host, port, base) = to.web()?;
        Some(Site {
            tls,
            host: host.into(),
            port,
            base: base.into(),
            sign: Mutex::default(),
            trusted: Mutex::default(),
            gone: Mutex::default(),
        })
    }

    pub fn sign_in(&self, user: &str, password: &str) {
        let mut both = Zeroizing::new(String::with_capacity(user.len() + 1 + password.len()));
        [user, ":", password].iter().for_each(|t| both.push_str(t));
        *lock(&self.sign) = Some(base64(both.as_bytes()));
    }

    /// Ends the connection, so that the user hears of it and it is made again.
    pub fn lost(&self) {
        if let Some(mut to) = lock(&self.gone).take() {
            let _ = to.write_all(b"x");
        }
    }

    /// As in the first lines of a request: without the usual number.
    fn short(&self) -> String {
        let name = self.name();
        let usual = if self.tls { ":443" } else { ":80" };
        name.strip_suffix(usual).unwrap_or(&name).to_owned()
    }

    /// The whole address of a path that is written as in one.
    pub fn address(&self, path: &str) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}{path}", self.short())
    }

    /// For the user, and for the file of certificates.
    pub fn name(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]:{}", self.host, self.port),
            false => format!("{}:{}", self.host, self.port),
        }
    }
}

struct In(gio::InputStream, gio::Cancellable);

impl Read for In {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let r = self.0.read(buf, Some(&self.1));
        r.map_err(|e| Fault::from(e).into())
    }
}

struct Wire {
    out: gio::OutputStream,
    from: BufReader<In>,
    socket: gio::Socket,
    used: Instant,
    /// Closes when dropped.
    _all: gio::IOStream,
}

/// The first part of an answer.
pub(crate) struct Head {
    pub status: u16,
    lines: Vec<(String, String)>,
}

impl Head {
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        let same = move |l: &&(String, String)| l.0.eq_ignore_ascii_case(name);
        self.lines.iter().filter(same).map(|l| &*l.1)
    }
    pub fn get<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.all(name).next()
    }
}

enum Left {
    Bytes(u64),
    /// In pieces: what is left of this one, and whether none came before.
    Pieces(u64, bool),
    UntilClosed,
    Nothing,
}

struct Body<R> {
    from: R,
    left: Left,
}

/// Without its end.
fn line(from: &mut impl BufRead) -> io::Result<String> {
    let mut l = vec![];
    from.take(MOST_LINE).read_until(b'\n', &mut l)?;
    match l.pop() {
        Some(b'\n') => {}
        None => return Err(aborted(BROKE_OFF)),
        _ => return Err(odd()),
    }
    if l.last() == Some(&b'\r') {
        l.pop();
    }
    Ok(String::from_utf8_lossy(&l).into_owned())
}

impl<R: BufRead> Read for Body<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Left::Pieces(0, first) = self.left {
            if !first && !line(&mut self.from)?.is_empty() {
                return Err(odd());
            }
            let size = line(&mut self.from)?;
            let size = size.split(';').next().unwrap_or_default().trim();
            // Rust would also take a "+".
            let hex = size.bytes().all(|b| b.is_ascii_hexdigit());
            let size = u64::from_str_radix(size, 16).ok().filter(|_| hex);
            self.left = match size.ok_or_else(odd)? {
                0 => {
                    let mut n = 0;
                    while !line(&mut self.from)?.is_empty() {
                        n += 1;
                        if n > MOST_LINES {
                            return Err(odd());
                        }
                    }
                    Left::Nothing
                }
                n => Left::Pieces(n, false),
            };
        }
        let left = match &mut self.left {
            Left::Nothing => return Ok(0),
            Left::UntilClosed => {
                let n = self.from.read(buf)?;
                if n == 0 {
                    self.left = Left::Nothing;
                }
                return Ok(n);
            }
            Left::Bytes(n) | Left::Pieces(n, _) => n,
        };
        let most = buf.len().min(usize::try_from(*left).unwrap_or(usize::MAX));
        let n = self.from.read(&mut buf[..most])?;
        if n == 0 {
            return Err(aborted(BROKE_OFF));
        }
        *left -= n as u64;
        if matches!(self.left, Left::Bytes(0)) {
            self.left = Left::Nothing;
        }
        Ok(n)
    }
}

/// The first part of an answer, and what will follow.
fn head(from: &mut impl BufRead) -> io::Result<(Head, Left)> {
    // Some servers say first that there will be an answer.
    for _ in 0..10 {
        let first = line(from)?;
        let mut words = first.split(' ');
        let http = words.next().is_some_and(|w| w.starts_with("HTTP/1."));
        let status = words.next().and_then(|w| w.parse().ok());
        let status = status.filter(|s| http && (100..600).contains(s));
        let status = status.ok_or_else(odd)?;
        let mut lines = vec![];
        loop {
            let l = line(from)?;
            if l.is_empty() {
                break;
            }
            let (name, text) = l.split_once(':').ok_or_else(odd)?;
            lines.push((name.to_owned(), text.trim().to_owned()));
            if lines.len() > MOST_LINES {
                return Err(odd());
            }
        }
        if status < 200 {
            continue;
        }
        let head = Head { status, lines };
        let packed = head.get("content-encoding");
        if packed.is_some_and(|e| !e.eq_ignore_ascii_case("identity")) {
            return Err(odd());
        }
        let left = match (status, head.get("transfer-encoding")) {
            (204 | 304, _) => Left::Nothing,
            (_, Some(t)) if t.eq_ignore_ascii_case("chunked") => Left::Pieces(0, true),
            (_, Some(_)) => return Err(odd()),
            (_, None) => match head.get("content-length") {
                Some(n) => match n.parse().map_err(|_| odd())? {
                    0 => Left::Nothing,
                    n => Left::Bytes(n),
                },
                None => Left::UntilClosed,
            },
        };
        return Ok((head, left));
    }
    Err(odd())
}

/// The start of a request with a body of `size` bytes, and that body if it is there already.
fn request(
    site: &Site,
    method: &str,
    path: &str,
    more: &str,
    size: u64,
    body: &str,
) -> io::Result<Zeroizing<String>> {
    // Everything else could begin a line of its own.
    if !path.starts_with('/') || path.contains(|c: char| !c.is_ascii_graphic()) {
        return Err(odd());
    }
    let start = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: file-manager\r\n\
         Accept-Encoding: identity\r\nContent-Length: {size}\r\n{more}",
        site.short(),
    );
    let sign = lock(&site.sign).clone();
    let sign = sign.as_ref().map_or("", |s| s.as_str());
    let (before, after) = match sign {
        "" => ("", "\r\n"),
        _ => ("Authorization: Basic ", "\r\n\r\n"),
    };
    // Made large enough at once, so that no copy of the password stays in memory.
    let parts = [&start, before, sign, after, body];
    let mut all = Zeroizing::new(String::with_capacity(parts.iter().map(|p| p.len()).sum()));
    parts.iter().for_each(|p| all.push_str(p));
    Ok(all)
}

/// One line to the server. It is kept open from one question to the next.
pub(crate) struct Line {
    stop: gio::Cancellable,
    wire: Option<Wire>,
}

impl Line {
    pub fn new(stop: gio::Cancellable) -> Line {
        Line { stop, wire: None }
    }

    fn open(&self, site: &Site) -> Result<Wire, Fault> {
        let client = gio::SocketClient::new();
        client.set_timeout(CONNECT);
        let to = gio::NetworkAddress::new(&site.host, site.port);
        let plain = SocketClientExt::connect(&client, &to, Some(&self.stop))?;
        let all: gio::IOStream = if site.tls {
            let tls = gio::TlsClientConnection::new(&plain, Some(&to))?;
            let seen = Rc::new(RefCell::new(None));
            let (note, trusted) = (seen.clone(), lock(&site.trusted).clone());
            // Asked only if the system does not trust it.
            tls.connect_accept_certificate(move |_, c, why| {
                let doubt = doubt(c, why);
                let good = doubt
                    .as_ref()
                    .is_some_and(|d| Some(&d.fingerprint) == trusted.as_ref());
                note.replace(doubt.filter(|_| !good));
                good
            });
            if let Err(e) = tls.handshake(Some(&self.stop)) {
                return Err(seen.take().map_or_else(|| e.into(), Fault::Certificate));
            }
            tls.upcast()
        } else {
            plain.clone().upcast()
        };
        plain.socket().set_timeout(SILENT);
        Ok(Wire {
            out: all.output_stream(),
            from: BufReader::new(In(all.input_stream(), self.stop.clone())),
            socket: plain.socket(),
            used: Instant::now(),
            _all: all,
        })
    }

    /// Asks, and hands the answer to `take`. `path` is written as in an address and starts with
    /// `/`. Only for questions that change nothing: one can be sent twice.
    pub fn ask<T>(
        &mut self,
        site: &Site,
        method: &str,
        path: &str,
        more: &str,
        body: &str,
        take: impl FnOnce(&Head, &mut dyn Read) -> io::Result<T>,
    ) -> Result<T, Fault> {
        let all = request(site, method, path, more, body.len() as u64, body)?;
        let old = self.wire.take();
        let used = old.is_some();
        let mut wire = match old {
            Some(w) => w,
            None => self.open(site)?,
        };
        let mut said = self.send(&mut wire, &all);
        // The server may have closed a line that was not used for a while.
        if used && said.is_err() && !self.stop.is_cancelled() {
            wire = self.open(site)?;
            said = self.send(&mut wire, &all);
        }
        let (head, left) = said?;
        self.finish(wire, head, left, take)
    }

    /// Asks for a change, with `size` bytes that `give` puts into the empty buffer it gets, some
    /// at a time. It is sent once: if the line breaks, nobody knows whether it was done.
    #[allow(clippy::too_many_arguments)]
    pub fn change(
        &mut self,
        site: &Site,
        method: &str,
        path: &str,
        more: &str,
        size: u64,
        mut give: impl FnMut(&mut Vec<u8>) -> io::Result<()>,
        take: impl FnOnce(&Head) -> io::Result<()>,
    ) -> Result<(), Fault> {
        let all = request(site, method, path, more, size, "")?;
        let old = self.wire.take().filter(|w| w.used.elapsed() < FRESH);
        let mut wire = match old {
            Some(w) => w,
            None => self.open(site)?,
        };
        wire.socket.set_timeout(SILENT_AFTER);
        let mut sent = self.write(&mut wire, all.as_bytes());
        let (mut left, mut buf) = (size, vec![]);
        while left > 0 && sent.is_ok() {
            buf.clear();
            give(&mut buf)?; // the line is dropped, so the server knows that it has not all
            left = left.checked_sub(buf.len() as u64).ok_or_else(odd)?;
            sent = self.write(&mut wire, &buf);
        }
        // A server that does not want it may say why and close before it has read all.
        let (head, rest) = match (head(&mut wire.from), sent) {
            (Ok(said), _) => said,
            (Err(_), Err(e)) => return Err(e),
            (Err(e), _) => return Err(e.into()),
        };
        if left > 0 && head.status < 300 {
            return Err(odd().into());
        }
        self.finish(wire, head, rest, |head, _| take(head))
    }

    fn write(&self, wire: &mut Wire, all: &[u8]) -> Result<(), Fault> {
        match wire.out.write_all(all, Some(&self.stop))?.1 {
            Some(e) => Err(e.into()),
            None => Ok(()),
        }
    }

    pub fn stop(&self) -> gio::Cancellable {
        self.stop.clone()
    }

    fn finish<T>(
        &mut self,
        mut wire: Wire,
        head: Head,
        left: Left,
        take: impl FnOnce(&Head, &mut dyn Read) -> io::Result<T>,
    ) -> Result<T, Fault> {
        let ends = matches!(left, Left::UntilClosed);
        let mut from = Body {
            from: &mut wire.from,
            left,
        };
        let r = take(&head, &mut from);
        // A short rest is read, so that the line can be used again.
        let rest = io::copy(&mut (&mut from).take(64 << 10), &mut io::sink());
        let clean = rest.is_ok() && matches!(from.left, Left::Nothing) && !ends;
        let close = head.get("connection").unwrap_or_default();
        if clean && !close.to_ascii_lowercase().contains("close") {
            wire.socket.set_timeout(SILENT);
            wire.used = Instant::now();
            self.wire = Some(wire);
        }
        if self.stop.is_cancelled() {
            return Err(Fault::Stopped);
        }
        Ok(r?)
    }

    fn send(&self, wire: &mut Wire, all: &str) -> Result<(Head, Left), Fault> {
        self.write(wire, all.as_bytes())?;
        Ok(head(&mut wire.from)?)
    }
}

/// `None` if the system can't say which certificate it is. Then it is refused.
fn doubt(c: &gio::TlsCertificate, why: gio::TlsCertificateFlags) -> Option<Doubt> {
    use gio::TlsCertificateFlags as F;
    let raw = c.certificate()?;
    let hex = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, &raw)?;
    let hex = hex.to_uppercase();
    let pairs: Vec<_> = hex
        .as_bytes()
        .chunks(2)
        .map(String::from_utf8_lossy)
        .collect();
    let words = [
        (F::UNKNOWN_CA, "nobody this computer trusts vouches for it"),
        (
            F::BAD_IDENTITY,
            "it was made for a server with another name",
        ),
        (F::NOT_ACTIVATED, "it is not valid yet"),
        (F::EXPIRED, "it has expired"),
        (F::REVOKED, "it was withdrawn"),
        (F::INSECURE, "it is made in a way that is no longer safe"),
    ];
    let why = words.iter().filter(|w| why.contains(w.0));
    let why: Vec<_> = why.map(|w| w.1).collect();
    Some(Doubt {
        fingerprint: pairs.join(":"),
        why: match why.is_empty() {
            true => "it could not be checked".into(),
            false => why.join(", and "),
        },
    })
}

#[test]
fn signs_in_as_others_do() {
    for (text, coded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("me:ö\u{ff}", "bWU6w7bDvw=="),
    ] {
        assert_eq!(*base64(text.as_bytes()), coded);
    }
}

#[test]
fn answers_are_measured() {
    let all = |text: &str| {
        let mut from = text.as_bytes();
        let (h, left) = head(&mut from)?;
        let mut body = String::new();
        let mut b = Body {
            from: &mut from,
            left,
        };
        b.read_to_string(&mut body)?;
        Ok::<_, io::Error>((h.status, body))
    };
    let is = |text: &str, status, body: &str| {
        assert_eq!(all(text).unwrap(), (status, body.to_owned()), "{text}");
    };
    is(
        "HTTP/1.1 200 OK\r\ncontent-LENGTH: 3\r\n\r\nabcX",
        200,
        "abc",
    );
    is("HTTP/1.1 100 C\r\n\r\nHTTP/1.0 404 N\n\nabc", 404, "abc");
    is("HTTP/1.1 204 N\r\n\r\nabc", 204, "");
    let start = "HTTP/1.1 207 M\r\nTransfer-Encoding: chunked\r\n\r\n";
    is(
        &format!("{start}3;x=1\r\nabc\r\nA\r\n0123456789\r\n0\r\nMore: x\r\n\r\nX"),
        207,
        "abc0123456789",
    );
    for bad in [
        "",
        "3\r\nab",
        "3\r\nabcd\r\n0\r\n\r\n",
        "+3\r\nabc\r\n0\r\n\r\n",
        "\r\n",
        "fffffffffffffffff\r\na",
        "-1\r\na",
        "3\r\nabc\r\n0\r\n",
    ] {
        assert!(all(&format!("{start}{bad}")).is_err(), "{bad:?}");
    }
    let long = "x".repeat(MOST_LINE as usize);
    for bad in [
        "",
        "HTTP/1.1 200",
        "SSH-2.0-x\r\n\r\n",
        "HTTP/1.1 99 x\r\n\r\n",
        "HTTP/1.1 200 OK\r\nno colon\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc",
        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\r\nabc",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\nabc",
        &format!("HTTP/1.1 200 {long}\r\n\r\n"),
        &format!(
            "HTTP/1.1 200 OK\r\n{}\r\n",
            "a: b\r\n".repeat(MOST_LINES + 1)
        ),
        &"HTTP/1.1 100 C\r\n\r\n".repeat(20),
    ] {
        assert!(all(bad).is_err(), "{:.60}", bad);
    }
}
