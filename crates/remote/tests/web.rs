//! Against servers with WebDAV on 127.0.0.1: `rclone`, a real one, and one of our own that
//! misbehaves. Where `rclone` is not installed that part is left out, unless `FM_TEST_RCLONE`
//! names it: then it has to be there.
use remote::{
    connect_web, Address, Attrs, Connection, End, Event, Failure, Question, Reply, Sftp, Way,
};
use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Receiver},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("fm-web-{name}-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        Dir(d)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Server(Child, u16);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `None` where it is not installed.
fn rclone(dir: &Path, more: &[&str]) -> Option<Server> {
    let named = std::env::var_os("FM_TEST_RCLONE");
    let program = named.clone().unwrap_or("rclone".into());
    let there = Command::new(&program)
        .arg("version")
        .stdout(Stdio::null())
        .status();
    if let Err(e) = there {
        assert!(named.is_none(), "{e}");
        println!("not tested: no rclone");
        return None;
    }
    for _ in 0..20 {
        // One after the other: a program that starts holds for a moment what is open here, so the
        // port of another test could still seem to answer.
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let mut c = Command::new(&program);
        c.args(["--config", "/dev/null", "serve", "webdav"])
            .arg(dir);
        c.args(["--addr", &format!("127.0.0.1:{port}")]);
        let c = c.args(["--user", "J D", "--pass", "gehäim:1"]).args(more);
        let mut s = Server(c.stderr(Stdio::null()).spawn().unwrap(), port);
        drop(one);
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end && s.0.try_wait().unwrap().is_none() {
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return Some(s);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    panic!("rclone did not start");
}

fn start(to: &str, known: &Path) -> (Connection, Receiver<Event>) {
    let (tx, rx) = channel();
    let tell = move |e| drop(tx.send(e));
    let c = connect_web(&Address::parse(to).unwrap(), known.into(), tell);
    (c.unwrap(), rx)
}
/// The next event, except that a question is over.
fn next(rx: &Receiver<Event>) -> Event {
    loop {
        let e = rx.recv_timeout(Duration::from_secs(20));
        match e.expect("nothing happened") {
            Event::Over(_) => {}
            e => return e,
        }
    }
}
#[track_caller]
fn asked(rx: &Receiver<Event>) -> (Question, Reply) {
    match next(rx) {
        Event::Ask(_, _, q, r) => (q, r),
        Event::Ended(e) => panic!("{e:?}"),
        _ => panic!("no question"),
    }
}
#[track_caller]
fn ready(rx: &Receiver<Event>) -> Sftp {
    match next(rx) {
        Event::Ready(Way::Files(f)) => *f,
        Event::Ask(_, _, q, _) => panic!("{q:?}"),
        Event::Ended(e) => panic!("{e:?}"),
        _ => panic!("not with WebDAV"),
    }
}
#[track_caller]
fn failed(rx: &Receiver<Event>) -> String {
    match next(rx) {
        Event::Ended(End::Failed(Failure::Other(why))) => why,
        Event::Ended(e) => format!("{e:?}"),
        Event::Ask(_, _, q, _) => panic!("{q:?}"),
        _ => panic!("connected"),
    }
}

static NO: AtomicBool = AtomicBool::new(false);

fn names(files: &Sftp, at: &str) -> Vec<OsString> {
    let all = files.list(Path::new(at), &NO).unwrap();
    let mut all: Vec<_> = all.into_iter().map(|e| e.0).collect();
    all.sort();
    all
}

#[test]
fn folders_of_a_real_server() {
    let d = Dir::new("real");
    let tree = d.at("tree");
    let odd = [
        "a b",
        "100%",
        "%41",
        "x&y<z>",
        "ä€😀",
        "q?r#s",
        "a;b=c,d",
        "+plus",
        "'\"",
        ".hidden",
        "-rf",
        "~",
        "@me",
    ];
    fs::create_dir_all(tree.join("off/in ner")).unwrap();
    for n in odd {
        fs::write(tree.join("off/in ner").join(n), n).unwrap();
        fs::create_dir(tree.join("off").join(n)).unwrap();
        fs::write(tree.join("off").join(n).join("deep"), "x").unwrap();
    }
    for i in 0..3000 {
        fs::write(tree.join(format!("off/%41/{i}")), "").unwrap();
    }
    let f = fs::File::open(tree.join("off/in ner/a b")).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(784_111_777))
        .unwrap();
    let Some(s) = rclone(&tree, &["--read-only"]) else {
        return;
    };
    let to = format!("dav://J%20D@127.0.0.1:{}/off", s.1);

    let (_c, rx) = start(&to, &d.at("known"));
    for (i, answer) in ["", "gehaim", "gehäim:1"].into_iter().enumerate() {
        let (q, r) = asked(&rx);
        let who = Question::Password("J D@127.0.0.1".into());
        assert_eq!(q, who, "{i}");
        r.answer(answer).unwrap();
    }
    let files = ready(&rx);
    assert!(!d.at("known").exists(), "nothing to remember");
    assert_eq!(files.home, Path::new("/"));
    let mut want: Vec<OsString> = odd.map(Into::into).into();
    want.push("in ner".into());
    want.sort();
    assert_eq!(names(&files, "/"), want);
    want.retain(|n| n != "in ner");
    assert_eq!(names(&files, "/in ner"), want);
    for n in odd {
        let all = names(&files, &format!("/{n}"));
        assert_eq!(all.len(), if n == "%41" { 3001 } else { 1 }, "{n:?}");
    }
    let a = files.stat(Path::new("/in ner/a b"), &NO).unwrap();
    assert_eq!(
        (a.kind(), a.size, a.mtime),
        (remote::Kind::File, 3, 784_111_777)
    );
    let a = files.stat(Path::new("/in ner"), &NO).unwrap();
    assert_eq!(a.kind(), remote::Kind::Folder);
    // Not above the folder that was asked for.
    assert_eq!(names(&files, "/../../"), names(&files, "/"));
    for gone in ["/no", "/a b/no/x"] {
        assert!(!files.exists(Path::new(gone), &NO).unwrap());
        let e = files.list(Path::new(gone), &NO).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
    }
    assert!(files.list(Path::new("/in ner/a b"), &NO).is_err());

    // What they hold: each has its own name in it.
    for n in odd {
        let p = Path::new("/in ner").join(n);
        let a = files.stat(&p, &NO).unwrap();
        assert_eq!(fetched(&files, &p, &a, 0).unwrap(), n.as_bytes(), "{n}");
        assert_eq!(
            files.part(&p, 1, n.len() - 1, &NO).unwrap(),
            &n.as_bytes()[1..]
        );
    }
    let folder = Path::new("/in ner");
    let e = files.part(folder, 0, 1, &NO).unwrap_err();
    assert!(e.to_string().contains("folder"), "{e}");
    let e = files.part(Path::new("/no"), 0, 1, &NO).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);

    // This server lets nothing be changed, and that is said.
    let (p, a) = (Path::new("/in ner/a b"), a);
    let e = files.make_dir(Path::new("/new"), 0o755, &NO).unwrap_err();
    assert!(!e.to_string().is_empty());
    assert!(files.rename(p, Path::new("/new"), &NO).is_err());
    assert!(files.remove(p, &NO).is_err());
    assert!(files
        .send(Path::new("/n"), &a, 0, &NO, |_, _| Ok(()), |_| ())
        .is_err());
    assert!(files.overwrite(p, &a, &NO, |_, _| Ok(())).is_err());
    assert_eq!(names(&files, "/in ner"), want);

    drop(s);
    let e = files.list(Path::new("/"), &NO).unwrap_err();
    assert!(
        e.to_string().contains("answer") || e.to_string().contains("broke"),
        "{e}"
    );
}

/// By hand: `cargo test --release -p remote --test web -- --ignored --nocapture`
#[test]
#[ignore = "takes long"]
fn a_hundred_thousand_in_one_folder() {
    let d = Dir::new("many");
    let tree = d.at("tree");
    fs::create_dir(&tree).unwrap();
    let mut want: Vec<OsString> = (0..100_000).map(|i| format!("ü {i}").into()).collect();
    for n in &want {
        fs::write(tree.join(n), "").unwrap();
    }
    want.sort();
    let s = rclone(&tree, &["--read-only"]).expect("needs rclone");
    let to = format!("dav://J%20D@127.0.0.1:{}/", s.1);
    let (_c, rx) = start(&to, &d.at("known"));
    asked(&rx).1.answer("").unwrap();
    asked(&rx).1.answer("gehäim:1").unwrap();
    let files = ready(&rx);
    for _ in 0..2 {
        let start = Instant::now();
        assert!(names(&files, "/") == want);
        eprintln!("list: {:.1} s", start.elapsed().as_secs_f32());
    }
}

#[test]
fn wrong_passwords_end_soon() {
    let d = Dir::new("wrong");
    fs::create_dir(d.at("tree")).unwrap();
    let Some(s) = rclone(&d.at("tree"), &[]) else {
        return;
    };
    let (_c, rx) = start(&format!("dav://me@127.0.0.1:{}", s.1), &d.at("known"));
    for _ in 0..3 {
        asked(&rx).1.answer("no").unwrap();
    }
    assert!(failed(&rx).contains("Refused"));
    // Without a name there is nobody to ask for.
    let (_c, rx) = start(&format!("dav://127.0.0.1:{}", s.1), &d.at("known"));
    assert!(failed(&rx).contains("user name"));
    let (_c, rx) = start(&format!("dav://J%20D@127.0.0.1:{}/no", s.1), &d.at("known"));
    asked(&rx).1.answer("gehäim:1").unwrap();
    assert!(failed(&rx).contains("no such folder"));
    // Not answered is not an empty password.
    let (c, rx) = start(&format!("dav://me@127.0.0.1:{}", s.1), &d.at("known"));
    let q = asked(&rx);
    drop(c);
    assert!(matches!(next(&rx), Event::Ended(End::Stopped)));
    drop(q);
}

#[test]
fn certificates_are_asked_about_once() {
    let d = Dir::new("tls");
    fs::create_dir(d.at("tree")).unwrap();
    fs::write(d.at("tree/file"), "x").unwrap();
    let make = |name: &str| {
        let mut c = Command::new("openssl");
        c.args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
        ]);
        c.args(["-subj", "/CN=nas"]).arg("-keyout").arg(d.at(name));
        let c = c.arg("-out").arg(d.at(&format!("{name}.pem")));
        assert!(c.stderr(Stdio::null()).status().unwrap().success());
        let mut c = Command::new("openssl");
        c.args(["x509", "-noout", "-fingerprint", "-sha256", "-in"]);
        let out = c.arg(d.at(&format!("{name}.pem"))).output().unwrap();
        let out = String::from_utf8(out.stdout).unwrap();
        out.trim().split_once('=').unwrap().1.to_owned()
    };
    let (one, two) = (make("one"), make("two"));
    let tls = |name: &str| {
        let (key, cert) = (d.at(name), d.at(&format!("{name}.pem")));
        let (key, cert) = (key.display().to_string(), cert.display().to_string());
        rclone(&d.at("tree"), &["--key", &key, "--cert", &cert])
    };
    let Some(s) = tls("one") else { return };
    let (to, known) = (
        format!("davs://J%20D@127.0.0.1:{}", s.1),
        d.at("more/known"),
    );

    // Not agreed: nothing is sent, not even the name.
    let (_c, rx) = start(&to, &known);
    let (q, r) = asked(&rx);
    let Question::Certificate {
        host,
        why,
        fingerprint,
        changed,
    } = q
    else {
        panic!("{q:?}")
    };
    assert_eq!((host, changed), (format!("127.0.0.1:{}", s.1), false));
    assert!(
        why.contains("nobody") && why.contains("another name"),
        "{why}"
    );
    assert_eq!(fingerprint, one);
    drop(r);
    assert!(failed(&rx).contains("not answered"));
    assert!(!known.exists());

    let (_c, rx) = start(&to, &known);
    asked(&rx).1.answer("yes").unwrap();
    let (q, r) = asked(&rx);
    assert!(matches!(q, Question::Password(_)));
    r.answer("gehäim:1").unwrap();
    let files = ready(&rx);
    assert_eq!(names(&files, "/"), ["file"]);
    assert_eq!(
        fs::read_to_string(&known).unwrap(),
        format!("127.0.0.1:{} {one}\n", s.1)
    );

    // The next time only the password.
    let (_c, rx) = start(&to, &known);
    assert!(matches!(asked(&rx).0, Question::Password(_)));

    // Another one than was agreed to, as if someone had come in between.
    let s = tls("two").unwrap();
    let to = format!("davs://J%20D@127.0.0.1:{}", s.1);
    fs::write(&known, format!("a:1 x\n127.0.0.1:{} {one}\n", s.1)).unwrap();
    let (_c, rx) = start(&to, &known);
    let (q, r) = asked(&rx);
    assert!(
        matches!(&q, Question::Certificate { changed: true, fingerprint, .. } if *fingerprint == two),
        "{q:?}"
    );
    r.answer("yes").unwrap();
    asked(&rx);
    let now = fs::read_to_string(&known).unwrap();
    assert_eq!(now, format!("a:1 x\n127.0.0.1:{} {two}\n", s.1));
}

/// At the end of an answer: the line is closed after it.
const CUT: &str = "\u{1}";

/// Gives each question to `answer`, with its number on this line, and sends what it says. An empty
/// text closes the line.
fn made_up(answer: impl Fn(&str, usize) -> String + Send + Sync + 'static) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for s in l.incoming() {
            let (mut s, answer) = (s.unwrap(), answer.clone());
            std::thread::spawn(move || {
                let mut from = BufReader::new(s.try_clone().unwrap());
                for nth in 1.. {
                    let (mut head, mut n) = (String::new(), 0);
                    while !head.ends_with("\r\n\r\n") {
                        let mut l = String::new();
                        if from.read_line(&mut l).unwrap_or(0) == 0 {
                            return;
                        }
                        if let Some(l) = l.strip_prefix("Content-Length: ") {
                            n = l.trim().parse().unwrap();
                        }
                        head += &l;
                    }
                    from.read_exact(&mut vec![0; n]).unwrap();
                    let said = answer(&head, nth);
                    let cut = said.strip_suffix(CUT);
                    let sent = s.write_all(cut.unwrap_or(&said).as_bytes());
                    if said.is_empty() || cut.is_some() || sent.is_err() {
                        return drop(s.shutdown(std::net::Shutdown::Both));
                    }
                }
            });
        }
    });
    port
}

fn sent(status: &str, more: &str, body: &str) -> String {
    let n = body.len();
    format!("HTTP/1.1 {status}\r\n{more}Content-Length: {n}\r\n\r\n{body}")
}

fn folder(href: &str, inside: &[&str]) -> String {
    let one = |h: &str, kind: &str| {
        format!("<D:response><D:href>{h}</D:href><D:propstat><D:prop><D:resourcetype>{kind}</D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>")
    };
    let mut all = one(href, "<D:collection/>");
    all.extend(inside.iter().map(|i| one(&format!("{href}{i}"), "")));
    let all = format!("<D:multistatus xmlns:D=\"DAV:\">{all}</D:multistatus>");
    sent("207 Multi-Status", "", &all)
}

#[test]
fn odd_servers() {
    let d = Dir::new("odd");
    let try_it = |said: String| {
        let heard = Arc::new(Mutex::new(vec![]));
        let h = heard.clone();
        let port = made_up(move |q, _| {
            h.lock().unwrap().push(q.to_owned());
            said.clone()
        });
        let (_c, rx) = start(&format!("dav://me@127.0.0.1:{port}/x"), &d.at("known"));
        let why = failed(&rx);
        let heard = heard.lock().unwrap().concat();
        assert!(!heard.contains("Authorization"), "{heard}");
        why
    };
    // The password must not follow there.
    let why = try_it(sent(
        "301 Moved",
        "Location: https://evil.example/\u{202e}x\r\n",
        "",
    ));
    assert!(why.contains("https://evil.example/\u{fffd}x"), "{why}");
    let why = try_it(sent(
        "401 No",
        "WWW-Authenticate: Digest realm=\"x\"\r\n",
        "",
    ));
    assert!(why.contains("not built yet: Digest"), "{why}");
    assert!(try_it(sent("200 OK", "", "<html>")).contains("no WebDAV"));
    assert!(try_it(sent("405 No", "", "")).contains("no WebDAV"));
    assert!(try_it(sent("207 M", "", "<html>")).contains("no sense"));
    assert!(try_it(folder("/y/", &[])).contains("another place"));
    assert!(try_it("SSH-2.0-OpenSSH\r\n".into()).contains("no sense"));
}

#[test]
fn lines_that_close_and_answers_that_never_come() {
    let d = Dir::new("lines");
    let slow = Arc::new(AtomicBool::new(false));
    let s = slow.clone();
    let port = made_up(move |q, nth| {
        if s.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(60));
        }
        // Closes after each answer and does not say so.
        if nth > 1 {
            return String::new();
        }
        let path = q.split(' ').nth(1).unwrap().to_owned();
        match path.as_str() {
            "/x/" => folder("/x/", &["a%0Ab", "..", "b%2Fc", "%00", "%FF"]),
            // Wants the slash.
            "/x/f" => sent("301 M", "Location: /x/f/\r\n", ""),
            p => folder(p, &[]),
        }
    });
    let (c, rx) = start(&format!("dav://127.0.0.1:{port}/x"), &d.at("known"));
    let files = Arc::new(ready(&rx));
    for _ in 0..20 {
        let all = files.list(Path::new("/"), &NO).unwrap();
        let all: Vec<_> = all.into_iter().map(|e| e.0.into_vec()).collect();
        assert_eq!(all, [&b"a\nb"[..], b"\xff"], "nothing that is no name");
        let a = files.stat(Path::new("/f"), &NO).unwrap();
        assert_eq!(a.kind(), remote::Kind::Folder);
    }

    // Giving up does not wait for the server, and neither does the end.
    slow.store(true, Ordering::Relaxed);
    let stop = Arc::new(AtomicBool::new(false));
    let (f, s) = (files.clone(), stop.clone());
    let t = std::thread::spawn(move || f.list(Path::new("/"), &s).map(|_| ()));
    std::thread::sleep(Duration::from_millis(200));
    let begun = Instant::now();
    stop.store(true, Ordering::Relaxed);
    let e = t.join().unwrap().unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::Interrupted);
    drop(files);
    Connection::finish(vec![c]);
    assert!(matches!(next(&rx), Event::Ended(End::Stopped)));
    assert!(begun.elapsed() < Duration::from_secs(2));
}

/// All from `start` on, put together by the places the parts say.
fn fetched(files: &Sftp, p: &Path, a: &Attrs, start: u64) -> std::io::Result<Vec<u8>> {
    let mut all = vec![0; (a.size - start) as usize];
    files.fetch(p, a, start, &NO, |at, data| {
        let at = (at - start) as usize;
        all[at..at + data.len()].copy_from_slice(data);
        Ok(())
    })?;
    Ok(all)
}

/// Bytes that differ from place to place.
fn content(n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect()
}

#[test]
fn files_of_a_real_server() {
    let d = Dir::new("files");
    fs::create_dir(d.at("tree")).unwrap();
    let large = content((9 << 20) + 17);
    fs::write(d.at("tree/large"), &large).unwrap();
    fs::write(d.at("tree/empty"), "").unwrap();
    for i in 0..12 {
        fs::write(d.at(&format!("tree/{i}")), &large[i..200_000]).unwrap();
    }
    let gone = fs::File::create(d.at("tree/gone")).unwrap();
    gone.set_len(1 << 30).unwrap();
    let Some(s) = rclone(&d.at("tree"), &[]) else {
        return;
    };
    let (_c, rx) = start(&format!("dav://J%20D@127.0.0.1:{}", s.1), &d.at("known"));
    asked(&rx).1.answer("gehäim:1").unwrap();
    let files = ready(&rx);
    let (p, stat) = (Path::new("/large"), |p| files.stat(p, &NO).unwrap());
    let a = stat(p);
    for start in [0, 1, 5 << 20, large.len() - 1] {
        let got = fetched(&files, p, &a, start as u64).unwrap();
        assert!(got == large[start..], "{start}");
    }
    assert!(files.part(p, 4_000_001, 100_000, &NO).unwrap() == large[4_000_001..4_100_001]);
    let e = Path::new("/empty");
    assert!(fetched(&files, e, &stat(e), 0).unwrap().is_empty());

    // More open at once than there are lines, and read by turns.
    let names: Vec<_> = (0..12).map(|i| PathBuf::from(format!("/{i}"))).collect();
    let mut open: Vec<_> = names
        .iter()
        .map(|n| files.reader(n, &NO).unwrap())
        .collect();
    let mut got = vec![vec![]; 12];
    let begun = Instant::now();
    while (0..12).any(|i| got[i].len() < 200_000 - i) {
        for (i, (r, _)) in open.iter_mut().enumerate() {
            let mut buf = [0; 50_000];
            let n = r.read(&mut buf).unwrap();
            got[i].extend_from_slice(&buf[..n]);
        }
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "they wait for each other"
        );
    }
    assert!(got.iter().enumerate().all(|(i, g)| *g == large[i..200_000]));
    drop(open);

    // Stopped in the middle, and the next one does not suffer from it.
    let stop = AtomicBool::new(false);
    let halt = |_: u64, _: &[u8]| {
        stop.store(true, Ordering::Relaxed);
        Ok(())
    };
    let g = Path::new("/gone");
    let e = files.fetch(g, &stat(g), 0, &stop, halt).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(files.part(p, 0, 3, &NO).unwrap(), large[..3]);

    // It changed since it was looked at. `rclone` still sends the old length for a while. That is
    // no reason to end the connection.
    fs::write(d.at("tree/large"), &large[1..]).unwrap();
    let e = fetched(&files, p, &a, 0).unwrap_err();
    let why = e.to_string();
    assert!(why.contains("changed") || why.contains("broke off"), "{e}");
    assert!(rx.try_recv().is_err());
    assert_eq!(files.part(&names[0], 0, 3, &NO).unwrap(), large[..3]);

    // The server ends in the middle: that is a lost connection, for the file and for the user.
    let (a, mut s, mut n) = (stat(g), Some(s), 0);
    let e = files.fetch(g, &a, 0, &NO, |_, data| {
        n += data.len();
        drop(s.take());
        Ok(())
    });
    let e = e.unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotConnected, "{e}");
    assert!(n > 0 && n < 1 << 30);
    assert!(matches!(next(&rx), Event::Ended(End::Lost(_))));
}

/// Looks like a file of `size` bytes from a certain time.
fn file(size: usize) -> String {
    let body = format!("<D:multistatus xmlns:D=\"DAV:\"><D:response><D:href>/x/f</D:href><D:propstat><D:prop><D:resourcetype/><D:getcontentlength>{size}</D:getcontentlength><D:getlastmodified>Sun, 06 Nov 1994 08:49:37 GMT</D:getlastmodified></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>");
    sent("207 Multi-Status", "", &body)
}

#[test]
fn odd_ways_to_send_a_file() {
    let d = Dir::new("ways");
    let text: String = (0..60_000).map(|i| format!("{i:06}\n")).collect();
    // What it is asked for from where, and how it sends that.
    type How = fn(&str, usize, usize) -> String;
    let try_it = |how: How, start: u64| {
        let (t, asked) = (text.clone(), Arc::new(Mutex::new(0)));
        let port = made_up(move |q, _| {
            if q.starts_with("PROPFIND /x/ ") {
                return folder("/x/", &["f"]);
            }
            if q.starts_with("PROPFIND") {
                return file(t.len());
            }
            let from = q.split("Range: bytes=").nth(1);
            let from = from.map_or(0, |r| r.split('-').next().unwrap().parse().unwrap());
            let mut nth = asked.lock().unwrap();
            *nth += 1;
            how(&t, from, *nth)
        });
        let (_c, rx) = start_at(port, &d.at("known"));
        let files = ready(&rx);
        let p = Path::new("/f");
        let a = files.stat(p, &NO).unwrap();
        fetched(&files, p, &a, start).map(|got| {
            assert!(got == text.as_bytes()[start as usize..], "wrong content");
        })
    };
    let ranged: How = |t, at, _| match at {
        0 => sent("200 OK", "ETag: \"1\"\r\n", t),
        _ => partial(t, at, "ETag: \"1\"\r\n"),
    };
    try_it(ranged, 0).unwrap();
    try_it(ranged, 100_000).unwrap();
    // It gives all, whatever was asked for.
    try_it(|t, _, _| sent("200 OK", "", t), 300_000).unwrap();
    // Breaks off now and then, and is asked for the rest.
    let breaks: How = |t, at, _| {
        let all = match at {
            0 => sent("200 OK", "", t),
            _ => partial(t, at, ""),
        };
        let most = all.len().min(100_000);
        format!("{}{CUT}", &all[..most])
    };
    try_it(breaks, 0).unwrap();
    // Never gives more than its first words.
    let never: How = |t, _, _| format!("{}{CUT}", &sent("200 OK", "", t)[..60]);
    let e = try_it(never, 0).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::Other, "{e}");

    // Another file comes after the break, or another length, or another place.
    let bad: [(How, &str); 6] = [
        (
            |t, at, nth| match at {
                0 => format!("{}{CUT}", &sent("200 OK", "ETag: \"1\"\r\n", t)[..99_000]),
                _ => partial(t, at, &format!("ETag: \"{nth}\"\r\n")),
            },
            "changed",
        ),
        (|t, _, _| sent("200 OK", "", &t[1..]), "changed"),
        (|t, _, _| sent("200 OK", "", &format!("{t}x")), "changed"),
        (|t, _, _| partial(t, 7, ""), "no sense"),
        (|_, _, _| sent("206 P", "", "x"), "no sense"),
        (
            |_, _, _| sent("302 F", "Location: http://evil.example/\r\n", ""),
            "302",
        ),
    ];
    for (i, (how, why)) in bad.into_iter().enumerate() {
        let e = try_it(how, 0).unwrap_err();
        assert!(e.to_string().contains(why), "{i}: {e}");
    }
    let e = try_it(|_, _, _| sent("403 No", "", ""), 0).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
}

fn partial(t: &str, at: usize, more: &str) -> String {
    let n = t.len();
    let range = format!("{more}Content-Range: bytes {at}-{}/{n}\r\n", n - 1);
    sent("206 Partial Content", &range, &t[at..])
}

fn start_at(port: u16, known: &Path) -> (Connection, Receiver<Event>) {
    start(&format!("dav://127.0.0.1:{port}/x"), known)
}

/// Everything here happens in the test's own folder.
#[test]
fn changes_on_a_real_server() {
    let d = Dir::new("changes");
    let tree = d.at("tree");
    fs::create_dir_all(tree.join("off/keep/in")).unwrap();
    fs::write(tree.join("off/keep/in/f"), "f").unwrap();
    fs::write(tree.join("above"), "a").unwrap();
    // It looks again each time, so what is changed here is seen at once.
    let Some(s) = rclone(&tree, &["--dir-cache-time", "0s"]) else {
        return;
    };
    let to = format!("dav://J%20D@127.0.0.1:{}/off", s.1);
    let (_c, rx) = start(&to, &d.at("known"));
    asked(&rx).1.answer("gehäim:1").unwrap();
    let files = ready(&rx);
    assert!(files.is_web() && files.replaces() && !files.saves());
    let p = Path::new;
    let like = |size: usize| Attrs {
        size: size as u64,
        mode: Some(0o600),
        mtime: 784_111_777,
        owner: None,
    };
    let send = |at: &str, data: &[u8]| {
        let give = |from: u64, buf: &mut [u8]| {
            let from = from as usize;
            buf.copy_from_slice(&data[from..from + buf.len()]);
            Ok(())
        };
        files.send(p(at), &like(data.len()), 0, &NO, give, |_| ())
    };
    let here = |f: &str| fs::read(tree.join("off").join(f)).unwrap();

    let odd = "/a b%41#?&ä;<";
    files.make_dir(p(odd), 0o700, &NO).unwrap();
    let e = files.make_dir(p(odd), 0o700, &NO).unwrap_err();
    assert!(e.to_string().contains("already"), "{e}");
    let large = content((6 << 20) + 5);
    for (name, data) in [("large", &large[..]), ("empty", b""), ("one", b"1")] {
        send(&format!("{odd}/{name}"), data).unwrap();
        assert!(here(&format!("{}/{name}", &odd[1..])) == data, "{name}");
    }
    // Never over another one, unless that is asked for.
    let one = format!("{odd}/one");
    let e = send(&one, b"2").unwrap_err();
    assert!(e.to_string().contains("already"), "{e}");
    assert!(send(odd, b"2").is_err(), "a folder");
    assert!(send("/no/x", b"2").is_err());
    files.may_write(p(&one), &NO).unwrap();
    assert_eq!(here("a b%41#?&ä;</one"), b"1");
    let give = |_: u64, buf: &mut [u8]| {
        buf.fill(b'3');
        Ok(())
    };
    files.overwrite(p(&one), &like(3), &NO, give).unwrap();
    assert_eq!(here("a b%41#?&ä;</one"), b"333");
    let e = files.overwrite(p("/no"), &like(3), &NO, give).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);

    // Names, of files and folders.
    assert!(files.rename(p(&one), p("/two %"), &NO).unwrap());
    assert!(!files.rename(p("/two %"), p("/keep"), &NO).unwrap());
    assert!(files.rename(p(odd), p("/dir"), &NO).unwrap());
    assert!(here("dir/large") == large);
    let e = files.rename(p("/gone"), p("/x"), &NO).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
    files.replace(p("/two %"), p("/dir/large"), &NO).unwrap();
    assert_eq!(here("dir/large"), b"333");
    for (from, to) in [("/dir/large", "/keep"), ("/keep", "/dir/large")] {
        let e = files.replace(p(from), p(to), &NO).unwrap_err();
        assert!(e.to_string().contains("only a file"), "{e}");
    }

    // Cancelled in the middle: nothing hangs, and the next one works.
    let stop = AtomicBool::new(false);
    let half = |at: u64, buf: &mut [u8]| {
        buf.fill(1);
        stop.store(at > 2 << 20, Ordering::Relaxed);
        Ok(())
    };
    let e = files.send(p("/half"), &like(9 << 20), 0, &stop, half, |_| ());
    assert_eq!(e.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
    send("/after", b"x").unwrap();
    // The one who gives it fails.
    let fails = |_: u64, _: &mut [u8]| Err(std::io::Error::other("no more"));
    let e = files.send(p("/half2"), &like(9), 0, &NO, fails, |_| ());
    assert_eq!(e.unwrap_err().to_string(), "no more");

    // A folder with something in it is not taken for an empty one.
    let folder = files.stat(p("/keep/in"), &NO).unwrap();
    let e = files.remove_same(&[("/keep/in".into(), folder)], &NO);
    assert!(e.unwrap_err().to_string().contains("not empty"));
    for top in ["/", "/..", "/dir/.."] {
        let e = files.make_dir(p(top), 0o700, &NO).unwrap_err();
        assert!(e.to_string().contains("whole server"), "{e}");
        assert!(files.rename(p("/dir"), p(top), &NO).is_ok_and(|r| !r));
        assert!(files.rename(p(top), p("/new"), &NO).is_err());
    }
    files.remove(p("/dir"), &NO).unwrap();
    assert!(!tree.join("off/dir").exists());
    assert_eq!(here("keep/in/f"), b"f");
    assert_eq!(fs::read(tree.join("above")).unwrap(), b"a");
    // What it can't do is said, and nothing happens.
    let link = std::ffi::OsStr::new("x");
    assert!(files.make_link(link, p("/link"), &NO).is_err());
    assert!(files.set_modes(&[("/after".into(), 0o600)], &NO)[0].is_err());
}

#[test]
fn changes_are_sent_once() {
    let d = Dir::new("once");
    let heard = Arc::new(Mutex::new(Vec::<String>::new()));
    let (h, silent) = (heard.clone(), Arc::new(AtomicBool::new(true)));
    let quiet = silent.clone();
    let port = made_up(move |q, _| {
        let what = q.split(' ').next().unwrap().to_owned();
        if what == "PROPFIND" {
            return match q.split(' ').nth(1).unwrap() {
                "/x/f" => file(3),
                p if p.contains("new") => sent("404 N", "", ""),
                p => folder(p, &[]),
            };
        }
        h.lock().unwrap().push(q.to_owned());
        if quiet.load(Ordering::Relaxed) {
            return String::new(); // the line closes without a word
        }
        match what.as_str() {
            "PUT" => sent("507 No", "", ""),
            "DELETE" => sent("207 M", "", ""),
            "MOVE" => sent("412 No", "", ""),
            _ => sent("423 No", "", ""),
        }
    });
    let (_c, rx) = start_at(port, &d.at("known"));
    let files = ready(&rx);
    let p = Path::new;
    let like = files.stat(p("/f"), &NO).unwrap();
    let try_all = || {
        let give = |_: u64, _: &mut [u8]| Ok(());
        let all = [
            files.make_dir(p("/new"), 0, &NO),
            files.send(p("/new"), &like, 0, &NO, give, |_| ()).map(drop),
            files.remove(p("/f"), &NO),
            files.rename(p("/f"), p("/new"), &NO).map(drop),
        ];
        let all: Vec<_> = all
            .into_iter()
            .map(|r| r.unwrap_err().to_string())
            .collect();
        let mut asked = std::mem::take(&mut *heard.lock().unwrap());
        asked.sort();
        (all, asked)
    };
    let (why, asked) = try_all();
    assert_eq!(asked.len(), 4, "{asked:?}");
    assert!(
        why.iter().all(|w| w.contains("may have been done")),
        "{why:?}"
    );
    let has = |i: usize, t: &str| assert!(asked[i].contains(t), "{}", asked[i]);
    has(0, "DELETE /x/f HTTP");
    has(1, "MKCOL /x/new/ HTTP");
    has(2, "MOVE /x/f HTTP");
    has(
        2,
        &format!("Destination: http://127.0.0.1:{port}/x/new\r\nOverwrite: F\r\n"),
    );
    has(3, "PUT /x/new HTTP");
    has(3, "Content-Length: 3\r\n");
    has(3, "X-OC-Mtime: 784111777\r\nIf-None-Match: *\r\n");
    silent.store(false, Ordering::Relaxed);
    let (why, asked) = try_all();
    assert_eq!(asked.len(), 4);
    for (w, want) in why
        .iter()
        .zip(["locked", "no space", "not do all", "already"])
    {
        assert!(w.contains(want), "{w}");
    }
    assert!(rx.try_recv().is_err(), "the connection goes on");
}
