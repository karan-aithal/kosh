//! Sorting through the shared journal, with undo, and killed at random points.
use ops::{Ops, Policy, Tidied, TrashCfg};
use organizer::{Category, Drive, Fate, Item, Move};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicUsize},
        Mutex,
    },
    time::Duration,
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Tmp {
    fn new(n: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("tidy-{n}-{}", std::process::id()));
        fs::create_dir_all(p.join("d/in")).unwrap();
        Tmp(p)
    }
    fn put(&self, name: &str, what: &str) {
        fs::write(self.0.join("d").join(name), what).unwrap();
    }
    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.0.join("d").join(name)).ok()
    }
    fn go(&self, ops: &mut Ops, groups: &[Vec<Move>]) -> Tidied {
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let r = ops.tidy("", &self.0.join("d"), groups, &stop, &done);
        r.unwrap()
    }
    fn moves(&self, groups: &[&str], to: &str) -> Vec<Vec<Move>> {
        moves(&self.0.join("d"), groups, to)
    }
}

/// Each text is one group of names, with spaces between them.
fn moves(root: &Path, groups: &[&str], to: &str) -> Vec<Vec<Move>> {
    let item = |n: &str| {
        let path = Path::new("in").join(n);
        let m = fs::metadata(root.join(&path)).unwrap();
        let (size, mtime) = (m.len(), m.mtime());
        Item { path, size, mtime }
    };
    let groups: Vec<Vec<_>> = groups
        .iter()
        .map(|g| g.split(' ').map(item).collect())
        .collect();
    let groups: Vec<_> = groups.iter().map(|g| (&g[..], 0.into())).collect();
    let no = AtomicBool::new(false);
    let d = Drive::open(root).unwrap();
    let all = d.arrange(&groups, &[Category::new(to)], &no).unwrap();
    let all = all.into_iter().map(|f| match f.1 {
        Fate::Moves(m) => m,
        f => panic!("{f:?}"),
    });
    all.collect()
}

/// A child has a copy of every open file until it runs its own program. With one of the journal's
/// lock, the next to open it would take it for a second window and repair nothing.
static STARTING: Mutex<()> = Mutex::new(());

fn open(work: &Path) -> (Ops, Vec<String>) {
    let _none = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    // Linux says that a child has started a moment before it closes its copies.
    if let Ok(lock) = fs::File::open(work.join("j.lock")) {
        let mut tries = (0..200).map(|_| std::thread::sleep(Duration::from_millis(5)));
        while lock.try_lock().is_err() && tries.next().is_some() {}
    }
    let cfg = TrashCfg {
        home: work.join("trash"),
        uid: 1,
    };
    Ops::open(&work.join("j.db"), cfg).unwrap()
}

#[test]
fn moves_and_takes_back() {
    let t = Tmp::new("all");
    for n in ["a", "b", "film.mkv", "film.srt"] {
        t.put(&format!("in/{n}"), n);
    }
    let (mut ops, _) = open(&t.0);
    let done = t.go(
        &mut ops,
        &t.moves(&["a", "b", "film.mkv film.srt"], "New/Deep"),
    );
    assert_eq!((done.moved, done.left.len(), done.stopped), (4, 0, false));
    assert_eq!(t.read("New/Deep/film.srt").as_deref(), Some("film.srt"));
    let past = ops.history(10).unwrap().remove(0);
    assert_eq!(
        (&past.kind[..], past.items, past.can_undo),
        ("sort", 4, true)
    );
    assert_eq!(past.from, t.0.join("d/in/a"));
    // It is there after a restart too, and the undo key takes it first.
    drop(ops);
    let (mut ops, notes) = open(&t.0);
    assert_eq!(notes, [""; 0]);
    assert_eq!(ops.undo().unwrap(), "Undone: 4 items");
    assert_eq!(t.read("in/film.srt").as_deref(), Some("film.srt"));
    assert!(!t.0.join("d/New").exists(), "folders it made are gone");
    assert_eq!(ops.redo().unwrap(), "Done again: 4 items");
    assert_eq!(t.read("New/Deep/a").as_deref(), Some("a"));
    assert_eq!(ops.undo().unwrap(), "Undone: 4 items");
    assert!(!t.0.join("d/New").exists());
    assert!(ops.undo().is_err());
}

#[test]
fn what_changed_since_stays() {
    let t = Tmp::new("since");
    for n in ["a", "b", "c", "film.mkv", "film.srt"] {
        t.put(&format!("in/{n}"), n);
    }
    let all = t.moves(&["a", "b", "c", "film.mkv film.srt"], "D");
    // After the review.
    t.put("in/a", "longer");
    fs::create_dir(t.0.join("d/D")).unwrap();
    t.put("D/film.srt", "other");
    let (mut ops, _) = open(&t.0);
    let done = t.go(&mut ops, &all);
    let left: Vec<_> = done.left.iter().map(|l| l.0.to_str().unwrap()).collect();
    assert_eq!(done.moved, 2);
    assert_eq!(left, ["in/film.mkv", "in/film.srt", "in/a"], "{done:?}");
    assert_eq!(t.read("D/film.srt").as_deref(), Some("other"));

    // After the sorting: one was edited, and the place of the other is taken.
    t.put("D/b", "edited");
    t.put("in/c", "new one");
    let e = ops.undo_group(done.group.unwrap()).unwrap_err().to_string();
    assert!(e.starts_with("Undone: 0 of 2 items"), "{e}");
    assert_eq!(ops.trouble().len(), 2);
    let now = ["D/b", "D/c", "in/c", "D/film.srt"].map(|n| t.read(n).unwrap());
    assert_eq!(now, ["edited", "c", "new one", "other"]);
    // Once there is room it goes back.
    fs::remove_file(t.0.join("d/in/c")).unwrap();
    ops.undo_group(done.group.unwrap()).unwrap_err();
    assert_eq!(t.read("in/c").as_deref(), Some("c"));
}

/// A second file of a group that fails takes the first one back.
#[test]
fn a_group_stays_together() {
    let t = Tmp::new("group");
    t.put("in/film.mkv", "1");
    t.put("in/film.srt", "2");
    let all = t.moves(&["film.mkv film.srt"], "D");
    t.put("in/film.srt", "changed");
    let (mut ops, _) = open(&t.0);
    let done = t.go(&mut ops, &all);
    assert_eq!((done.moved, done.left.len(), done.group), (0, 2, None));
    assert_eq!(t.read("in/film.mkv").as_deref(), Some("1"));
    assert!(!t.0.join("d/D").exists());
    assert!(ops.history(10).unwrap().is_empty());
}

#[test]
fn stops_and_other_actions_stay_in_order() {
    let t = Tmp::new("stop");
    t.put("in/a", "a");
    t.put("in/b", "b");
    let (mut ops, _) = open(&t.0);
    let all = t.moves(&["a"], "D");
    let (stop, seen) = (AtomicBool::new(true), AtomicUsize::new(0));
    let done = ops.tidy("", &t.0.join("d"), &all, &stop, &seen).unwrap();
    assert!(done.stopped && done.moved == 0 && t.read("in/a").is_some());
    t.go(&mut ops, &all);
    let no = AtomicBool::new(false);
    let to = t.0.join("d/D");
    ops.mv(&t.0.join("d/in/b"), &to, Policy::Skip, &no).unwrap();
    ops.undo().unwrap();
    assert!(t.read("in/b").is_some() && t.read("D/a").is_some());
    ops.undo().unwrap();
    assert!(t.read("in/a").is_some());
}

#[test]
fn a_drive_that_is_away_is_waited_for() {
    let t = Tmp::new("away");
    t.put("in/a", "a");
    let (mut ops, _) = open(&t.0);
    t.go(&mut ops, &t.moves(&["a"], "D"));
    drop(ops);
    let sql = |s: &str| {
        let c = rusqlite::Connection::open(t.0.join("j.db")).unwrap();
        c.execute_batch(s).unwrap();
    };
    sql("UPDATE journal SET drive='none-has-this'");
    let (mut ops, _) = open(&t.0);
    let e = ops.undo().unwrap_err().to_string();
    assert!(e.contains("not connected"), "{e}");
    drop(ops);
    // The program was killed while it was being taken back, and the drive pulled out.
    sql("UPDATE journal SET state='undoing'");
    let (mut ops, _) = open(&t.0);
    assert!(ops.history(9).unwrap().is_empty());
    ops.sweep().unwrap();
    sql("UPDATE journal SET drive=''");
    ops.sweep().unwrap();
    assert_eq!(
        ops.undo().unwrap(),
        format!("Undone: sort {}", t.0.join("d/in/a").display())
    );
    assert_eq!(t.read("in/a").as_deref(), Some("a"));
}

/// `FM_TEST_MANY=5000` for the gate of phase 4.
#[test]
fn undo_of_very_many_is_exact() {
    let n = std::env::var("FM_TEST_MANY").ok();
    let n: usize = n.and_then(|n| n.parse().ok()).unwrap_or(500);
    let t = Tmp::new("many");
    let names: Vec<_> = (0..n).map(|i| format!("f{i}")).collect();
    let state = || {
        let mut all: Vec<_> = fs::read_dir(t.0.join("d/in"))
            .unwrap()
            .map(|e| {
                let p = e.unwrap().path();
                let m = fs::metadata(&p).unwrap();
                let time = (m.mtime(), m.mtime_nsec(), m.mode());
                (p.clone(), m.ino(), time, fs::read(p).unwrap())
            })
            .collect();
        all.sort();
        all
    };
    for (i, name) in names.iter().enumerate() {
        t.put(&format!("in/{name}"), &format!("{i} {i}"));
        let f = fs::File::open(t.0.join("d/in").join(name)).unwrap();
        let time = Duration::new(1_000_000_000 + i as u64 * 7, 123_456_700);
        f.set_modified(std::time::UNIX_EPOCH + time).unwrap();
    }
    let before = state();
    let (mut ops, _) = open(&t.0);
    let names: Vec<&str> = names.iter().map(|n| &n[..]).collect();
    let done = t.go(&mut ops, &t.moves(&names, "D/E"));
    assert_eq!((done.moved, state().len()), (n, 0));
    ops.undo().unwrap();
    assert!(state() == before);
    assert!(!t.0.join("d/D").exists());
}

const N: usize = 400;

/// Runs inside the child: sorts what is left, or takes the last sorting back.
#[test]
fn crash_worker() {
    let Some(work) = std::env::var_os("TIDY_WORK").map(PathBuf::from) else {
        return;
    };
    let (mut ops, _) = open(&work);
    if std::env::var_os("TIDY_UNDO").is_some() {
        while ops.undo().is_ok() {}
        return;
    }
    let root = work.join("d");
    let left = |i: &usize| root.join(format!("in/{i}")).exists();
    let left: Vec<_> = (0..N).filter(left).map(|i| i.to_string()).collect();
    let left: Vec<&str> = left.iter().map(|n| &n[..]).collect();
    let (no, done) = (AtomicBool::new(false), AtomicUsize::new(0));
    let all = moves(&root, &left, "New/Deep");
    ops.tidy("", &root, &all, &no, &done).unwrap();
}

/// Killed while moving and while taking back: each file is in one place, whole, and the journal
/// knows where, so that all of them come back.
#[test]
fn killing_at_random_points_loses_nothing() {
    if std::env::var_os("TIDY_WORK").is_some() {
        return;
    }
    let rounds = std::env::var("CRASH_ROUNDS").ok();
    let rounds: u32 = rounds.and_then(|n| n.parse().ok()).unwrap_or(30);
    let t = Tmp::new("crash");
    let exe = std::env::current_exe().unwrap();
    // Gives how long it ran, if it was not killed before the end.
    let run = |undo: bool, kill: Option<Duration>| {
        let mut c = Command::new(&exe);
        c.args(["--exact", "crash_worker", "--test-threads=1"]);
        c.env("TIDY_WORK", &t.0).stdout(std::process::Stdio::null());
        if undo {
            c.env("TIDY_UNDO", "1");
        }
        let start = std::time::Instant::now();
        let mut c = {
            let _one = STARTING.lock().unwrap_or_else(|e| e.into_inner());
            c.spawn().unwrap()
        };
        match kill {
            Some(d) => {
                std::thread::sleep(d);
                let _ = c.kill();
                let _ = c.wait();
            }
            None => assert!(c.wait().unwrap().success()),
        }
        start.elapsed()
    };
    let check = |round: u32, all_at: Option<&str>| {
        for i in 0..N {
            let at = ["in", "New/Deep"].map(|d| (d, t.read(&format!("{d}/{i}"))));
            let at: Vec<_> = at.into_iter().filter(|a| a.1.is_some()).collect();
            assert_eq!(at.len(), 1, "round {round}: {i} is at {at:?}");
            assert_eq!(at[0].1, Some(format!("file {i}")), "round {round}");
            assert!(all_at.is_none_or(|a| a == at[0].0), "round {round}: {at:?}");
        }
        let hidden = fs::read_dir(t.0.join("d")).unwrap();
        let hidden = hidden.filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.as_encoded_bytes().starts_with(b".fm")
        });
        // The probe can be cut off too. It holds nothing of the user.
        assert!(hidden.count() <= 2 * round as usize);
    };
    for i in 0..N {
        t.put(&format!("in/{i}"), &format!("file {i}"));
    }
    let full = [run(false, None), run(true, None)];
    check(0, Some("in"));
    let mut caught = 0;
    for round in 1..=rounds {
        for undo in [false, true] {
            if undo {
                run(false, None);
                check(round, Some("New/Deep"));
            }
            let part = f64::from((round * 2_654_435 + u32::from(undo) * 317) % 1000) / 1000.0;
            run(
                undo,
                Some(full[usize::from(undo)].mul_f64(0.05 + 0.9 * part)),
            );
            let (mut ops, notes) = open(&t.0);
            caught += usize::from(!notes.is_empty());
            check(round, None);
            if !undo {
                // The history names what has moved, and nothing else.
                let there = (0..N).filter(|i| t.0.join(format!("d/New/Deep/{i}")).exists());
                let last = ops.history(1).unwrap().pop();
                let said = last.filter(|p| p.can_undo).map_or(0, |p| p.items);
                assert_eq!(said, there.count() as i64, "round {round}");
            }
            // Whatever is in the new folder can be taken back.
            while ops.undo().is_ok() {}
            drop(ops);
            check(round, Some("in"));
            assert!(!t.0.join("d/New").exists(), "round {round}");
        }
    }
    eprintln!("{} kills, {caught} caught files on their way", 2 * rounds);
    assert!(caught >= rounds as usize / 5, "{caught}: weak test");
}
