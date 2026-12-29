//! Copying to and from a "server": the real `sftp-server` of OpenSSH, started here without any
//! network. Needs the package `openssh-sftp-server`.
use ops::{change, run, Change, Event, Kind, Ops, Policy, Queue, TrashCfg};
use remote::{Address, Sftp};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::symlink, fs::MetadataExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{atomic::AtomicBool, atomic::Ordering, Arc, Mutex},
};

struct Place {
    root: PathBuf,
    name: Address,
}
impl Drop for Place {
    fn drop(&mut self) {
        remote::set_open(&self.name, None);
        remote::set_open(&self.second(), None);
        fs::remove_dir_all(&self.root).unwrap();
    }
}
impl Place {
    fn new(name: &str) -> Place {
        let root = std::env::temp_dir().join(format!("fm-far-{name}-{}", std::process::id()));
        for d in ["near", "far", "home"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let name = Address::parse(name).unwrap();
        let p = Place { root, name };
        p.connect("");
        p
    }
    /// `wrap` is put before the command, for a server that behaves differently.
    fn connect(&self, wrap: &str) {
        self.connect_to(&self.name, wrap);
    }
    /// Another server, on `far2`.
    fn second(&self) -> Address {
        Address::parse(&format!("{}-2", self.name)).unwrap()
    }
    fn far2(&self, p: &str) -> PathBuf {
        self.root.join("far2").join(p)
    }
    fn there2(&self, p: &str) -> PathBuf {
        remote::at(&self.second(), &self.far2(p))
    }
    fn with_second(self) -> Place {
        fs::create_dir(self.far2("")).unwrap();
        self.connect_to(&self.second(), "");
        self
    }
    fn connect_to(&self, name: &Address, wrap: &str) {
        let wrap = wrap.to_owned();
        let files = Sftp::over(move || {
            let mut c = Command::new("sh");
            c.args(["-c", &format!("{wrap} exec /usr/lib/openssh/sftp-server")]);
            c
        });
        remote::set_open(name, Some(Arc::new(files.unwrap())));
    }
    fn near(&self, p: &str) -> PathBuf {
        self.root.join("near").join(p)
    }
    fn far(&self, p: &str) -> PathBuf {
        self.root.join("far").join(p)
    }
    /// The same place as the program names it.
    fn there(&self, p: &str) -> PathBuf {
        remote::at(&self.name, &self.far(p))
    }
    fn ops(&self) -> (Ops, Vec<String>) {
        let mut cfg = TrashCfg::for_user();
        cfg.home = self.root.join("home/Trash");
        Ops::open(&self.root.join("home/journal.db"), cfg).unwrap()
    }
}

static GO: AtomicBool = AtomicBool::new(false);

fn look(p: &Path) -> Vec<(PathBuf, Vec<u8>, u32, i64)> {
    let mut all = vec![];
    let mut todo = vec![p.to_owned()];
    while let Some(p) = todo.pop() {
        let m = p.symlink_metadata().unwrap();
        let (what, time) = if m.is_dir() {
            todo.extend(fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
            (vec![], m.mtime())
        } else if m.is_symlink() {
            let to = fs::read_link(&p).unwrap();
            (to.as_os_str().as_bytes().to_vec(), 0)
        } else if m.is_file() {
            (fs::read(&p).unwrap(), m.mtime())
        } else {
            (vec![], 0) // reading a pipe would wait for ever
        };
        all.push((p, what, m.mode() & 0o7777, time));
    }
    all.sort();
    all
}
/// As `look`, with names from the folder on, so that two places can be compared.
fn tree(p: &Path) -> Vec<(PathBuf, Vec<u8>, u32, i64)> {
    let cut = |e: (PathBuf, _, _, _)| (e.0.strip_prefix(p).unwrap().to_owned(), e.1, e.2, e.3);
    look(p).into_iter().map(cut).collect()
}
fn nothing_hidden(p: &Path) {
    let left: Vec<_> = look(p).into_iter().map(|e| e.0).collect();
    let hidden = |p: &&PathBuf| p.to_string_lossy().contains(".fm-tmp");
    assert_eq!(left.iter().find(hidden), None);
}
fn long_ago(p: &Path) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    fs::File::open(p).unwrap().set_modified(t).unwrap();
}
fn some_tree(d: &Path) {
    fs::create_dir_all(d.join("deep/deeper")).unwrap();
    fs::create_dir(d.join("empty")).unwrap();
    let big: Vec<u8> = (0..9_000_001u32).map(|i| (i * 7 / 3) as u8).collect();
    fs::write(d.join("big"), &big).unwrap();
    for n in [0, 1, 32767, 32768, 32769, 261_120, 261_121] {
        fs::write(d.join(format!("deep/{n}")), &big[..n]).unwrap();
    }
    for n in [
        &b"a\nb"[..],
        b"$(touch x)",
        b"'; touch x; '",
        b"-rf",
        b"\xff",
    ] {
        fs::write(d.join("deep/deeper").join(OsStr::from_bytes(n)), n).unwrap();
    }
    fs::set_permissions(d.join("deep/1"), fs::Permissions::from_mode(0o400)).unwrap();
    symlink("../nowhere", d.join("deep/link")).unwrap();
    for p in ["big", "deep/1", "deep/deeper", "deep", "empty", ""] {
        long_ago(&d.join(p));
    }
}

#[test]
fn there_and_back() {
    let p = Place::new("back");
    let (mut o, _) = p.ops();
    some_tree(&p.near("tree"));
    let r = o
        .copy(&p.near("tree"), &p.there(""), Policy::Skip, &GO)
        .unwrap();
    assert_eq!((r.dest, r.warnings), (Some(p.there("tree")), vec![]));
    assert_eq!(tree(&p.far("tree")), tree(&p.near("tree")));
    nothing_hidden(&p.far(""));
    fs::create_dir(p.near("back")).unwrap();
    let r = o
        .copy(&p.there("tree"), &p.near("back"), Policy::Skip, &GO)
        .unwrap();
    assert_eq!((r.dest, r.warnings), (Some(p.near("back/tree")), vec![]));
    assert_eq!(tree(&p.near("back/tree")), tree(&p.near("tree")));
    nothing_hidden(&p.near(""));
    // What was brought here can be undone, what was sent cannot.
    o.undo().unwrap();
    assert!(!p.near("back/tree").exists() && p.far("tree").exists());
    let e = o.undo().unwrap_err().to_string();
    assert!(e.contains("cannot be undone"), "{e}");
    assert!(p.far("tree/big").exists());
    o.redo().unwrap();
    assert_eq!(tree(&p.near("back/tree")), tree(&p.near("tree")));
}

#[test]
fn names_that_are_taken() {
    let p = Place::new("taken");
    let (mut o, _) = p.ops();
    let read = |f: PathBuf| fs::read_to_string(f).unwrap();
    // To the server and from it, the same rules.
    for (src, src_dir, dst, dst_dir) in [
        (p.near("up"), p.near("up"), p.far("up"), p.there("up")),
        (
            p.far("down"),
            p.there("down"),
            p.near("down"),
            p.near("down"),
        ),
    ] {
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        fs::write(src.join("f.txt"), "new").unwrap();
        fs::write(dst.join("f.txt"), "old").unwrap();
        let from = src_dir.join("f.txt");
        let r = o.copy(&from, &dst_dir, Policy::Skip, &GO).unwrap();
        assert_eq!((r.dest, read(dst.join("f.txt"))), (None, "old".into()));
        let r = o.copy(&from, &dst_dir, Policy::KeepBoth, &GO).unwrap();
        assert_eq!(r.dest, Some(dst_dir.join("f (copy).txt")));
        assert_eq!(read(dst.join("f.txt")), "old");
        assert_eq!(read(dst.join("f (copy).txt")), "new");
        o.copy(&from, &dst_dir, Policy::Replace, &GO).unwrap();
        assert_eq!(read(dst.join("f.txt")), "new");

        // Folders: the same files are left alone, others are kept both.
        fs::create_dir_all(src.join("d/in")).unwrap();
        fs::create_dir(dst.join("d")).unwrap();
        for (f, a, b) in [
            ("same", "xyz", "xyz"),
            ("size", "abc", "abd"),
            ("len", "a", "ab"),
        ] {
            fs::write(src.join("d").join(f), a).unwrap();
            fs::write(dst.join("d").join(f), b).unwrap();
        }
        fs::write(src.join("d/in/new"), "n").unwrap();
        for _ in 0..2 {
            o.copy(&src_dir.join("d"), &dst_dir, Policy::Merge, &GO)
                .unwrap();
        }
        let mut names: Vec<_> = tree(&dst.join("d")).into_iter().map(|e| e.0).collect();
        names.retain(|n| !n.to_string_lossy().contains("(copy 2)"));
        let want = [
            "",
            "in",
            "in/new",
            "len",
            "len (copy)",
            "same",
            "size",
            "size (copy)",
        ];
        assert_eq!(names, want.map(PathBuf::from));
        assert_eq!(read(dst.join("d/size")), "abd");
        assert_eq!(read(dst.join("d/size (copy)")), "abc");
        nothing_hidden(&dst);
    }
    // A folder on a server is never replaced.
    let e = o.copy(&p.near("up/d"), &p.there("up"), Policy::Replace, &GO);
    assert!(e.unwrap_err().to_string().contains("not replaced"));
    assert_eq!(read(p.far("up/d/size")), "abd");
    nothing_hidden(&p.far(""));
    // Nor by a file, whatever was chosen.
    fs::write(p.near("d"), "file").unwrap();
    o.copy(&p.near("d"), &p.there("up"), Policy::Replace, &GO)
        .unwrap_err();
    assert_eq!(read(p.far("up/d/size")), "abd");
    nothing_hidden(&p.far(""));
}

#[test]
fn what_is_refused() {
    let p = Place::new("refused");
    let (mut o, _) = p.ops();
    fs::write(p.near("f"), "f").unwrap();
    fs::write(p.far("f"), "f").unwrap();
    o.mv(&p.there("f"), &p.there("d"), Policy::KeepBoth, &GO)
        .unwrap_err();
    o.copy(&p.there(""), &p.there("f"), Policy::KeepBoth, &GO)
        .unwrap_err();
    o.copy(&p.near("f"), &p.there("none"), Policy::Skip, &GO)
        .unwrap_err();
    o.copy(&p.there("none"), &p.near(""), Policy::Skip, &GO)
        .unwrap_err();
    // Pipes are left out, the rest arrives.
    fs::create_dir(p.near("d")).unwrap();
    fs::write(p.near("d/f"), "f").unwrap();
    let made = Command::new("mkfifo").arg(p.near("d/pipe")).status();
    assert!(made.unwrap().success());
    let r = o
        .copy(&p.near("d"), &p.there(""), Policy::Skip, &GO)
        .unwrap();
    assert_eq!(r.warnings.len(), 1);
    assert!(p.far("d/f").exists() && !p.far("d/pipe").exists());
    let made = Command::new("mkfifo").arg(p.far("d/pipe")).status();
    assert!(made.unwrap().success());
    fs::create_dir(p.near("x")).unwrap();
    let r = o
        .copy(&p.there("d"), &p.near("x"), Policy::Skip, &GO)
        .unwrap();
    assert_eq!(r.warnings.len(), 1);
    assert!(p.near("x/d/f").exists() && !p.near("x/d/pipe").exists());
    let stop = AtomicBool::new(true);
    o.copy(&p.near("d"), &p.there("d"), Policy::Skip, &stop)
        .unwrap_err();
    o.copy(&p.there("d"), &p.near("d"), Policy::Skip, &stop)
        .unwrap_err();
    // Nothing was moved, and nothing is left behind.
    assert!(p.near("f").exists() && p.far("f").exists());
    nothing_hidden(&p.root);
    if !fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0) {
        fs::create_dir(p.far("shut")).unwrap();
        fs::set_permissions(p.far("shut"), fs::Permissions::from_mode(0o500)).unwrap();
        let e = o.copy(&p.near("f"), &p.there("shut"), Policy::Skip, &GO);
        assert!(e.unwrap_err().to_string().contains("permission"));
    }
}

/// The server allows only small files, which looks to us like a full drive.
#[test]
fn a_full_server() {
    let p = Place::new("full");
    p.connect("trap '' XFSZ; ulimit -f 4096;");
    let (mut o, _) = p.ops();
    fs::create_dir(p.near("d")).unwrap();
    fs::write(p.near("d/small"), "s").unwrap();
    fs::write(p.near("d/z"), vec![1; 9 << 20]).unwrap();
    let e = o
        .copy(&p.near("d"), &p.there(""), Policy::Skip, &GO)
        .unwrap_err();
    assert!(e.to_string().contains("may be full"), "{e}");
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 0);
}

#[test]
fn a_lost_connection_leaves_nothing_for_good() {
    lose_it("lost", Kind::Copy);
}

#[test]
fn a_move_that_loses_the_connection_keeps_the_original() {
    lose_it("lost-move", Kind::Move);
}

fn lose_it(name: &str, kind: Kind) {
    let p = Place::new(name);
    let (o, _) = p.ops();
    let q = Mutex::new(Queue::open(&o).unwrap());
    let mut o = o;
    fs::create_dir(p.near("d")).unwrap();
    for i in 0..40 {
        fs::write(p.near(&format!("d/{i}")), vec![i as u8; 3 << 20]).unwrap();
    }
    // The server dies in the middle of it, and does not answer a third time.
    let n = p.root.join("home/n");
    let (n, far) = (n.display(), p.far(""));
    p.connect(&format!(
        "echo >>{n}; [ $(wc -l <{n}) -gt 2 ] && exit
         (until ls -A {} | grep -q fm-tmp; do sleep 0.01; done; kill -9 $$) &",
        far.display()
    ));
    let mut end = vec![];
    let items = [(p.near("d"), Policy::Skip)];
    q.lock().unwrap().add(kind, &p.there(""), &items).unwrap();
    run(&q, &mut o, &GO, |e| end.push(e)).unwrap();
    let Some(Event::JobEnd {
        failed: 1, done: 0, ..
    }) = end.last()
    else {
        panic!("{end:?}");
    };
    assert!(!p.far("d").exists());
    assert_eq!(tree(&p.near("d")).len(), 41);
    // Without a connection the rest has to wait.
    remote::set_open(&p.name, None);
    o.sweep().unwrap();
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 1);
    // Something else that looks like ours, from another computer. Ours waits for the next try.
    fs::create_dir(p.far(".fm-tmp-0123456789abcdef")).unwrap();
    p.connect("");
    o.sweep().unwrap();
    assert!(p.far(".fm-tmp-0123456789abcdef").exists());
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 2);
    // And trying again finishes the job.
    q.lock().unwrap().retry().unwrap();
    run(&q, &mut o, &GO, |_| {}).unwrap();
    assert_eq!(tree(&p.far("d")).len(), 41);
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 2);
    assert_eq!(o.bytes().moved.load(Ordering::Relaxed), 3 << 20);
    assert_eq!(p.near("d").exists(), kind == Kind::Copy);
}

/// Everything deleted here lies in the test's own folder. Never ask this "server" to delete
/// anything else: it is this computer.
#[test]
fn new_renamed_and_deleted() {
    let p = Place::new("change");
    let (mut o, _) = p.ops();
    let at = |n: &[u8]| OsStr::from_bytes(n).to_owned();
    for n in [&b"$(touch x)"[..], b"-rf", b"a\nb", b"\xff"] {
        assert_eq!(
            o.mkdir(&p.there(""), &at(n)).unwrap(),
            p.there("").join(at(n))
        );
        assert!(p.far("").join(at(n)).is_dir());
        let e = o.mkdir(&p.there(""), &at(n)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        let to = o
            .rename(&p.there("").join(at(n)), OsStr::new("new"))
            .unwrap();
        assert_eq!(to, p.there("new"));
        o.rename(&to, &at(n)).unwrap();
    }
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 4);
    o.mkfile(&p.there(""), OsStr::new("f")).unwrap();
    assert!(p.far("f").metadata().unwrap().mtime() > 1_700_000_000);
    // Nothing that is there is replaced, not even an empty folder.
    fs::write(p.far("full"), "full").unwrap();
    let taken = std::io::ErrorKind::AlreadyExists;
    let e = [
        o.mkfile(&p.there(""), OsStr::new("full")).unwrap_err(),
        o.rename(&p.there("f"), OsStr::new("full")).unwrap_err(),
        o.rename(&p.there("f"), OsStr::new("-rf")).unwrap_err(),
        o.rename(&p.there("-rf"), OsStr::new("a\nb")).unwrap_err(),
    ];
    assert!(e.iter().all(|e| e.kind() == taken), "{e:?}");
    assert_eq!(fs::read(p.far("full")).unwrap(), b"full");
    for bad in ["", ".", "..", "a/b", "../x", "a\0b"] {
        o.rename(&p.there("f"), OsStr::new(bad)).unwrap_err();
        o.mkdir(&p.there(""), OsStr::new(bad)).unwrap_err();
    }
    o.rename(&p.there("gone"), OsStr::new("x")).unwrap_err();
    assert!(o
        .undo()
        .unwrap_err()
        .to_string()
        .contains("cannot be undone"));

    // Deleting goes into folders, never through links.
    some_tree(&p.far("tree"));
    some_tree(&p.near("safe"));
    symlink(p.near("safe"), p.far("tree/deep/out")).unwrap();
    symlink(p.near("safe"), p.far("link")).unwrap();
    let before = tree(&p.near("safe"));
    let all = [p.there("tree"), p.there("link"), p.there("full")];
    let n = remote::count(&all, &GO, |_| {}).unwrap();
    // The big file, 7 sizes, 5 names and 2 links in the tree; then the link and the file.
    assert_eq!((n.files, n.folders, n.unread), (1 + 7 + 5 + 2 + 2, 4, 0));
    let q = Mutex::new(Queue::open(&o).unwrap());
    let items = ["tree", "link", "gone", "full"].map(|i| (p.there(i), Policy::Skip));
    q.lock()
        .unwrap()
        .add(Kind::Delete, Path::new(""), &items)
        .unwrap();
    let mut end = None;
    run(&q, &mut o, &GO, |e| end = Some(e)).unwrap();
    let Some(Event::JobEnd {
        done: 3, failed: 1, ..
    }) = end
    else {
        panic!("{end:?}");
    };
    assert_eq!(tree(&p.near("safe")), before);
    assert!(!p.far("tree").exists() && p.far("link").symlink_metadata().is_err());
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 5);
}

/// Moving removes the original, so the rule of the test above holds for all below.
#[test]
fn moved_there_and_back() {
    let p = Place::new("move");
    let (mut o, _) = p.ops();
    some_tree(&p.near("tree"));
    some_tree(&p.near("safe"));
    // A link is moved itself, what it leads to stays.
    symlink(p.near("safe"), p.near("tree/out")).unwrap();
    long_ago(&p.near("tree"));
    let (want, safe) = (tree(&p.near("tree")), tree(&p.near("safe")));
    let r = o.mv(&p.near("tree"), &p.there(""), Policy::Skip, &GO);
    let r = r.unwrap();
    assert_eq!((r.dest, r.warnings), (Some(p.there("tree")), vec![]));
    assert_eq!(tree(&p.far("tree")), want);
    assert!(!p.near("tree").exists());
    let e = o.undo().unwrap_err().to_string();
    assert!(e.contains("cannot be undone"), "{e}");
    let r = o.mv(&p.there("tree"), &p.near(""), Policy::Skip, &GO);
    let r = r.unwrap();
    assert_eq!((r.dest, r.warnings), (Some(p.near("tree")), vec![]));
    assert_eq!(tree(&p.near("tree")), want);
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 0);
    let e = o.undo().unwrap_err().to_string();
    assert!(e.contains("cannot be undone"), "{e}");
    assert_eq!(tree(&p.near("tree")), want);
    assert_eq!(tree(&p.near("safe")), safe);
    nothing_hidden(&p.root);
}

#[test]
fn a_move_onto_taken_names() {
    let p = Place::new("move-taken");
    let (mut o, _) = p.ops();
    let read = |f: PathBuf| fs::read_to_string(f).unwrap();
    for (src, src_dir, dst, dst_dir) in [
        (p.near("up"), p.near("up"), p.far("up"), p.there("up")),
        (
            p.far("down"),
            p.there("down"),
            p.near("down"),
            p.near("down"),
        ),
    ] {
        fs::create_dir_all(src.join("d/in")).unwrap();
        fs::create_dir_all(dst.join("d/in")).unwrap();
        for (f, new, old) in [
            ("f", "new", "old"),
            ("d/same", "s", "s"),
            ("d/in/x", "a", "b"),
        ] {
            fs::write(src.join(f), new).unwrap();
            fs::write(dst.join(f), old).unwrap();
        }
        // Skipped: both stay as they are.
        let look = || {
            let mut all = [tree(&src), tree(&dst)];
            // Our hidden folder comes and goes, which gives the folder itself a new time.
            all.iter_mut().for_each(|t| t[0].3 = 0);
            all
        };
        let before = look();
        for i in ["f", "d"] {
            let r = o.mv(&src_dir.join(i), &dst_dir, Policy::Skip, &GO).unwrap();
            assert_eq!(r.dest, None);
        }
        assert_eq!(look(), before);
        o.mv(&src_dir.join("f"), &dst_dir, Policy::KeepBoth, &GO)
            .unwrap();
        assert!(!src.join("f").exists());
        assert_eq!(read(dst.join("f (copy)")), "new");
        fs::write(src.join("f"), "newer").unwrap();
        o.mv(&src_dir.join("f"), &dst_dir, Policy::Replace, &GO)
            .unwrap();
        assert!(!src.join("f").exists());
        assert_eq!(read(dst.join("f")), "newer");
        // Merged: nothing is lost on either side.
        let r = o.mv(&src_dir.join("d"), &dst_dir, Policy::Merge, &GO);
        assert_eq!(r.unwrap().warnings, Vec::<String>::new());
        assert!(!src.join("d").exists());
        assert_eq!(read(dst.join("d/same")), "s");
        assert_eq!(read(dst.join("d/in/x")), "b");
        assert_eq!(read(dst.join("d/in/x (copy)")), "a");
        // Something that is not brought keeps the whole original.
        fs::create_dir(src.join("p")).unwrap();
        fs::write(src.join("p/f"), "f").unwrap();
        let made = Command::new("mkfifo").arg(src.join("p/pipe")).status();
        assert!(made.unwrap().success());
        let r = o.mv(&src_dir.join("p"), &dst_dir, Policy::Skip, &GO);
        let w = r.unwrap().warnings;
        assert!(w.iter().any(|w| w.contains("original was kept")), "{w:?}");
        assert!(src.join("p/f").exists() && dst.join("p/f").exists());
        nothing_hidden(&dst);
        nothing_hidden(&src);
    }
}

/// The "server" is this computer. A move that did not notice would delete what it just wrote.
#[test]
fn a_move_onto_itself_is_noticed() {
    let p = Place::new("itself");
    let (mut o, _) = p.ops();
    some_tree(&p.near("d"));
    fs::write(p.near("f"), "f").unwrap();
    symlink(p.near(""), p.far("other-name")).unwrap();
    let before = tree(&p.near(""));
    let here = |s: &str| remote::at(&p.name, &p.near(s));
    let all = [
        Policy::Skip,
        Policy::KeepBoth,
        Policy::Replace,
        Policy::Merge,
    ];
    for policy in all {
        for i in ["f", "d"] {
            let r = [
                o.mv(&p.near(i), &here(""), policy, &GO),
                o.mv(&here(i), &p.near(""), policy, &GO),
                o.mv(&p.near(i), &p.there("other-name"), policy, &GO),
                o.mv(&p.there("other-name").join(i), &p.near(""), policy, &GO),
            ];
            for r in r {
                let e = r.unwrap_err().to_string();
                assert!(e.contains("same folder on both sides"), "{e}");
            }
        }
        // A folder into itself.
        for r in [
            o.mv(&p.near("d"), &here("d/deep"), policy, &GO),
            o.mv(&here("d"), &p.near("d/deep"), policy, &GO),
            o.copy(&p.near("d"), &here("d/deep"), policy, &GO),
            o.copy(&here("d"), &p.near("d/deep"), policy, &GO),
        ] {
            let e = r.unwrap_err().to_string();
            assert!(e.contains("into itself"), "{e}");
        }
    }
    let names = |t: &[(PathBuf, Vec<u8>, u32, i64)]| {
        let cut = |e: &(PathBuf, Vec<u8>, u32, i64)| (e.0.clone(), e.1.clone(), e.2);
        t.iter().map(cut).collect::<Vec<_>>()
    };
    assert_eq!(names(&tree(&p.near(""))), names(&before));

    // Only a folder inside is the same one, because it is mounted there.
    let (near, far) = (p.near("d"), p.far("d"));
    fs::create_dir(&far).unwrap();
    let wrap = ["bwrap", "--dev-bind", "/", "/", "--bind"];
    let wrap = [
        wrap.as_slice(),
        &[near.to_str().unwrap(), far.to_str().unwrap()],
    ]
    .concat();
    let works = Command::new(wrap[0]).args(&wrap[1..]).arg("true").output();
    if !works.is_ok_and(|w| w.status.success()) {
        return eprintln!("not tested with a mounted folder: bwrap does not work here");
    }
    let wrap = format!("exec {} /usr/lib/openssh/sftp-server;", wrap.join(" "));
    p.connect(&wrap);
    for r in [o.mv(&p.near("d"), &p.there(""), Policy::Merge, &GO), {
        fs::create_dir(p.near("x")).unwrap();
        o.mv(&p.there("d"), &p.near(""), Policy::Merge, &GO)
    }] {
        let e = r.unwrap_err().to_string();
        assert!(e.contains("same folder on both sides"), "{e}");
    }
    fs::remove_dir(p.near("x")).unwrap();
    assert_eq!(names(&tree(&p.near(""))), names(&before));
}

#[test]
fn only_what_was_brought_is_removed() {
    let p = Place::new("brought");
    let (mut o, _) = p.ops();
    some_tree(&p.far("t"));
    fs::write(p.far("t/deep/edited"), "1").unwrap();
    let (files, t) = remote::for_copying(&p.there("t")).unwrap();
    let mut seen = vec![];
    for d in ["deep/deeper", "deep", "empty", ""] {
        let d = t.join(d);
        let inside = files.list(&d, &GO).unwrap();
        let inside = inside
            .into_iter()
            .filter(|i| i.1.kind() != remote::Kind::Folder);
        seen.extend(inside.map(|(n, a)| (d.join(n), a)));
        seen.push((d.clone(), files.stat(&d, &GO).unwrap()));
    }
    fs::write(p.far("t/deep/edited"), "22").unwrap();
    fs::write(p.far("t/deep/deeper/added"), "a").unwrap();
    files.remove_same(&seen, &GO).unwrap_err();
    let left: Vec<_> = tree(&p.far("t")).into_iter().map(|e| e.0).collect();
    let want = [
        "",
        "deep",
        "deep/deeper",
        "deep/deeper/added",
        "deep/edited",
    ];
    assert_eq!(left, want.map(PathBuf::from));

    if fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0) {
        return; // may do everything
    }
    // Brought here, but it may not be taken away there; and the other way round, not begun.
    for d in [p.near("shut"), p.far("shut")] {
        fs::create_dir(&d).unwrap();
        fs::write(d.join("f"), "f").unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o500)).unwrap();
    }
    let r = o.mv(&p.there("shut/f"), &p.near(""), Policy::Skip, &GO);
    let w = r.unwrap().warnings;
    assert!(w.len() == 1 && w[0].contains("permission"), "{w:?}");
    assert!(p.near("f").exists() && p.far("shut/f").exists());
    o.mv(&p.near("shut/f"), &p.there("t"), Policy::Skip, &GO)
        .unwrap_err();
    assert!(p.near("shut/f").exists() && !p.far("t/f").exists());
    for d in [p.near("shut"), p.far("shut")] {
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
    }
    // Cancelled before it begins.
    let stop = AtomicBool::new(true);
    o.mv(&p.near("f"), &p.there("t"), Policy::Skip, &stop)
        .unwrap_err();
    o.mv(&p.there("t"), &p.near(""), Policy::Skip, &stop)
        .unwrap_err();
    assert!(p.near("f").exists() && p.far("t/deep/edited").exists());
    nothing_hidden(&p.root);
}

#[test]
fn what_is_added_during_a_move_stays() {
    let p = Place::new("added");
    let (mut o, _) = p.ops();
    fs::create_dir(p.far("t")).unwrap();
    for i in 0..40 {
        fs::write(p.far(&format!("t/{i}")), vec![i as u8; 3 << 20]).unwrap();
    }
    // As soon as the first file arrives, the folder has been read.
    p.connect(&format!(
        "(until ls {}/.fm-tmp-*/*/* >/dev/null 2>&1; do sleep 0.002; done; echo new >{}/added) &",
        p.near("").display(),
        p.far("t").display()
    ));
    let r = o.mv(&p.there("t"), &p.near(""), Policy::Skip, &GO).unwrap();
    assert!(r.warnings[0].contains("could not be removed"), "{r:?}");
    assert_eq!(fs::read_dir(p.near("t")).unwrap().count(), 40);
    let left: Vec<_> = tree(&p.far("t")).into_iter().map(|e| e.0).collect();
    assert_eq!(left, ["", "added"].map(PathBuf::from));
}

/// Permissions are changed only inside the test's own folder, too.
#[test]
fn permissions() {
    let p = Place::new("perms");
    let mode = |f: &str| p.far(f).metadata().unwrap().mode() & 0o7777;
    let set = |f: &str, m| fs::set_permissions(p.far(f), fs::Permissions::from_mode(m)).unwrap();
    // With the addition that never follows links, and for servers without it.
    for deny in ["", "exec /usr/lib/openssh/sftp-server -P lsetstat;"] {
        p.connect(deny);
        fs::create_dir_all(p.far("t/in/deep")).unwrap();
        for i in 0..70 {
            fs::write(p.far(&format!("t/in/{i}")), "x").unwrap();
            set(&format!("t/in/{i}"), 0o644);
        }
        fs::write(p.far("t/in/deep/\n"), "x").unwrap();
        fs::write(p.far("t/run"), "x").unwrap();
        fs::write(p.far("outside"), "x").unwrap();
        for (f, m) in [
            ("t/run", 0o4755),
            ("outside", 0o644),
            ("t/in/deep/\n", 0o600),
        ] {
            set(f, m);
        }
        for d in ["t", "t/in", "t/in/deep"] {
            set(d, 0o755);
        }
        let _ = symlink(p.far("outside"), p.far("t/link"));
        let _ = symlink(p.far("outside"), p.far("link"));
        let n = ops::count(&[p.there("t")], &GO, &mut |_| {});
        assert_eq!((n.files, n.folders, n.links, n.bytes), (72, 3, 1, 72));

        // One file: nothing else, and the special bits stay.
        let how = |set, clear| Change { set, clear };
        let r = change(&[p.there("t/run")], how(0o020, 0o001), false, &GO);
        assert_eq!((r.done, r.failed, r.error), (1, 0, None));
        assert_eq!((mode("t/run"), mode("t")), (0o4774, 0o755));
        // A folder alone, then with all inside. Files keep "run", links are left alone.
        let r = change(&[p.there("t")], how(0, 0o005), false, &GO);
        assert_eq!((r.done, mode("t"), mode("t/in")), (1, 0o750, 0o755));
        let r = change(&[p.there("t")], how(0o010, 0o777 & !0o710), true, &GO);
        assert_eq!(
            (r.done, r.same, r.failed, r.ignored),
            (74, 1, 0, 0),
            "{r:?}"
        );
        assert_eq!((mode("t"), mode("t/in/deep")), (0o710, 0o710));
        assert_eq!((mode("t/in/69"), mode("t/run")), (0o600, 0o4710));
        // Even the way in can be taken away and given back.
        let r = change(&[p.there("t")], how(0, 0o777), true, &GO);
        assert_eq!((r.done, r.failed), (75, 0), "{r:?}");
        assert_eq!(mode("t"), 0);
        let r = change(&[p.there("t")], how(0o700, 0), true, &GO);
        assert_eq!((r.done, r.failed), (75, 0), "{r:?}");
        assert_eq!((mode("t/in/deep"), mode("t/in/0")), (0o700, 0o600));
        // Links, as chosen, and what is gone.
        let r = change(&[p.there("link")], how(0o777, 0), true, &GO);
        assert_eq!((r.done, r.failed), (0, 0));
        let r = change(&[p.there("gone")], how(0o777, 0), true, &GO);
        assert_eq!((r.done, r.failed), (0, 1));
        // The request itself does not follow a link that appeared after the look either.
        let (files, link) = remote::for_copying(&p.there("link")).unwrap();
        files.set_modes(&[(link, 0o777)], &GO)[0]
            .as_ref()
            .unwrap_err();
        assert_eq!(mode("outside"), 0o644);
        let stop = AtomicBool::new(true);
        let r = change(&[p.there("t")], how(0o077, 0), true, &stop);
        assert!(r.stopped && r.done == 0 && mode("t") == 0o700);
    }
}

/// The connection ends after so many bytes, each time.
fn cut(p: &Place, up: bool, after: usize) {
    let server = "/usr/lib/openssh/sftp-server";
    // Not `dd`: it counts a short read as a full one, so a slow drive would mean an early cut.
    let head = format!("stdbuf -o0 head -c {after}");
    p.connect(&match up {
        true => format!("{head} | {server}; exit;"),
        false => format!("{server} | ({head}; kill -9 $$); exit;"),
    });
}
struct Going<'a> {
    p: &'a Place,
    up: bool,
    ops: Ops,
    q: Mutex<Queue>,
}
impl Going<'_> {
    /// Begins a job that is cut off, with `d` from one side to the other.
    fn new(p: &Place, up: bool, kind: Kind, after: usize) -> Going<'_> {
        remote::SAVE_EVERY.store(1 << 20, Ordering::Relaxed);
        let (ops, _) = p.ops();
        let q = Mutex::new(Queue::open(&ops).unwrap());
        let (from, to) = match up {
            true => (p.near("d"), p.there("")),
            false => (p.there("d"), p.near("")),
        };
        q.lock()
            .unwrap()
            .add(kind, &to, &[(from, Policy::Skip)])
            .unwrap();
        let mut g = Going { p, up, ops, q };
        cut(p, up, after);
        let (failed, notes) = g.run();
        assert_eq!(failed, 1);
        assert!(notes[0].contains("goes on where it stopped"), "{notes:?}");
        g
    }
    fn run(&mut self) -> (i64, Vec<String>) {
        let mut end = None;
        run(&self.q, &mut self.ops, &GO, |e| end = Some(e)).unwrap();
        match end {
            Some(Event::JobEnd { failed, notes, .. }) => (failed, notes),
            e => panic!("{e:?}"),
        }
    }
    fn again(&mut self) -> (i64, Vec<String>) {
        self.q.lock().unwrap().retry().unwrap();
        self.run()
    }
    fn dest(&self, f: &str) -> PathBuf {
        [self.p.near(f), self.p.far(f)][usize::from(self.up)].clone()
    }
    /// The only file of our hidden folder that is not complete.
    fn half(&self) -> PathBuf {
        let all = look(&self.dest(""));
        let mut all = all.into_iter().filter(|e| e.1.len() > 1 << 20);
        let half = all.next().unwrap().0;
        assert!(half.to_string_lossy().contains(".fm-tmp"));
        half
    }
}
/// Bytes that are nowhere the same.
fn noise(n: usize) -> Vec<u8> {
    let mut x = 88_172_645_463_325_252u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()
    };
    (0..n.div_ceil(8)).flat_map(|_| next()).take(n).collect()
}

#[test]
fn cut_off_many_times() {
    for (up, name) in [(true, "cuts-up"), (false, "cuts-down")] {
        let p = Place::new(name);
        let src = if up { p.near("d") } else { p.far("d") };
        some_tree(&src);
        // Read only, which must not be in the way, and stay so.
        // This server throws away its last answers when it is cut off, so sending gets on less.
        let size = if up { 60 << 20 } else { 130 << 20 };
        fs::write(src.join("deep/m-long"), noise(size)).unwrap();
        let read_only = fs::Permissions::from_mode(0o440);
        fs::set_permissions(src.join("deep/m-long"), read_only).unwrap();
        long_ago(&src.join("deep/m-long"));
        long_ago(&src.join("deep"));
        let want = tree(&src);
        let mut g = Going::new(&p, up, Kind::Move, 7 << 20);
        let mut cuts = 1;
        let notes = loop {
            // Never enough for all of it, so without going on this would never end.
            cut(&p, up, (6 << 20) + cuts * 7_919_317 % (3 << 20));
            let (failed, notes) = g.again();
            if failed == 0 {
                break notes;
            }
            assert_eq!(tree(&src), want);
            cuts += 1;
            assert!(cuts < 200, "no way forward: {notes:?}");
        };
        eprintln!("{name}: cut off {cuts} times {notes:?}");
        assert!(cuts >= 6, "only {cuts}");
        assert_eq!(tree(&g.dest("d")), want);
        // It can also be cut off in the very last steps. That is said, and nothing is lost.
        let last = [
            "still on the server",
            "already there",
            "could not be removed",
        ];
        let said = |l: &str| notes.iter().any(|n| n.contains(l));
        assert!(
            notes.is_empty() || last.iter().any(|l| said(l)),
            "{notes:?}"
        );
        // If the answer to the very last removal got lost, it is gone although that is said.
        assert!(!src.exists() || said(last[1]) || said(last[2]), "{notes:?}");
        p.connect("");
        g.ops.sweep().unwrap();
        nothing_hidden(&p.root);
    }
}

/// The size the plan asks for. Needs 2 GB on the drive, so it is started by hand.
#[test]
#[ignore = "large"]
fn a_gigabyte_cut_off_twenty_times() {
    let sum = |f: PathBuf| {
        let out = Command::new("sha256sum").arg(f).output().unwrap().stdout;
        String::from_utf8(out[..64].to_vec()).unwrap()
    };
    for (up, name) in [(true, "long-up"), (false, "long-down")] {
        let p = Place::new(name);
        let src = if up { p.near("d") } else { p.far("d") };
        let mut make = Command::new("sh");
        make.args(["-c", "head -c 1G /dev/urandom >\"$0\""])
            .arg(&src);
        assert!(make.status().unwrap().success());
        let want = sum(src);
        let mut random = noise(8 * 20).into_iter().step_by(8).map(usize::from);
        let mut after = || (15 << 20) + random.next().unwrap() * (100 << 10);
        let mut g = Going::new(&p, up, Kind::Copy, after());
        for _ in 1..20 {
            cut(&p, up, after());
            let (failed, notes) = g.again();
            assert_eq!(failed, 1);
            assert!(notes[0].contains("goes on where it stopped"), "{notes:?}");
        }
        let half = fs::metadata(g.half()).unwrap();
        assert!(half.len() > 100 << 20, "only {} there", half.len());
        p.connect("");
        assert_eq!(g.again(), (0, vec![]));
        assert_eq!(fs::metadata(g.dest("d")).unwrap().ino(), half.ino());
        assert_eq!(sum(g.dest("d")), want);
        nothing_hidden(&p.root);
    }
}

#[test]
fn what_changed_while_it_was_cut_off() {
    for (up, name) in [(true, "chg-up"), (false, "chg-down")] {
        let p = Place::new(name);
        let src = if up { p.near("d") } else { p.far("d") };
        fs::create_dir_all(src.join("a")).unwrap();
        // First, because some drives list the newest first: the others should come before it.
        let long = noise(20 << 20);
        fs::write(src.join("a/long"), &long).unwrap();
        for f in ["a/1", "a/2", "a/3"] {
            fs::write(src.join(f), f).unwrap();
        }
        let mut g = Going::new(&p, up, Kind::Copy, 12 << 20);
        // Another file in its place, and others changed, gone and new.
        let mut other = long.clone();
        other[5] ^= 1;
        other.push(0);
        fs::write(src.join("a/long"), &other).unwrap();
        fs::write(src.join("a/1"), "changed").unwrap();
        fs::remove_file(src.join("a/2")).unwrap();
        fs::write(src.join("a/4"), "4").unwrap();
        cut(&p, up, 18 << 20);
        let (failed, _) = g.again();
        assert_eq!(failed, 1);
        // The old server may still be busy.
        std::thread::sleep(std::time::Duration::from_millis(300));
        // What is there does not fit, though the size and all we know does.
        let half = fs::File::options().write(true).open(g.half()).unwrap();
        use std::os::unix::fs::FileExt;
        let n = half.metadata().unwrap().len();
        half.write_all_at(&vec![7; 7 << 20], n - (7 << 20)).unwrap();
        drop(half);
        p.connect("");
        let (failed, notes) = g.again();
        assert_eq!(failed, 0, "{notes:?}");
        assert!(notes[0].contains("from the beginning"), "{notes:?}");
        assert_eq!(tree(&g.dest("d")), tree(&src));
        nothing_hidden(&p.root);
    }
}

#[test]
fn a_change_is_said() {
    let p = Place::new("said");
    fs::create_dir(p.near("d")).unwrap();
    fs::write(p.near("d/long"), noise(20 << 20)).unwrap();
    let mut g = Going::new(&p, true, Kind::Copy, 12 << 20);
    fs::write(p.near("d/long"), "short now").unwrap();
    p.connect("");
    let (failed, notes) = g.again();
    assert!(failed == 0 && notes[0].contains("changed in the meantime"));
    assert_eq!(tree(&p.far("d")), tree(&p.near("d")));
    nothing_hidden(&p.root);
}

#[test]
fn goes_on_after_a_crash_or_is_thrown_away() {
    for (up, name) in [(true, "crash-up"), (false, "crash-down")] {
        let p = Place::new(name);
        let src = if up { p.near("d") } else { p.far("d") };
        fs::create_dir(&src).unwrap();
        fs::write(src.join("long"), noise(20 << 20)).unwrap();
        let g = Going::new(&p, up, Kind::Copy, 15 << 20);
        let half = g.half();
        drop(g);
        // As if the program had been killed instead.
        let c = rusqlite::Connection::open(p.root.join("home/journal.db")).unwrap();
        c.execute_batch(
            "UPDATE journal SET state='intent' WHERE state='part';
             UPDATE items SET state='running'; UPDATE jobs SET state='queued';",
        )
        .unwrap();
        drop(c);
        // A process that another test starts just now can hold our lock for a moment. Then this
        // counts as a second window, which leaves everything as it is.
        let (ops, notes) = (0..50)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                Some(p.ops()).filter(|(_, notes)| !notes.is_empty())
            })
            .expect("nothing was said about the copy");
        assert!(notes[0].contains("can go on where it stopped"), "{notes:?}");
        assert!(half.exists());
        let q = Mutex::new(Queue::open(&ops).unwrap());
        assert_eq!(q.lock().unwrap().status().unwrap().unfinished, 1);
        let mut g = Going { p: &p, up, ops, q };
        g.q.lock().unwrap().resume().unwrap();
        cut(&p, up, 15 << 20); // not enough for all of it
        assert_eq!(g.run(), (0, vec![]));
        assert_eq!(tree(&g.dest("d")), tree(&src));
        nothing_hidden(&p.root);
        drop(g);

        // Thrown away by the user: nothing stays.
        fs::remove_dir_all([p.near("d"), p.far("d")][usize::from(up)].clone()).unwrap();
        let mut g = Going::new(&p, up, Kind::Copy, 12 << 20);
        g.ops.sweep().unwrap();
        assert!(g.half().exists());
        g.q.lock().unwrap().discard().unwrap();
        p.connect("");
        g.ops.sweep().unwrap();
        nothing_hidden(&p.root);
        assert!(src.join("long").exists() && !g.dest("d").exists());
    }
}

/// Without anybody pressing "Retry": only copies and moves that a lost connection cut off.
#[test]
fn what_goes_on_by_itself() {
    let p = Place::new("alone");
    fs::write(p.near("d"), noise(20 << 20)).unwrap();
    let mut g = Going::new(&p, true, Kind::Move, 9 << 20);
    let status = |g: &Going| g.q.lock().unwrap().status().unwrap();
    // Failed for another reason: its folder is not there.
    let add = |g: &Going, kind, from: PathBuf, to: PathBuf| {
        let items = [(from, Policy::Skip)];
        g.q.lock().unwrap().add(kind, &to, &items).unwrap();
    };
    add(&g, Kind::Copy, p.near("none"), p.near(""));
    assert_eq!(g.run().0, 1);
    // A delete was confirmed for what was there then.
    fs::write(p.far("old"), "x").unwrap();
    remote::set_open(&p.name, None);
    add(&g, Kind::Delete, p.there("old"), PathBuf::new());
    assert_eq!(g.run().0, 1);
    assert_eq!((status(&g).failed, status(&g).waiting), (3, 1));

    let go_on = |g: &mut Going| {
        g.q.lock().unwrap().go_on().unwrap();
        let mut done = 0;
        run(&g.q, &mut g.ops, &GO, |e| {
            if let Event::JobEnd { done: n, .. } = e {
                done += n;
            }
        })
        .unwrap();
        done
    };
    assert_eq!(go_on(&mut g), 0, "still not connected");
    assert_eq!(status(&g).waiting, 1);
    p.connect("");
    let half = fs::metadata(g.half()).unwrap().ino();
    assert_eq!(go_on(&mut g), 1);
    assert_eq!(fs::read(p.far("d")).unwrap(), noise(20 << 20));
    assert_eq!(fs::metadata(p.far("d")).unwrap().ino(), half);
    assert!(!p.near("d").exists() && p.far("old").exists());
    assert_eq!((status(&g).failed, status(&g).waiting), (2, 0));
    assert_eq!(go_on(&mut g), 0);

    // What was dismissed stays dismissed.
    remote::set_open(&p.name, None);
    add(&g, Kind::Copy, p.there("old"), p.near(""));
    assert_eq!(g.run().0, 1);
    g.q.lock().unwrap().discard().unwrap();
    p.connect("");
    assert_eq!(go_on(&mut g), 0);
    assert!(!p.near("old").exists());
}

#[test]
fn between_servers() {
    let p = Place::new("between").with_second();
    let (mut o, _) = p.ops();
    some_tree(&p.far("t"));
    let want = tree(&p.far("t"));
    let r = o.copy(&p.there("t"), &p.there2(""), Policy::Skip, &GO);
    let r = r.unwrap();
    assert_eq!((r.dest, r.warnings), (Some(p.there2("t")), vec![]));
    assert_eq!(tree(&p.far2("t")), want);
    assert!(o
        .undo()
        .unwrap_err()
        .to_string()
        .contains("cannot be undone"));
    // From a server to another place on it, and beside itself.
    fs::create_dir(p.far("sub")).unwrap();
    o.copy(&p.there("t"), &p.there("sub"), Policy::Skip, &GO)
        .unwrap();
    assert_eq!(tree(&p.far("sub/t")), want);
    let r = o.copy(&p.there("t"), &p.there(""), Policy::KeepBoth, &GO);
    assert_eq!(r.unwrap().dest, Some(p.there("t (copy)")));
    assert_eq!(tree(&p.far("t (copy)")), want);
    // Moved to the other server.
    let r = o.mv(&p.there("sub/t"), &p.there2("t"), Policy::Skip, &GO);
    assert_eq!(r.unwrap().warnings, Vec::<String>::new());
    assert_eq!(tree(&p.far2("t/t")), want);
    assert!(!p.far("sub/t").exists() && p.far("sub").exists());
    // Moved on one server: the same file under a new name, whatever is in it.
    let id = fs::metadata(p.far("t/big")).unwrap().ino();
    let made = Command::new("mkfifo").arg(p.far("t/pipe")).status();
    assert!(made.unwrap().success());
    let r = o.mv(&p.there("t"), &p.there("sub"), Policy::Skip, &GO);
    assert_eq!(r.unwrap().warnings, Vec::<String>::new());
    assert_eq!(fs::metadata(p.far("sub/t/big")).unwrap().ino(), id);
    assert!(!p.far("t").exists());
    nothing_hidden(&p.root);
    assert_eq!(fs::read_dir(p.near("")).unwrap().count(), 0);
    let stop = AtomicBool::new(true);
    o.mv(&p.there("sub/t"), &p.there2(""), Policy::Skip, &stop)
        .unwrap_err();
    o.copy(&p.there("none"), &p.there2(""), Policy::Skip, &GO)
        .unwrap_err();
    assert!(p.far("sub/t/big").exists());
    nothing_hidden(&p.root);
}

#[test]
fn between_servers_onto_taken_names() {
    let p = Place::new("between-taken").with_second();
    let (mut o, _) = p.ops();
    let read = |f: PathBuf| fs::read_to_string(f).unwrap();
    // To the other server, and to another folder of the same one.
    for (dst, dst_dir) in [(p.far2("to"), p.there2("to")), (p.far("to"), p.there("to"))] {
        for kind in [Kind::Copy, Kind::Move] {
            let src = p.far("from");
            let fresh = || {
                for d in [&src, &dst] {
                    let _ = fs::remove_dir_all(d);
                    fs::create_dir_all(d.join("d/in")).unwrap();
                }
                for (f, new, old) in [
                    ("f", "new", "old"),
                    ("d/same", "s", "s"),
                    ("d/in/x", "a", "b"),
                ] {
                    fs::write(src.join(f), new).unwrap();
                    fs::write(dst.join(f), old).unwrap();
                }
                symlink("f", src.join("d/link")).unwrap();
                symlink("f", dst.join("d/link")).unwrap();
            };
            let mut go = |f: &str, policy| match kind {
                Kind::Copy => o.copy(&p.there("from").join(f), &dst_dir, policy, &GO),
                _ => o.mv(&p.there("from").join(f), &dst_dir, policy, &GO),
            };
            let stays = |f: &str| assert_eq!(src.join(f).exists(), kind == Kind::Copy, "{f}");
            fresh();
            for f in ["f", "d"] {
                assert_eq!(go(f, Policy::Skip).unwrap().dest, None);
                assert!(src.join(f).exists());
            }
            assert_eq!(read(dst.join("f")), "old");
            go("f", Policy::KeepBoth).unwrap();
            assert_eq!(
                (read(dst.join("f")), read(dst.join("f (copy)"))),
                ("old".into(), "new".into())
            );
            stays("f");
            let e = go("d", Policy::Replace).unwrap_err().to_string();
            assert!(e.contains("not replaced"), "{e}");
            assert!(src.join("d/in/x").exists());
            fresh();
            go("f", Policy::Replace).unwrap();
            assert_eq!(read(dst.join("f")), "new");
            stays("f");
            let r = go("d", Policy::Merge).unwrap();
            assert_eq!(r.warnings, Vec::<String>::new());
            stays("d");
            assert_eq!(
                (read(dst.join("d/in/x")), read(dst.join("d/in/x (copy)"))),
                ("b".into(), "a".into())
            );
            assert_eq!(fs::read_dir(dst.join("d")).unwrap().count(), 3);
            nothing_hidden(&p.root);
        }
    }
}

/// Both servers are this computer, and one shows the folder of the other under another name.
#[test]
fn between_servers_onto_itself() {
    let p = Place::new("between-itself").with_second();
    let (mut o, _) = p.ops();
    some_tree(&p.far("d"));
    fs::write(p.far("f"), "f").unwrap();
    symlink(p.far(""), p.far2("other-name")).unwrap();
    symlink(p.far(""), p.far("own-name")).unwrap();
    let names = || {
        tree(&p.far(""))
            .into_iter()
            .map(|e| (e.0, e.1, e.2))
            .collect::<Vec<_>>()
    };
    let before = names();
    let same = [p.there2("other-name"), p.there("own-name"), p.there("")];
    for policy in [
        Policy::Skip,
        Policy::KeepBoth,
        Policy::Replace,
        Policy::Merge,
    ] {
        for i in ["f", "d"] {
            for to in &same {
                let e = o.mv(&p.there(i), to, policy, &GO).unwrap_err().to_string();
                assert!(e.contains("same folder on both sides"), "{e}");
            }
        }
        for to in &same {
            let e = o.mv(&p.there("d"), &to.join("d/deep"), policy, &GO);
            let e = e.unwrap_err().to_string();
            assert!(e.contains("into itself"), "{e}");
            let e = o.copy(&p.there("d"), &to.join("d/deep"), policy, &GO);
            let e = e.unwrap_err().to_string();
            assert!(e.contains("into itself"), "{e}");
        }
    }
    assert_eq!(names(), before);
}

/// The same size, so only its time tells.
#[test]
fn between_servers_changed_while_copying() {
    let p = Place::new("between-changed").with_second();
    let (mut o, _) = p.ops();
    // Each its own file: the server of the round before also touches one when it ends.
    for (kind, name) in [(Kind::Copy, "a"), (Kind::Move, "b")] {
        let f = p.far(name);
        fs::write(&f, noise(20 << 20)).unwrap();
        p.connect(&format!(
            "/usr/lib/openssh/sftp-server | (stdbuf -o0 head -c {}; touch -cd @1000 '{}'; cat); exit;",
            8 << 20,
            f.display()
        ));
        let r = match kind {
            Kind::Copy => o.copy(&p.there(name), &p.there2(""), Policy::Skip, &GO),
            _ => o.mv(&p.there(name), &p.there2(""), Policy::Skip, &GO),
        };
        let e = r.unwrap_err().to_string();
        assert!(e.contains("changed while copying"), "{e}");
        assert!(f.exists());
        assert_eq!(fs::read_dir(p.far2("")).unwrap().count(), 0);
    }
}

/// Either server goes away again and again. The move ends all the same, with nothing lost.
#[test]
fn between_servers_cut_off_many_times() {
    for (source, name) in [(true, "cuts-from"), (false, "cuts-to")] {
        let p = Place::new(name).with_second();
        remote::SAVE_EVERY.store(1 << 20, Ordering::Relaxed);
        some_tree(&p.far("d"));
        fs::write(p.far("d/deep/m-long"), noise(40 << 20)).unwrap();
        let read_only = fs::Permissions::from_mode(0o440);
        fs::set_permissions(p.far("d/deep/m-long"), read_only).unwrap();
        for f in ["d/deep/m-long", "d/deep"] {
            long_ago(&p.far(f));
        }
        let want = tree(&p.far("d"));
        let (mut ops, _) = p.ops();
        let q = Mutex::new(Queue::open(&ops).unwrap());
        let items = [(p.there("d"), Policy::Skip)];
        q.lock()
            .unwrap()
            .add(Kind::Move, &p.there2(""), &items)
            .unwrap();
        // A server that sends is cut in what it sends, one that receives in what it gets.
        let cut = |after: usize| {
            let server = "/usr/lib/openssh/sftp-server";
            let head = format!("stdbuf -o0 head -c {after}");
            match source {
                true => p.connect(&format!("{server} | ({head}; kill -9 $$); exit;")),
                false => p.connect_to(&p.second(), &format!("{head} | {server}; exit;")),
            }
        };
        let mut cuts = 0;
        let notes = loop {
            cut((6 << 20) + cuts * 7_919_317 % (3 << 20));
            let mut end = None;
            run(&q, &mut ops, &GO, |e| end = Some(e)).unwrap();
            let Some(Event::JobEnd { failed, notes, .. }) = end else {
                panic!("nothing was done");
            };
            if failed == 0 {
                break notes;
            }
            assert_eq!(tree(&p.far("d")), want);
            cuts += 1;
            assert!(cuts < 100, "no way forward: {notes:?}");
            // It goes on by itself, but only when both are there.
            if cuts == 1 {
                for name in [p.name.clone(), p.second()] {
                    let files = remote::find(&remote::at(&name, Path::new("/"))).unwrap().0;
                    remote::set_open(&name, None);
                    q.lock().unwrap().go_on().unwrap();
                    assert_eq!(q.lock().unwrap().status().unwrap().waiting, 1);
                    remote::set_open(&name, Some(files));
                }
            }
            q.lock().unwrap().go_on().unwrap();
            assert_eq!(q.lock().unwrap().status().unwrap().waiting, 0);
        };
        eprintln!("{name}: cut off {cuts} times {notes:?}");
        assert!(cuts >= 4, "only {cuts}");
        assert_eq!(tree(&p.far2("d")), want);
        let said = |l: &str| notes.iter().any(|n| n.contains(l));
        assert!(!p.far("d").exists() || said("already there") || said("could not be removed"));
        p.connect("");
        p.connect_to(&p.second(), "");
        ops.sweep().unwrap();
        nothing_hidden(&p.root);
    }
}

/// Folders with many small files: empty ones, some that can only be read, names of all kinds.
fn many_small(d: &Path) {
    for f in ["", "a", "a/b"] {
        fs::create_dir_all(d.join(f)).unwrap();
        for i in 0..300usize {
            let p = d.join(f).join(format!("{i:03} '\n$x"));
            fs::write(&p, noise(i * 97 % 40_000)).unwrap();
            if i % 7 == 0 {
                fs::set_permissions(&p, fs::Permissions::from_mode(0o440)).unwrap();
            }
            long_ago(&p);
        }
    }
    for f in ["a/b", "a", ""] {
        long_ago(&d.join(f));
    }
}

#[test]
fn many_small_files_there_and_back() {
    let p = Place::new("many");
    let (mut ops, _) = p.ops();
    many_small(&p.near("d"));
    let want = tree(&p.near("d"));
    let up = ops
        .copy(&p.near("d"), &p.there(""), Policy::Skip, &GO)
        .unwrap();
    assert!(up.warnings.is_empty(), "{:?}", up.warnings);
    assert_eq!(tree(&p.far("d")), want);
    fs::create_dir(p.near("back")).unwrap();
    ops.mv(&p.there("d"), &p.near("back"), Policy::Skip, &GO)
        .unwrap();
    assert_eq!(tree(&p.near("back/d")), want);
    assert!(!p.far("d").exists());

    // Into a folder that is there: the same are left alone, others get a second name.
    fs::create_dir_all(p.far("d")).unwrap();
    fs::copy(p.near("d/001 '\n$x"), p.far("d/001 '\n$x")).unwrap();
    fs::write(p.near("back/d/002 '\n$x"), "other").unwrap();
    let r = ops
        .copy(&p.near("back/d"), &p.near(""), Policy::Merge, &GO)
        .unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(tree(&p.near("d")).len(), want.len() + 1);
    ops.copy(&p.near("d"), &p.there(""), Policy::Merge, &GO)
        .unwrap();
    assert_eq!(tree(&p.far("d")).len(), want.len() + 1);
    let r = ops
        .copy(&p.there("d"), &p.near(""), Policy::Merge, &GO)
        .unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(tree(&p.near("d")).len(), want.len() + 1);
    nothing_hidden(&p.root);
}

/// One file that cannot be read ends it, and nothing is left on either side.
#[test]
fn many_small_files_with_a_bad_one() {
    // Root may read everything, and the checks on GitHub run as root.
    if rustix::process::getuid().is_root() {
        return;
    }
    let p = Place::new("many-bad");
    let (mut ops, _) = p.ops();
    for side in [p.near("d"), p.far("d")] {
        many_small(&side);
        let no = fs::Permissions::from_mode(0o000);
        fs::set_permissions(side.join("a/150 '\n$x"), no).unwrap();
    }
    let e = |r: std::io::Result<ops::Report>| r.unwrap_err().to_string();
    fs::create_dir(p.near("to")).unwrap();
    for from in [p.near("d"), p.there("d")] {
        let e = e(ops
            .mv(&from, &p.near("to"), Policy::Skip, &GO)
            .and_then(|r| {
                // On one drive a move is only a new name, so that one is copied.
                let back = ops.mv(&p.near("to/d"), &p.near(""), Policy::Skip, &GO);
                back.unwrap();
                assert!(r.warnings.is_empty());
                ops.copy(&from, &p.near("to"), Policy::Skip, &GO)
            }));
        assert!(e.to_lowercase().contains("permission"), "{e}");
        assert_eq!(fs::read_dir(p.near("to")).unwrap().count(), 0);
    }
    fs::create_dir(p.far("to")).unwrap();
    let e = e(ops.mv(&p.near("d"), &p.there("to"), Policy::Skip, &GO));
    assert!(e.to_lowercase().contains("permission"), "{e}");
    assert_eq!(fs::read_dir(p.far("to")).unwrap().count(), 0);
    for side in [p.near("d"), p.far("d")] {
        assert_eq!(fs::read_dir(side.join("a")).unwrap().count(), 301);
        let yes = fs::Permissions::from_mode(0o600);
        fs::set_permissions(side.join("a/150 '\n$x"), yes).unwrap();
    }
    nothing_hidden(&p.root);
}

#[test]
fn many_small_files_cancelled() {
    let p = Place::new("many-stop");
    many_small(&p.near("d"));
    many_small(&p.far("e"));
    fs::create_dir(p.near("to")).unwrap();
    let want = (tree(&p.near("d")), tree(&p.far("e")));
    let (mut ops, _) = p.ops();
    let mut stopped = 0;
    for ms in 0..30u64 {
        for (from, to) in [
            (p.near("d"), p.near("to")),
            (p.near("d"), p.there("")),
            (p.there("e"), p.near("to")),
        ] {
            let stop = Arc::new(AtomicBool::new(false));
            let s = stop.clone();
            let t = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(ms * 3));
                s.store(true, Ordering::Relaxed);
            });
            let r = ops.copy(&from, &to, Policy::Skip, &stop);
            t.join().unwrap();
            // All of it, or nothing.
            let name = from.file_name().unwrap();
            let dest = match to == p.near("to") {
                true => p.near("to").join(name),
                false => p.far("").join(name),
            };
            let whole = if name == "d" { &want.0 } else { &want.1 };
            match r {
                Ok(_) => assert_eq!(&tree(&dest), whole),
                Err(e) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::Interrupted, "{e}");
                    assert!(!dest.exists());
                    stopped += 1;
                }
            }
            if dest.exists() {
                fs::remove_dir_all(&dest).unwrap();
            }
        }
    }
    assert!(stopped > 20, "only {stopped}");
    ops.sweep().unwrap();
    nothing_hidden(&p.root);
}

/// Each try gets on, whatever was under way when the connection ended.
#[test]
fn many_small_files_cut_off() {
    for (up, name) in [(true, "many-up"), (false, "many-down")] {
        let p = Place::new(name);
        let src = if up { p.near("d") } else { p.far("d") };
        many_small(&src);
        let want = tree(&src);
        // Each session for itself, and sending has five.
        let step = if up { 700_000 } else { 3_000_000 };
        let mut g = Going::new(&p, up, Kind::Move, step);
        let mut cuts = 1;
        let notes = loop {
            cut(&p, up, step + cuts * 7_919_317 % step);
            let (failed, notes) = g.again();
            if failed == 0 {
                break notes;
            }
            assert_eq!(tree(&src), want);
            cuts += 1;
            assert!(cuts < 200, "no way forward: {notes:?}");
        };
        eprintln!("{name}: cut off {cuts} times {notes:?}");
        assert!(cuts >= 2, "only {cuts}");
        assert_eq!(tree(&g.dest("d")), want);
        p.connect("");
        g.ops.sweep().unwrap();
        nothing_hidden(&p.root);
    }
}
