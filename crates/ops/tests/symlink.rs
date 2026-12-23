//! Symlink and swap attacks: a hostile or racing neighbour must not be able to
//! make an operation read, write or delete anywhere outside what the user chose.
use ops::{Ops, Policy, TrashCfg};
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

static NO: AtomicBool = AtomicBool::new(false);

struct Env {
    root: PathBuf,
    ops: Ops,
}
impl Env {
    fn new(tag: &str) -> Env {
        let root = std::env::temp_dir().join(format!("sym-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["src", "dst", "outside"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let cfg = TrashCfg {
            home: root.join("trash"),
            uid: rustix::process::getuid().as_raw(),
        };
        let (ops, _) = Ops::open(&root.join("j.db"), cfg).unwrap();
        Env { root, ops }
    }
    fn p(&self, s: &str) -> PathBuf {
        self.root.join(s)
    }
    fn w(&self, s: &str, c: &str) {
        let p = self.p(s);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }
}
impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn count(p: &Path) -> usize {
    fs::read_dir(p).map_or(0, |d| d.count())
}

#[test]
fn merge_does_not_write_through_a_symlink_planted_in_the_destination() {
    let mut e = Env::new("plant");
    e.w("src/d/sub/x", "payload");
    fs::create_dir_all(e.p("dst/d")).unwrap();
    symlink(e.p("outside"), e.p("dst/d/sub")).unwrap();
    e.ops
        .copy(&e.p("src/d"), &e.p("dst"), Policy::Merge, &NO)
        .unwrap();
    assert_eq!(count(&e.p("outside")), 0, "wrote through the link");
    assert_eq!(
        fs::read_to_string(e.p("dst/d/sub (copy)/x")).unwrap(),
        "payload"
    );
    assert!(fs::symlink_metadata(e.p("dst/d/sub")).unwrap().is_symlink());
}

#[test]
fn replace_and_trash_treat_a_link_as_the_item_not_its_target() {
    let mut e = Env::new("replace");
    e.w("outside/precious", "keep me");
    e.w("src/d/f", "new");
    fs::create_dir_all(e.p("dst/d")).unwrap();
    symlink(e.p("outside"), e.p("dst/d/link")).unwrap();
    e.ops
        .copy(&e.p("src/d"), &e.p("dst"), Policy::Replace, &NO)
        .unwrap();
    assert_eq!(
        fs::read_to_string(e.p("outside/precious")).unwrap(),
        "keep me"
    );
    e.ops.trash(&e.p("dst/d")).unwrap();
    assert_eq!(
        fs::read_to_string(e.p("outside/precious")).unwrap(),
        "keep me"
    );
}

#[test]
fn a_symlinked_folder_in_the_source_is_copied_as_a_link_never_entered() {
    let mut e = Env::new("srclink");
    e.w("outside/secret", "do not copy");
    e.w("src/d/a", "a");
    symlink(e.p("outside"), e.p("src/d/link")).unwrap();
    let d = e
        .ops
        .copy(&e.p("src/d"), &e.p("dst"), Policy::Skip, &NO)
        .unwrap()
        .dest
        .unwrap();
    assert!(fs::symlink_metadata(d.join("link")).unwrap().is_symlink());
    assert!(!d.join("link/secret").exists() || fs::read_link(d.join("link")).is_ok());
    assert_eq!(count(&e.p("outside")), 1);
    // moving and permanent delete across such a tree never reach the target either
    e.ops.delete_permanently(&e.p("src/d")).unwrap();
    assert_eq!(
        fs::read_to_string(e.p("outside/secret")).unwrap(),
        "do not copy"
    );
}

#[test]
fn staging_names_are_unguessable_so_planted_links_do_nothing() {
    let mut e = Env::new("stage");
    e.w("src/a", "A");
    for n in [
        ".fm-tmp-1",
        ".fm-tmp-1-0000000000000000",
        ".fm-tmp-2-0000000000000000",
    ] {
        symlink(e.p("outside"), e.p("dst").join(n)).unwrap();
    }
    e.ops
        .copy(&e.p("src/a"), &e.p("dst"), Policy::Skip, &NO)
        .unwrap();
    assert_eq!(count(&e.p("outside")), 0);
    assert_eq!(fs::read_to_string(e.p("dst/a")).unwrap(), "A");
}

/// One thread keeps swapping a folder for a symlink to `outside` while we copy.
fn flip(dir: PathBuf, link_to: PathBuf, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let _ = fs::remove_dir_all(&dir);
            let _ = symlink(&link_to, &dir);
            let _ = fs::remove_file(&dir);
            let _ = fs::create_dir(&dir);
        }
    })
}

#[test]
fn racing_swap_in_the_destination_never_writes_outside() {
    let mut e = Env::new("racedst");
    e.w("src/d/sub/x", "payload");
    e.w("src/d/sub/y", "payload");
    e.w("src/d/top", "payload");
    let stop = Arc::new(AtomicBool::new(false));
    let t = flip(e.p("dst/d/sub"), e.p("outside"), stop.clone());
    fs::create_dir_all(e.p("dst/d")).unwrap();
    for _ in 0..400 {
        let _ = e.ops.copy(&e.p("src/d"), &e.p("dst"), Policy::Merge, &NO);
        let _ = e
            .ops
            .copy(&e.p("src/d"), &e.p("dst"), Policy::KeepBoth, &NO);
    }
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
    assert_eq!(
        count(&e.p("outside")),
        0,
        "an operation wrote through a swapped-in link"
    );
}

#[test]
fn racing_swap_in_the_source_never_copies_from_outside() {
    let mut e = Env::new("racesrc");
    e.w("outside/secret", "TOP SECRET");
    for i in 0..30 {
        e.w(&format!("src/d/sub/x{i}"), "ok"); // more reads in the window between check and use
    }
    let stop = Arc::new(AtomicBool::new(false));
    let t = flip(e.p("src/d/sub"), e.p("outside"), stop.clone());
    for i in 0..4000 {
        let dst = e.p("dst").join(format!("r{i}"));
        fs::create_dir_all(&dst).unwrap();
        let _ = e.ops.copy(&e.p("src/d"), &dst, Policy::Skip, &NO);
    }
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
    // `secret` is only reachable by following the swapped-in link.
    fn find(p: &Path) -> bool {
        fs::read_dir(p).is_ok_and(|d| {
            d.flatten().any(|e| {
                let q = e.path();
                let m = fs::symlink_metadata(&q).unwrap();
                (!m.is_dir() && q.file_name().unwrap() == "secret") || (m.is_dir() && find(&q))
            })
        })
    }
    assert!(
        !find(&e.p("dst")),
        "copied a file that is only reachable through a link"
    );
}

#[test]
fn a_planted_or_loose_drive_trash_is_refused_and_the_file_stays() {
    // /dev/shm is a different drive from the temp dir, so its top folder gets its own trash.
    let top = PathBuf::from(format!("/dev/shm/sym-trash-{}", std::process::id()));
    fs::create_dir_all(&top).unwrap();
    let uid = 4_242_001; // names the folder only; nothing else uses it
    let mut e = Env::new("trash");
    e.ops = Ops::open(
        &e.p("j2.db"),
        TrashCfg {
            home: e.p("trash"),
            uid,
        },
    )
    .unwrap()
    .0;
    // The drive's top is /dev/shm itself: plant the per-drive trash name there.
    let planted = PathBuf::from(format!("/dev/shm/.Trash-{uid}"));
    let _ = fs::remove_dir_all(&planted);
    let _ = fs::remove_file(&planted);
    fs::write(top.join("f"), "x").unwrap();

    symlink(e.p("outside"), &planted).unwrap();
    assert!(
        e.ops.trash(&top.join("f")).is_err(),
        "used a symlinked trash folder"
    );
    assert!(top.join("f").exists());
    assert_eq!(count(&e.p("outside")), 0);
    fs::remove_file(&planted).unwrap();

    fs::create_dir(&planted).unwrap();
    fs::set_permissions(
        &planted,
        std::os::unix::fs::PermissionsExt::from_mode(0o777),
    )
    .unwrap();
    assert!(
        e.ops.trash(&top.join("f")).is_err(),
        "used a trash folder open to others"
    );
    assert!(top.join("f").exists());
    fs::remove_dir(&planted).unwrap();

    // a correct one is created by us, private, and works
    e.ops.trash(&top.join("f")).unwrap();
    let m = fs::metadata(&planted).unwrap();
    assert_eq!(m.mode() & 0o777, 0o700);
    assert!(!top.join("f").exists());
    fs::remove_dir_all(&planted).unwrap();
    fs::remove_dir_all(&top).unwrap();
}
