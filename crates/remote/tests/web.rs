//! Against servers with WebDAV on 127.0.0.1: `rclone`, a real one, and one of our own that
//! misbehaves. Where `rclone` is not installed that part is left out, unless `FM_TEST_RCLONE`
//! names it: then it has to be there.
use remote::{connect_web, Address, Connection, End, Event, Failure, Question, Reply, Sftp, Way};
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
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let mut c = Command::new(&program);
        c.args(["--config", "/dev/null", "serve", "webdav"])
            .arg(dir);
        c.args(["--addr", &format!("127.0.0.1:{port}"), "--read-only"]);
        let c = c.args(["--user", "J D", "--pass", "gehäim:1"]).args(more);
        let mut s = Server(c.stderr(Stdio::null()).spawn().unwrap(), port);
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
    let Some(s) = rclone(&tree, &[]) else { return };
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

    // So far one can only look.
    let (p, a) = (Path::new("/in ner/a b"), a);
    let e = files.make_dir(Path::new("/new"), 0o755, &NO).unwrap_err();
    assert!(e.to_string().contains("not built yet"), "{e}");
    assert!(files.rename(p, Path::new("/new"), &NO).is_err());
    assert!(files.remove(p, &NO).is_err());
    assert!(files
        .send(Path::new("/n"), &a, 0, &NO, |_, _| Ok(()), |_| ())
        .is_err());
    assert!(files.part(p, 0, 1, &NO).is_err());
    assert_eq!(names(&files, "/in ner"), want);

    drop(s);
    let e = files.list(Path::new("/"), &NO).unwrap_err();
    assert!(
        e.to_string().contains("answer") || e.to_string().contains("broke"),
        "{e}"
    );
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
                    if said.is_empty() || s.write_all(said.as_bytes()).is_err() {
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
