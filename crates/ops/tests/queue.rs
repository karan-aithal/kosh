//! The queue: undo as one, retry, cancel, restart, two windows, and being killed.
use ops::{run, Event, Kind, Ops, Policy, Queue, Status, TrashCfg};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("queue-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    for s in ["src", "dst"] {
        fs::create_dir_all(d.join(s)).unwrap();
    }
    d
}
fn open(d: &Path) -> (Ops, Mutex<Queue>, Vec<String>) {
    let cfg = TrashCfg {
        home: d.join("trash"),
        uid: 1,
    };
    let (ops, notes) = Ops::open(&d.join("j.db"), cfg).unwrap();
    let q = Queue::open(&ops).unwrap();
    (ops, Mutex::new(q), notes)
}
fn go(q: &Mutex<Queue>, ops: &mut Ops) -> Vec<Event> {
    let mut v = Vec::new();
    run(q, ops, &AtomicBool::new(false), |e| v.push(e)).unwrap();
    v
}
fn add(q: &Mutex<Queue>, k: Kind, dst: &Path, items: &[(PathBuf, Policy)]) {
    q.lock().unwrap().add(k, dst, items).unwrap();
}
/// How many files are below `d` while a copy is moving them about.
fn count_now(d: &Path) -> usize {
    let entries = fs::read_dir(d).into_iter().flatten().flatten();
    entries
        .map(|e| match e.path() {
            p if p.is_dir() => count_now(&p),
            _ => 1,
        })
        .sum()
}
/// Every file below `d` with its contents.
fn tree(d: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(d: &Path, base: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.insert(p.strip_prefix(base).unwrap().into(), fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(d, d, &mut out);
    out
}

#[test]
fn a_job_undoes_as_one_and_failures_can_be_retried() {
    let d = dir("undo");
    let (mut ops, q, _) = open(&d);
    let src = |n: &str| d.join("src").join(n);
    for n in ["a", "b", "d"] {
        fs::write(src(n), n).unwrap();
    }
    let items = ["a", "b", "late"].map(|n| (src(n), Policy::Skip));
    add(&q, Kind::Move, &d.join("dst"), &items);
    let ev = go(&q, &mut ops);
    assert!(
        matches!(
            ev.last(),
            Some(Event::JobEnd {
                done: 2,
                failed: 1,
                ..
            })
        ),
        "{ev:?}"
    );
    assert_eq!(q.lock().unwrap().status().unwrap().failed, 1);
    fs::write(src("late"), "late").unwrap();
    q.lock().unwrap().retry().unwrap();
    go(&q, &mut ops);
    assert_eq!(q.lock().unwrap().status().unwrap(), Status::default());
    assert_eq!(tree(&d.join("dst")).len(), 3);
    // One undo for the whole job, from a second handle; a later action is separate.
    ops.sibling().unwrap().trash(&src("d")).unwrap();
    ops.undo().unwrap();
    assert!(src("d").exists() && !src("a").exists());
    ops.undo().unwrap();
    assert_eq!(tree(&d.join("src")).len(), 4);
    drop((ops, q));
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn cancelled_folder_copy_leaves_nothing_and_pause_holds() {
    let d = dir("cancel");
    let (mut ops, q, _) = open(&d);
    fs::create_dir(d.join("src/big")).unwrap();
    for i in 0..300 {
        fs::write(d.join(format!("src/big/{i}")), vec![7u8; 20_000]).unwrap();
    }
    let items = [(d.join("src/big"), Policy::Skip)];
    let (stop, pause) = (AtomicBool::new(false), ops.pause_flag());
    add(&q, Kind::Copy, &d.join("dst"), &items);
    let mut ended = None;
    std::thread::scope(|s| {
        s.spawn(|| {
            run(&q, &mut ops, &stop, |e| {
                if let Event::JobEnd { cancelled, .. } = e {
                    ended = Some(cancelled);
                }
            })
            .unwrap()
        });
        // Wait until files are really being written, then pause.
        while count_now(&d.join("dst")) < 3 {
            std::thread::yield_now();
        }
        pause.store(true, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(200));
        let held = tree(&d.join("dst")).len();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(tree(&d.join("dst")).len(), held);
        assert!(held < 300 && !d.join("dst/big").exists());
        stop.store(true, Ordering::Relaxed);
    });
    assert_eq!(ended, Some(true));
    assert_eq!(fs::read_dir(d.join("dst")).unwrap().count(), 0);
    pause.store(false, Ordering::Relaxed);
    add(&q, Kind::Copy, &d.join("dst"), &items);
    go(&q, &mut ops);
    assert_eq!(tree(&d.join("dst")), tree(&d.join("src")));
    drop((ops, q));
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn merge_does_not_duplicate_identical_files() {
    let d = dir("merge");
    let (mut ops, q, _) = open(&d);
    for (p, c) in [
        ("src/f/same", "xx"),
        ("src/f/other", "new"),
        ("src/f/sub/x", "x"),
        ("dst/f/same", "xx"),
        ("dst/f/other", "old"),
    ] {
        fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
        fs::write(d.join(p), c).unwrap();
    }
    add(
        &q,
        Kind::Move,
        &d.join("dst"),
        &[(d.join("src/f"), Policy::Merge)],
    );
    go(&q, &mut ops);
    let names: Vec<_> = tree(&d.join("dst")).into_keys().collect();
    assert_eq!(
        names,
        ["f/other", "f/other (copy)", "f/same", "f/sub/x"].map(PathBuf::from)
    );
    assert!(!d.join("src/f").exists());
    drop((ops, q));
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_second_window_repairs_nothing_and_left_over_work_waits() {
    let d = dir("two");
    let (mut first, q, _) = open(&d);
    fs::write(d.join("src/a"), "a").unwrap();
    add(
        &q,
        Kind::Copy,
        &d.join("dst"),
        &[(d.join("src/a"), Policy::Skip)],
    );
    // Same process here, but the lock belongs to the open file, so it counts as another.
    let (second, q2, _) = open(&d);
    assert_eq!(q2.lock().unwrap().status().unwrap().unfinished, 0);
    drop((second, q2));
    go(&q, &mut first);
    assert!(d.join("dst/a").exists());

    add(
        &q,
        Kind::Copy,
        &d.join("dst"),
        &[(d.join("src/a"), Policy::KeepBoth)],
    );
    drop((first, q)); // the app ends before it ran
    let (mut ops, q, _) = open(&d);
    assert_eq!(q.lock().unwrap().status().unwrap().unfinished, 1);
    assert!(go(&q, &mut ops).is_empty(), "must wait for the user");
    q.lock().unwrap().resume().unwrap();
    go(&q, &mut ops);
    assert!(d.join("dst/a (copy)").exists());
    drop((ops, q));
    fs::remove_dir_all(d).unwrap();
}

/// The child: takes up whatever the queue holds.
#[test]
fn queue_worker() {
    let Some(d) = std::env::var_os("QUEUE_WORK").map(PathBuf::from) else {
        return;
    };
    let (mut ops, q, _) = open(&d);
    q.lock().unwrap().resume().unwrap();
    go(&q, &mut ops);
}

#[test]
fn killed_over_and_over_the_queue_still_finishes_exactly() {
    if std::env::var_os("QUEUE_WORK").is_some() {
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let child = |d: &Path| {
        Command::new(&exe)
            .args(["--exact", "queue_worker", "--test-threads=1"])
            .env("QUEUE_WORK", d)
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    };
    let setup = |d: &Path| {
        fs::create_dir(d.join("moved")).unwrap();
        fs::create_dir(d.join("m")).unwrap();
        for k in ["src", "m"] {
            for i in 0..12 {
                let sub = d.join(k).join(format!("dir{i}/in"));
                fs::create_dir_all(&sub).unwrap();
                for j in 0..8 {
                    fs::write(sub.join(format!("{j}")), vec![(i * j) as u8; 3000 * j]).unwrap();
                }
                let len = if i % 3 == 0 { 3 << 20 } else { 500 };
                fs::write(d.join(k).join(format!("file{i}")), vec![i as u8; len]).unwrap();
            }
        }
        let list = |k: &str| -> Vec<(PathBuf, Policy)> {
            fs::read_dir(d.join(k))
                .unwrap()
                .map(|e| (e.unwrap().path(), Policy::Skip))
                .collect()
        };
        let (_ops, q, _) = open(d);
        add(&q, Kind::Copy, &d.join("dst"), &list("src"));
        add(&q, Kind::Move, &d.join("moved"), &list("m"));
        (tree(&d.join("src")), tree(&d.join("m")))
    };
    let d = dir("kill-time");
    setup(&d);
    let t = Instant::now();
    assert!(child(&d).wait().unwrap().success());
    let full = t.elapsed();
    fs::remove_dir_all(d).unwrap();

    let (mut kills, mut mid) = (0, 0);
    for round in 0..12u32 {
        let d = dir("kill");
        let (src, m) = setup(&d);
        for k in 0..4u32 {
            let mut c = child(&d);
            let part = f64::from((round * 37 + k * 23) % 100) / 100.0;
            std::thread::sleep(full.mul_f64(0.05 + 0.4 * part));
            c.kill().unwrap();
            c.wait().unwrap();
            kills += 1;
            // No top-level folder may ever be visible half full.
            for i in 0..12 {
                let p = d.join(format!("dst/dir{i}"));
                assert!(!p.exists() || tree(&p).len() == 8, "half a folder");
            }
            let (_o, _q, notes) = open(&d);
            mid += notes.len();
        }
        assert!(child(&d).wait().unwrap().success());
        assert_eq!(tree(&d.join("src")), src, "copy changed its source");
        assert_eq!(tree(&d.join("dst")), src, "round {round}");
        assert_eq!(tree(&d.join("moved")), m, "round {round}");
        assert_eq!(tree(&d.join("m")).len(), 0, "round {round}");
        let (ops, q, _) = open(&d);
        assert_eq!(q.lock().unwrap().status().unwrap(), Status::default());
        drop((ops, q));
        fs::remove_dir_all(d).unwrap();
    }
    eprintln!("{kills} kills ({full:?} full run), {mid} mid-operation");
    assert!(mid >= 10, "weak test: {mid} of {kills} kills mid-operation");
}
