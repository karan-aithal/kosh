//! Against servers of our own on 127.0.0.1, with throwaway keys. Needs `openssh-server`
//! installed; its service need not run. The user's own `~/.ssh` is not used.
use remote::{connect, Address, Connection, End, Event, Failure, Question, Reply};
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
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (t, conf) = (d.0.display(), d.at(&format!("{name}.conf")));
        fs::write(&conf, format!("{more}\nPort {port}\nListenAddress 127.0.0.1\nHostKey {t}/{name}\nAuthorizedKeysFile {t}/user.pub\nStrictModes no\nPidFile none\nSubsystem sftp internal-sftp\n")).unwrap();
        let mut c = Command::new("/usr/sbin/sshd");
        c.args(["-D", "-e", "-f"]).arg(conf).process_group(0);
        let log = fs::File::create(d.at(&format!("{name}.log"))).unwrap();
        let s = Server(
            c.stderr(log).spawn().expect("openssh-server is needed"),
            port,
        );
        let end = Instant::now() + Duration::from_secs(10);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < end, "sshd did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        s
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
fn asked(rx: &Receiver<Event>) -> (Question, Reply) {
    match next(rx) {
        Event::Ask(_, q, r) => (q, r),
        Event::Ended(e) => panic!("{e:?}"),
        _ => panic!("no question"),
    }
}
fn ready(rx: &Receiver<Event>) -> PathBuf {
    match next(rx) {
        Event::Ready(p) => p,
        Event::Ask(_, q, _) => panic!("{q:?}"),
        Event::Ended(e) => panic!("{e:?}"),
        Event::Over(_) => unreachable!(),
    }
}
fn ended(rx: &Receiver<Event>) -> End {
    match next(rx) {
        Event::Ended(e) => e,
        Event::Ask(_, q, _) => panic!("{q:?}"),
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
