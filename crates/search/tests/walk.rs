//! The walk against real folders, with GNU find as the judge.
use search::{names, up_to, End, Query, Report};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, AtomicU64},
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
    let r = names(
        root,
        q,
        &AtomicBool::new(false),
        &AtomicU64::new(0),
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
    let (go, n) = (AtomicBool::new(false), AtomicU64::new(0));
    let q = note(true, &[]);
    let all = run(&t.0, &q).1.hits;
    let r = up_to(all, &t.0, &q, &go, &n, |_| true).unwrap();
    assert_eq!((r.end, r.hits), (End::Complete, all));
    let r = up_to(2, &t.0, &q, &go, &n, |_| true).unwrap();
    assert_eq!((r.end, r.hits), (End::Limited, 2));
    let r = names(&t.0, &q, &AtomicBool::new(true), &n, |_| true).unwrap();
    assert_eq!(r.end, End::Stopped);
    assert!(names(Path::new("/proc/self"), &q, &go, &n, |_| true).is_err());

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
