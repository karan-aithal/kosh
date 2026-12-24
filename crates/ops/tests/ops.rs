use ops::{Folders, Ops, Policy, TrashCfg};
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

static NO: AtomicBool = AtomicBool::new(false);

struct Env {
    root: PathBuf,
    ops: Ops,
}
impl Env {
    fn new(tag: &str) -> Env {
        let root = std::env::temp_dir().join(format!("ops-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        let cfg = TrashCfg {
            home: root.join("trash"),
            uid: 1000,
        };
        let (ops, notes) = Ops::open(&root.join("j.db"), cfg).unwrap();
        assert!(notes.is_empty());
        Env { root, ops }
    }
    fn p(&self, s: &str) -> PathBuf {
        self.root.join(s)
    }
    fn w(&self, s: &str, c: &str) -> PathBuf {
        let p = self.p(s);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, c).unwrap();
        p
    }
    fn names(&self, d: &str) -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(self.p(d))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}
impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn copy_keeps_content_mode_and_mtime_and_leaves_no_staging() {
    let mut e = Env::new("copy");
    let s = e.w("src/a.txt", "hello");
    fs::set_permissions(&s, std::os::unix::fs::PermissionsExt::from_mode(0o640)).unwrap();
    let r = e.ops.copy(&s, &e.p("dst"), Policy::Skip, &NO).unwrap();
    let d = r.dest.unwrap();
    assert_eq!(fs::read_to_string(&d).unwrap(), "hello");
    let (ms, md) = (fs::metadata(&s).unwrap(), fs::metadata(&d).unwrap());
    assert_eq!(std::os::unix::fs::MetadataExt::mode(&md) & 0o777, 0o640);
    assert_eq!(ms.modified().unwrap(), md.modified().unwrap());
    assert_eq!(e.names("dst"), ["a.txt"]);
}

#[test]
fn conflicts_skip_keepboth_replace() {
    let mut e = Env::new("conf");
    let s = e.w("src/a.txt", "new");
    e.w("dst/a.txt", "old");
    let r = e.ops.copy(&s, &e.p("dst"), Policy::Skip, &NO).unwrap();
    assert!(r.dest.is_none());
    assert_eq!(fs::read_to_string(e.p("dst/a.txt")).unwrap(), "old");
    e.ops.copy(&s, &e.p("dst"), Policy::KeepBoth, &NO).unwrap();
    e.ops.copy(&s, &e.p("dst"), Policy::KeepBoth, &NO).unwrap();
    assert_eq!(e.names("dst"), ["a (copy 2).txt", "a (copy).txt", "a.txt"]);
    e.ops.copy(&s, &e.p("dst"), Policy::Replace, &NO).unwrap();
    assert_eq!(fs::read_to_string(e.p("dst/a.txt")).unwrap(), "new");
    // the old content is in the trash, not gone
    let trashed: Vec<_> = fs::read_dir(e.p("trash/files")).unwrap().collect();
    assert_eq!(trashed.len(), 1);
    assert_eq!(
        fs::read_to_string(trashed[0].as_ref().unwrap().path()).unwrap(),
        "old"
    );
}

#[test]
fn undo_replace_brings_the_old_file_back() {
    let mut e = Env::new("undorep");
    let s = e.w("src/a.txt", "new");
    e.w("dst/a.txt", "old");
    e.ops.copy(&s, &e.p("dst"), Policy::Replace, &NO).unwrap();
    e.ops.undo().unwrap();
    assert_eq!(fs::read_to_string(e.p("dst/a.txt")).unwrap(), "old");
    assert!(s.exists());
}

#[test]
fn folder_copy_merge_and_self_copy_refused() {
    let mut e = Env::new("dir");
    e.w("src/d/x", "1");
    e.w("src/d/sub/y", "2");
    e.w("dst/d/x", "other");
    e.w("dst/d/z", "keep");
    e.ops
        .copy(&e.p("src/d"), &e.p("dst"), Policy::Merge, &NO)
        .unwrap();
    assert_eq!(e.names("dst/d"), ["sub", "x", "x (copy)", "z"]);
    assert_eq!(fs::read_to_string(e.p("dst/d/x")).unwrap(), "other");
    assert!(e.ops.undo().is_err(), "merge is not undoable");
    assert!(e
        .ops
        .copy(&e.p("src/d"), &e.p("src/d/sub"), Policy::KeepBoth, &NO)
        .is_err());
    // duplicate in place: a new folder, never a merge into itself
    let r = e
        .ops
        .copy(&e.p("src/d"), &e.p("src"), Policy::KeepBoth, &NO)
        .unwrap();
    assert_eq!(r.dest.unwrap(), e.p("src/d (copy)"));
    assert!(e
        .ops
        .copy(&e.p("src/d"), &e.p("src"), Policy::Merge, &NO)
        .is_err());
}

#[test]
fn move_rename_trash_mkdir_undo_chain() {
    let mut e = Env::new("chain");
    let s = e.w("src/a", "A");
    let d = e
        .ops
        .mv(&s, &e.p("dst"), Policy::Skip, &NO)
        .unwrap()
        .dest
        .unwrap();
    assert!(!s.exists() && d.exists());
    let r = e.ops.rename(&d, OsStr::new("b")).unwrap();
    let t = e.ops.trash(&r).unwrap();
    assert!(!r.exists() && t.exists());
    let info = fs::read_to_string(e.p("trash/info/b.trashinfo")).unwrap();
    assert!(info.starts_with("[Trash Info]\nPath=/") && info.contains("DeletionDate="));
    let m = e.ops.mkdir(&e.p("dst"), OsStr::new("new")).unwrap();
    e.ops.undo().unwrap(); // mkdir
    assert!(!m.exists());
    e.ops.undo().unwrap(); // trash
    assert_eq!(fs::read_to_string(&r).unwrap(), "A");
    assert!(!e.p("trash/info/b.trashinfo").exists());
    e.ops.undo().unwrap(); // rename
    e.ops.undo().unwrap(); // move
    assert_eq!(fs::read_to_string(&s).unwrap(), "A");
    assert!(e.ops.undo().is_err());
}

#[test]
fn undo_refuses_when_changed_and_never_deletes_for_undoing_a_copy() {
    let mut e = Env::new("changed");
    let s = e.w("src/a", "1");
    let d = e
        .ops
        .copy(&s, &e.p("dst"), Policy::Skip, &NO)
        .unwrap()
        .dest
        .unwrap();
    fs::write(&d, "edited since").unwrap();
    let err = e.ops.undo().unwrap_err().to_string();
    assert!(err.contains("changed"), "{err}");
    assert!(d.exists());
    fs::write(&d, "1").unwrap_or(()); // size equal but mtime differs: still refused
    assert!(e.ops.undo().is_err());
}

#[test]
fn rename_rejects_bad_names_and_never_overwrites() {
    let mut e = Env::new("ren");
    let a = e.w("src/a", "A");
    e.w("src/b", "B");
    for bad in ["", ".", "..", "x/y"] {
        assert!(e.ops.rename(&a, OsStr::new(bad)).is_err(), "{bad:?}");
    }
    assert!(e.ops.rename(&a, OsStr::new("b")).is_err());
    assert_eq!(fs::read_to_string(e.p("src/b")).unwrap(), "B");
    assert_eq!(fs::read_to_string(&a).unwrap(), "A");
}

#[test]
fn hostile_names_roundtrip() {
    let mut e = Env::new("names");
    for raw in [
        &b"-rf"[..],
        b"line\nbreak",
        b"bad\xffutf8",
        b"$(touch pwned)",
        b"<b>x<i>",
    ] {
        let s = e.p("src").join(OsStr::from_bytes(raw));
        match fs::write(&s, "x") {
            // A Windows drive can't hold this name at all.
            Err(_) if raw.contains(&0xff) => continue,
            r => r.unwrap(),
        }
        let d = e
            .ops
            .copy(&s, &e.p("dst"), Policy::Skip, &NO)
            .unwrap()
            .dest
            .unwrap();
        assert_eq!(d.file_name().unwrap().as_bytes(), raw);
        e.ops.trash(&d).unwrap();
    }
    assert!(!e.p("pwned").exists());
}

#[test]
fn symlinks_are_copied_as_links() {
    let mut e = Env::new("sym");
    e.w("src/target", "T");
    std::os::unix::fs::symlink("target", e.p("src/link")).unwrap();
    std::os::unix::fs::symlink("link", e.p("src/loop1")).unwrap();
    let d = e
        .ops
        .copy(&e.p("src/link"), &e.p("dst"), Policy::Skip, &NO)
        .unwrap()
        .dest
        .unwrap();
    assert_eq!(fs::read_link(d).unwrap(), Path::new("target"));
    e.ops
        .copy(&e.p("src/loop1"), &e.p("dst"), Policy::Skip, &NO)
        .unwrap();
}

#[test]
fn cancel_leaves_nothing_behind() {
    let mut e = Env::new("cancel");
    let s = e.w("src/a", "data");
    let r = e
        .ops
        .copy(&s, &e.p("dst"), Policy::Skip, &AtomicBool::new(true));
    assert!(r.is_err());
    assert!(e.names("dst").is_empty());
}

#[test]
fn move_across_drives_verifies_then_removes_source() {
    // /dev/shm is a different filesystem from the temp dir on most systems.
    let shm = PathBuf::from(format!("/dev/shm/ops-xdev-{}", std::process::id()));
    fs::create_dir_all(&shm).unwrap();
    let mut e = Env::new("xdev");
    e.w("src/d/f", "payload");
    let r = e.ops.mv(&e.p("src/d"), &shm, Policy::Skip, &NO).unwrap();
    let dest = r.dest.unwrap();
    assert_eq!(fs::read_to_string(dest.join("f")).unwrap(), "payload");
    assert!(!e.p("src/d").exists());
    e.ops.undo().unwrap();
    assert_eq!(fs::read_to_string(e.p("src/d/f")).unwrap(), "payload");
    fs::remove_dir_all(shm).unwrap();
}

#[test]
fn recovery_removes_only_its_staging_and_reports() {
    let root = std::env::temp_dir().join(format!("ops-rec-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("dst/.fm-tmp-1-deadbeef")).unwrap();
    fs::write(root.join("dst/.fm-tmp-1-deadbeef/1"), "half").unwrap();
    fs::write(root.join("dst/.fm-tmp-keep"), "not ours").unwrap();
    fs::create_dir_all(root.join("dst/.fm-tmp-10-other")).unwrap(); // another operation's id
    let cfg = TrashCfg {
        home: root.join("trash"),
        uid: 1,
    };
    {
        let (ops, _) = Ops::open(&root.join("j.db"), cfg.clone()).unwrap();
        drop(ops);
        let c = rusqlite_insert(&root.join("j.db"), &root.join("dst"));
        assert_eq!(c, 1);
    }
    let (ops, notes) = Ops::open(&root.join("j.db"), cfg).unwrap();
    drop(ops);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!root.join("dst/.fm-tmp-1-deadbeef").exists());
    assert!(root.join("dst/.fm-tmp-keep").exists());
    assert!(root.join("dst/.fm-tmp-10-other").exists());
    fs::remove_dir_all(root).unwrap();
}

/// Fakes a crash: an intent row with no completion.
fn rusqlite_insert(db: &Path, stage: &Path) -> i64 {
    let c = rusqlite::Connection::open(db).unwrap();
    c.execute(
        "INSERT INTO journal(id,kind,a,b,stage,state) VALUES(1,'copy',x'61',x'62',?1,'intent')",
        [stage.as_os_str().as_bytes()],
    )
    .unwrap();
    c.query_row("SELECT count(*) FROM journal", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn folder_sorts_survive_a_restart_with_any_name() {
    let e = Env::new("folders");
    let f = Folders::open(&e.ops).unwrap();
    let odd = PathBuf::from(OsStr::from_bytes(b"/x/new\nline \xff"));
    f.set(&odd, "size", "grid").unwrap();
    f.set(&odd, "date-desc", "").unwrap();
    f.set(Path::new("/x/b/"), "size", "list").unwrap();
    f.set(Path::new("/x/b"), "", "").unwrap(); // the same folder
    let again = Folders::open(&e.ops).unwrap();
    assert_eq!(
        again.all().unwrap(),
        [(odd, "date-desc".to_owned(), String::new())]
    );
}

#[test]
fn new_file_and_link_never_replace_and_can_be_undone() {
    let mut e = Env::new("make");
    let (dir, a) = (e.p("src"), OsStr::new("a.txt"));
    let f = e.ops.mkfile(&dir, a).unwrap();
    fs::write(&f, "mine").unwrap();
    assert!(e.ops.mkfile(&dir, a).is_err());
    assert_eq!(fs::read(&f).unwrap(), b"mine");
    assert!(e.ops.mkfile(&dir, OsStr::new("a/b")).is_err());
    assert!(e.ops.undo().is_err(), "a file with contents was undone");

    let l = e.ops.link(&f, &dir).unwrap();
    assert_eq!(fs::read_link(&l).unwrap(), f);
    let l2 = e.ops.link(&f, &dir).unwrap();
    assert_ne!(l, l2);
    e.ops.undo().unwrap();
    e.ops.undo().unwrap();
    assert_eq!(e.names("src"), ["a.txt"]);
    assert!(e.ops.link(&dir.join("gone"), &dir).is_err());
}

#[test]
fn restore_keeps_both_and_purge_is_final() {
    let mut e = Env::new("restore");
    let f = e.w("src/d/a.txt", "old");
    let t = e.ops.trash(&f).unwrap();
    e.w("src/d/a.txt", "new");
    let r = e.ops.restore(&t, &NO).unwrap();
    assert_eq!(r.warnings.len(), 1);
    assert_eq!(fs::read(r.dest.unwrap()).unwrap(), b"old");
    assert_eq!(fs::read(&f).unwrap(), b"new");
    assert!(e.names("trash/info").is_empty());
    e.ops.undo().unwrap(); // back into the trash
    assert_eq!(e.names("src/d"), ["a.txt"]);
    assert_eq!(e.names("trash/files").len(), 1);

    // The folder is gone too: it is made again.
    let t = e.ops.trash(&f).unwrap();
    fs::remove_dir(e.p("src/d")).unwrap();
    e.ops.restore(&t, &NO).unwrap();
    assert_eq!(fs::read(&f).unwrap(), b"new");

    let t = e.ops.trash(&f).unwrap();
    let mut all = vec![];
    let cfg = TrashCfg {
        home: e.p("trash"),
        uid: 4_242_002, // no such trash on any drive
    };
    ops::trashed(&cfg, |part| {
        all.extend(part.unwrap());
        true
    });
    assert_eq!(all.len(), 2);
    let one = all.iter().find(|i| i.path == t).unwrap();
    assert_eq!(one.original.as_ref(), Some(&f));
    e.ops.purge(&t).unwrap();
    assert!(!t.exists());
    assert_eq!(e.names("trash/info").len(), 1);
    assert!(e.ops.purge(&f).is_err(), "purge outside a trash");
    assert!(e.ops.undo().is_err());
}

#[test]
fn redo_brings_back_every_kind_of_action() {
    let mut e = Env::new("redo");
    let (src, dst) = (e.p("src"), e.p("dst"));
    let (a, m) = (e.w("src/a.txt", "a"), e.w("src/m/in.txt", "m"));
    e.w("dst/a.txt", "old");
    let t = e.w("src/t.txt", "t");
    fn all(e: &Env) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        fn walk(d: &Path, out: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
            for f in fs::read_dir(d).unwrap() {
                let p = f.unwrap().path();
                let dir = p.symlink_metadata().unwrap().is_dir();
                out.push((p.clone(), fs::read(&p).ok()));
                if dir {
                    walk(&p, out);
                }
            }
        }
        let mut out = vec![];
        walk(&e.p("src"), &mut out);
        walk(&e.p("dst"), &mut out);
        out.sort();
        out
    }
    let mut states = vec![all(&e)];
    e.ops.copy(&a, &dst, Policy::Replace, &NO).unwrap();
    states.push(all(&e));
    e.ops
        .mv(m.parent().unwrap(), &dst, Policy::Skip, &NO)
        .unwrap();
    states.push(all(&e));
    let gone = e.ops.trash(&t).unwrap();
    states.push(all(&e));
    e.ops.restore(&gone, &NO).unwrap();
    states.push(all(&e));
    e.ops.mkdir(&src, OsStr::new("new")).unwrap();
    states.push(all(&e));
    e.ops.mkfile(&src, OsStr::new("empty")).unwrap();
    states.push(all(&e));
    e.ops.link(&a, &dst).unwrap();
    states.push(all(&e));
    assert!(e.ops.redo().is_err());
    // Twice, because the second undo works with what the redo wrote down.
    for _ in 0..2 {
        for s in states.iter().rev().skip(1) {
            e.ops.undo().unwrap();
            assert_eq!(&all(&e), s);
        }
        assert!(e.ops.undo().is_err());
        for s in &states[1..] {
            e.ops.redo().unwrap();
            assert_eq!(&all(&e), s);
        }
        assert!(e.ops.redo().is_err());
    }
    let h = e.ops.history(3).unwrap();
    let kinds: Vec<_> = h.iter().map(|p| (p.kind.as_str(), p.can_undo)).collect();
    assert_eq!(kinds, [("link", true), ("new file", true), ("mkdir", true)]);
}

#[test]
fn redo_refuses_what_changed_and_a_refused_undo_lets_older_ones_through() {
    let mut e = Env::new("redo2");
    let a = e.w("src/a.txt", "a");
    let first = e.ops.mkdir(&e.p("dst"), OsStr::new("d")).unwrap();
    let b = e.ops.rename(&a, OsStr::new("b.txt")).unwrap();
    e.ops.undo().unwrap();
    fs::write(&a, "changed").unwrap();
    assert!(e.ops.redo().is_err());
    assert_eq!(fs::read(&a).unwrap(), b"changed");
    assert!(!b.exists());

    // Something new: the redo key forgets, the history does not.
    e.w("src/x.txt", "x");
    let y = e
        .ops
        .rename(&e.p("src/x.txt"), OsStr::new("y.txt"))
        .unwrap();
    e.ops.undo().unwrap();
    let c = e.ops.mkfile(&e.p("src"), OsStr::new("c")).unwrap();
    assert!(e.ops.redo().is_err());
    let h = e.ops.history(10).unwrap();
    let old = h.iter().find(|p| p.to == y).unwrap();
    assert!(old.can_redo && !old.can_undo);
    e.ops.redo_group(old.group).unwrap();
    assert!(y.exists());

    fs::write(&c, "mine now").unwrap();
    assert!(e.ops.undo().is_err());
    e.ops.undo().unwrap(); // the rename to y
    assert!(!y.exists() && c.exists());
    e.ops.undo().unwrap(); // the folder
    assert!(!first.exists());
}
