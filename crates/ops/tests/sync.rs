//! One-way sync: what the preview says is what happens, undo brings everything back, and what
//! changed after the preview is left alone.
use ops::{run, Event, Kind, Ops, Queue, SyncItem, TrashCfg};
use search::{compare, Compare, Compared, Going, How, Plan, Step};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{atomic::AtomicBool, Mutex},
    time::{Duration, SystemTime},
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Tmp {
    fn new(n: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("sync-{n}-{}", std::process::id()));
        for d in ["l", "r"] {
            fs::create_dir_all(p.join(d)).unwrap();
        }
        Tmp(p)
    }
    fn l(&self) -> PathBuf {
        self.0.join("l")
    }
    fn r(&self) -> PathBuf {
        self.0.join("r")
    }
    /// On both sides, so that little of it goes.
    fn many(&self) {
        for i in 0..20 {
            for d in [self.l(), self.r()] {
                put(&d.join(format!("many{i}")), "same", 0);
            }
        }
    }
}
fn open(work: &Path) -> (Ops, Vec<String>) {
    let cfg = TrashCfg {
        home: work.join("trash"),
        uid: ops::my_uid(),
    };
    Ops::open(&work.join("j.db"), cfg).unwrap()
}
fn put(p: &Path, text: &str, time: u64) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + time);
    let f = fs::File::options().write(true).open(p).unwrap();
    f.set_modified(time).unwrap();
}
/// Everything below a folder: what it is, what is in it, and when a file was changed.
fn see(root: &Path) -> BTreeMap<PathBuf, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, String>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let m = p.symlink_metadata().unwrap();
            let what = if m.is_symlink() {
                format!("link {:?}", fs::read_link(&p).unwrap())
            } else if m.is_dir() {
                walk(root, &p, out);
                "folder".into()
            } else {
                let text = String::from_utf8(fs::read(&p).unwrap()).unwrap();
                format!("{} {text}", m.mtime())
            };
            out.insert(p.strip_prefix(root).unwrap().into(), what);
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}
fn look(t: &Tmp, contents: bool) -> Compared {
    let (stop, going) = (AtomicBool::new(false), Going::default());
    compare(&t.l(), &t.r(), contents, &stop, &going).unwrap()
}
const LIKE_LEFT: How = How {
    to: 1,
    mirror: true,
    newer: true,
    own: &[],
};
/// As the window does it.
fn list(c: &Compared, p: &Plan, to: usize) -> Vec<SyncItem> {
    let one = |(i, step): &(u32, Step)| {
        let e = &c.entries[*i as usize];
        let sides = [&e.left, &e.right].map(|s| s.as_ref().map(|s| s.sign()));
        let [from, to] = [sides[1 - to].clone(), sides[to].clone()];
        assert_eq!(*step == Step::Remove, from.is_none());
        let path = e.path.clone();
        SyncItem { path, from, to }
    };
    p.steps.iter().map(one).collect()
}
fn add(ops: &Ops, c: &Compared, p: &Plan, to: usize) -> Mutex<Queue> {
    let mut q = Queue::open(ops).unwrap();
    q.add_sync(&c.roots[1 - to], &c.roots[to], &list(c, p, to))
        .unwrap();
    Mutex::new(q)
}
/// (done, skipped, failed) and what was said.
fn go(ops: &mut Ops, q: &Mutex<Queue>) -> ((i64, i64, i64), Vec<String>) {
    let mut end = ((0, 0, 0), vec![]);
    run(q, ops, &AtomicBool::new(false), |e| {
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
            assert!(kind == Kind::Sync && no_trash.is_empty());
            end = ((done, skipped, failed), notes);
        }
    })
    .unwrap();
    end
}

/// Two trees that are alike in part, different every round.
fn grow(t: &Tmp, any: &mut impl FnMut(usize) -> usize) {
    let mut dirs = vec![PathBuf::new()];
    for i in 0..60 {
        let path = dirs[any(dirs.len())].join(format!("n{i}"));
        let (how, folder) = (any(12), any(5) == 0);
        for (i, root) in [t.l(), t.r()].iter().enumerate() {
            let p = root.join(&path);
            // 0 and 1: on one side only.
            if how == i || !p.parent().unwrap().is_dir() {
                continue;
            }
            match (folder, i == 1, how) {
                (true, false, 2) | (true, true, 3) => put(&p, "file for folder", 0),
                (true, ..) => fs::create_dir(&p).unwrap(),
                (_, second, 4) => symlink(if second { "/a" } else { "/b" }, &p).unwrap(),
                (_, second, 5) => put(&p, "same size", u64::from(second)),
                (_, second, 6) => put(&p, if second { "one" } else { "two" }, 0),
                (_, second, 7) => put(&p, "longer"[..if second { 6 } else { 3 }].into(), 0),
                (_, second, 8) => put(&p, "older", u64::from(!second)),
                _ => put(&p, "same", 0),
            }
        }
        if folder {
            dirs.push(path);
        }
    }
}

#[test]
fn the_preview_is_what_happens_and_undo_brings_it_back() {
    let mut seed = 3u64;
    let mut any = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let (mut stopped, mut steps, mut refused) = (0, 0, 0);
    for round in 0..60 {
        let t = Tmp::new(&format!("random{round}"));
        grow(&t, &mut any);
        let (l, r) = (see(&t.l()), see(&t.r()));
        let how = How {
            mirror: any(2) == 0,
            newer: any(2) == 0,
            ..LIKE_LEFT
        };
        let c = look(&t, true);
        assert!(!c.partial());
        assert_eq!(c.items, [l.len() as u64, r.len() as u64]);
        let mut p = c.plan(&how);
        // Here it may be more than a third.
        stopped += usize::from(p.stop.take().is_some());
        steps += p.steps.len();

        // What the list says, done by hand.
        let mut want = r.clone();
        let mut gone = 0;
        for (i, step) in &p.steps {
            let path = &c.entries[*i as usize].path;
            let below = |m: &BTreeMap<PathBuf, String>| -> Vec<_> {
                let all = m.iter().filter(|e| e.0.starts_with(path));
                all.map(|(a, b)| (a.clone(), b.clone())).collect()
            };
            let old = below(&want);
            if *step == Step::Remove || want.get(path).is_some_and(|w| w == "folder") {
                gone += old.len() as u64;
            }
            old.iter().for_each(|(p, _)| drop(want.remove(p)));
            want.extend(below(&l));
        }
        assert_eq!(p.gone, gone);

        let (mut ops, _) = open(&t.0);
        let q = add(&ops, &c, &p, 1);
        let (n, notes) = go(&mut ops, &q);
        assert_eq!(n, (p.steps.len() as i64, 0, 0), "{notes:?}");
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(see(&t.r()), want);
        assert_eq!(see(&t.l()), l, "the side it comes from never changes");
        if how.mirror && how.newer {
            // Times of files with equal contents were left alone, and nothing else.
            let after = look(&t, true);
            assert!(after.entries.iter().all(|e| e.state == Compare::Same));
        } else {
            refused += p.newer + p.extra;
        }
        if !p.steps.is_empty() {
            let past = ops.history(1).unwrap().remove(0);
            assert_eq!(past.items, p.steps.len() as i64);
            ops.undo().unwrap();
            assert_eq!(see(&t.r()), r);
            ops.redo().unwrap();
            assert_eq!(see(&t.r()), want);
        }
    }
    assert!(
        steps > 500 && stopped > 5 && refused > 20,
        "{steps} {stopped} {refused}"
    );
}

#[test]
fn the_plan_leaves_alone_what_it_should() {
    let t = Tmp::new("plan");
    t.many();
    put(&t.l().join("new"), "new", 0);
    put(&t.l().join("old here"), "a", 0);
    put(&t.r().join("old here"), "b", 9);
    put(&t.r().join("extra"), "x", 0);
    put(&t.l().join("was folder"), "file", 0);
    put(&t.r().join("was folder/in"), "x", 0);
    let plan = |how: How| {
        let c = look(&t, false);
        let p = c.plan(&how);
        let name = |s: &(u32, Step)| {
            (
                c.entries[s.0 as usize].path.to_str().unwrap().to_owned(),
                s.1,
            )
        };
        (p.steps.iter().map(name).collect::<Vec<_>>(), p)
    };
    let s = |n: &str, s| (n.to_owned(), s);
    let (steps, p) = plan(How {
        mirror: false,
        newer: false,
        ..LIKE_LEFT
    });
    assert_eq!(steps, [s("new", Step::Copy)]);
    assert_eq!((p.newer, p.extra, p.gone, p.size), (1, 2, 0, 3));
    assert!(p.stop.is_none());
    let (steps, p) = plan(LIKE_LEFT);
    let all = [
        s("new", Step::Copy),
        s("old here", Step::Replace),
        s("was folder", Step::Replace),
        s("extra", Step::Remove),
    ];
    assert_eq!(steps, all);
    assert_eq!((p.gone, p.stop), (3, None));
    // The other way round.
    let (steps, _) = plan(How { to: 0, ..LIKE_LEFT });
    assert!(steps.contains(&s("extra", Step::Copy)) && steps.contains(&s("new", Step::Remove)));
    // What belongs to this program.
    let own = [t.r().canonicalize().unwrap().join("was folder/in")];
    let (steps, p) = plan(How {
        own: &own,
        ..LIKE_LEFT
    });
    assert!(steps.iter().all(|s| s.0 != "was folder") && p.own == 1);
    let own = [t.0.canonicalize().unwrap()];
    assert!(plan(How {
        own: &own,
        ..LIKE_LEFT
    })
    .1
    .stop
    .is_some());
    // An empty folder, as when a drive is not there.
    fs::remove_dir_all(t.l()).unwrap();
    fs::create_dir(t.l()).unwrap();
    assert!(plan(LIKE_LEFT).1.stop.unwrap().contains("percent"));
    let c = Compared {
        stopped: true,
        ..look(&t, false)
    };
    assert!(c.plan(&LIKE_LEFT).stop.unwrap().contains("Not everything"));
}

#[test]
fn what_changed_after_the_preview_stays() {
    let t = Tmp::new("changed");
    t.many();
    let (l, r) = (t.l(), t.r());
    for n in ["a", "b", "c", "d/in", "good"] {
        put(&l.join(n), "left", 5);
        put(&r.join(n), "right", 0);
    }
    put(&l.join("new"), "left", 0);
    put(&l.join("deep/new"), "left", 0);
    put(&l.join("deep/x"), "same", 0);
    put(&r.join("deep/x"), "same", 0);
    put(&r.join("extra"), "right", 0);
    let c = look(&t, false);
    let p = c.plan(&LIKE_LEFT);
    assert!(p.stop.is_none());
    let (mut ops, _) = open(&t.0);
    let q = add(&ops, &c, &p, 1);
    // Meanwhile: one written to there, one here, one gone here, new ones there, and a folder
    // that leads elsewhere now.
    put(&r.join("a"), "right!", 0);
    put(&l.join("b"), "left!", 5);
    fs::remove_file(l.join("c")).unwrap();
    put(&r.join("new"), "mine", 0);
    let away = t.0.join("away");
    fs::rename(r.join("deep"), &away).unwrap();
    symlink(&away, r.join("deep")).unwrap();
    let before = see(&r);
    let (n, notes) = go(&mut ops, &q);
    // Only "good" and "d/in" are as they were. And as not all went well, nothing is removed.
    assert_eq!(n, (2, 6, 0), "{notes:?}");
    assert_eq!(notes.len(), 6, "{notes:?}");
    assert!(
        notes[5].contains("1 item(s) that should go stayed"),
        "{notes:?}"
    );
    let mut want = before;
    for n in ["good", "d/in"] {
        want.insert(n.into(), see(&l)[Path::new(n)].clone());
    }
    assert_eq!(see(&r), want);
    assert!(!away.join("new").exists());

    // Another folder in the place of the one that was looked at.
    let c = look(&t, false);
    let p = c.plan(&LIKE_LEFT);
    let q = add(&ops, &c, &p, 1);
    fs::rename(&r, t.0.join("real")).unwrap();
    fs::create_dir(&r).unwrap();
    let (n, notes) = go(&mut ops, &q);
    assert_eq!((n.0, see(&r).len()), (0, 0), "{notes:?}");
}

#[test]
fn only_what_is_below_the_folders() {
    let t = Tmp::new("below");
    let (ops, _) = open(&t.0);
    let mut q = Queue::open(&ops).unwrap();
    for bad in ["../x", "/etc/x", "", ".", "a/../../x"] {
        let item = SyncItem {
            path: bad.into(),
            from: None,
            to: Some("f0:0:0".into()),
        };
        assert!(q.add_sync(&t.l(), &t.r(), &[item]).is_err(), "{bad}");
    }
    let go = |from: Option<&str>| SyncItem {
        path: "a".into(),
        from: from.map(Into::into),
        to: None,
    };
    assert!(q
        .add_sync(&t.l(), &t.r(), &[go(None), go(Some("f"))])
        .is_err());
}

/// Not a test of its own: runs a sync until it is killed.
#[test]
fn worker() {
    let Some(work) = std::env::var_os("SYNC_WORK").map(PathBuf::from) else {
        return;
    };
    let (mut ops, _) = open(&work);
    let q = Mutex::new(Queue::open(&ops).unwrap());
    q.lock().unwrap().resume().unwrap();
    run(&q, &mut ops, &AtomicBool::new(false), |_| {}).unwrap();
}

#[test]
fn killed_again_and_again_it_still_ends_right() {
    let mut mid = 0;
    for round in 0..30u64 {
        let t = Tmp::new(&format!("kill{round}"));
        let (l, r) = (t.l(), t.r());
        for i in 0..150 {
            let n = format!("d{}/f{i}", i % 7);
            match i % 5 {
                0 => put(&l.join(n), "left", 0),
                1 => put(&r.join(n), "right", 0),
                2 => {
                    put(&l.join(&n), "left", 0);
                    put(&r.join(n), "right", 0);
                }
                _ => {
                    put(&l.join(&n), "same", 0);
                    put(&r.join(n), "same", 0);
                }
            }
        }
        let (want, old) = (see(&l), see(&r));
        {
            let (ops, _) = open(&t.0);
            let c = look(&t, false);
            let p = c.plan(&LIKE_LEFT);
            assert_eq!((p.steps.len(), &p.stop), (90, &None));
            add(&ops, &c, &p, 1);
        }
        let count = || {
            let (ops, _) = open(&t.0);
            Queue::open(&ops).unwrap().status().unwrap()
        };
        let mut kills = 0;
        for kill in 0..200u64 {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["worker", "--exact"])
                .env("SYNC_WORK", &t.0)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_millis(3 + (round * 31 + kill * 17) % 23));
            child.kill().unwrap();
            child.wait().unwrap();
            let s = count();
            assert_eq!(s.failed, 0);
            if s.unfinished == 0 {
                break;
            }
            kills += 1;
        }
        assert_eq!(count().unfinished, 0);
        assert_eq!(see(&r), want, "round {round}");
        assert_eq!(see(&l), want);
        // Nothing is lost: what was there is in the trash, once.
        let kept = see(&t.0.join("trash/files"));
        let right = |m: &BTreeMap<_, String>| m.values().filter(|w| w.ends_with("right")).count();
        assert_eq!(right(&kept), right(&old));
        let (mut ops, _) = open(&t.0);
        // What was cut off right before its line in the journal is not undone, but its old
        // version is still in the trash.
        let _ = ops.undo();
        let now = see(&r);
        let same = old.iter().filter(|o| now.get(o.0) == Some(o.1)).count();
        let cut = old.len() - same;
        assert!(cut <= kills, "{cut} not undone after {kills} kills");
        let trash = see(&t.0.join("trash/files"));
        assert_eq!(right(&now) + right(&trash), right(&old));
        mid += kills;
    }
    assert!(mid > 10, "only {mid} were cut off in the middle");
}
