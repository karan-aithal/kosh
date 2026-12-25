//! Saving a changed text. These tests replace and trash files: run them in the sandbox described
//! in PROGRESS.md.
use ops::{may_edit, Ops, TrashCfg};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

struct Place(PathBuf);
impl Drop for Place {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn place(name: &str) -> (Place, Ops) {
    let root = std::env::temp_dir().join(format!("fm-save-{name}-{}", std::process::id()));
    fs::create_dir_all(root.join("w")).unwrap();
    let mut cfg = TrashCfg::for_user();
    cfg.home = root.join("Trash");
    let ops = Ops::open(&root.join("journal.db"), cfg).unwrap().0;
    (Place(root), ops)
}

fn names(d: &Path) -> Vec<String> {
    let all = fs::read_dir(d).into_iter().flatten();
    let mut all: Vec<_> = all
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    all.sort();
    all
}

#[test]
fn saves_and_takes_back() {
    let (p, mut ops) = place("back");
    let f = p.0.join("w/a b.txt");
    fs::write(&f, "old").unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o640)).unwrap();
    let r = ops.save(&f, b"old", b"new and longer").unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(fs::read(&f).unwrap(), b"new and longer");
    assert_eq!(f.metadata().unwrap().mode() & 0o7777, 0o640);
    assert_eq!(names(&p.0.join("w")), ["a b.txt"]);
    assert_eq!(names(&p.0.join("Trash/files")), ["a b.txt"]);

    ops.save(&f, b"new and longer", b"").unwrap();
    ops.undo().unwrap();
    assert_eq!(fs::read(&f).unwrap(), b"new and longer");
    ops.undo().unwrap();
    assert_eq!(fs::read(&f).unwrap(), b"old");
    ops.redo().unwrap();
    assert_eq!(fs::read(&f).unwrap(), b"new and longer");
    // Not over something newer.
    fs::write(&f, "by another").unwrap();
    assert!(ops.undo().is_err());
    assert_eq!(fs::read(&f).unwrap(), b"by another");
}

#[test]
fn refuses_what_has_changed() {
    let (p, mut ops) = place("changed");
    let f = p.0.join("w/a.txt");
    for now in ["olx", "old and more", "ol", ""] {
        fs::write(&f, now).unwrap();
        let e = ops.save(&f, b"old", b"mine").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData, "{now}");
        assert_eq!(fs::read_to_string(&f).unwrap(), now);
    }
    // Written again with the same text: nothing would be lost.
    fs::write(&f, "old").unwrap();
    ops.save(&f, b"old", b"mine").unwrap();
    fs::remove_file(&f).unwrap();
    let e = ops.save(&f, b"mine", b"x").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    assert!(!f.exists());
    assert_eq!(names(&p.0.join("w")), [""; 0]);
}

#[test]
fn refuses_what_would_lose_something() {
    let (p, mut ops) = place("lose");
    let w = p.0.join("w");
    let f = w.join("a.txt");
    fs::write(&f, "old").unwrap();
    symlink("a.txt", w.join("link")).unwrap();
    assert!(ops.save(&w.join("link"), b"old", b"x").is_err());
    assert!(w.join("link").is_symlink());
    fs::hard_link(&f, w.join("second")).unwrap();
    assert!(ops.save(&f, b"old", b"x").is_err());
    assert!(may_edit(&File::open(&f).unwrap()).is_err());
    fs::remove_file(w.join("second")).unwrap();
    assert!(may_edit(&File::open(&f).unwrap()).is_ok());
    fs::set_permissions(&f, fs::Permissions::from_mode(0o444)).unwrap();
    assert!(ops.save(&f, b"old", b"x").is_err());
    assert_eq!(fs::read(&f).unwrap(), b"old");
    assert_eq!(names(&w), ["a.txt", "link"]);
}

/// While another program writes to it again and again, each save either sees that or is seen.
#[test]
fn nobody_is_overwritten_unseen() {
    let (p, mut ops) = place("race");
    let f = p.0.join("w/a.txt");
    fs::write(&f, "0").unwrap();
    let (other, new) = (f.clone(), p.0.join("w/new"));
    let stop = Arc::new(AtomicBool::new(false));
    let end = stop.clone();
    let writer = std::thread::spawn(move || {
        let mut i = 0;
        while !end.load(Relaxed) {
            i += 1;
            fs::write(&new, format!("other {i}")).unwrap();
            fs::rename(&new, &other).unwrap();
            // Now and then quick, so that it hits every moment of a save.
            std::thread::sleep(Duration::from_micros(i * 37 % 900));
        }
        format!("other {i}")
    });
    let (mut saved, mut refused) = (vec![], 0);
    for _ in 0..1500 {
        let old = fs::read(&f).unwrap();
        match ops.save(&f, &old, format!("mine {}", saved.len()).as_bytes()) {
            Ok(_) => saved.push(old),
            Err(e) => {
                assert_eq!(e.kind(), ErrorKind::InvalidData, "{e}");
                refused += 1;
            }
        }
    }
    stop.store(true, Relaxed);
    let theirs = writer.join().unwrap();
    println!("{} saved, {refused} refused", saved.len());
    assert!(!saved.is_empty() && refused > 0);
    let last = fs::read_to_string(&f).unwrap();
    assert!(last == theirs || last.starts_with("mine"), "{last}");
    // What each save replaced is in the trash, and is what it had read.
    let trash = p.0.join("Trash/files");
    let mut kept: Vec<_> = names(&trash)
        .iter()
        .map(|n| fs::read(trash.join(n)).unwrap())
        .collect();
    kept.sort();
    saved.sort();
    assert_eq!(kept, saved, "{refused} refused");
}
