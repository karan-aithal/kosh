//! Searching on a server. It is the real `sftp-server`, and a shell that runs the two commands
//! here; the same search of the same folder as a local one is the judge.
use remote::{Address, Sftp};
use search::{everything, find, lines, up_to, End, Progress, Query, Report};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};

const NAMES: [&[u8]; 9] = [
    b"a\nb",
    b"$(touch ran)",
    b"'; touch ran; '",
    b"`touch ran`",
    b"-delete",
    b"-rf",
    b"\xff\xfe",
    b"x 1\n",
    "\u{c9}cole".as_bytes(),
];

struct Place {
    root: PathBuf,
    name: Address,
}
impl Drop for Place {
    fn drop(&mut self) {
        remote::set_open(&self.name, None);
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Place {
    fn new(name: &str) -> Place {
        let root = std::env::temp_dir().join(format!("fm-look-{name}-{}", std::process::id()));
        for d in ["t/a/b", "t/.hid", "t/node_modules", "t/[x]*", "cwd"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        for (i, n) in NAMES.iter().enumerate() {
            for d in ["t", "t/a/b", "t/.hid", "t/node_modules", "t/[x]*"] {
                let text = format!("line\nNeedle {i} é $(touch ran)\n");
                fs::write(root.join(d).join(OsStr::from_bytes(n)), text).unwrap();
            }
        }
        fs::write(root.join("t/zero"), b"\0needle").unwrap();
        fs::write(root.join("t/empty"), b"").unwrap();
        fs::write(root.join("t/old.pdf"), b"needle").unwrap();
        std::os::unix::fs::symlink("..", root.join("t/a/loop")).unwrap();
        let name = Address::parse(name).unwrap();
        let p = Place { root, name };
        p.connect(Some(""));
        p
    }
    /// With this put before each command, or without a shell.
    fn connect(&self, before: Option<&str>) {
        let files = Sftp::over(|| Command::new("/usr/lib/openssh/sftp-server")).unwrap();
        let files = match before.map(str::to_owned) {
            None => files,
            Some(before) => {
                let cwd = self.root.join("cwd");
                files.with_shell(move |what| {
                    let mut c = Command::new("sh");
                    c.arg("-c").arg(format!("{before} {what}"));
                    c.current_dir(&cwd);
                    c
                })
            }
        };
        remote::set_open(&self.name, Some(Arc::new(files)));
    }
    fn near(&self) -> PathBuf {
        self.root.join("t")
    }
    fn far(&self) -> PathBuf {
        remote::at(&self.name, &self.near())
    }
    /// Nothing that was typed or that a file is called has been run.
    fn nothing_ran(&self) {
        assert_eq!(fs::read_dir(self.root.join("cwd")).unwrap().count(), 0);
        assert!(!self.near().join("ran").exists());
        assert!(self.near().join("a/b/-delete").exists());
    }
}

type Rows = BTreeMap<Vec<u8>, (bool, u64, i64)>;
fn run(root: &Path, q: &Query) -> (Rows, Report, Progress) {
    let (mut last, progress) = (Rows::new(), Progress::default());
    let r = find(root, q, &AtomicBool::new(false), &progress, |mut l| {
        l.set_view(true, "");
        let row = |i| (l.row(i).is_dir, l.row(i).size, l.row(i).mtime);
        last = (0..l.len()).map(|i| (l.name(i).to_vec(), row(i))).collect();
        true
    });
    (last, r.unwrap(), progress)
}
fn q(text: &str, inside: bool) -> Query {
    Query {
        text: text.into(),
        inside,
        ..Query::default()
    }
}

#[test]
fn finds_what_a_local_search_finds() {
    let p = Place::new("same");
    let mut all = vec![];
    for text in [
        "e",
        "*",
        "*o*e",
        "ecole",
        "$(touch ran)",
        "'; touch ran; '",
        "`touch ran`",
        "-delete",
        "-rf",
        "\\",
        "' -o -name '*",
        "-exec touch ran ;",
        "loop",
        "nothing at all",
    ] {
        for (hidden, subfolders) in [(false, true), (true, true), (true, false)] {
            all.push(Query {
                hidden,
                subfolders,
                ..q(text, false)
            });
        }
    }
    for excluded in [
        "*",
        "[x]*",
        ".",
        "..",
        "a/b",
        "-delete",
        ")",
        "'; touch ran; '",
        "\\",
        "",
    ] {
        all.push(Query {
            excluded: vec![excluded.into()],
            ..q("e", false)
        });
    }
    all.push(Query {
        excluded: vec!["a".into(); 500],
        ..q("e", false)
    });
    all.push(Query {
        regex: true,
        ..q("^-", false)
    });
    all.push(Query {
        other_drives: true,
        ..q("e", false)
    });
    all.push(Query {
        least: "1 B".into(),
        endings: "pdf".into(),
        ..q("", false)
    });
    for before in [Some(""), Some("exit 1;"), None] {
        p.connect(before);
        for q in &all {
            let ((near, a, _), (far, b, _)) = (run(&p.near(), q), run(&p.far(), q));
            assert_eq!(near, far, "{before:?} {q:?}");
            let counts = |r: &Report| (r.end, r.looked, r.hidden, r.skipped);
            assert_eq!(counts(&a), counts(&b), "{before:?} {q:?}");
        }
        p.nothing_ran();
    }
    // A zero byte would make one word two.
    p.connect(Some(""));
    let zero = Query {
        excluded: vec!["a\0-delete".into()],
        ..q("e", false)
    };
    let (_, r, _) = run(&p.far(), &zero);
    assert_eq!((r.end, r.skipped), (End::Complete, 0));
    let (rows, r, _) = run(&p.far(), &q("e\0-f\0/etc/passwd", true));
    // The refusal, and the document if the walk came to it before that.
    assert_eq!((rows.len(), r.end), (0, End::Partial));
    assert!((1..=2).contains(&r.skipped), "{}", r.skipped);
    p.nothing_ran();
}

#[test]
fn looks_inside_files() {
    let p = Place::new("inside");
    let mut all = vec![];
    for text in [
        "needle",
        "É",
        "é",
        "needle 1 É",
        "$(touch ran)",
        "$(touch ran) ",
        "-e",
        "-f/etc/passwd",
        "e.d",
        "(",
        "[",
        "\\",
        "*",
        "{",
        "|",
        "^",
        "'",
        "nothing at all",
    ] {
        for case in [false, true] {
            all.push(Query {
                case,
                hidden: true,
                ..q(text, true)
            });
        }
    }
    all.push(Query {
        regex: true,
        ..q(r"^needle \d é", true)
    });
    all.push(Query {
        regex: true,
        case: true,
        ..q(r"^needle", true)
    });
    for before in [Some(""), Some("exit 1;"), None] {
        p.connect(before);
        for q in &all {
            let ((near, _, _), (far, b, seen)) = (run(&p.near(), q), run(&p.far(), q));
            assert_eq!(near, far, "{before:?} {q:?}");
            // The PDF file.
            assert_eq!((b.end, b.skipped), (End::Partial, 1), "{:?}", b.list);
            let here = q.regex || before != Some("");
            assert_eq!(seen.fetched.load(Relaxed) > 0, here, "{before:?} {q:?}");
        }
        p.nothing_ran();
    }
    let never = AtomicBool::new(false);
    for n in NAMES {
        let below =
            |root: PathBuf| lines(&root.join(OsStr::from_bytes(n)), &q("É", true), 5, &never);
        let (near, far) = (below(p.near()).unwrap(), below(p.far()).unwrap());
        assert_eq!(near, far);
        assert_eq!((far.0.len(), far.0[0].number), (1, Some(2)));
    }
    let of = |name: &str| lines(&p.far().join(name), &q("needle", true), 5, &never).unwrap_err();
    assert!(of("zero").contains("no text") && of("old.pdf").contains("PDF"));
    assert!(of("gone").contains("not there") && of("a").contains("not there"));
}

#[test]
fn many_files_in_groups() {
    let p = Place::new("many");
    for i in 0..1500 {
        let long = "n".repeat(i % 230);
        let text = if i % 3 == 0 { "yes" } else { "no" };
        fs::write(p.near().join(format!("a/{i}-{long}")), text).unwrap();
    }
    let (far, r, _) = run(&p.far(), &q("yes", true));
    assert_eq!((far.len(), r.looked), (500, 1500 + 3 * 9 + 2));
    // Full, and stopped by nobody else.
    let never = AtomicBool::new(false);
    for q in [q("n", false), q("no", true)] {
        let start = Instant::now();
        let r = up_to(20, &p.far(), &q, &never, &Progress::default(), |_| true).unwrap();
        assert_eq!((r.end, r.hits), (End::Limited, 20));
        assert!(start.elapsed() < Duration::from_secs(2) && !never.load(Relaxed));
    }
    let mut n = 0;
    let all = |l: listing::Listing| {
        n = l.total();
        true
    };
    let r = everything(100_000, &p.far(), false, &never, &Progress::default(), all).unwrap();
    assert_eq!((r.end, n), (End::Complete, r.hits));
}

#[test]
fn says_what_it_could_not_search() {
    let p = Place::new("trouble");
    let set = |f: &str, mode| {
        fs::set_permissions(p.near().join(f), fs::Permissions::from_mode(mode)).unwrap();
    };
    if !rustix::process::getuid().is_root() {
        set("a", 0o000);
        set("-rf", 0o000);
        for before in [Some(""), None] {
            p.connect(before);
            let (_, r, _) = run(&p.far(), &q("e", false));
            assert_eq!((r.end, &r.list[0].0), (End::Partial, &p.far().join("a")));
            let (_, r, _) = run(&p.far(), &q("needle", true));
            // Also the PDF file.
            assert_eq!(r.skipped, 3, "{:?}", r.list);
            assert!(r.list.iter().any(|s| s.0 == p.far().join("-rf")));
        }
        set("a", 0o700);
        set("-rf", 0o600);
    }
    // Ended by the server before it was done.
    for (before, inside) in [("head -c 40; exit 255;", false), ("exit 255;", true)] {
        p.connect(Some(""));
        let first = run(&p.far(), &q("e", inside));
        assert!(!first.0.is_empty());
        p.connect(Some(before));
        // Not good enough, so it goes on without.
        assert_eq!(run(&p.far(), &q("e", inside)).0, first.0);
    }
    for gone in ["none", "empty"] {
        let r = find(
            &p.far().join(gone),
            &q("e", false),
            &AtomicBool::new(false),
            &Progress::default(),
            |_| true,
        );
        assert!(r.unwrap_err().starts_with("ssh://trouble"));
    }
    let system = remote::at(&p.name, Path::new("/proc/self"));
    let r = find(
        &system,
        &q("e", false),
        &AtomicBool::new(false),
        &Progress::default(),
        |_| true,
    );
    assert!(r.unwrap_err().contains("not searched"));
}

#[test]
fn a_hostile_find_and_a_slow_one() {
    let p = Place::new("hostile");
    // Answers the first question well, and then with paths that lead elsewhere.
    let bad = r"printf 'd 1 1.0 5 \0f 1 1.0 5 ../../ex\0f 1 1.0 5 /etc/e\0f 1 1.0 5 a//e\0f 1 1.0 5 good-e\0'; exit 0;";
    let marks = p.root.join("asked");
    let once = format!("if [ -e {0} ]; then {bad} fi; : > {0};", marks.display());
    p.connect(Some(&once));
    let (rows, r, _) = run(&p.far(), &q("e", false));
    assert_eq!(rows.keys().collect::<Vec<_>>(), [b"good-e"]);
    assert_eq!(r.end, End::Complete);
    // It did not read what it was told. This is more than fits into the pipe, so that shows.
    let much = Query {
        excluded: vec!["x".repeat(5000); 50],
        ..q("e", false)
    };
    let (rows, r, _) = run(&p.far(), &much);
    assert_eq!((rows.len(), r.end), (1, End::Complete));
    // Cut off in the middle of its answer: what is there stays, and it is said.
    fs::remove_file(&marks).unwrap();
    let cut = bad.replace("exit 0", "exit 255");
    let once = format!("if [ -e {0} ]; then {cut} fi; : > {0};", marks.display());
    p.connect(Some(&once));
    let (rows, r, _) = run(&p.far(), &q("e", false));
    assert_eq!((rows.len(), r.end, r.skipped), (1, End::Partial, 1));
    // Says nothing any more. Stopping does not wait for it, and ends it.
    fs::remove_file(&marks).unwrap();
    let once = format!(
        "if [ -e {0} ]; then exec sleep 47.5; fi; : > {0};",
        marks.display()
    );
    p.connect(Some(&once));
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            cancel.store(true, Relaxed);
        });
        let r = find(
            &p.far(),
            &q("e", false),
            &cancel,
            &Progress::default(),
            |_| true,
        );
        assert_eq!(r.unwrap().end, End::Stopped);
    });
    assert!(start.elapsed() < Duration::from_secs(2));
    let left = Command::new("pgrep")
        .args(["-f", "^sleep 47.5"])
        .output()
        .unwrap();
    assert!(left.stdout.is_empty());
}
