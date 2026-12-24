//! Against a small server in this program, that can misbehave.
use super::*;
use std::{
    io::{BufRead, BufReader},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    time::Instant,
};

const BIG: usize = 300_000;
/// What was asked for, and from which byte on, in this order.
type Asked = Arc<Mutex<Vec<(String, usize)>>>;

#[derive(Clone, Copy, PartialEq)]
enum How {
    Good,
    /// Ends after so many bytes of an answer.
    Cuts(usize),
    /// One other byte.
    Alters,
    /// One byte more.
    TooLong,
    /// Claims that a shorter file is all there is.
    TooShort,
    /// Always from the start.
    NoRanges,
    /// Sends a bit, then nothing.
    Stalls,
    Refuses,
    /// To a file of this computer.
    LeadsAway,
}

fn body(name: &str) -> Vec<u8> {
    let n = if name == "words" { 10 } else { BIG };
    (0..n).map(|i| (i * 7 % 251) as u8).collect()
}

fn answer(mut s: TcpStream, how: How, asked: &Asked) -> io::Result<()> {
    let mut r = BufReader::new(s.try_clone()?);
    let (mut line, mut from, mut name) = (String::new(), 0, String::new());
    while r.read_line(&mut line)? > 2 {
        if let Some(l) = line.strip_prefix("GET /") {
            name = l.split(' ').next().unwrap().to_owned();
        }
        if let Some(l) = line.to_lowercase().strip_prefix("range: bytes=") {
            from = l.trim().trim_end_matches('-').parse().unwrap();
        }
        line.clear();
    }
    asked.lock().unwrap().push((name.clone(), from));
    let mut b = body(&name);
    let total = b.len();
    match how {
        How::Refuses => return s.write_all(b"HTTP/1.1 404 No\r\nContent-Length: 0\r\n\r\n"),
        How::LeadsAway => {
            let to = "Location: file:///etc/hostname\r\nContent-Length: 0";
            return s.write_all(format!("HTTP/1.1 302 Go\r\n{to}\r\n\r\n").as_bytes());
        }
        How::Alters => b[total / 2] ^= 1,
        How::TooLong => b.push(0),
        How::TooShort => b.truncate(9),
        How::NoRanges => from = 0,
        _ => {}
    }
    let (end, rest) = (b.len() - 1, b.len() - from);
    let head = match from {
        0 => "HTTP/1.1 200 OK".to_owned(),
        f => format!(
            "HTTP/1.1 206 Part\r\nContent-Range: bytes {f}-{end}/{}",
            b.len()
        ),
    };
    s.write_all(format!("{head}\r\nContent-Length: {rest}\r\n\r\n").as_bytes())?;
    let b = &b[from..];
    match how {
        How::Cuts(n) if n < b.len() => s.write_all(&b[..n]),
        How::Stalls if b.len() > 1000 => {
            s.write_all(&b[..1000])?;
            std::thread::sleep(Duration::from_secs(20));
            Ok(())
        }
        _ => s.write_all(b),
    }
}

struct Try {
    dir: PathBuf,
    all: [Piece; 2],
    seen: AtomicU64,
}

impl Try {
    fn new(name: &str) -> Try {
        let dir = std::env::temp_dir().join(format!("model-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let piece = |name: &'static str| {
            let b = body(name);
            let sum = Sha256::digest(&b);
            let sum: String = sum.iter().map(|b| format!("{b:02x}")).collect();
            Piece {
                name,
                size: b.len() as u64,
                sha256: sum.leak(),
            }
        };
        Try {
            dir: dir.join("models/one"),
            all: [piece("words"), piece("table")],
            seen: AtomicU64::new(0),
        }
    }

    fn go(&self, how: How) -> (Result<(), Trouble>, Vec<(String, usize)>) {
        self.go_until(how, &AtomicBool::new(false))
    }

    fn go_until(&self, how: How, stop: &AtomicBool) -> (Result<(), Trouble>, Vec<(String, usize)>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let from = format!("http://{}", l.local_addr().unwrap());
        let asked = Asked::default();
        let a = asked.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let a = a.clone();
                std::thread::spawn(move || answer(s, how, &a));
            }
        });
        let r = fetch_all(&from, &self.dir, &self.all, stop, &self.seen);
        let asked = asked.lock().unwrap().clone();
        (r, asked)
    }

    fn stand(&self) -> Stand {
        stand_of(&self.dir, &self.all)
    }

    /// Everything is there and right, and nothing else but the lock.
    fn is_right(&self) {
        assert_eq!(self.stand(), Stand::Ready);
        assert_eq!(self.seen.load(Relaxed), 10 + BIG as u64);
        for p in &self.all {
            assert!(fs::read(self.dir.join(p.name)).unwrap() == body(p.name));
        }
        assert_eq!(fs::read_dir(&self.dir).unwrap().count(), 3);
    }
}

impl Drop for Try {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.dir.parent().unwrap().parent().unwrap());
    }
}

fn asked(all: &[(&str, usize)]) -> Vec<(String, usize)> {
    all.iter().map(|(n, f)| ((*n).into(), *f)).collect()
}

#[test]
fn arrives_and_is_taken_away_again() {
    let t = Try::new("good");
    assert_eq!(t.stand(), Stand::Missing(0));
    let (r, a) = t.go(How::Good);
    r.unwrap();
    assert_eq!(a, asked(&[("words", 0), ("table", 0)]));
    t.is_right();
    // Nothing is asked for a second time.
    let (r, a) = t.go(How::Good);
    r.unwrap();
    assert_eq!(a, []);
    fs::write(t.dir.join("mine"), "of the user").unwrap();
    remove_all(&t.dir, &t.all).unwrap();
    assert_eq!(t.stand(), Stand::Missing(0));
    let left: Vec<_> = fs::read_dir(&t.dir).unwrap().flatten().collect();
    assert_eq!(left.len(), 1);
    fs::remove_file(left[0].path()).unwrap();
    File::create(t.dir.join("words.part")).unwrap();
    remove_all(&t.dir, &t.all).unwrap();
    assert!(!t.dir.exists() && t.dir.parent().unwrap().exists());
}

#[test]
fn goes_on_where_it_broke_off() {
    let t = Try::new("cut");
    let (r, _) = t.go(How::Cuts(100_000));
    assert!(matches!(r, Err(Trouble::Net(_))), "{r:?}");
    assert_eq!(t.stand(), Stand::Missing(100_010));
    let (r, a) = t.go(How::Good);
    r.unwrap();
    assert_eq!(a, asked(&[("table", 100_000)]));
    t.is_right();
}

#[test]
fn starts_over_if_the_server_cannot_go_on() {
    let t = Try::new("ranges");
    assert!(t.go(How::Cuts(100_000)).0.is_err());
    let (r, a) = t.go(How::NoRanges);
    r.unwrap();
    assert_eq!(a, asked(&[("table", 100_000), ("table", 0)]));
    t.is_right();
}

#[test]
fn anything_else_is_thrown_away() {
    let t = Try::new("other");
    for how in [How::Alters, How::TooLong] {
        let (r, _) = t.go(how);
        assert!(matches!(r, Err(Trouble::Altered)), "{r:?}");
        let names = fs::read_dir(&t.dir).unwrap().flatten();
        let names: Vec<_> = names.map(|e| e.file_name()).collect();
        assert_eq!(names, ["lock"]);
    }
    // Something wrong from before is noticed too, and then it works from the start.
    fs::write(t.dir.join("table.part"), vec![9; 1000]).unwrap();
    assert!(matches!(t.go(How::Good).0, Err(Trouble::Altered)));
    // Longer than it can be.
    fs::write(t.dir.join("table.part"), vec![9; BIG + 5]).unwrap();
    t.go(How::Good).0.unwrap();
    t.is_right();
}

#[test]
fn stops_at_once_also_while_nothing_comes() {
    let t = Try::new("stop");
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        let run = s.spawn(|| t.go_until(How::Stalls, &stop));
        while t.seen.load(Relaxed) < 1010 {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Somebody else has to wait meanwhile.
        let (r, _) = t.go(How::Good);
        assert!(matches!(r, Err(Trouble::Busy)), "{r:?}");
        assert!(matches!(remove_all(&t.dir, &t.all), Err(Trouble::Busy)));
        let start = Instant::now();
        stop.store(true, Relaxed);
        let (r, _) = run.join().unwrap();
        assert!(matches!(r, Err(Trouble::Stopped)), "{r:?}");
        assert!(start.elapsed() < Duration::from_secs(5));
    });
    assert_eq!(t.stand(), Stand::Missing(1010));
    t.go(How::Good).0.unwrap();
    t.is_right();
}

#[test]
fn says_why_it_did_not_work() {
    let t = Try::new("why");
    for how in [How::Refuses, How::LeadsAway] {
        let (r, _) = t.go(how);
        let Err(Trouble::Net(why)) = r else {
            panic!("{r:?}");
        };
        assert!(why.starts_with("curl: ("), "{why}");
        // Refused because of the kind of address, before anything there is opened.
        assert_eq!(why.contains("disabled"), how == How::LeadsAway, "{why}");
        assert_eq!(t.stand(), Stand::Missing(0));
    }
    let (r, _) = t.go(How::TooShort);
    assert!(matches!(r, Err(Trouble::Net(_))), "{r:?}");
    assert_eq!(t.stand(), Stand::Missing(9));
    let (stop, seen) = (AtomicBool::new(false), AtomicU64::new(0));
    let r = fetch_all("http://127.0.0.1:1", &t.dir, &t.all, &stop, &seen);
    assert!(matches!(r, Err(Trouble::Net(_))), "{r:?}");
    // More than any drive has.
    let all = [Piece {
        name: "huge",
        size: 1 << 60,
        sha256: "",
    }];
    let r = fetch_all("http://127.0.0.1:1", &t.dir, &all, &stop, &seen);
    assert!(matches!(r, Err(Trouble::Space(_))), "{r:?}");
}
