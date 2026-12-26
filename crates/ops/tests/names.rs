//! Many new names at once: chains, circles, undo, and killed at random points.
use ops::{Ops, TrashCfg};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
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
        let p = std::env::temp_dir().join(format!("names-{n}-{}", std::process::id()));
        fs::create_dir_all(p.join("d")).unwrap();
        Tmp(p)
    }
    fn dir(&self) -> PathBuf {
        self.0.join("d")
    }
    /// Each file holds its first name.
    fn put(&self, names: &str) {
        for n in names.split(' ') {
            fs::write(self.dir().join(n), n).unwrap();
        }
    }
    /// "name=what is in it", sorted.
    fn see(&self) -> String {
        see(&self.dir())
    }
    fn go(&self, ops: &mut Ops, list: &str) -> std::io::Result<usize> {
        ops.rename_many(&self.dir(), &pairs(list))
    }
}

fn see(dir: &Path) -> String {
    let all: BTreeMap<_, _> = fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(&p).unwrap_or("folder".into()))
        })
        .collect();
    let all: Vec<_> = all.iter().map(|(n, w)| format!("{n}={w}")).collect();
    all.join(" ")
}

fn pairs(list: &str) -> Vec<(OsString, OsString)> {
    let one = |p: &str| p.split_once('>').map(|(a, b)| (a.into(), b.into()));
    list.split(' ').map(|p| one(p).unwrap()).collect()
}

fn open(work: &Path) -> (Ops, Vec<String>) {
    let cfg = TrashCfg {
        home: work.join("trash"),
        uid: 1,
    };
    Ops::open(&work.join("j.db"), cfg).unwrap()
}

#[test]
fn swaps_and_takes_back() {
    let t = Tmp::new("swap");
    t.put("a b c d e x");
    let (mut ops, _) = open(&t.0);
    // A circle of two, a chain, and one that stays.
    let n = t.go(&mut ops, "a>b b>a c>d d>f x>x").unwrap();
    assert_eq!(n, 4);
    let new = "a=b b=a d=c e=e f=d x=x";
    assert_eq!(t.see(), new);
    let past = ops.history(5).unwrap().remove(0);
    assert_eq!(
        (&*past.kind, past.items, past.can_undo),
        ("rename", 4, true)
    );
    // The contents may change, also after a restart.
    fs::write(t.dir().join("f"), "longer").unwrap();
    drop(ops);
    let (mut ops, notes) = open(&t.0);
    assert_eq!(notes, [""; 0]);
    assert_eq!(ops.undo().unwrap(), "Undone: 4 new names");
    assert_eq!(t.see(), "a=a b=b c=c d=longer e=e x=x");
    assert!(ops.history(5).unwrap()[0].can_redo);
    assert_eq!(ops.redo().unwrap(), "Done again: 4 new names");
    assert_eq!(t.see(), "a=b b=a d=c e=e f=longer x=x");
    ops.undo().unwrap();
    assert!(ops.undo().is_err());
}

#[test]
fn all_or_nothing() {
    let t = Tmp::new("all");
    t.put("a b c d");
    fs::create_dir(t.dir().join("dir")).unwrap();
    let (mut ops, _) = open(&t.0);
    let old = t.see();
    let long = format!("a>1 b>{}", "x".repeat(256));
    for (list, why) in [
        ("a>b c>e", "“b” is there already"),
        ("a>e b>e", "same name"),
        ("a>e a>f", "same name"),
        ("a>e no>f", "“no”"),
        ("a>a", "no name would change"),
        ("a>1 b>x/y", "not a valid name"),
        ("a>1 b>..", "not a valid name"),
        // Only the drive knows how long a name may be. By then `a` has its new one.
        (&long, "All names are as before"),
    ] {
        let e = t.go(&mut ops, list).unwrap_err().to_string();
        assert!(e.contains(why), "{list:.20}: {e}");
        assert_eq!(t.see(), old, "{list:.20}");
    }
    assert!(ops.undo().is_err(), "nothing was done");

    // Folders too. An undo that can't do all of it does nothing.
    t.go(&mut ops, "dir>a a>dir b>z").unwrap();
    let new = t.see();
    t.put("b");
    let e = ops.undo().unwrap_err().to_string();
    assert!(e.contains("“b” is there already"), "{e}");
    assert_eq!(t.see(), new.replace("c=c", "b=b c=c"));
    fs::remove_file(t.dir().join("b")).unwrap();
    // Another file under the new name is not touched.
    fs::rename(t.dir().join("z"), t.0.join("away")).unwrap();
    fs::write(t.dir().join("z"), "a stranger").unwrap();
    let group = ops.history(1).unwrap()[0].group;
    let e = ops.undo_group(group).unwrap_err().to_string();
    assert!(e.contains("another item now"), "{e}");
    fs::rename(t.0.join("away"), t.dir().join("z")).unwrap();
    ops.undo_group(group).unwrap();
    assert_eq!(t.see(), old);
}

const N: usize = 400;

/// Runs inside the child: turns all names round by one, takes it back, and again.
#[test]
fn crash_worker() {
    let Some(work) = std::env::var_os("NAMES_WORK").map(PathBuf::from) else {
        return;
    };
    let (mut ops, _) = open(&work);
    let list: Vec<(OsString, OsString)> = (0..N)
        .map(|i| (format!("f{i}").into(), format!("f{}", (i + 1) % N).into()))
        .collect();
    loop {
        ops.rename_many(&work.join("d"), &list).unwrap();
        ops.undo().unwrap();
        ops.redo().unwrap();
        ops.undo().unwrap();
    }
}

#[test]
fn killed_at_any_point() {
    let t = Tmp::new("crash");
    let names = |by: usize| {
        let mut all: Vec<_> = (0..N).map(|i| format!("f{}=f{i}", (i + by) % N)).collect();
        all.sort_by(|a, b| a.split('=').next().cmp(&b.split('=').next()));
        all.join(" ")
    };
    t.put(
        &(0..N)
            .map(|i| format!("f{i}"))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let (old, new) = (names(0), names(1));
    let mut cut = 0;
    for round in 0..40u64 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["crash_worker", "--exact"])
            .env("NAMES_WORK", &t.0)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(30 + round * 7 % 90));
        child.kill().unwrap();
        child.wait().unwrap();
        let (mut ops, notes) = open(&t.0);
        cut += usize::from(!notes.is_empty());
        let now = t.see();
        // Either all old, or it was finished, and then it can be undone.
        if now == new {
            ops.undo().unwrap();
        }
        assert_eq!(t.see(), old, "round {round}: {notes:?}");
    }
    assert!(cut > 5, "only {cut} were cut off in the middle");
}
