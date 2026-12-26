//! Two folders compared: random trees against a plain comparison, and what must never be "same".
use search::{compare, compare_up_to, Compare, Compared, Going};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{symlink, PermissionsExt},
        net::UnixListener,
    },
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, SystemTime},
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tmp(n: &str) -> Tmp {
    let p = std::env::temp_dir().join(format!("compare-{n}-{}", std::process::id()));
    fs::create_dir_all(p.join("l")).unwrap();
    fs::create_dir_all(p.join("r")).unwrap();
    Tmp(p)
}
impl Tmp {
    fn go(&self, contents: bool) -> Compared {
        let (l, r) = (self.0.join("l"), self.0.join("r"));
        compare(&l, &r, contents, &AtomicBool::new(false), &Going::default()).unwrap()
    }
    /// The same file on both sides, `apart` seconds from each other.
    fn both(&self, name: &str, left: &str, right: &str, apart: u64) {
        for (side, text, more) in [("l", left, 0), ("r", right, apart)] {
            let p = self.0.join(side).join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            put(&p, text.as_bytes(), more);
        }
    }
}
fn put(p: &Path, bytes: &[u8], time: u64) {
    fs::write(p, bytes).unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + time);
    let f = fs::File::options().write(true).open(p).unwrap();
    f.set_modified(time).unwrap();
}
fn states(c: &Compared) -> BTreeMap<PathBuf, Compare> {
    c.entries
        .iter()
        .map(|e| (e.path.clone(), e.state))
        .collect()
}

/// What `compare` should say, the simple way.
fn plain(l: &Path, r: &Path, below: &Path, contents: bool, out: &mut BTreeMap<PathBuf, Compare>) {
    let names = |p: &Path| -> BTreeSet<_> {
        let all = fs::read_dir(p.join(below)).unwrap();
        all.map(|e| e.unwrap().file_name()).collect()
    };
    let (ln, rn) = (names(l), names(r));
    for name in ln.union(&rn) {
        let path = below.join(name);
        let (a, b) = (l.join(&path), r.join(&path));
        let state = match (a.symlink_metadata(), b.symlink_metadata()) {
            (Ok(_), Err(_)) => Compare::OnlyLeft,
            (Err(_), _) => Compare::OnlyRight,
            (Ok(x), Ok(y)) if x.is_dir() && y.is_dir() => {
                plain(l, r, &path, contents, out);
                continue;
            }
            (Ok(x), Ok(y)) => {
                let same = x.file_type() == y.file_type()
                    && if x.is_symlink() {
                        fs::read_link(&a).unwrap() == fs::read_link(&b).unwrap()
                    } else if contents {
                        fs::read(&a).unwrap() == fs::read(&b).unwrap()
                    } else {
                        x.len() == y.len() && x.modified().unwrap() == y.modified().unwrap()
                    };
                match same {
                    true => Compare::Same,
                    false => Compare::Changed,
                }
            }
        };
        out.insert(path, state);
    }
}

#[test]
fn random_trees_agree_with_a_plain_comparison() {
    let t = tmp("random");
    let mut seed = 9u64;
    let mut any = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let sides = [t.0.join("l"), t.0.join("r")];
    let mut dirs = vec![PathBuf::new()];
    for i in 0..900 {
        let mut name = OsStr::from_bytes([&b"n"[..], b"\xff\n", b".h"][any(3)]).to_owned();
        name.push(i.to_string());
        let path = dirs[any(dirs.len())].join(name);
        let how = any(10);
        let folder = any(6) == 0;
        for (i, side) in sides.iter().enumerate() {
            let p = side.join(&path);
            // 0 and 1: on one side only. The folder it belongs in may be missing as well.
            if how == i || !p.parent().unwrap().is_dir() {
                continue;
            }
            if folder && !(how == 2 && i == 1) {
                fs::create_dir(&p).unwrap();
                continue;
            }
            let other = i == 1 && how == 3;
            match how % 4 {
                2 => symlink(if other { "/a" } else { "/b" }, &p).unwrap(),
                _ => {
                    // Longer than one piece now and then.
                    let len = if how == 9 { (1 << 20) + 7 } else { how * 50 };
                    let mut bytes = vec![7u8; len];
                    if i == 1 && (how == 5 || how == 9) {
                        *bytes.last_mut().unwrap() = 8;
                    }
                    let time = if i == 1 && how == 7 { 1 } else { 0 };
                    put(&p, &bytes, time);
                }
            }
        }
        if folder {
            dirs.push(path);
        }
    }
    for contents in [false, true] {
        let got = t.go(contents);
        let mut want = BTreeMap::new();
        plain(&sides[0], &sides[1], Path::new(""), contents, &mut want);
        assert_eq!(states(&got), want);
        assert_eq!(got.entries.len(), want.len());
        assert!(!got.partial());
        for s in [
            Compare::Same,
            Compare::Changed,
            Compare::OnlyLeft,
            Compare::OnlyRight,
        ] {
            let n = want.values().filter(|w| **w == s).count();
            assert!(n > 10, "{s:?} only {n} times, the test says little");
        }
    }
}

#[test]
fn times_and_contents() {
    let t = tmp("times");
    t.both("equal", "one", "one", 0);
    t.both("two seconds", "one", "one", 2);
    t.both("three seconds", "one", "one", 3);
    // Neither size nor time gives it away.
    t.both("hidden change", "one", "two", 0);
    let at = |c: &Compared, n: &str| states(c)[Path::new(n)];
    let exact = t.go(false);
    assert!(!exact.loose);
    assert_eq!(at(&exact, "equal"), Compare::Same);
    assert_eq!(at(&exact, "two seconds"), Compare::Changed);
    assert_eq!(at(&exact, "hidden change"), Compare::Same);
    let (l, r) = (t.0.join("l"), t.0.join("r"));
    let (go, stop) = (Going::default(), AtomicBool::new(false));
    let loose = compare_up_to(99, Some(2), [&l, &r], false, &stop, &go).unwrap();
    assert!(loose.loose);
    assert_eq!(at(&loose, "two seconds"), Compare::Same);
    assert_eq!(at(&loose, "three seconds"), Compare::Changed);
    let contents = t.go(true);
    assert_eq!(at(&contents, "three seconds"), Compare::Same);
    assert_eq!(at(&contents, "hidden change"), Compare::Changed);
}

#[test]
fn folders_on_one_side_and_mixed_kinds() {
    let t = tmp("kinds");
    let (l, r) = (t.0.join("l"), t.0.join("r"));
    fs::create_dir_all(l.join("only/deep")).unwrap();
    fs::write(l.join("only/deep/f"), [0; 70]).unwrap();
    fs::write(l.join("only/g"), [0; 30]).unwrap();
    fs::create_dir(l.join("mixed")).unwrap();
    fs::write(l.join("mixed/x"), [0; 5]).unwrap();
    fs::write(r.join("mixed"), "text").unwrap();
    let _a = UnixListener::bind(l.join("socket")).unwrap();
    let _b = UnixListener::bind(r.join("socket")).unwrap();
    for p in [
        l.join(".Trash-1000"),
        r.join(".fm-tmp-1-a"),
        l.join("lost+found"),
    ] {
        fs::create_dir(p).unwrap();
    }
    let c = t.go(true);
    let names: Vec<_> = c.entries.iter().map(|e| e.path.to_str().unwrap()).collect();
    assert_eq!(names, ["mixed", "only", "socket"]);
    let [mixed, only, socket] = &c.entries[..] else {
        unreachable!()
    };
    assert_eq!(mixed.state, Compare::Changed);
    assert_eq!(mixed.why, "Left a folder, right a file");
    let side = only.left.as_ref().unwrap();
    assert_eq!(
        (only.state, side.size, side.items),
        (Compare::OnlyLeft, 100, 3)
    );
    assert_eq!(socket.state, Compare::Same);
}

#[test]
fn what_was_not_read_is_never_the_same() {
    let t = tmp("unread");
    t.both("shut/a", "one", "one", 0);
    t.both("file", "one", "one", 0);
    t.both("fine", "one", "one", 0);
    let (l, r) = (t.0.join("l"), t.0.join("r"));
    fs::create_dir_all(l.join("alone/shut")).unwrap();
    let shut = [r.join("shut"), l.join("file"), l.join("alone/shut")];
    let set = |mode| {
        for p in &shut {
            fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    set(0);
    let got = t.go(true);
    set(0o755);
    if fs::read_to_string("/proc/self/status")
        .unwrap()
        .contains("CapEff:\t0000000000000000")
    {
        let s = states(&got);
        for p in ["shut", "file", "alone/shut"] {
            assert_eq!(s[Path::new(p)], Compare::Unreadable, "{p}");
        }
        assert_eq!(s[Path::new("fine")], Compare::Same);
        assert_eq!(s[Path::new("alone")], Compare::OnlyLeft);
        assert!(got.partial());
    }
    // Stopped before anything, and full after one.
    let (go, stop) = (Going::default(), AtomicBool::new(true));
    let c = compare(&l, &r, true, &stop, &go).unwrap();
    assert!(c.stopped && c.partial());
    assert!(c.entries.iter().all(|e| e.state != Compare::Same));
    let stop = AtomicBool::new(false);
    let c = compare_up_to(1, None, [&l, &r], true, &stop, &go).unwrap();
    assert!(c.limited && c.partial());
}

#[test]
fn folders_that_can_not_be_compared() {
    let t = tmp("refused");
    let (l, r) = (t.0.join("l"), t.0.join("r"));
    fs::create_dir(l.join("in")).unwrap();
    fs::write(r.join("file"), "").unwrap();
    symlink(&l, t.0.join("again")).unwrap();
    let no = |a: &Path, b: &Path| {
        compare(a, b, false, &AtomicBool::new(false), &Going::default()).unwrap_err()
    };
    assert!(no(&l, &t.0.join("again")).contains("the same folder"));
    assert!(no(&l, &l.join("in")).contains("inside the other"));
    assert!(no(&l.join("in"), &l).contains("inside the other"));
    assert!(no(&l, &r.join("file")).contains("not a folder"));
    assert!(no(&l, &r.join("gone")).contains("not there"));
    assert!(no(&l, Path::new("/proc")).contains("left alone"));
}
