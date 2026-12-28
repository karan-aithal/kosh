//! Folders inside folders without end: an archive or a drive of a stranger can hold them. The
//! program may refuse, but it must not crash, and nothing may be half gone without a word.
use ops::{Ops, Policy, TrashCfg};
use rustix::fs::{mkdirat, open, openat, Mode, OFlags};
use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
use search::{copies, find, usage, Ask, Counted, Going, Progress, Query};
use std::{fs, path::Path, sync::atomic::AtomicBool};

static NO: AtomicBool = AtomicBool::new(false);

fn dig(top: &Path, depth: usize) {
    fs::create_dir_all(top).unwrap();
    let how = OFlags::RDONLY | OFlags::DIRECTORY;
    let mut at = open(top, how, Mode::empty()).unwrap();
    for _ in 0..depth {
        mkdirat(&at, "d", Mode::RWXU).unwrap();
        at = openat(&at, "d", how, Mode::empty()).unwrap();
    }
}

#[test]
fn a_very_deep_folder_does_not_end_the_program() {
    // As the program does at its start.
    let now = getrlimit(Resource::Nofile);
    let current = Some(1024);
    setrlimit(Resource::Nofile, Rlimit { current, ..now }).unwrap();
    let depth = 20_000;
    let root = std::env::temp_dir().join(format!("deep-{}", std::process::id()));
    fs::create_dir_all(root.join("dst")).unwrap();
    let cfg = TrashCfg {
        home: root.join("trash"),
        uid: rustix::process::getuid().as_raw(),
    };
    let (mut ops, _) = Ops::open(&root.join("j.db"), cfg).unwrap();
    let top = root.join("top");
    dig(&top, depth);
    // Looking may give up on what is too deep, and has to say so.
    let all = Query {
        regex: true,
        ..Query::default()
    };
    let r = find(&top, &all, &NO, &Progress::default(), |_| true).unwrap();
    assert!(r.hits > 100 && r.skipped > 0, "{} {}", r.hits, r.skipped);
    assert!(usage(&top, &NO, &Counted::default()).unwrap().partial());
    let ask = Ask {
        root: top.clone(),
        hidden: false,
        least: 0,
        trash: root.join("trash"),
    };
    copies(&ask, &NO, &Going::default()).unwrap();

    let e = ops.copy(&top, &root.join("dst"), Policy::Merge, &NO);
    assert!(ops::why(&e.unwrap_err()).contains("nested too deeply"));
    assert_eq!(fs::read_dir(root.join("dst")).unwrap().count(), 0);
    let gone = ops.trash(&top).unwrap();
    assert!(!top.exists() && gone.join("d/d/d").is_dir());
    assert!(ops.purge(&gone).is_err());
    let _ = std::process::Command::new("rm")
        .arg("-rf")
        .arg(&root)
        .status();
}
