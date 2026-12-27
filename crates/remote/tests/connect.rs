//! Against servers of our own on 127.0.0.1, with throwaway keys. Needs `openssh-server`
//! installed; its service need not run. The user's own `~/.ssh` is not used.
use remote::{connect, Address, Connection, End, Event, Failure, Question, Reply, Way};
use std::{
    fs,
    net::{TcpListener, TcpStream},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{channel, Receiver},
    time::{Duration, Instant},
};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for log in fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().path()) {
                if log.extension().is_some_and(|e| e == "log") {
                    println!("{log:?}:\n{}", fs::read_to_string(&log).unwrap());
                }
            }
        }
        fs::remove_dir_all(&self.0).unwrap();
    }
}
impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("fm-ssh-{name}-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        let d = Dir(d);
        d.key("user", "test phrase");
        d
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn key(&self, name: &str, phrase: &str) {
        let mut c = Command::new("ssh-keygen");
        c.args(["-qt", "ed25519", "-N", phrase, "-f"])
            .arg(self.at(name));
        assert!(c.status().unwrap().success());
    }
    /// Settings for the program, with `more` lines first.
    fn config(&self, more: &str) -> PathBuf {
        let d = self.0.display();
        let f = self.at("config");
        fs::write(&f, format!("{more}\nHost *\n HostName 127.0.0.1\n IdentityFile {d}/user\n IdentitiesOnly yes\n IdentityAgent none\n UserKnownHostsFile {d}/known\n GlobalKnownHostsFile /dev/null\n")).unwrap();
        f
    }
    fn known(&self) -> String {
        fs::read_to_string(self.at("known")).unwrap_or_default()
    }
    fn fingerprint(&self, key: &str) -> String {
        let out = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(self.at(key))
            .output()
            .unwrap();
        String::from_utf8(out.stdout)
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .into()
    }
}

struct Server(Child, u16);
impl Server {
    fn new(d: &Dir, name: &str, more: &str) -> Server {
        d.key(name, "");
        if rustix::process::getuid().is_root() {
            fs::create_dir_all("/run/sshd").unwrap();
        }
        // Another server may take the port in the moment before ours does. Then this one ends.
        loop {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            drop(l);
            if let Some(s) = Server::on(d, name, more, port) {
                return s;
            }
        }
    }
    /// `None` if the port is taken.
    fn on(d: &Dir, name: &str, more: &str, port: u16) -> Option<Server> {
        let (t, conf) = (d.0.display(), d.at(&format!("{name}.conf")));
        fs::write(&conf, format!("Port {port}\nListenAddress 127.0.0.1\nHostKey {t}/{name}\nAuthorizedKeysFile {t}/user.pub\nStrictModes no\nPidFile none\nSubsystem sftp internal-sftp\n{more}\n")).unwrap();
        let mut c = Command::new("/usr/sbin/sshd");
        c.args(["-D", "-e", "-f"]).arg(conf).process_group(0);
        let log = d.at(&format!("{name}.log"));
        c.stderr(fs::File::create(&log).unwrap());
        let mut s = Server(c.spawn().expect("openssh-server is needed"), port);
        let end = Instant::now() + Duration::from_secs(10);
        while !fs::read_to_string(&log).unwrap().contains("listening on") {
            assert!(Instant::now() < end, "sshd did not start");
            if s.0.try_wait().unwrap().is_some() {
                let said = fs::read_to_string(&log).unwrap();
                assert!(said.contains("in use"), "{said}");
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Some(s)
    }
}
impl Drop for Server {
    /// With the children that hold the connections.
    fn drop(&mut self) {
        let _ = Command::new("pkill")
            .args(["-P", &self.0.id().to_string()])
            .status();
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
const KEYS_ONLY: &str = "PasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no";

fn start(to: &str, config: &Path) -> (Connection, Receiver<Event>) {
    let (tx, rx) = channel();
    let helper = env!("CARGO_BIN_EXE_askpass").into();
    let tell = move |e| drop(tx.send(e));
    let c = connect(
        &Address::parse(to).unwrap(),
        Some(config.into()),
        helper,
        tell,
    );
    (c.unwrap(), rx)
}
/// The next event, except that a question is over.
fn next(rx: &Receiver<Event>) -> Event {
    loop {
        match rx
            .recv_timeout(Duration::from_secs(20))
            .expect("nothing happened")
        {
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
fn ready(rx: &Receiver<Event>) -> PathBuf {
    match next(rx) {
        Event::Ready(Way::Ssh(p)) => p,
        Event::Ready(_) => panic!("not with ssh"),
        Event::Ask(_, _, q, _) => panic!("{q:?}"),
        Event::Ended(e) => panic!("{e:?}"),
        Event::Over(_) => unreachable!(),
    }
}
#[track_caller]
fn ended(rx: &Receiver<Event>) -> End {
    match next(rx) {
        Event::Ended(e) => e,
        Event::Ask(_, _, q, _) => panic!("{q:?}"),
        _ => panic!("connected"),
    }
}
/// Programs with this in their command line.
fn running(what: &Path) -> bool {
    let c = Command::new("pgrep")
        .arg("-f")
        .arg("--")
        .arg(what)
        .stdout(Stdio::null())
        .status();
    c.unwrap().success()
}
fn gone(what: &Path) {
    let end = Instant::now() + Duration::from_secs(5);
    while running(what) {
        assert!(Instant::now() < end, "something of {what:?} still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn unknown_then_trusted_then_changed() {
    let d = Dir::new("trust");
    let s = Server::new(&d, "host", KEYS_ONLY);
    // The user's own settings must not loosen anything.
    let config = d.config(&format!(
        "Host web\n Port {}\n StrictHostKeyChecking no\n BatchMode yes\n ForkAfterAuthentication yes\n RemoteCommand date\n LogLevel QUIET",
        s.1
    ));

    let (c, rx) = start("web", &config);
    let (q, _reply) = asked(&rx);
    let Question::HostKey {
        host,
        kind,
        fingerprint,
        ..
    } = q
    else {
        panic!("{q:?}")
    };
    assert!(
        host.contains("127.0.0.1") && host.contains(&s.1.to_string()),
        "{host}"
    );
    assert_eq!(
        (kind.as_str(), fingerprint),
        ("ED25519", d.fingerprint("host.pub"))
    );
    drop(c);
    assert_eq!(ended(&rx), End::Stopped);
    assert_eq!(d.known(), "", "nothing is remembered");
    gone(&config);

    // Not answered is not a yes.
    let (_c, rx) = start("web", &config);
    drop(asked(&rx));
    assert!(matches!(ended(&rx), End::Failed(Failure::Other(_))));
    assert_eq!(d.known(), "");

    let (c, rx) = start("web", &config);
    asked(&rx).1.answer("yes").unwrap();
    for answer in ["wrong", "test phrase"] {
        let (q, r) = asked(&rx);
        assert_eq!(q, Question::Passphrase(d.at("user").display().to_string()));
        r.answer(answer).unwrap();
    }
    let socket = ready(&rx);
    assert_eq!(d.known().lines().count(), 1);
    // Others join without a question.
    let mut join = Command::new("ssh");
    join.arg("-F").arg(&config).arg("-S").arg(&socket);
    let out = join
        .args(["-oRemoteCommand=none", "web", "echo joined"])
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"joined\n");
    drop(c);
    assert_eq!(ended(&rx), End::Stopped);
    gone(&config);
    assert!(!socket.parent().unwrap().exists());

    let before = d.known();
    let (kind_and_name, _) = before.trim().rsplit_once(' ').unwrap();
    d.key("other", "");
    let other = fs::read_to_string(d.at("other.pub")).unwrap();
    let other = other.split(' ').nth(1).unwrap();
    fs::write(d.at("known"), format!("{kind_and_name} {other}\n")).unwrap();
    let (_c, rx) = start("web", &config);
    assert_eq!(ended(&rx), End::Failed(Failure::ChangedKey));
}

/// Two tests once met on one port. It looks like this, and `Server::new` now prevents it.
#[test]
fn a_taken_port_is_noticed() {
    let (a, b) = (Dir::new("port-a"), Dir::new("port-b"));
    let s = Server::new(&a, "host", KEYS_ONLY);
    b.key("host", "");
    assert!(Server::on(&b, "host", KEYS_ONLY, s.1).is_none());
    let (_c, rx) = start("web", &b.config(&format!("Host web\n Port {}", s.1)));
    asked(&rx).1.answer("yes").unwrap();
    let e = ended(&rx);
    assert!(
        matches!(&e, End::Failed(Failure::Refused(w)) if w == "publickey"),
        "{e:?}"
    );
}

#[test]
fn through_another_server() {
    let d = Dir::new("jump");
    let (gate, far) = (
        Server::new(&d, "gate", KEYS_ONLY),
        Server::new(&d, "far", KEYS_ONLY),
    );
    let config = d.config(&format!(
        "Host gate\n Port {}\nHost far\n Port {}\n ProxyJump gate",
        gate.1, far.1
    ));
    let (c, rx) = start("far", &config);
    for (name, port) in [("gate", gate.1), ("far", far.1)] {
        let (q, r) = asked(&rx);
        let Question::HostKey {
            host, fingerprint, ..
        } = q
        else {
            panic!("{q:?}")
        };
        assert!(host.contains(&port.to_string()), "{name}: {host}");
        assert_eq!(fingerprint, d.fingerprint(&format!("{name}.pub")));
        r.answer("yes").unwrap();
        let (q, r) = asked(&rx);
        assert!(matches!(q, Question::Passphrase(_)), "{q:?}");
        r.answer("test phrase").unwrap();
    }
    ready(&rx);
    drop(c);
    assert_eq!(ended(&rx), End::Stopped);
    gone(&config);
}

#[test]
fn reasons_for_a_failure() {
    let d = Dir::new("fail");
    let s = Server::new(&d, "host", KEYS_ONLY);
    let port = s.1;
    let config = d.config(&format!("Host web\n Port {port}\nHost strict\n Port {port}\n StrictHostKeyChecking yes\nHost nowhere\n HostName nowhere.invalid\nHost shut\n Port 1"));
    let end = |to| ended(&start(to, &config).1);
    assert_eq!(end("nowhere"), End::Failed(Failure::NoSuchName));
    assert_eq!(end("shut"), End::Failed(Failure::NoAnswer));
    assert_eq!(end("strict"), End::Failed(Failure::UnknownKey));
    assert_eq!(d.known(), "");

    d.key("stranger", "");
    fs::rename(d.at("stranger"), d.at("user")).unwrap();
    let (_c, rx) = start("web", &config);
    asked(&rx).1.answer("yes").unwrap();
    assert_eq!(
        ended(&rx),
        End::Failed(Failure::Refused("publickey".into()))
    );
}

#[test]
fn a_dropped_line_is_noticed() {
    let d = Dir::new("lost");
    let s = Server::new(&d, "host", KEYS_ONLY);
    let config = d.config(&format!("Host web\n Port {}", s.1));
    let (_c, rx) = start("web", &config);
    asked(&rx).1.answer("yes").unwrap();
    asked(&rx).1.answer("test phrase").unwrap();
    ready(&rx);
    drop(s);
    assert!(matches!(ended(&rx), End::Lost(_)));
    gone(&config);
}

/// Plays the file manager that is killed in the test below.
#[test]
#[ignore = "started by the test below"]
fn to_be_killed() {
    let (_c, rx) = start(
        "web",
        Path::new(&std::env::var_os("FM_TEST_CONFIG").unwrap()),
    );
    asked(&rx).1.answer("yes").unwrap();
    asked(&rx).1.answer("test phrase").unwrap();
    fs::write(
        std::env::var_os("FM_TEST_READY").unwrap(),
        ready(&rx).as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn nothing_is_left_when_the_program_is_killed() {
    let d = Dir::new("kill");
    let s = Server::new(&d, "host", KEYS_ONLY);
    let config = d.config(&format!("Host web\n Port {}", s.1));
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "to_be_killed", "--ignored"])
        .stdout(Stdio::null());
    c.env("FM_TEST_CONFIG", &config)
        .env("FM_TEST_READY", d.at("ready"));
    let mut child = c.env("XDG_RUNTIME_DIR", &d.0).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while !d.at("ready").exists() {
        assert!(Instant::now() < end, "it did not connect");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(running(&config));
    child.kill().unwrap();
    child.wait().unwrap();
    gone(&config);
}

/// The agent has the key open, so there is nothing to ask but the key of the server.
#[test]
fn with_an_agent() {
    let d = Dir::new("agent");
    let s = Server::new(&d, "host", KEYS_ONLY);
    let run = |c: &mut Command| assert!(c.status().unwrap().success());
    fs::copy(d.at("user"), d.at("open")).unwrap();
    let change = ["-q", "-p", "-P", "test phrase", "-N", "", "-f"];
    run(Command::new("ssh-keygen").args(change).arg(d.at("open")));
    let socket = d.at("agent");
    let mut agent = Command::new("ssh-agent");
    agent.arg("-D").arg("-a").arg(&socket).stdout(Stdio::null());
    let mut agent = agent.spawn().unwrap();
    while !socket.exists() {
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut add = Command::new("ssh-add");
    run(add
        .arg("-q")
        .arg(d.at("open"))
        .env("SSH_AUTH_SOCK", &socket));
    fs::remove_file(d.at("open")).unwrap();
    let config = d.config(&format!(
        "Host web\n Port {}\n IdentityAgent {}",
        s.1,
        socket.display()
    ));
    let (c, rx) = start("web", &config);
    asked(&rx).1.answer("yes").unwrap();
    ready(&rx);
    drop(c);
    assert_eq!(ended(&rx), End::Stopped);
    agent.kill().unwrap();
    agent.wait().unwrap();
}

/// A crash of the helper, with the answer in its memory, must not reach a crash reporter.
#[test]
fn a_crash_leaves_no_dump() {
    use std::{io::Read, os::unix::net::UnixListener, os::unix::process::ExitStatusExt};
    let d = Dir::new("crash");
    let l = UnixListener::bind(d.at("ask")).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_askpass"));
    c.arg("Enter passphrase").env(remote::ASK, d.at("ask"));
    let mut c = c.spawn().unwrap();
    // It has asked, so it waits for the answer now.
    let mut line = l.accept().unwrap().0;
    line.read_to_string(&mut String::new()).unwrap();
    let mut kill = Command::new("kill");
    kill.args(["-ABRT", &c.id().to_string()]).status().unwrap();
    let end = c.wait().unwrap();
    assert!(end.signal() == Some(6) && !end.core_dumped(), "{end:?}");

    // The same for this program and what it starts, `ssh` first of all.
    drop(start("nowhere", &d.config("")));
    let limits = |p: &str| fs::read_to_string(format!("/proc/{p}/limits")).unwrap();
    let core = |l: String| {
        l.lines()
            .any(|l| l.starts_with("Max core file size        1 "))
    };
    assert!(core(limits("self")));
    let mut child = Command::new("sleep").arg("9").spawn().unwrap();
    let child_has = core(limits(&child.id().to_string()));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(child_has);
}

/// Needs a user with a password, so it runs only where one may be made: in CI.
/// `FM_TEST_LOGIN` is `user:password`.
#[test]
fn passwords() {
    let Ok(login) = std::env::var("FM_TEST_LOGIN") else {
        return println!("passwords: not tested, no FM_TEST_LOGIN");
    };
    let (user, pass) = login.split_once(':').unwrap();
    let d = Dir::new("pass");
    let s = Server::new(&d, "host", "PubkeyAuthentication no\nUsePAM yes");
    for (way, server) in [("password", false), ("keyboard-interactive", true)] {
        let _ = fs::remove_file(d.at("known"));
        let config = d.config(&format!(
            "Host web\n Port {}\n User {user}\n PreferredAuthentications {way}",
            s.1
        ));
        let (c, rx) = start("web", &config);
        asked(&rx).1.answer("yes").unwrap();
        for answer in ["", "wrong", pass] {
            let (q, r) = asked(&rx);
            let who = format!("{user}@127.0.0.1");
            match q {
                Question::Password(w) => assert_eq!((w, server), (who, false)),
                Question::Server { who: w, text } => {
                    assert_eq!((w, server), (who, true));
                    assert_eq!(text.trim(), "Password:");
                }
                q => panic!("{q:?}"),
            }
            r.answer(answer).unwrap();
        }
        ready(&rx);
        // Not where others could read it.
        let ps = Command::new("ps")
            .args(["axeww", "-o", "args"])
            .output()
            .unwrap();
        let ps = String::from_utf8_lossy(&ps.stdout).replace(&login, "");
        assert!(!ps.contains(pass));
        drop(c);
        assert_eq!(ended(&rx), End::Stopped);
    }
    println!("passwords: tested");
}

/// Reads a folder and gives what came: how many rows each time, and all rows at the end.
fn read(p: &Path) -> std::io::Result<(Vec<usize>, listing::Listing)> {
    let (mut sizes, mut last) = (vec![], listing::Listing::default());
    let never = std::sync::atomic::AtomicBool::new(false);
    let all = remote::read(p, &never, |l| {
        sizes.push(l.total());
        last = l;
        true
    })?;
    assert!(all);
    Ok((sizes, last))
}

#[test]
fn folders_of_a_server() {
    use std::{
        ffi::OsStr,
        io::ErrorKind,
        os::unix::ffi::OsStrExt,
        os::unix::fs::{symlink, PermissionsExt},
    };
    let d = Dir::new("sftp");
    let s = Server::new(&d, "host", KEYS_ONLY);
    let config = d.config(&format!("Host files\n Port {}", s.1));
    let (_c, rx) = start("files", &config);
    asked(&rx).1.answer("yes").unwrap();
    asked(&rx).1.answer("test phrase").unwrap();
    let files = remote::Sftp::open(&ready(&rx)).unwrap();
    assert!(files.home.is_absolute());
    let web = Address::parse("files").unwrap();
    assert!(!remote::is_open(&web));

    let names: [&[u8]; 6] = [
        b"a\nb",
        b"$(touch x)",
        b"'; touch x; '",
        b"-rf",
        b"\xff\xfe",
        b"\xc3\xa9",
    ];
    let odd = d.at("odd");
    fs::create_dir_all(odd.join("folder")).unwrap();
    for n in names {
        fs::write(odd.join(OsStr::from_bytes(n)), n).unwrap();
    }
    symlink("folder", odd.join("to folder")).unwrap();
    symlink("nowhere", odd.join("to nothing")).unwrap();
    let there = remote::at(&web, &odd);
    assert_eq!(read(&there).unwrap_err().kind(), ErrorKind::NotConnected);
    remote::set_open(&web, Some(files.into()));
    // The same rows as for a local folder.
    let (_, far) = read(&there).unwrap();
    let near = listing::read(&odd, &Default::default()).unwrap().unwrap();
    let rows = |l: &listing::Listing| -> Vec<_> {
        let row = |i| (l.name(i).to_vec(), l.row(i).is_dir, l.row(i).mtime);
        (0..l.len()).map(row).collect()
    };
    assert_eq!(far.total(), 9);
    assert_eq!(rows(&far), rows(&near));

    for (name, dir) in [("folder", true), ("to folder", true), ("-rf", false)] {
        assert_eq!(remote::is_dir(&there.join(name)).unwrap(), dir, "{name}");
    }
    assert!(remote::is_dir(&there.join("to nothing")).is_err());

    // Searching with the programs of the server, over the same connection.
    let (files, at) = remote::find(&there).unwrap();
    let never = Default::default();
    let seen = std::sync::Mutex::new(vec![]);
    let how = remote::Walk {
        subfolders: true,
        hidden: true,
        other_drives: false,
        excluded: &[],
    };
    let each = |s: remote::Step| match s {
        remote::Step::Item { path, .. } => {
            seen.lock().unwrap().push(path.to_vec());
            true
        }
        remote::Step::Skipped(..) => false,
    };
    files.walk(&at, &how, &never, &each).unwrap();
    assert_eq!(seen.into_inner().unwrap().len(), 9);
    assert!(files.has_grep(&never));
    let (tx, all) = channel();
    for n in names {
        tx.send((at.join(OsStr::from_bytes(n)), n)).unwrap();
    }
    drop(tx);
    let hits = std::cell::RefCell::new(vec![]);
    let each = |n, has| {
        hits.borrow_mut().push((n, has));
        true
    };
    files
        .matching(("; TOUCH x; '", false), all, &never, &each)
        .unwrap();
    assert_eq!(hits.into_inner(), names.map(|n| (n, Some(n == names[2]))));
    assert_eq!(fs::read_dir(&odd).unwrap().count(), 9);

    let big = d.at("big");
    fs::create_dir(&big).unwrap();
    for i in 0..3000 {
        fs::write(big.join(format!("f{i}")), "").unwrap();
    }
    let big = remote::at(&web, &big);
    let (sizes, _) = read(&big).unwrap();
    assert!(
        sizes.len() == 2 && sizes[0] < 200 && sizes[1] == 3000,
        "{sizes:?}"
    );
    // Kept from the last time, then read again.
    fs::write(d.at("big/new"), "").unwrap();
    assert_eq!(read(&big).unwrap().0, [3000, 3001]);

    assert_eq!(
        read(&there.join("none")).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(read(&there.join("-rf")).is_err());
    let shut = d.at("shut");
    fs::create_dir(&shut).unwrap();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
    let refused = read(&remote::at(&web, &shut));
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
    // Root may read every folder, and the checks on GitHub run as root.
    if !rustix::process::getuid().is_root() {
        assert_eq!(refused.unwrap_err().kind(), ErrorKind::PermissionDenied);
    }
    fs::create_dir(d.at("empty")).unwrap();
    assert_eq!(read(&remote::at(&web, &d.at("empty"))).unwrap().0, [0]);
    let stopped = std::sync::atomic::AtomicBool::new(true);
    assert!(!remote::read(&there.join("folder"), &stopped, |_| true).unwrap());

    drop(s);
    assert!(matches!(ended(&rx), End::Lost(_)));
    let (sizes, e) = (std::cell::Cell::new(0), std::time::Instant::now());
    let never = std::sync::atomic::AtomicBool::new(false);
    let r = remote::read(&big, &never, |l| {
        sizes.set(l.total());
        true
    });
    assert_eq!(
        (r.unwrap_err().kind(), sizes.get()),
        (ErrorKind::NotConnected, 3001)
    );
    assert!(e.elapsed() < Duration::from_secs(2));
    remote::set_open(&web, None);
}

/// A second sign-in would ask for the passphrase again.
#[test]
fn a_terminal_uses_the_connection() {
    let d = Dir::new("terminal");
    let s = Server::new(
        &d,
        "host",
        &format!("{KEYS_ONLY}\nSetEnv HISTFILE=/dev/null"),
    );
    let (c, rx) = start(&format!("web:{}", s.1), &d.config(""));
    asked(&rx).1.answer("yes").unwrap();
    asked(&rx).1.answer("test phrase").unwrap();
    let socket = ready(&rx);
    let folder = d.at("it's $(touch bad); \\ `x`");
    fs::create_dir(&folder).unwrap();
    let open = |run| {
        let (tx, said) = channel();
        let start = term::Start {
            shell: "ssh".into(),
            args: remote::terminal(&socket, run),
            far: Some("web".into()),
            folder: "/".into(),
            home: "/".into(),
            cols: 100,
            rows: 24,
            colours: term::Palette::default(),
        };
        let shell = term::Shell::open(start, move |s| drop(tx.send(s))).unwrap();
        (shell, said)
    };
    let until = |(shell, said): &(term::Shell, Receiver<term::Said>), what: &str| loop {
        match said.recv_timeout(Duration::from_secs(20)).expect(what) {
            term::Said::Screen(s) => {
                let runs = s.rows.iter().flatten().map(|r| r.text.as_str());
                if runs.collect::<String>().contains(what) {
                    return;
                }
                shell.send(term::Do::Next);
            }
            term::Said::Lost if what == "lost" => return,
            term::Said::Lost => panic!("lost, not {what}"),
            term::Said::Ended(why) => panic!("ended, not {what}: {why:?}"),
        }
    };
    let line = |t: &(term::Shell, _), text: &str| {
        t.0.send(term::Do::Type(text.into()));
        t.0.send(term::Do::Key(term::Key::Enter, term::Mods::default()));
    };
    let one = open(term::start_in(&folder));
    line(&one, "touch here; stty size; echo $((40+2))ok");
    until(&one, "42ok");
    assert!(folder.join("here").exists());
    assert!(!folder.join("bad").exists() && !d.at("bad").exists());
    let two = open(None);
    line(&two, "echo $((40+3))ok");
    until(&two, "43ok");
    // No question came for them.
    assert!(rx.try_recv().map_or(true, |e| matches!(e, Event::Over(_))));
    drop(c);
    until(&one, "lost");
    until(&two, "lost");
}

#[test]
fn a_server_without_sftp() {
    let d = Dir::new("nosftp");
    let more = format!("{KEYS_ONLY}\nMatch all\nForceCommand /bin/false");
    let s = Server::new(&d, "host", &more);
    let config = d.config(&format!("Host web\n Port {}", s.1));
    let (_c, rx) = start("web", &config);
    asked(&rx).1.answer("yes").unwrap();
    asked(&rx).1.answer("test phrase").unwrap();
    let e = remote::Sftp::open(&ready(&rx)).err().unwrap();
    assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
    // Without the connection no new one is made.
    let e = remote::Sftp::open(&d.at("no socket")).err().unwrap();
    assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
}

/// Passes a connection on, each way 150 ms late.
fn far_away(to: u16) -> u16 {
    use std::io::{Read, Write};
    fn late(mut from: TcpStream, mut to: TcpStream) {
        let (tx, rx) = channel::<(Instant, Vec<u8>)>();
        std::thread::spawn(move || {
            for (at, data) in rx {
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                if to.write_all(&data).is_err() {
                    return;
                }
            }
            let _ = to.shutdown(std::net::Shutdown::Write);
        });
        std::thread::spawn(move || {
            let mut buf = [0; 65536];
            while let Ok(n @ 1..) = from.read(&mut buf) {
                let at = Instant::now() + Duration::from_millis(150);
                if tx.send((at, buf[..n].to_vec())).is_err() {
                    return;
                }
            }
        });
    }
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for a in l.incoming() {
            let (a, b) = (a.unwrap(), TcpStream::connect(("127.0.0.1", to)).unwrap());
            a.set_nodelay(true).unwrap();
            b.set_nodelay(true).unwrap();
            late(a.try_clone().unwrap(), b.try_clone().unwrap());
            late(b, a);
        }
    });
    port
}

#[test]
fn a_large_folder_far_away() {
    let d = Dir::new("far");
    let s = Server::new(&d, "host", KEYS_ONLY);
    let config = d.config(&format!("Host distant\n Port {}", far_away(s.1)));
    let (_c, rx) = start("distant", &config);
    asked(&rx).1.answer("yes").unwrap();
    asked(&rx).1.answer("test phrase").unwrap();
    let files = remote::Sftp::open(&ready(&rx)).unwrap();
    let server = Address::parse("distant").unwrap();
    remote::set_open(&server, Some(files.into()));
    fs::create_dir(d.at("big")).unwrap();
    for i in 0..10_000 {
        fs::write(d.at(&format!("big/f{i}")), "").unwrap();
    }
    let (t, mut first, mut rows) = (Instant::now(), None, 0);
    let never = std::sync::atomic::AtomicBool::new(false);
    let r = remote::read(&remote::at(&server, &d.at("big")), &never, |l| {
        first.get_or_insert(t.elapsed());
        rows = l.total();
        true
    });
    assert!(r.unwrap() && rows == 10_000);
    println!("first rows after {first:?}, all after {:?}", t.elapsed());
    // Three round trips of 300 ms.
    assert!(first.unwrap() < Duration::from_millis(900), "{first:?}");
    remote::set_open(&server, None);
}
