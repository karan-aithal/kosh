use listing::{read, watch, Change, Delta, Listing, Order, SortBy, FIRST};
use std::{
    fs,
    path::PathBuf,
    sync::{atomic::AtomicBool, mpsc, Mutex},
    time::{Duration, Instant},
};

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("live-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}
fn load(d: &std::path::Path) -> Listing {
    let mut l = read(d, &AtomicBool::new(false)).unwrap().unwrap();
    l.sort_by_name();
    l
}
fn names(l: &Listing) -> Vec<String> {
    (0..l.len())
        .map(|i| String::from_utf8_lossy(l.name(i)).into_owned())
        .collect()
}
fn up(name: &str, is_dir: bool) -> Delta {
    Delta::Upsert {
        name: name.as_bytes().to_vec(),
        is_dir,
        size: 1,
        mtime: 1,
    }
}

#[test]
fn apply_keeps_order_view_and_positions() {
    let d = tmp("apply");
    for n in ["b", "d", ".hid"] {
        fs::write(d.join(n), "").unwrap();
    }
    fs::create_dir(d.join("zdir")).unwrap();
    let mut l = load(&d);
    l.set_view(false, "");
    assert_eq!(names(&l), ["zdir", "b", "d"]);
    assert_eq!(l.apply(&up("c", false)), [Change::Inserted(2)]);
    assert_eq!(l.apply(&up("adir", true)), [Change::Inserted(0)]);
    assert_eq!(l.apply(&up(".new", false)), [], "hidden stays hidden");
    assert_eq!(names(&l), ["adir", "zdir", "b", "c", "d"]);
    assert_eq!(l.apply(&up("c", false)), [Change::Changed(3)]);
    assert_eq!(l.apply(&Delta::Remove(b"b".to_vec())), [Change::Removed(2)]);
    assert_eq!(l.apply(&Delta::Remove(b"nope".to_vec())), []);
    // file turns into a folder: old row out, new row in
    let ch = l.apply(&up("c", true));
    assert_eq!(ch, [Change::Removed(2), Change::Inserted(1)]);
    assert_eq!(names(&l), ["adir", "c", "zdir", "d"]);
    // with a filter, only matching rows are announced
    l.set_view(true, "d");
    assert_eq!(names(&l), ["adir", "zdir", ".hid", "d"]);
    assert_eq!(l.apply(&up("zzz", false)), []);
    assert_eq!(l.apply(&up("dd", false)), [Change::Inserted(4)]);
    fs::remove_dir_all(d).unwrap();
}

/// Random live changes under every order, with and without a filter: the result
/// must equal a listing sorted from scratch, and the announced changes must
/// turn the old display into the new one.
#[test]
fn every_order_survives_live_changes() {
    let mut seed = 7u64;
    let mut rnd = |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    for by in [SortBy::Name, SortBy::Size, SortBy::Kind, SortBy::Modified] {
        for descending in [false, true] {
            for query in ["", "1"] {
                let order = Order { by, descending };
                let mut l = Listing::default();
                l.set_view(false, query);
                l.set_order(order);
                for _ in 0..1500 {
                    let hidden = if rnd(5) == 0 { "." } else { "" };
                    let n = ["n", "N", "n0", "ñ"][rnd(4) as usize];
                    let name = format!("{hidden}{n}{}{}", rnd(20), ["", ".rs"][rnd(2) as usize])
                        .into_bytes();
                    let d = if rnd(3) == 0 {
                        Delta::Remove(name)
                    } else {
                        Delta::Upsert {
                            name,
                            is_dir: rnd(4) == 0,
                            size: rnd(6),
                            mtime: rnd(6) as i64 - 3,
                        }
                    };
                    let mut shown = names(&l);
                    let changes = l.apply(&d);
                    let now = names(&l);
                    for c in changes {
                        match c {
                            Change::Removed(p) => drop(shown.remove(p)),
                            Change::Inserted(p) => shown.insert(p, now[p].clone()),
                            Change::Changed(p) => assert_eq!(shown[p], now[p]),
                        }
                    }
                    assert_eq!(shown, now, "{order:?} {query:?} {d:?}");
                    for (i, n) in now.iter().enumerate() {
                        assert_eq!(l.position_of(n.as_bytes()), Some(i));
                    }
                    // The independent definition of the order: here every name is a
                    // number behind some spelling of "n".
                    let natural = |i: usize| {
                        let s = String::from_utf8(l.name(i).to_vec()).unwrap();
                        let n: u32 = s
                            .trim_start_matches(|c: char| !c.is_ascii_digit())
                            .trim_end_matches(".rs")
                            .parse()
                            .unwrap();
                        (!s.starts_with('.'), n, s.ends_with(".rs"), s)
                    };
                    let mut want: Vec<_> = (0..l.len()).collect();
                    want.sort_by(|&a, &b| {
                        let (x, y) = (l.row(a), l.row(b));
                        let col = match by {
                            SortBy::Name => natural(a).cmp(&natural(b)),
                            SortBy::Size if x.is_dir => std::cmp::Ordering::Equal,
                            SortBy::Size => x.size.cmp(&y.size),
                            SortBy::Kind => listing::kind(l.name(a), x.is_dir)
                                .0
                                .cmp(listing::kind(l.name(b), y.is_dir).0),
                            SortBy::Modified => x.mtime.cmp(&y.mtime),
                        };
                        let col = if descending { col.reverse() } else { col };
                        (y.is_dir.cmp(&x.is_dir))
                            .then(col)
                            .then(natural(a).cmp(&natural(b)))
                    });
                    assert!(want.is_sorted(), "{order:?} not in order");
                }
            }
        }
    }
}

fn collect(rx: &mpsc::Receiver<Vec<Delta>>, wait: Duration) -> Vec<Delta> {
    let end = Instant::now() + wait;
    let mut all = vec![];
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(b) => all.extend(b),
            Err(_) => break,
        }
    }
    all
}

fn start(d: &std::path::Path) -> (listing::Watch, mpsc::Receiver<Vec<Delta>>) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let w = watch(d, move |b| tx.lock().unwrap().send(b).is_ok()).unwrap();
    (w, rx)
}

#[test]
fn watcher_reports_create_modify_rename_delete_and_nothing_else() {
    let d = tmp("watch");
    let (_w, rx) = start(&d);
    fs::write(d.join("a"), "123").unwrap();
    let got = collect(&rx, Duration::from_millis(500));
    assert_eq!(
        got,
        [Delta::Upsert {
            name: b"a".to_vec(),
            is_dir: false,
            size: 3,
            mtime: got_mtime(&got)
        }]
    );

    fs::rename(d.join("a"), d.join("b")).unwrap();
    let mut got = collect(&rx, Duration::from_millis(500));
    got.sort_by_key(|x| format!("{x:?}"));
    assert_eq!(got.len(), 2);
    assert!(got.contains(&Delta::Remove(b"a".to_vec())));
    assert!(
        matches!(&got[..], [_, _])
            && got
                .iter()
                .any(|x| matches!(x, Delta::Upsert { name, .. } if name == b"b"))
    );

    fs::remove_file(d.join("b")).unwrap();
    assert_eq!(
        collect(&rx, Duration::from_millis(500)),
        [Delta::Remove(b"b".to_vec())]
    );

    // reading the folder is not a change (no self-triggered refresh)
    let _ = load(&d);
    let _ = fs::read_dir(&d).unwrap().count();
    assert!(collect(&rx, Duration::from_millis(300)).is_empty());
    // staging folders of the operations crate stay invisible
    fs::create_dir(d.join(".fm-tmp-7")).unwrap();
    fs::remove_dir(d.join(".fm-tmp-7")).unwrap();
    assert!(collect(&rx, Duration::from_millis(300)).is_empty());
    fs::remove_dir_all(d).unwrap();
}

fn got_mtime(g: &[Delta]) -> i64 {
    match &g[0] {
        Delta::Upsert { mtime, .. } => *mtime,
        _ => 0,
    }
}

#[test]
fn a_burst_is_batched_and_a_flood_becomes_a_reload() {
    let d = tmp("burst");
    let (_w, rx) = start(&d);
    for i in 0..50 {
        fs::write(d.join(format!("f{i}")), "").unwrap();
    }
    let got = collect(&rx, Duration::from_millis(600));
    assert_eq!(got.len(), 50);
    for i in 0..2500 {
        fs::write(d.join(format!("g{i}")), "").unwrap();
    }
    let got = collect(&rx, Duration::from_millis(1500));
    assert!(got.contains(&Delta::Reload), "{} deltas", got.len());
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn dropping_the_watch_ends_the_thread_and_folder_removal_asks_for_reload() {
    let d = tmp("drop");
    let (w, rx) = start(&d);
    drop(w);
    fs::write(d.join("x"), "").unwrap();
    assert!(collect(&rx, Duration::from_millis(300)).is_empty());
    let d2 = tmp("gone");
    let (_w2, rx2) = start(&d2);
    fs::remove_dir_all(&d2).unwrap();
    assert!(collect(&rx2, Duration::from_millis(500)).contains(&Delta::Reload));
    fs::remove_dir_all(d).unwrap();
}

/// The kernel has one watch for a folder. The end of the old one must not end the new one.
#[test]
fn watching_the_same_folder_again_at_once_works() {
    let d = tmp("again");
    for i in 0..40 {
        let (old, _rx) = start(&d);
        let (new, rx) = std::thread::scope(|s| {
            s.spawn(move || drop(old));
            s.spawn(|| start(&d)).join().unwrap()
        });
        std::thread::sleep(Duration::from_millis(5));
        let name = format!("f{i}");
        fs::write(d.join(&name), "").unwrap();
        let got = collect(&rx, Duration::from_millis(120));
        assert!(
            got.iter()
                .any(|g| matches!(g, Delta::Upsert { name: n, .. } if *n == name.as_bytes())),
            "round {i}: {got:?}"
        );
        drop(new);
    }
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn first_rows_come_early_and_changes_before_the_watch_are_not_missed() {
    let d = tmp("stream");
    for i in 0..6000 {
        fs::write(d.join(format!("f{i:05}")), "x").unwrap();
    }
    let never = AtomicBool::new(false);
    let mut got = vec![];
    // Everything changes between the first look and the watch.
    let change = || {
        fs::remove_file(d.join("f00007")).unwrap();
        fs::write(d.join("f00008"), "longer").unwrap();
        fs::create_dir(d.join("new")).unwrap();
    };
    assert!(
        listing::read_streaming(&d, &never, FIRST, true, change, |b| {
            got.push(b);
            true
        })
        .unwrap()
    );
    assert_eq!(
        got.iter().map(Listing::len).collect::<Vec<_>>(),
        [100, 6000]
    );
    assert_eq!(names(&got[1]), names(&load(&d)));
    assert_eq!(got[1].position_of(b"f00007"), None);
    let p = got[1].position_of(b"f00008").unwrap();
    assert_eq!(got[1].row(p).size, 6);

    // Stopping early and cancelling both report "not complete".
    let mut n = 0;
    assert!(!listing::read_streaming(
        &d,
        &never,
        FIRST,
        true,
        || (),
        |_| {
            n += 1;
            false
        }
    )
    .unwrap());
    assert_eq!(n, 1);
    assert!(
        !listing::read_streaming(&d, &AtomicBool::new(true), FIRST, true, || (), |_| true).unwrap()
    );

    // Hidden ones do not count when they are not shown.
    let dots = tmp("dots");
    for i in 0..150 {
        fs::write(dots.join(format!(".h{i:03}")), "").unwrap();
        fs::write(dots.join(format!("f{i:03}")), "").unwrap();
    }
    for hidden in [false, true] {
        let mut lens = vec![];
        let emit = |mut b: Listing| {
            b.set_view(hidden, "");
            lens.push(b.len());
            true
        };
        listing::read_streaming(&dots, &never, FIRST, hidden, || (), emit).unwrap();
        assert_eq!(lens, [100, if hidden { 300 } else { 150 }]);
    }
    fs::remove_dir_all(dots).unwrap();

    // A small or empty folder that did not change is handed over once.
    let small = tmp("small");
    for want in [0, 1] {
        let mut lens = vec![];
        listing::read_streaming(
            &small,
            &never,
            FIRST,
            true,
            || (),
            |b| {
                lens.push(b.len());
                true
            },
        )
        .unwrap();
        assert_eq!(lens, [want]);
        fs::write(small.join("a"), "").unwrap();
    }
    fs::remove_dir_all(small).unwrap();
    fs::remove_dir_all(d).unwrap();
}
