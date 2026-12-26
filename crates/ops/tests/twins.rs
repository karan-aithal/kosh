//! To the trash only with what has a copy at that very moment.
use ops::{run, Event, Kind, Ops, Queue, TrashCfg};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Mutex},
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn open(n: &str) -> (Tmp, Ops) {
    let p = std::env::temp_dir().join(format!("twins-{n}-{}", std::process::id()));
    fs::create_dir_all(p.join("d")).unwrap();
    let cfg = TrashCfg {
        home: p.join("trash"),
        uid: ops::my_uid(),
    };
    let ops = Ops::open(&p.join("j.db"), cfg).unwrap().0;
    (Tmp(p), ops)
}
/// (done, skipped, failed) and what was said.
fn go(ops: &mut Ops, dir: &Path, pairs: &[(&str, &str)]) -> ((i64, i64, i64), Vec<String>) {
    let q = Mutex::new(Queue::open(ops).unwrap());
    let pairs: Vec<_> = pairs
        .iter()
        .map(|p| (dir.join(p.0), dir.join(p.1)))
        .collect();
    q.lock().unwrap().add_copies(dir, &pairs).unwrap();
    let mut end = None;
    run(&q, ops, &AtomicBool::new(false), |e| {
        if let Event::JobEnd {
            kind,
            done,
            skipped,
            failed,
            notes,
            no_trash,
            ..
        } = e
        {
            assert!(kind == Kind::TrashCopy && no_trash.is_empty());
            end = Some(((done, skipped, failed), notes));
        }
    })
    .unwrap();
    end.unwrap()
}
fn see(dir: &Path) -> Vec<String> {
    let all = fs::read_dir(dir).unwrap();
    let mut all: Vec<_> = all
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    all.sort();
    all
}

#[test]
fn only_what_is_the_same_goes() {
    let (t, mut ops) = open("same");
    let d = t.0.join("d");
    let long = vec![5u8; 3 << 20];
    let mut other = long.clone();
    other[(3 << 20) - 1] = 6;
    fs::write(d.join("a"), &long).unwrap();
    fs::write(d.join("b"), &long).unwrap();
    fs::write(d.join("c\n1"), &long).unwrap();
    fs::write(d.join("end"), &other).unwrap();
    fs::write(d.join("short"), &long[1..]).unwrap();
    fs::hard_link(d.join("a"), d.join("a2")).unwrap();
    symlink("a", d.join("link")).unwrap();
    fs::create_dir(d.join("dir")).unwrap();
    let old = see(&d);
    // None of these may go, and all of them for a reason.
    let bad = [
        ("end", "a"),
        ("short", "a"),
        ("a2", "a"),
        ("link", "b"),
        ("dir", "a"),
        ("gone", "a"),
    ];
    let (n, notes) = go(&mut ops, &d, &bad);
    assert_eq!((n, notes.len()), ((0, 6, 0), 6), "{notes:?}");
    assert_eq!(see(&d), old);
    // The one that is to stay has to be there, and be a file itself.
    let (n, notes) = go(&mut ops, &d, &[("b", "gone"), ("c\n1", "link")]);
    assert_eq!(n, (0, 2, 0), "{notes:?}");
    assert!(
        notes.iter().all(|n| n.contains("the copy that stays")),
        "{notes:?}"
    );
    assert_eq!(see(&d), old);

    let (n, notes) = go(&mut ops, &d, &[("b", "a"), ("c\n1", "a")]);
    assert_eq!((n, notes.len()), ((2, 0, 0), 0), "{notes:?}");
    assert_eq!(see(&d), ["a", "a2", "dir", "end", "link", "short"]);
    let past = ops.history(1).unwrap().remove(0);
    assert_eq!((&*past.kind, past.items, past.can_undo), ("trash", 2, true));
    ops.undo().unwrap();
    assert_eq!(see(&d), old);
    assert_eq!(fs::read(d.join("b")).unwrap(), long);
}

#[test]
fn one_always_stays() {
    let (t, mut ops) = open("stays");
    let d = t.0.join("d");
    for n in ["a", "b"] {
        fs::write(d.join(n), "x").unwrap();
    }
    let mut q = Queue::open(&ops).unwrap();
    let (a, b) = (d.join("a"), d.join("b"));
    let round = [(a.clone(), b.clone()), (b.clone(), a.clone())];
    assert!(q.add_copies(&d, &round).is_err());
    // Also from two jobs, one after the other.
    drop(q);
    assert_eq!(go(&mut ops, &d, &[("a", "b")]).0, (1, 0, 0));
    assert_eq!(go(&mut ops, &d, &[("b", "a")]).0, (0, 1, 0));
    assert_eq!(see(&d), ["b"]);
}
