//! Files with the same contents: compared with a plain search that reads everything.
use search::{copies, Ask, Copies, Going};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tmp(n: &str) -> Tmp {
    let p = std::env::temp_dir().join(format!("copies-{n}-{}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    Tmp(p)
}
fn put(root: &Path, name: &str, what: impl AsRef<[u8]>) {
    let p = root.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, what).unwrap();
}
fn ask(root: &Path) -> Ask {
    Ask {
        root: root.to_owned(),
        hidden: false,
        least: 0,
        trash: root.join("Trash"),
    }
}
fn go(a: &Ask) -> Copies {
    copies(a, &AtomicBool::new(false), &Going::default()).unwrap()
}
fn names(c: &Copies) -> Vec<String> {
    let one = |g: &search::Group| {
        let all = g.files.iter().map(|f| f.path.to_str().unwrap());
        all.collect::<Vec<_>>().join(" ")
    };
    c.groups.iter().map(one).collect()
}

#[test]
fn finds_what_a_plain_search_finds() {
    let t = tmp("random");
    let mut seed = 3u64;
    let mut any = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    // Around the size of the part that is read first; they differ at the start, at the end, or not.
    let sizes = [0, 1, 10, 65_535, 65_536, 65_537, 200_000];
    let mut plain: BTreeMap<Vec<u8>, Vec<String>> = BTreeMap::new();
    for i in 0..400 {
        let mut what = vec![7u8; sizes[any(sizes.len())]];
        if !what.is_empty() && any(3) > 0 {
            let at = [0, what.len() - 1][any(2)];
            what[at] = any(4) as u8;
        }
        let name = format!("{}/{}/f{i}", any(3), any(3));
        put(&t.0, &name, &what);
        plain.entry(what).or_default().push(name);
    }
    let mut want: Vec<Vec<String>> = plain
        .into_iter()
        .filter(|(what, all)| !what.is_empty() && all.len() > 1)
        .map(|(_, mut all)| {
            all.sort();
            all
        })
        .collect();
    want.sort();
    let found = go(&ask(&t.0));
    let mut got: Vec<Vec<String>> = names(&found)
        .iter()
        .map(|g| {
            let mut all: Vec<String> = g.split(' ').map(str::to_owned).collect();
            all.sort();
            all
        })
        .collect();
    got.sort();
    assert_eq!(got, want);
    assert!(want.len() > 20, "{}", want.len());
    let spare: Vec<u64> = found.groups.iter().map(|g| g.spare()).collect();
    assert!(spare.is_sorted_by(|a, b| a >= b), "{spare:?}");
    assert_eq!(
        (found.looked, found.skipped, found.stopped),
        (400, 0, false)
    );
}

#[test]
fn what_is_left_alone() {
    let t = tmp("rules");
    let r = &t.0;
    for n in [
        "a",
        "b",
        ".hidden",
        ".git/x",
        "sub/node_modules/x",
        "Trash/files/x",
        ".fm-tmp-1/x",
    ] {
        put(r, n, "same");
    }
    symlink("a", r.join("link")).unwrap();
    symlink(".", r.join("round")).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        r.join("pipe"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    // One file with two names is no copy of itself, and is no saving either.
    fs::hard_link(r.join("a"), r.join("a2")).unwrap();
    put(r, "single", "alone!");
    fs::hard_link(r.join("single"), r.join("single2")).unwrap();
    let found = go(&ask(r));
    assert_eq!(names(&found), ["a b"]);
    assert_eq!(
        found.groups[0]
            .files
            .iter()
            .map(|f| f.linked)
            .collect::<Vec<_>>(),
        [true, false]
    );
    assert_eq!(found.groups[0].spare(), 4);
    let mut a = ask(r);
    a.hidden = true;
    assert_eq!(names(&go(&a)), [".hidden a b"]);
    a.least = 5;
    assert_eq!(names(&go(&a)), [""; 0]);

    put(r, "c", "same");
    fs::set_permissions(r.join("c"), fs::Permissions::from_mode(0o0)).unwrap();
    let found = go(&ask(r));
    // The super-user can read it.
    if fs::read(r.join("c")).is_err() {
        assert_eq!((names(&found), found.skipped), (vec!["a b".to_owned()], 1));
    }
    let stop = AtomicBool::new(true);
    assert!(copies(&ask(r), &stop, &Going::default()).unwrap().stopped);
    assert!(copies(&ask(&r.join("gone")), &stop, &Going::default()).is_err());
}

/// Stopped while a large file is read: soon over, and nothing half read counts.
#[test]
fn stops_while_reading() {
    let t = tmp("stop");
    for n in ["a", "b"] {
        let f = fs::File::create(t.0.join(n)).unwrap();
        f.set_len(40 << 30).unwrap();
    }
    let (stop, going) = (AtomicBool::new(false), Going::default());
    std::thread::scope(|s| {
        let work = s.spawn(|| copies(&ask(&t.0), &stop, &going).unwrap());
        while going.read.load(Relaxed) < 10 << 20 {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        stop.store(true, Relaxed);
        let found = work.join().unwrap();
        assert!(found.stopped && found.groups.is_empty());
    });
}
