//! Full, read-only, forbidden and pulled drives. Needs drives that `scripts/check-faults.sh`
//! makes in a private namespace; without them there is nothing to do here.
use ops::{run, Event, Kind, Ops, Policy, Queue, TrashCfg};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{atomic::AtomicBool, Mutex},
    time::Duration,
};

fn drives() -> Option<PathBuf> {
    std::env::var_os("FM_FAULTS").map(PathBuf::from)
}
fn open(home: &Path) -> Ops {
    fs::create_dir_all(home).unwrap();
    let cfg = TrashCfg {
        home: home.join("trash"),
        uid: ops::my_uid(),
    };
    let (ops, notes) = Ops::open(&home.join("j.db"), cfg).unwrap();
    for n in notes {
        println!("    at start: {n}");
    }
    ops
}
fn tree(d: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    for e in fs::read_dir(d).into_iter().flatten().flatten() {
        let (p, name) = (e.path(), PathBuf::from(e.file_name()));
        if p.is_dir() {
            out.extend(tree(&p).into_iter().map(|(k, v)| (name.join(k), v)));
            out.insert(name, vec![]);
        } else {
            out.insert(name, fs::read(&p).unwrap_or_else(|_| b"unreadable".into()));
        }
    }
    out
}
/// A folder of eight files and one large file, `mb` megabytes together.
fn fill(d: &Path, mb: usize) {
    fs::create_dir_all(d.join("dir/in")).unwrap();
    for i in 0..8u8 {
        fs::write(d.join(format!("dir/in/{i}")), vec![i; (mb << 20) / 16]).unwrap();
    }
    fs::write(d.join("big"), vec![9; (mb << 20) / 2]).unwrap();
}
/// Runs one job as the window does. Returns how many were done and what the user is told.
fn job(ops: &mut Ops, kind: Kind, dst: &Path, items: &[PathBuf]) -> (i64, Vec<String>) {
    let q = Mutex::new(Queue::open(ops).unwrap());
    let items: Vec<_> = items.iter().map(|p| (p.clone(), Policy::Skip)).collect();
    let mut end = None;
    q.lock().unwrap().add(kind, dst, &items).unwrap();
    let r = run(&q, ops, &AtomicBool::new(false), |e| {
        if let Event::JobEnd { done, notes, .. } = e {
            end = Some((done, notes));
        }
    });
    let (done, mut notes) = end.unwrap_or_default();
    if let Err(e) = r {
        notes.push(e.to_string());
    }
    for n in &notes {
        assert!(!n.contains("os error"), "{n}");
        println!("    {kind:?}: {n}");
    }
    (done, notes)
}
fn clean(d: &Path) {
    let left: Vec<_> = tree(d).into_keys().collect();
    let ours = |p: &PathBuf| p.to_string_lossy().contains(".fm-tmp");
    assert!(!left.iter().any(ours), "staging left: {left:?}");
}

#[test]
fn full_drive() {
    let Some(d) = drives() else { return };
    let (work, full) = (d.join("plain/full"), d.join("full"));
    fill(&work.join("src"), 24);
    let mut ops = open(&work.join("home"));
    let before = tree(&work.join("src"));
    let items = [work.join("src/big"), work.join("src/dir")];
    for kind in [Kind::Copy, Kind::Move] {
        let (done, notes) = job(&mut ops, kind, &full, &items);
        assert_eq!((done, notes.len()), (0, 2));
        assert_eq!(tree(&work.join("src")), before);
        assert_eq!(tree(&full).len(), 0, "something half copied");
    }

    // The program's own database on a full drive: no action without a journal.
    let home = d.join("fullhome");
    let mut ops = open(&home);
    fs::write(home.join("fill"), vec![0; 3 << 20]).unwrap_err();
    let mut refused = 0;
    for i in 0..200 {
        let name = std::ffi::OsString::from(format!("new{i}"));
        if let Err(e) = ops.mkdir(&work, &name) {
            if refused == 0 {
                println!("    database on a full drive: {e}");
            }
            refused += 1;
            assert!(!work.join(&name).exists(), "done without a journal entry");
        }
    }
    let r = ops.trash(&items[0]);
    println!("    trash on a full drive: {r:?}");
    assert!(r.is_ok() || tree(&work.join("src")) == before);
    assert!(refused > 0, "weak test: the database still had room");
}

#[test]
fn read_only_drive() {
    let Some(d) = drives() else { return };
    let (work, ro) = (d.join("plain/ro"), d.join("ro"));
    fill(&work.join("src"), 2);
    let mut ops = open(&work.join("home"));
    let (src, there) = (tree(&work.join("src")), tree(&ro));
    let out = work.join("out");
    fs::create_dir(&out).unwrap();
    let on_ro = [ro.join("big"), ro.join("dir")];
    let items = [work.join("src/big"), work.join("src/dir")];
    for kind in [Kind::Copy, Kind::Move] {
        assert_eq!(job(&mut ops, kind, &ro, &items).0, 0);
    }
    for kind in [Kind::Move, Kind::Trash, Kind::Delete] {
        let (_, notes) = job(&mut ops, kind, &out, &on_ro);
        assert_eq!(tree(&out).len(), 0, "left behind by {kind:?}");
        assert_eq!(notes.len(), 2);
    }
    let e = ops.mkdir(&ro, OsStr::new("n")).unwrap_err();
    println!("    mkdir: {}", ops::why(&e));
    let e = ops.rename(&ro.join("big"), OsStr::new("n")).unwrap_err();
    println!("    rename: {}", ops::why(&e));
    assert_eq!((tree(&work.join("src")), tree(&ro)), (src, there));
    clean(&out);
}

#[test]
fn forbidden_places() {
    let Some(d) = drives() else { return };
    let work = d.join("plain/denied");
    let mode = |p: &Path, m| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    fill(&work.join("src"), 2);
    let mut ops = open(&work.join("home"));
    let (closed, open_) = (work.join("closed"), work.join("open"));
    fs::create_dir(&closed).unwrap();
    fs::create_dir(&open_).unwrap();
    let before = tree(&work.join("src"));
    let items = [work.join("src/big"), work.join("src/dir")];

    mode(&closed, 0o555);
    for kind in [Kind::Copy, Kind::Move] {
        assert_eq!(job(&mut ops, kind, &closed, &items).0, 0);
    }
    assert_eq!(tree(&closed).len(), 0);

    // Files that cannot be read: one alone, and one inside a folder.
    mode(&items[0], 0);
    mode(&work.join("src/dir/in/3"), 0);
    let (done, notes) = job(&mut ops, Kind::Copy, &open_, &items);
    assert!(!notes.is_empty() && done < 2);
    println!(
        "    after copying the unreadable: {} there",
        tree(&open_).len()
    );
    mode(&items[0], 0o644);
    mode(&work.join("src/dir/in/3"), 0o644);
    assert_eq!(tree(&work.join("src")), before);

    // A folder whose contents may not be taken away.
    mode(&work.join("src"), 0o555);
    for kind in [Kind::Move, Kind::Trash, Kind::Delete] {
        assert_eq!(job(&mut ops, kind, &open_, &items).0, 0);
    }
    mode(&work.join("src"), 0o755);
    assert_eq!(tree(&work.join("src")), before);
    clean(&work);
}

/// `FM_PULL` is "copy-to", "move-to", "copy-from" or "move-from"; `FM_PID` the program behind the
/// drive, which is killed while the job runs. `FM_AGAIN` looks after the drive was plugged in again.
#[test]
fn pulled_drive() {
    let (Some(d), Ok(how)) = (drives(), std::env::var("FM_PULL")) else {
        return;
    };
    let work = d.join("plain").join(&how);
    let drive = d.join("pull");
    let (from, dst) = if how.ends_with("-to") {
        (work.join("src"), drive.join("dst"))
    } else {
        (drive.join("src"), work.join("dst"))
    };
    let whole = d.join("plain/whole");
    if std::env::var_os("FM_AGAIN").is_none() {
        let mut ops = open(&work.join("home"));
        let pid = std::env::var("FM_PID").unwrap();
        let watched = dst.clone();
        let killer = std::thread::spawn(move || {
            let staged = || {
                let all = fs::read_dir(&watched).into_iter().flatten().flatten();
                all.filter(|e| e.file_name().to_string_lossy().starts_with(".fm-tmp"))
                    .flat_map(|e| fs::read_dir(e.path()).into_iter().flatten().flatten())
                    .count()
            };
            for _ in 0..5000 {
                if staged() > 0 {
                    std::thread::sleep(Duration::from_millis(15));
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let kill = Command::new("kill").args(["-9", &pid]).status();
            assert!(kill.unwrap().success());
        });
        let kind = if how.starts_with("copy") {
            Kind::Copy
        } else {
            Kind::Move
        };
        let (done, notes) = job(&mut ops, kind, &dst, &[from.join("big"), from.join("dir")]);
        killer.join().unwrap();
        println!("    done: {done}");
        assert!(done < 2 && !notes.is_empty(), "weak test: pulled too late");
        return;
    }
    // Every item must be whole on at least one side, and nothing half may look like a file.
    let staging = |d: &Path| {
        let all = tree(d).into_keys();
        all.filter(|p| p.to_string_lossy().contains(".fm-tmp"))
            .count()
    };
    println!("    ours left on the drive: {}", staging(&drive));
    drop(open(&work.join("home")));
    assert_eq!(staging(&drive), 0, "half copies left on the drive");
    let (want, a, b) = (tree(&whole), tree(&from), tree(&dst));
    for item in ["big", "dir"] {
        let part = |t: &BTreeMap<PathBuf, Vec<u8>>| -> BTreeMap<_, _> {
            let all = t.clone().into_iter();
            all.filter(|(p, _)| p.starts_with(item)).collect()
        };
        let (want, a, b) = (part(&want), part(&a), part(&b));
        assert!(a == want || b == want, "{item} is on neither side");
        assert!(b.is_empty() || b == want, "{item} half arrived");
        assert!(how.starts_with("move") || a == want, "the original changed");
    }
}
