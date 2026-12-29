//! The last checks of phase 6: what a window shows is what happens and undo brings all of it back,
//! on random trees and with 100,000 files. Renaming and syncing random trees are in `names.rs` of
//! the app and `sync.rs` here.
use ops::{run, Event, Kind, Ops, Policy, Queue, SyncItem, TrashCfg};
use search::{compare, copies, usage, Ask, Copies, Counted, Going, How, Usage};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::OsString,
    fs,
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Mutex},
    time::{Duration, Instant, SystemTime},
};

static GO: AtomicBool = AtomicBool::new(false);

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn open(n: &str) -> (Tmp, PathBuf, Ops) {
    let p = std::env::temp_dir().join(format!("gate-{n}-{}", std::process::id()));
    let d = p.join("d");
    fs::create_dir_all(&d).unwrap();
    let cfg = TrashCfg {
        home: p.join("trash"),
        uid: ops::my_uid(),
    };
    let ops = Ops::open(&p.join("j.db"), cfg).unwrap().0;
    (Tmp(p), d, ops)
}

fn dice(mut seed: u64) -> impl FnMut(usize) -> usize {
    move |n| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    }
}

/// Which item is where: kind, number on the drive, length, last change.
type Seen = BTreeMap<PathBuf, (u32, u64, u64, i64)>;
fn see(root: &Path) -> Seen {
    let (mut out, mut todo) = (Seen::new(), vec![root.to_owned()]);
    while let Some(dir) = todo.pop() {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let m = p.symlink_metadata().unwrap();
            let (len, time) = match m.is_dir() {
                true => (0, 0),
                false => (m.len(), m.mtime()),
            };
            let what = (m.mode(), m.ino(), len, time);
            out.insert(p.strip_prefix(root).unwrap().into(), what);
            if m.is_dir() {
                todo.push(p);
            }
        }
    }
    out
}

/// Runs the job, which has to do all of it without a word.
fn go(ops: &mut Ops, q: Queue, items: usize) {
    let mut end = None;
    run(&Mutex::new(q), ops, &AtomicBool::new(false), |e| {
        if let Event::JobEnd {
            done,
            skipped,
            failed,
            notes,
            no_trash,
            ..
        } = e
        {
            assert!(notes.is_empty() && no_trash.is_empty(), "{notes:?}");
            end = Some((done, skipped, failed));
        }
    })
    .unwrap();
    assert_eq!(end, Some((items as i64, 0, 0)));
}

/// Undo, redo and undo once more.
fn back_and_forth(ops: &mut Ops, d: &Path, old: &Seen, new: &Seen) {
    ops.undo().unwrap();
    assert!(see(d) == *old, "undo");
    ops.redo().unwrap();
    assert!(see(d) == *new, "redo");
    ops.undo().unwrap();
    assert!(see(d) == *old, "second undo");
}

fn alike(d: &Path, t: &Tmp) -> Copies {
    let ask = Ask {
        root: d.into(),
        hidden: true,
        least: 1,
        trash: t.0.join("trash"),
    };
    copies(&ask, &GO, &Going::default()).unwrap()
}
fn count(d: &Path) -> Usage {
    let u = usage(d, &GO, &Counted::default()).unwrap();
    assert!(!u.partial() && !u.folded);
    u
}

const NAMES: [&str; 6] = ["a", "ü b", "-rf", "<b>x&amp;", "new\nline", "$(x)"];

/// Files, links and folders in folders. Only `kinds` different contents.
fn grow(d: &Path, n: usize, kinds: usize, hard: bool, any: &mut impl FnMut(usize) -> usize) {
    let (mut dirs, mut files) = (vec![d.to_owned()], vec![]);
    for i in 0..n {
        let p = dirs[any(dirs.len())].join(format!("{}{i}", NAMES[any(NAMES.len())]));
        match any(10) {
            0 | 1 => {
                fs::create_dir(&p).unwrap();
                dirs.push(p);
            }
            2 => symlink("a", p).unwrap(),
            3 if hard && !files.is_empty() => fs::hard_link(&files[any(files.len())], p).unwrap(),
            _ => {
                let k = any(kinds);
                // Many of the same length, some of them alike but for the end.
                let mut what = vec![7u8; [1, 5000, 70_000][k % 3]];
                *what.last_mut().unwrap() = k as u8;
                fs::write(&p, what).unwrap();
                files.push(p);
            }
        }
    }
}

#[test]
fn duplicates_that_were_ticked_go_and_come_back() {
    let mut any = dice(11);
    let (mut gone, mut linked) = (0, 0);
    for round in 0..40 {
        let (t, d, mut ops) = open(&format!("twins{round}"));
        grow(&d, 80, 9, true, &mut any);
        let old = see(&d);
        let found = alike(&d, &t);
        assert!(!found.stopped && !found.limited && found.skipped == 0);

        // Any of a group, but one stays. As the window adds up what that frees.
        let (mut pairs, mut free) = (vec![], 0);
        let mut want = old.clone();
        for g in &found.groups {
            let stays = any(g.files.len());
            for (i, f) in g.files.iter().enumerate() {
                if i == stays || any(4) == 0 {
                    continue;
                }
                free += if f.linked { 0 } else { g.size };
                linked += usize::from(f.linked);
                want.remove(&f.path).unwrap();
                pairs.push((d.join(&f.path), d.join(&g.files[stays].path)));
            }
        }
        if pairs.is_empty() {
            continue;
        }
        gone += pairs.len();
        let mut q = Queue::open(&ops).unwrap();
        q.add_copies(&d, &pairs).unwrap();
        go(&mut ops, q, pairs.len());
        let new = see(&d);
        assert_eq!(new, want);
        let room = |s: &Seen| -> u64 {
            let files = s.values().filter(|f| f.0 & 0o170_000 == 0o100_000);
            let each: HashMap<u64, u64> = files.map(|f| (f.1, f.2)).collect();
            each.values().sum()
        };
        assert_eq!(room(&old) - room(&new), free);
        back_and_forth(&mut ops, &d, &old, &new);
    }
    assert!(gone > 500 && linked > 20, "{gone} {linked}");
}

#[test]
fn what_takes_up_room_goes_and_comes_back() {
    let mut any = dice(12);
    let mut gone = 0;
    for round in 0..40 {
        let (_t, d, mut ops) = open(&format!("usage{round}"));
        // Without hard links: which of the names has the size is chance.
        grow(&d, 80, 50, false, &mut any);
        let old = see(&d);
        let u = count(&d);
        assert_eq!(u.nodes[0].items as usize, old.len());

        // As in the window: what is in a ticked folder goes with it.
        let mut ticks = BTreeSet::new();
        // By name: the numbers come in the order the drive lists the files, which is chance.
        let mut ids: Vec<u32> = (1..u.nodes.len() as u32).collect();
        ids.sort_by_key(|i| u.path(*i));
        for _ in 0..1 + any(12) {
            let id = ids[any(ids.len())];
            if !u.up(id).any(|i| ticks.contains(&i)) {
                ticks.retain(|t| !u.up(*t).any(|i| i == id));
                ticks.insert(id);
            }
        }
        let paths: Vec<PathBuf> = ticks.iter().map(|t| u.path(*t)).collect();
        let mut want = old.clone();
        want.retain(|p, _| !paths.iter().any(|t| p.starts_with(t)));
        gone += old.len() - want.len();

        let items: Vec<_> = paths.iter().map(|p| (d.join(p), Policy::Skip)).collect();
        let mut q = Queue::open(&ops).unwrap();
        q.add(Kind::Trash, &d, &items).unwrap();
        go(&mut ops, q, items.len());
        let new = see(&d);
        assert_eq!(new, want);
        // The total is smaller by what the window said.
        let shown: u64 = ticks.iter().map(|t| u.nodes[*t as usize].size).sum();
        assert_eq!(u.nodes[0].size - count(&d).nodes[0].size, shown);
        back_and_forth(&mut ops, &d, &old, &new);
    }
    assert!(gone > 500, "{gone}");
}

const MANY: usize = 100_000;

/// 100 folders with 1,000 files each. The contents of `i` are up to `what`.
fn many(d: &Path, what: impl Fn(usize) -> Option<(String, u64)>) {
    for i in 0..MANY {
        let dir = d.join(format!("f{}", i / 1000));
        if i % 1000 == 0 {
            fs::create_dir(&dir).unwrap();
        }
        let Some((text, time)) = what(i) else {
            continue;
        };
        let p = dir.join(format!("n{i}"));
        fs::write(&p, text).unwrap();
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + time);
        let f = fs::File::options().write(true).open(p).unwrap();
        f.set_modified(time).unwrap();
    }
}

fn said(what: &str, start: &mut Instant) {
    eprintln!("{what}: {:.1} s", start.elapsed().as_secs_f32());
    *start = Instant::now();
}

/// Takes minutes in the unoptimised build. By hand:
/// `cargo test --release -p ops --test gate -- --ignored --nocapture`
#[test]
#[ignore = "takes long"]
fn many_new_names() {
    let (_t, d, mut ops) = open("names");
    for i in 0..MANY {
        fs::write(d.join(format!("n{i}")), "").unwrap();
    }
    let old = see(&d);
    // All in one circle, the longest way there is.
    let name = |i: usize| OsString::from(format!("n{}", i % MANY));
    let list: Vec<_> = (0..MANY).map(|i| (name(i), name(i + 1))).collect();
    let mut start = Instant::now();
    assert_eq!(ops.rename_many(&d, &list).unwrap(), MANY);
    said("rename", &mut start);
    let new = see(&d);
    for (from, to) in &list {
        assert_eq!(old[Path::new(from)], new[Path::new(to)]);
    }
    assert_eq!(new.len(), MANY);
    start = Instant::now();
    back_and_forth(&mut ops, &d, &old, &new);
    said("undo, redo, undo", &mut start);
}

#[test]
#[ignore = "takes long"]
fn many_duplicates() {
    let (t, d, mut ops) = open("many-twins");
    many(&d, |i| Some((format!("{:09}", i / 4), 0)));
    let old = see(&d);
    let mut start = Instant::now();
    let found = alike(&d, &t);
    said("look for duplicates", &mut start);
    assert_eq!(found.groups.len(), MANY / 4);
    let (mut pairs, mut want) = (vec![], old.clone());
    for g in &found.groups {
        for f in &g.files[1..] {
            want.remove(&f.path).unwrap();
            pairs.push((d.join(&f.path), d.join(&g.files[0].path)));
        }
    }
    let mut q = Queue::open(&ops).unwrap();
    q.add_copies(&d, &pairs).unwrap();
    said("write the job", &mut start);
    go(&mut ops, q, MANY / 4 * 3);
    said("75,000 to the trash", &mut start);
    let new = see(&d);
    assert!(new == want);
    back_and_forth(&mut ops, &d, &old, &new);
    said("undo, redo, undo", &mut start);
}

#[test]
#[ignore = "takes long"]
fn many_in_folders_to_the_trash() {
    let (_t, d, mut ops) = open("many-usage");
    many(&d, |_| Some(("x".into(), 0)));
    let old = see(&d);
    let mut start = Instant::now();
    let u = count(&d);
    said("count", &mut start);
    assert_eq!(u.nodes[0].items as usize, MANY + 100);
    let half: Vec<_> = (0..50)
        .map(|i| (d.join(format!("f{i}")), Policy::Skip))
        .collect();
    let mut q = Queue::open(&ops).unwrap();
    q.add(Kind::Trash, &d, &half).unwrap();
    go(&mut ops, q, 50);
    said("50 folders to the trash", &mut start);
    let new = see(&d);
    assert_eq!(new.len(), old.len() / 2);
    back_and_forth(&mut ops, &d, &old, &new);
    said("undo, redo, undo", &mut start);
}

#[test]
#[ignore = "takes long"]
fn many_to_sync() {
    let (_t, d, mut ops) = open("many-sync");
    let (l, r) = (d.join("l"), d.join("r"));
    for p in [&l, &r] {
        fs::create_dir(p).unwrap();
    }
    // Of ten: one is only left, one only right, one is older on the right.
    many(&l, |i| (i % 10 != 1).then(|| ("new".into(), 60)));
    many(&r, |i| match i % 10 {
        0 => None,
        2 => Some(("old".into(), 0)),
        _ => Some(("new".into(), 60)),
    });
    let old = see(&d);
    let mut start = Instant::now();
    let c = compare(&l, &r, false, &GO, &Going::default()).unwrap();
    said("compare", &mut start);
    let how = How {
        to: 1,
        mirror: true,
        newer: false,
        own: &[],
    };
    let p = c.plan(&how);
    assert_eq!((p.steps.len(), &p.stop), (MANY / 10 * 3, &None));
    let one = |i: u32| {
        let e = &c.entries[i as usize];
        let [from, to] = [&e.left, &e.right].map(|s| s.as_ref().map(|s| s.sign()));
        let path = e.path.clone();
        SyncItem { path, from, to }
    };
    let list: Vec<_> = p.steps.iter().map(|s| one(s.0)).collect();
    let mut q = Queue::open(&ops).unwrap();
    q.add_sync(&c.roots[0], &c.roots[1], &list).unwrap();
    said("write the job", &mut start);
    go(&mut ops, q, list.len());
    said("30,000 steps", &mut start);
    let after = compare(&l, &r, true, &GO, &Going::default()).unwrap();
    assert!(after
        .entries
        .iter()
        .all(|e| e.state == search::Compare::Same));
    let new = see(&d);
    start = Instant::now();
    ops.undo().unwrap();
    assert!(see(&d) == old);
    said("undo", &mut start);
    // Copies made again are new files with new numbers, the rest is the same.
    ops.redo().unwrap();
    let plain = |s: &Seen| -> Vec<_> {
        let all = s.iter().map(|(p, w)| (p.clone(), w.0, w.2, w.3));
        all.collect()
    };
    assert!(plain(&see(&d)) == plain(&new));
    said("redo", &mut start);
}
