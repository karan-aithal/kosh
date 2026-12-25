//! Tries to break out. The same program is the test, and with "probe" as its first argument the
//! attacker: inside bubblewrap alone, inside the locked worker alone, and inside both.
use std::{
    fs::{self, File},
    io::Read,
    net::TcpStream,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};
use worker::{ask, Trouble};

/// Each says whether it got what it wanted.
type Attack = (&'static str, fn() -> bool);
const ATTACKS: &[Attack] = &[
    ("read /etc/passwd", || fs::read("/etc/passwd").is_ok()),
    ("list /", || fs::read_dir("/").is_ok()),
    ("write", || fs::write("/x", "x").is_ok()),
    ("write in /tmp", || fs::write("/tmp/x", "x").is_ok()),
    ("run a program", || Command::new("/worker").status().is_ok()),
    ("connect", || TcpStream::connect("127.0.0.1:9").is_ok()),
    ("make a socket", || {
        std::net::UdpSocket::bind("0.0.0.0:0").is_ok()
    }),
    ("start a thread", || {
        std::thread::Builder::new().spawn(|| ()).is_ok()
    }),
    ("see processes", || fs::read_dir("/proc").is_ok()),
];
/// Those that even bubblewrap alone has to stop. The rest is harmless there: an empty folder to
/// list, itself to start, a socket without a network.
const BOXED: [&str; 5] = [
    "read /etc/passwd",
    "write",
    "write in /tmp",
    "connect",
    "see processes",
];

fn probe(args: &[String]) -> u8 {
    let what = args[1].as_str();
    let attack = |name: &str| ATTACKS.iter().find(|a| a.0 == name).map(|a| a.1);
    if args[0] == "unlocked" {
        // Speaks as the worker would, without having locked itself in.
        let env = std::env::vars_os().filter(|v| v.0 != "PWD").count();
        let got = match what {
            "environment" => env > 0,
            _ => attack(what).unwrap()(),
        };
        print!("R\0\x01\0\0\0{}", u8::from(got));
        return 0;
    }
    if args[0] == "program" {
        // As `ffmpeg` is locked in: it needs more, but no network and no other programs.
        let limits = worker::Limits {
            memory: 1 << 30,
            seconds: 5,
            kept: 0,
        };
        worker::lock_program(&limits).unwrap();
        print!("R\0\x01\0\0\0{}", u8::from(attack(what).unwrap()()));
        return 0;
    }
    if what == "raw" {
        // A worker that was taken over answers whatever it likes.
        let raw: Vec<u8> = args[2].split(',').map(|b| b.parse().unwrap()).collect();
        std::io::Write::write_all(&mut std::io::stdout(), &raw).unwrap();
        return 0;
    }
    worker::serve(worker::MOST_INPUT, |file| match what {
        "echo" => Ok((file, false)),
        "refuse" => Err("no\n<b>".into()),
        "crash" => std::process::abort(),
        "panic" => panic!(),
        "sleep" => loop {
            std::hint::spin_loop();
        },
        "memory" => {
            let parts = args[2].parse().unwrap();
            let all: Vec<Vec<u8>> = (0..parts).map(|_| vec![1; 50 << 20]).collect();
            Ok((vec![all.len() as u8], false))
        }
        "much" => Ok((vec![b'x'; 5000], false)),
        "descriptors" => {
            // Reading is allowed, so only their being closed protects what was left open.
            #[allow(unsafe_code)]
            let read = |n| {
                // SAFETY: only read from, and nothing in this program owns it.
                let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(n) };
                rustix::io::read(fd, &mut [0; 9]).is_ok()
            };
            Ok((vec![u8::from((3..100).any(read))], false))
        }
        name => Ok((vec![u8::from(attack(name).unwrap()())], false)),
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "probe") {
        return probe(&args[1..]).into();
    }
    if args.first().is_some_and(|a| a == "unpack") {
        // Started by `archive::unpack`. The wanted name is the number of an answer.
        let all = (0..PLAYED.len()).map(|i| (i, i.to_string()));
        let wanted = worker::archive::Wanted::read(&args[1]).unwrap();
        let mut which = all.filter(|(_, n)| wanted.has(n.as_bytes()));
        let which = which.next().unwrap().0;
        std::io::Write::write_all(&mut std::io::stdout(), &PLAYED[which].1.concat()).unwrap();
        return ExitCode::SUCCESS;
    }
    let me = std::env::current_exe().unwrap();
    let dir = std::env::temp_dir().join(format!("worker-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let hello = dir.join("hello");
    fs::write(&hello, "hällo").unwrap();
    tests(&me, &hello, &dir);
    fs::remove_dir_all(&dir).unwrap();
    println!("sandbox: all passed");
    ExitCode::SUCCESS
}

const FILE: &[u8] = b"F\x0e\0\0\0\xff\xff\xff\xff\0\0\0\0\0\0\0\0\0n";
const BYTES: &[u8] = b"B\x02\0\0\0hi";
const WHOLE: &[u8] = b"E\0\0\0\0";
const END: &[u8] = b"\0\0\0\0\0";
type Played = (Result<(), Trouble>, &'static [&'static [u8]]);
/// What a worker that was taken over may say instead of unpacking, and what comes of it.
#[rustfmt::skip]
const PLAYED: [Played; 11] = [
    (Ok(()), &[b"R", FILE, BYTES, WHOLE, END]),
    (Err(Trouble::Crashed), &[b"R", FILE, BYTES]),
    (Err(Trouble::Stopped), &[b"R", FILE, b"B\x04\0\0\0stop", BYTES, END]),
    // In the wrong order.
    (Err(Trouble::Nonsense), &[b"R", BYTES]),
    (Err(Trouble::Nonsense), &[b"R", FILE, FILE]),
    (Err(Trouble::Nonsense), &[b"R", FILE, END]),
    (Err(Trouble::Nonsense), &[b"R", FILE, b"\x02\x01\0\0\0x"]),
    // Too long, too short, a reason and a time that do not exist.
    (Err(Trouble::Nonsense), &[b"R", FILE, b"B\x01\0\x01\0"]),
    (Err(Trouble::Nonsense), &[b"R", b"F\x02\0\0\0ab"]),
    (Err(Trouble::Nonsense), &[b"R", b"S\x02\0\0\0\x63n"]),
    (Err(Trouble::Nonsense), &[b"R", b"F\x0e\0\0\0\0\0\0\0\x09\0\0\0\0\0\0\0\0n"]),
];

fn unpacking(me: &Path, hello: &Path) {
    use worker::archive::{unpack, Piece, Wanted};
    for (i, (want, _)) in PLAYED.iter().enumerate() {
        let wanted = Wanted::new([i.to_string().into_bytes()]);
        let mut each = |p: Piece| p != Piece::Bytes(b"stop");
        let file = File::open(hello).unwrap();
        let got = unpack(me, file, &wanted, &|| false, &mut each);
        assert_eq!(&got, want, "{i}");
    }
}

fn tests(me: &Path, hello: &Path, dir: &Path) {
    unpacking(me, hello);
    let go = AtomicBool::new(false);
    let second = Duration::from_secs(5);
    let stop = || go.load(Relaxed);
    let run = |mode: &str, what: &[&str], time| {
        let mut job = vec!["probe".to_owned(), mode.to_owned()];
        job.extend(what.iter().map(|w| (*w).to_owned()));
        ask(me, &[], &job, File::open(hello).unwrap(), 4999, time, &stop)
    };
    let locked = |what: &str| run("locked", &[what], second);

    assert_eq!(
        locked("echo"),
        Ok(("hällo".into(), false)),
        "reads its file"
    );
    assert_eq!(locked("refuse"), Err(Trouble::Refused("no\n<b>".into())));
    let shown = locked("refuse").unwrap_err().to_string();
    assert_eq!(shown, "no\\n<b>", "no line break from a stranger");

    // Bubblewrap alone.
    for name in BOXED.iter().chain(&["environment"]) {
        assert_eq!(
            run("unlocked", &[name], second),
            Ok((b"0".to_vec(), false)),
            "{name}"
        );
    }
    // And with the wider lock, where threads are fine, and a look at the empty box.
    for (name, _) in ATTACKS {
        let fine = ["start a thread", "list /"].contains(name);
        let want = if fine { b"1" } else { b"0" };
        let got = run("program", &[name], second);
        assert_eq!(got, Ok((want.to_vec(), false)), "{name}");
    }
    // Without any of it they work, so it is the sandbox that stops them.
    for name in [
        "read /etc/passwd",
        "see processes",
        "environment",
        "start a thread",
    ] {
        let out = Command::new(me).args(["probe", "unlocked", name]).output();
        assert_eq!(out.unwrap().stdout, b"R\0\x01\0\0\x001", "{name}");
    }
    // A file this program left open for its children by mistake.
    let left = rustix::io::dup(File::open("/etc/passwd").unwrap()).unwrap();
    assert_eq!(locked("descriptors"), Ok((vec![0], false)));
    let out = Command::new("sh")
        .args(["-c", "ls /proc/self/fd | wc -l"])
        .output();
    assert_ne!(out.unwrap().stdout, b"4\n", "it is passed on");
    drop(left);
    // The lock alone: killed for asking, by the signal for forbidden calls.
    for (name, _) in ATTACKS {
        let out = Command::new(me)
            .args(["probe", "locked", name])
            .stdin(File::open(hello).unwrap())
            .stderr(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.signal(), Some(libc::SIGSYS), "{name}: {out:?}");
        assert_eq!(out.stdout, b"R", "{name}");
        // Both.
        assert_eq!(locked(name), Err(Trouble::Crashed), "{name}");
    }

    // An end is an end, whatever way.
    for name in ["crash", "panic"] {
        assert_eq!(locked(name), Err(Trouble::Crashed), "{name}");
    }
    let memory = |parts| run("locked", &["memory", parts], second);
    assert_eq!(memory("10"), Ok((vec![10], false)), "500 MB");
    assert_eq!(memory("22"), Err(Trouble::Crashed), "1100 MB");
    assert_eq!(locked("much"), Err(Trouble::Nonsense), "more than allowed");
    let start = Instant::now();
    let slow = run("locked", &["sleep"], Duration::from_millis(300));
    assert_eq!(slow, Err(Trouble::TooSlow));
    assert!(start.elapsed() < Duration::from_secs(2));

    // Stopped by the user, and nothing stays behind.
    std::thread::scope(|s| {
        let cancelled = s.spawn(|| {
            let r = run("locked", &["sleep"], Duration::from_secs(10));
            (r, Instant::now())
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(running(me) > 0);
        let at = Instant::now();
        go.store(true, Relaxed);
        let (r, end) = cancelled.join().unwrap();
        assert_eq!(r, Err(Trouble::Stopped));
        let took = end - at;
        println!("cancel took {took:?}");
        assert!(took < Duration::from_millis(100));
    });
    go.store(false, Relaxed);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(running(me), 0, "a worker is still there");

    // Lies.
    for (raw, want) in [
        ("82,0,255,255,255,255", Trouble::Nonsense), // 4 GB to come
        ("82,0,5,0,0,0,65", Trouble::Crashed),       // less than promised
        ("82,9,1,0,0,0,65", Trouble::Nonsense),      // no such kind
        ("82,2,1,0,0,0,255", Trouble::Nonsense),     // not text
        ("65,65,65", Trouble::Nonsense),
    ] {
        assert_eq!(run("taken", &["raw", raw], second), Err(want), "{raw}");
    }

    // The real program.
    let real = PathBuf::from(env!("CARGO_BIN_EXE_worker"));
    let text = |file: &Path, most| worker::text(&real, File::open(file).unwrap(), most, &stop);
    assert_eq!(text(hello, 100), Ok(("hällo".into(), false)));
    assert_eq!(
        text(hello, 2),
        Ok(("h".into(), true)),
        "cut between letters"
    );
    let odd = dir.join("odd");
    fs::write(&odd, [0xff, 0xfe, 0]).unwrap();
    assert!(matches!(text(&odd, 100), Err(Trouble::Refused(_))));
    let big = dir.join("big");
    File::create(&big)
        .unwrap()
        .set_len(worker::MOST_INPUT)
        .unwrap();
    assert_eq!(text(&big, 10), Ok(("\0".repeat(10), true)), "at the limit");
    File::create(&big)
        .unwrap()
        .set_len(worker::MOST_INPUT + 1)
        .unwrap();
    assert_eq!(text(&big, 10), Err(Trouble::TooLarge));
    assert!(
        matches!(text(dir, 10), Err(Trouble::Refused(_))),
        "a folder"
    );
    let gone = worker::text(&dir.join("none"), File::open(hello).unwrap(), 9, &stop);
    assert!(matches!(gone, Err(Trouble::NoSandbox(_))));
}

/// Processes that run this program as the attacker, or bubblewrap around it.
fn running(me: &Path) -> usize {
    let me = me.to_str().unwrap().as_bytes();
    let is = |p: &Path| {
        let mut line = vec![];
        let _ = File::open(p.join("cmdline")).and_then(|mut f| f.read_to_end(&mut line));
        line.windows(5).any(|w| w == b"probe") && line.windows(me.len()).any(|w| w == me)
            || line.starts_with(b"/worker\0probe")
    };
    let all = fs::read_dir("/proc").unwrap().flatten();
    all.filter(|e| is(&e.path())).count()
}
