//! Older, newer and broken databases.
use ops::{Folders, Kept, KeptRule, Ops, Queue, Sorting, TrashCfg};
use rusqlite::Connection;
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fm-store-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}
fn open(d: &Path) -> (Ops, Vec<String>) {
    let cfg = TrashCfg {
        home: d.join("trash"),
        ..TrashCfg::for_user()
    };
    Ops::open(&d.join("j.db"), cfg).unwrap()
}
/// The very first shape of the database.
fn oldest(d: &Path) -> Connection {
    let c = Connection::open(d.join("j.db")).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE journal(id INTEGER PRIMARY KEY, kind TEXT NOT NULL, a BLOB, b BLOB,
           extra BLOB, stage BLOB, sig TEXT, state TEXT NOT NULL);
         INSERT INTO journal(id,kind,a,b,state) VALUES(7,'copy',x'2F61FF',x'2F62','done');",
    )
    .unwrap();
    c
}
fn version(file: &Path) -> i64 {
    let c = Connection::open(file).unwrap();
    c.query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}
fn only_looks(d: &Path) -> String {
    let (mut ops, notes) = open(d);
    let problem = ops.problem().expect("a problem").to_owned();
    assert!(notes.is_empty());
    let e = ops.mkdir(d, OsStr::new("new")).unwrap_err();
    assert!(e.to_string().contains("Nothing was changed"), "{e}");
    assert!(ops.mkfile(d, OsStr::new("new")).is_err());
    fs::write(d.join("keep"), "x").unwrap();
    assert!(ops.trash(&d.join("keep")).is_err());
    assert!(ops.rename(&d.join("keep"), OsStr::new("new")).is_err());
    assert!(d.join("keep").exists() && !d.join("new").exists());
    let item = [(d.join("keep"), ops::Policy::Skip)];
    let mut q = Queue::open(&ops).unwrap();
    assert!(q.add(ops::Kind::Delete, Path::new(""), &item).is_err());
    assert_eq!(q.status().unwrap(), ops::Status::default());
    let other = ops.sibling().unwrap();
    assert_eq!(other.history(9).unwrap_err().to_string(), problem);
    let f = Folders::open(&other).unwrap();
    assert!(f.set(d, "size", "").is_err());
    let mut s = Sorting::open(&other).unwrap();
    assert!(s.set_categories("x", &[]).is_err());
    problem
}

#[test]
fn an_old_database_is_upgraded_once_after_a_backup() {
    let d = dir("old");
    drop(oldest(&d));
    let (mut ops, _) = open(&d);
    assert_eq!(ops.problem(), None);
    ops.mkdir(&d, OsStr::new("made")).unwrap();
    Folders::open(&ops)
        .unwrap()
        .set(&d, "size", "grid")
        .unwrap();
    drop(ops);
    assert_eq!(version(&d.join("j.db")), 6);

    let bak = d.join("j.v0.bak");
    assert_eq!(version(&bak), 0);
    for file in ["j.db", "j.v0.bak"] {
        let c = Connection::open(d.join(file)).unwrap();
        let sql = "SELECT a FROM journal WHERE id=7 AND state='done'";
        let a: Vec<u8> = c.query_row(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(a, b"/a\xff");
    }
    fs::remove_file(&bak).unwrap();
    drop(open(&d));
    assert!(!bak.exists(), "backed up without an upgrade");
    // A new one needs no backup.
    let n = dir("fresh");
    drop(open(&n));
    assert_eq!(version(&n.join("j.db")), 6);
    assert!(!n.join("j.v0.bak").exists());
    fs::remove_dir_all(d).unwrap();
    fs::remove_dir_all(n).unwrap();
}

#[test]
fn a_newer_database_is_only_read() {
    let d = dir("newer");
    drop(open(&d));
    let c = Connection::open(d.join("j.db")).unwrap();
    c.execute_batch(
        "PRAGMA user_version=99;
         INSERT INTO journal(id,kind,a,b,state) VALUES(1,'copy',x'2F61',x'2F62','intent');
         INSERT INTO folders(path,sort) VALUES(x'2F61','size');",
    )
    .unwrap();
    drop(c);
    let before = fs::read(d.join("j.db")).unwrap();
    assert!(only_looks(&d).contains("newer"));
    let (ops, _) = open(&d);
    assert_eq!(Folders::open(&ops).unwrap().all().unwrap().len(), 1);
    drop(ops);
    assert!(before == fs::read(d.join("j.db")).unwrap(), "written to");
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_failed_upgrade_changes_nothing() {
    // A step that fails halfway: a view cannot get a column.
    let d = dir("fails");
    let c = oldest(&d);
    c.execute_batch("CREATE VIEW folders AS SELECT 1 AS path, 2 AS sort;")
        .unwrap();
    drop(c);
    only_looks(&d);
    assert_eq!(version(&d.join("j.db")), 0);
    let c = Connection::open(d.join("j.db")).unwrap();
    assert!(
        c.prepare("SELECT grp FROM journal").is_err(),
        "half upgraded"
    );
    drop(c);
    fs::remove_dir_all(d).unwrap();

    // No backup, no upgrade.
    let d = dir("nobackup");
    drop(oldest(&d));
    fs::create_dir_all(d.join("j.v0.part/x")).unwrap();
    only_looks(&d);
    assert_eq!(version(&d.join("j.db")), 0);
    fs::remove_dir_all(d).unwrap();

    // Not a database at all.
    let d = dir("broken");
    let rubbish = vec![b'x'; 9000];
    fs::write(d.join("j.db"), &rubbish).unwrap();
    only_looks(&d);
    assert!(rubbish == fs::read(d.join("j.db")).unwrap());
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn no_upgrade_under_an_open_window() {
    let d = dir("window");
    let c = oldest(&d);
    let lock = fs::File::create(d.join("j.lock")).unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockShared).unwrap();
    assert!(only_looks(&d).contains("older version is still open"));
    assert_eq!(version(&d.join("j.db")), 0);
    drop((c, lock));
    assert_eq!(open(&d).0.problem(), None);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn categories_belong_to_one_drive() {
    let d = dir("categories");
    let (ops, _) = open(&d);
    let mut s = Sorting::open(&ops).unwrap();
    let odd = Path::new(OsStr::from_bytes(b"in\nv\xff"));
    let one = |p: &Path, about: &str| -> Kept { (p.into(), about.into(), "pictures".into()) };
    let first = [one(Path::new("b"), "it's \"mine\""), one(odd, "")];
    s.set_categories("A", &first).unwrap();
    s.set_categories("B", &[one(Path::new("b"), "other")])
        .unwrap();
    // Twice the same folder: nothing of it is kept.
    let twice = [one(odd, ""), one(odd, "")];
    assert!(s.set_categories("A", &twice).is_err());
    let again = Sorting::open(&ops).unwrap();
    assert_eq!(again.categories("A").unwrap(), first);
    assert_eq!(again.categories("B").unwrap().len(), 1);
    assert_eq!(again.categories("C").unwrap(), []);
    s.set_categories("A", &first[1..]).unwrap();
    assert_eq!(again.categories("A").unwrap(), first[1..]);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn rules_keep_their_order() {
    let d = dir("rules");
    let (ops, _) = open(&d);
    let mut s = Sorting::open(&ops).unwrap();
    let rule = |n: &str| KeptRule {
        folder: OsStr::from_bytes(b"in\nv\xff").into(),
        from: "Downloads".into(),
        regex: n == "b",
        words: ["n", "e", "k", "1 B", "2 B", "today", "1 day"].map(|w| format!("{w}{n}'")),
    };
    let all = ["c", "a", "b"].map(rule);
    s.set_rules("A", &all).unwrap();
    s.set_rules("B", &all[..1]).unwrap();
    // The folders are another matter.
    s.set_categories("A", &[]).unwrap();
    let again = Sorting::open(&ops).unwrap();
    assert_eq!(again.rules("A").unwrap(), all);
    s.set_rules("A", &[]).unwrap();
    assert_eq!(again.rules("A").unwrap(), []);
    assert_eq!(again.rules("B").unwrap(), all[..1]);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn lessons_belong_to_one_drive() {
    let d = dir("lessons");
    let (ops, _) = open(&d);
    let mut s = Sorting::open(&ops).unwrap();
    let l = |p: &[u8], f: &str| (PathBuf::from(OsStr::from_bytes(p)), PathBuf::from(f));
    s.learn("A", &[l(b"In/a\xff", "In"), l(b"In/b", "In")])
        .unwrap();
    s.learn("B", &[l(b"In/old", "In")]).unwrap();
    // A change of mind: the last word counts, and is the newest.
    s.learn("A", &[l(b"In/a\xff", "Out")]).unwrap();
    let again = Sorting::open(&ops).unwrap();
    let both = [l(b"In/a\xff", "Out"), l(b"In/b", "In")];
    assert_eq!(again.lessons("A").unwrap(), both);
    assert_eq!(again.lessons("B").unwrap(), [l(b"In/old", "In")]);
    assert_eq!(again.lessons("C").unwrap(), []);
    s.forget("A", Some(Path::new("In/b"))).unwrap();
    assert_eq!(again.lessons("A").unwrap(), both[..1]);
    assert_eq!(again.lessons("B").unwrap().len(), 1);
    // The oldest of a folder make room, those of others and of other drives stay.
    let many: Vec<_> = (0..40)
        .map(|i| l(format!("In/{i}").as_bytes(), "In"))
        .collect();
    s.learn("A", &many).unwrap();
    let all = again.lessons("A").unwrap();
    assert_eq!(all.len(), ops::LESSONS + 1);
    assert_eq!((&all[0], all.last().unwrap()), (&many[39], &both[0]));
    s.forget("A", None).unwrap();
    assert_eq!(again.lessons("A").unwrap(), []);
    assert_eq!(again.lessons("B").unwrap().len(), 1);
    fs::remove_dir_all(d).unwrap();
}
