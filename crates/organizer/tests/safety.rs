use organizer::{At, Category, Drive, Fate, Item, Move};
use std::{
    fs,
    io::ErrorKind,
    os::unix::{
        ffi::OsStrExt,
        fs::{symlink, MetadataExt},
    },
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

struct Tmp(PathBuf);
impl Tmp {
    fn new(n: &str) -> Self {
        let p = std::env::temp_dir().join(format!("org-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// As it was reviewed: this file into this folder.
fn plan(t: &Tmp, file: impl AsRef<Path>, folder: &str) -> std::io::Result<Move> {
    let m = fs::metadata(t.0.join(&file))?;
    let item = Item {
        path: file.as_ref().into(),
        size: m.len(),
        mtime: m.mtime(),
    };
    let groups = [(&[item][..], 0.into())];
    let go = AtomicBool::new(false);
    let cats = [Category::new(folder)];
    match Drive::open(&t.0)?.arrange(&groups, &cats, &go)?.remove(0).1 {
        Fate::Moves(mut m) => Ok(m.remove(0)),
        f => Err(std::io::Error::other(format!("{f:?}"))),
    }
}

#[test]
fn moves_and_undoes_even_odd_names() {
    let t = Tmp::new("ok");
    let mut odd = Path::new(std::ffi::OsStr::from_bytes(b"in\nv\xff.pdf"));
    // NTFS cannot store invalid UTF-8.
    if fs::write(t.0.join(odd), "x").is_err() {
        odd = Path::new("in v.pdf");
        fs::write(t.0.join(odd), "x").unwrap();
    }
    let d = Drive::open(&t.0).unwrap();
    let m = plan(&t, odd, "Documents/Invoices").unwrap();
    assert!(t.0.join(odd).exists(), "planning must not touch files");
    let new = d.missing(Path::new("Documents/Invoices")).unwrap();
    assert_eq!(
        new,
        [Path::new("Documents"), Path::new("Documents/Invoices")]
    );
    // As it comes back from a journal.
    let m = Move::from_mark(m.from.clone(), m.to.clone(), &m.mark()).unwrap();
    assert_eq!(d.find(&m).unwrap(), At::From);
    d.go(&m).unwrap();
    assert!(t.0.join("Documents/Invoices").join(odd).exists());
    assert_eq!(d.find(&m).unwrap(), At::To);
    assert!(!d.remove_empty(Path::new("Documents/Invoices")).unwrap());
    d.go_back(&m).unwrap();
    assert!(t.0.join(odd).exists());
    for f in new.iter().rev() {
        assert!(d.remove_empty(f).unwrap());
    }
    assert!(!t.0.join("Documents").exists());
}

#[test]
fn never_overwrites() {
    let t = Tmp::new("clash");
    fs::create_dir(t.0.join("D")).unwrap();
    fs::write(t.0.join("a"), "new").unwrap();
    let d = Drive::open(&t.0).unwrap();
    let m = plan(&t, "a", "D").unwrap();
    // It came after the review.
    fs::write(t.0.join("D/a"), "old").unwrap();
    assert_eq!(d.go(&m).unwrap_err().kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read_to_string(t.0.join("D/a")).unwrap(), "old");
    assert!(t.0.join("a").exists());
    // The same on the way back.
    fs::remove_file(t.0.join("D/a")).unwrap();
    d.go(&m).unwrap();
    fs::write(t.0.join("a"), "newer").unwrap();
    assert_eq!(d.go_back(&m).unwrap_err().kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read_to_string(t.0.join("a")).unwrap(), "newer");
    assert_eq!(fs::read_to_string(t.0.join("D/a")).unwrap(), "new");
}

#[test]
fn refuses_escape_symlink_and_bad_category() {
    let (t, out) = (Tmp::new("esc"), Tmp::new("out"));
    fs::write(t.0.join("a"), "x").unwrap();
    let d = Drive::open(&t.0).unwrap();
    for bad in ["../x", "/etc"] {
        assert!(plan(&t, "a", bad).is_err());
        let m = plan(&t, "a", "D").unwrap();
        let to = Path::new(bad).join("a");
        let m = Move::from_mark(m.from.clone(), to, &m.mark()).unwrap();
        assert!(d.go(&m).is_err(), "{bad}");
    }
    let m = plan(&t, "a", "Link").unwrap();
    // It came after the review.
    symlink(&out.0, t.0.join("Link")).unwrap();
    assert!(plan(&t, "a", "Link").is_err());
    assert!(d.go(&m).is_err());
    assert!(fs::read_dir(&out.0).unwrap().next().is_none());
    assert!(t.0.join("a").exists());
    assert!(!d.remove_empty(Path::new("Link")).unwrap());
    assert!(out.0.exists());
}

#[test]
fn refuses_file_changed_after_review() {
    let t = Tmp::new("chg");
    fs::write(t.0.join("a"), "x").unwrap();
    let d = Drive::open(&t.0).unwrap();
    let m = plan(&t, "a", "D").unwrap();
    fs::write(t.0.join("a"), "longer").unwrap();
    assert!(d.go(&m).is_err());
    assert_eq!(d.find(&m).unwrap(), At::Neither);
    assert!(t.0.join("a").exists());
}

#[test]
fn undo_leaves_edited_files_and_repairs_half_done_moves() {
    let t = Tmp::new("half");
    fs::write(t.0.join("a"), "x").unwrap();
    let d = Drive::open(&t.0).unwrap();
    let m = plan(&t, "a", "D").unwrap();
    d.go(&m).unwrap();
    fs::write(t.0.join("D/a"), "edited").unwrap();
    assert!(d.go_back(&m).is_err());
    assert_eq!(fs::read_to_string(t.0.join("D/a")).unwrap(), "edited");

    // As if the link fallback was killed before it removed the old name.
    let half = |name: &str| {
        fs::write(t.0.join(name), "keep").unwrap();
        let m = plan(&t, name, "D").unwrap();
        fs::hard_link(t.0.join(name), t.0.join("D").join(name)).unwrap();
        assert_eq!(d.find(&m).unwrap(), At::Both);
        m
    };
    let read = |p: &str| fs::read_to_string(t.0.join(p)).unwrap_or_default();
    let m = half("b");
    assert_eq!(d.finish(&m).unwrap(), At::To);
    assert_eq!([read("b"), read("D/b")], ["", "keep"]);
    let m = half("c");
    assert_eq!(d.finish(&m.back()).unwrap(), At::To);
    assert_eq!([read("c"), read("D/c")], ["keep", ""]);
    // Another file with the same words is no half of it.
    fs::write(t.0.join("D/c"), "keep").unwrap();
    assert_eq!(d.finish(&m).unwrap(), At::From);
    assert_eq!([read("c"), read("D/c")], ["keep", "keep"]);
}

/// Needs a second filesystem mounted at $CROSS_MOUNT/other; see testing.md.
#[test]
#[ignore]
fn refuses_other_drive() {
    let base = PathBuf::from(std::env::var("CROSS_MOUNT").unwrap());
    fs::write(base.join("a"), "x").unwrap();
    let t = Tmp(base.clone());
    let m = plan(&t, "a", "D");
    // Not ours to remove.
    std::mem::forget(t);
    let m = m.unwrap();
    let m = Move::from_mark(m.from.clone(), "other/D/a".into(), &m.mark()).unwrap();
    assert!(Drive::open(&base).unwrap().go(&m).is_err());
    assert!(base.join("a").exists() && !base.join("other/D").exists());
}

/// The last check, for a plan that did not come from a scan.
#[test]
fn refuses_the_system_and_programs_even_if_planned() {
    let t = Tmp::new("programs");
    for f in "Program Files/a.txt|Users/Public/a.mp4|D/x.dll|D/a.txt|D/b.txt".split('|') {
        let p = t.0.join(f);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "x").unwrap();
    }
    let d = Drive::open(&t.0).unwrap();
    for (from, to) in [
        ("Program Files/a.txt", "Out"),
        ("Users/Public/a.mp4", "Out"),
        ("D/a.txt", "Users/Public/D"),
        ("D/x.dll", "Out"),
        ("D/a.txt", "Program Files"),
        ("D/a.txt", "Out/node_modules"),
    ] {
        let mark = plan(&t, from, "Out").unwrap().mark();
        let to = Path::new(to).join("new");
        let m = Move::from_mark(from.into(), to.clone(), &mark).unwrap();
        assert!(d.go(&m).is_err(), "{from} to {to:?}");
        assert!(!t.0.join(to).exists());
        assert!(t.0.join(from).exists());
    }
    d.go(&plan(&t, "D/b.txt", "Out").unwrap()).unwrap();
}
