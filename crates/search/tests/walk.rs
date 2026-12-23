//! The walk against real folders, with GNU find as the judge.
use search::{find, lines, up_to, End, Progress, Query, Report};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
};

struct Tree(PathBuf);
impl Tree {
    fn new(name: &str) -> Tree {
        let t = std::env::temp_dir().join(format!("search-{name}-{}", std::process::id()));
        for d in ["a/b/c", "a/.git/x", ".hid/y", "node_modules/m"] {
            fs::create_dir_all(t.join(d)).unwrap();
            fs::write(t.join(d).join("note.txt"), "x").unwrap();
            fs::write(t.join(d).join("other"), "x").unwrap();
        }
        // A loop, and a way out of the tree: links are found but not entered.
        std::os::unix::fs::symlink("..", t.join("a/note-loop")).unwrap();
        std::os::unix::fs::symlink("/usr", t.join("note-usr")).unwrap();
        Tree(t)
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &Path, q: &Query) -> (BTreeSet<Vec<u8>>, Report) {
    let mut last = BTreeSet::new();
    let r = find(
        root,
        q,
        &AtomicBool::new(false),
        &Progress::default(),
        |mut l| {
            l.set_view(true, "");
            last = (0..l.len()).map(|i| l.name(i).to_vec()).collect();
            true
        },
    );
    (last, r.unwrap())
}

fn note(hidden: bool, excluded: &[&str]) -> Query {
    Query {
        text: "note".into(),
        hidden,
        excluded: excluded.iter().map(|s| s.to_string()).collect(),
        ..Query::default()
    }
}

#[test]
fn finds_what_find_finds() {
    let t = Tree::new("same");
    let judge = Command::new("find")
        .args([t.0.to_str().unwrap(), "-mindepth", "1", "-iname", "*note*"])
        .args(["-printf", "%P\\0"])
        .output()
        .unwrap();
    let judge = judge.stdout.split(|b| *b == 0).filter(|n| !n.is_empty());
    let (found, r) = run(&t.0, &note(true, &[]));
    assert_eq!(found, judge.map(<[u8]>::to_vec).collect());
    assert_eq!((r.end, r.hits), (End::Complete, found.len()));
}

#[test]
fn leaves_out_what_it_should_and_says_so() {
    let t = Tree::new("less");
    let (found, r) = run(&t.0, &note(false, &["node_modules"]));
    let want = ["a/b/c/note.txt", "a/note-loop", "note-usr"];
    assert_eq!(found, want.map(|s| s.as_bytes().to_vec()).into());
    assert_eq!((r.end, r.hidden), (End::Complete, 2));
    let here = Query {
        subfolders: false,
        ..note(false, &[])
    };
    assert_eq!(run(&t.0, &here).0.len(), 1);
}

#[test]
fn stops_when_full_cancelled_or_not_allowed() {
    let t = Tree::new("stop");
    let (go, n) = (AtomicBool::new(false), Progress::default());
    let q = note(true, &[]);
    let all = run(&t.0, &q).1.hits;
    let r = up_to(all, &t.0, &q, &go, &n, |_| true).unwrap();
    assert_eq!((r.end, r.hits), (End::Complete, all));
    let r = up_to(2, &t.0, &q, &go, &n, |_| true).unwrap();
    assert_eq!((r.end, r.hits), (End::Limited, 2));
    let r = find(&t.0, &q, &AtomicBool::new(true), &n, |_| true).unwrap();
    assert_eq!(r.end, End::Stopped);
    assert!(find(Path::new("/proc/self"), &q, &go, &n, |_| true).is_err());

    use std::os::unix::fs::PermissionsExt;
    let shut = t.0.join("a/b");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
    let r = run(&t.0, &q).1;
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
    // Root may open everything.
    if !rustix::process::getuid().is_root() {
        assert_eq!((r.end, r.skipped, &r.list[0].0), (End::Partial, 1, &shut));
    }
}

#[test]
fn looks_inside_files() {
    let t = Tree::new("inside");
    let put = |name: &str, text: &[u8]| fs::write(t.0.join(name), text).unwrap();
    put("a/one", b"first\nThe Needle, needle\n\nneedles\n");
    put("a/two", b"nothing");
    put("a/caf\u{e9}", "un \u{c9}t\u{e9}\n".as_bytes());
    put("picture", b"\x89PNG\0\0needle");
    let wide = "needle\n".encode_utf16().flat_map(u16::to_le_bytes);
    put(
        "wide",
        &[&b"\xff\xfe"[..], &wide.collect::<Vec<_>>()].concat(),
    );
    fs::File::create(t.0.join("huge"))
        .unwrap()
        .set_len(300 << 20)
        .unwrap();
    // Reading from this one would wait for ever.
    let pipe = t.0.join("pipe");
    assert!(Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    let q = |text: &str| Query {
        inside: true,
        ..Query {
            text: text.into(),
            ..note(false, &[])
        }
    };
    let set = |all: &[&str]| all.iter().map(|s| s.as_bytes().to_vec()).collect();
    let (found, r) = run(&t.0, &q("needle"));
    assert_eq!(found, set(&["a/one", "wide"]));
    assert_eq!((r.end, r.not_text, r.skipped), (End::Partial, 1, 1));
    assert_eq!(r.list[0].0, t.0.join("huge"));
    assert_eq!(run(&t.0, &q("\u{e9}T\u{c9}")).0, set(&["a/caf\u{e9}"]));
    let exact = Query {
        case: true,
        regex: true,
        ..q("Need.e,")
    };
    assert_eq!(run(&t.0, &exact).0, set(&["a/one"]));

    let go = AtomicBool::new(false);
    let (all, more) = lines(&t.0.join("a/one"), &q("needle"), 9, &go).unwrap();
    let got: Vec<_> = all.iter().map(|l| (l.number, l.marks.len())).collect();
    assert_eq!((got, more), (vec![(Some(2), 2), (Some(4), 1)], false));
    assert!(lines(&t.0.join("a/one"), &q("needle"), 1, &go).unwrap().1);
    assert!(lines(&t.0.join("picture"), &q("needle"), 9, &go).is_err());
    assert!(lines(&pipe, &q("needle"), 9, &go).is_err());
    let bad = Query {
        regex: true,
        ..q("(")
    };
    let e = find(&t.0, &bad, &go, &Progress::default(), |_| true).unwrap_err();
    assert!(e.starts_with("This regular expression is not valid"), "{e}");
}

#[test]
fn kind_ending_size_and_date_limit_the_hits() {
    let t = Tree::new("limits");
    let put = |name: &str, len: usize, days: u64| {
        let f = fs::File::create(t.0.join(name)).unwrap();
        f.set_len(len as u64).unwrap();
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86400);
        f.set_modified(then).unwrap();
    };
    put("a/new.PDF", 5_000_000, 1);
    put("a/old.pdf", 100, 40);
    put("film.mkv", 2_000_000, 40);
    fs::create_dir(t.0.join("dir.pdf")).unwrap();
    let q = || Query {
        excluded: vec![],
        ..Query::default()
    };
    let is = |set: &dyn Fn(&mut Query), want: &[&str]| {
        let mut q = q();
        set(&mut q);
        let want = want.iter().map(|s| s.as_bytes().to_vec()).collect();
        assert_eq!(run(&t.0, &q).0, want, "{q:?}");
    };
    let (new, old, film) = ("a/new.PDF", "a/old.pdf", "film.mkv");
    is(&|_| {}, &[]); // nothing asked for
    is(&|q| q.endings = "pdf".into(), &[new, old]);
    is(&|q| q.kind = "Video".into(), &[film]);
    is(
        &|q| q.kind = "Folder".into(),
        &[
            "a",
            "a/b",
            "a/b/c",
            "dir.pdf",
            "node_modules",
            "node_modules/m",
        ],
    );
    is(&|q| q.least = "1 MB".into(), &[new, film]);
    is(&|q| q.until = "30 days".into(), &[old, film]);
    is(
        &|q| (q.least, q.most) = ("1 MB".into(), "2 MB".into()),
        &[film],
    );
    is(
        &|q| (q.since, q.endings) = ("2 days".into(), "pdf mkv".into()),
        &[new],
    );
    is(
        &|q| (q.text, q.endings) = ("o".into(), "pdf".into()),
        &[old],
    );
    // The other files are not even read.
    let mut x = q();
    (x.text, x.inside, x.endings, x.most) = ("x".into(), true, "txt".into(), "1 b".into());
    let (found, r) = run(&t.0, &x);
    assert_eq!((found.len(), r.looked, r.not_text), (2, 2, 0));
    x.since = "soon".into();
    let go = AtomicBool::new(false);
    assert!(find(&t.0, &x, &go, &Progress::default(), |_| true).is_err());
}
