//! Copying to and from a "server": the real `sftp-server` of OpenSSH, started here without any
//! network. Needs the package `openssh-sftp-server`.
use ops::{run, Event, Kind, Ops, Policy, Queue, TrashCfg};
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
        let wrap = wrap.to_owned();
        let files = Sftp::over(move || {
            let mut c = Command::new("sh");
            c.args(["-c", &format!("{wrap} exec /usr/lib/openssh/sftp-server")]);
            c
        });
        remote::set_open(&self.name, Some(Arc::new(files.unwrap())));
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
    o.mv(&p.near("f"), &p.there(""), Policy::KeepBoth, &GO)
        .unwrap_err();
    o.mv(&p.there("f"), &p.near(""), Policy::KeepBoth, &GO)
        .unwrap_err();
    o.copy(&p.there("f"), &p.there(""), Policy::KeepBoth, &GO)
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
    let p = Place::new("lost");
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
    q.lock()
        .unwrap()
        .add(Kind::Copy, &p.there(""), &items)
        .unwrap();
    run(&q, &mut o, &GO, |e| end.push(e)).unwrap();
    let Some(Event::JobEnd {
        failed: 1, done: 0, ..
    }) = end.last()
    else {
        panic!("{end:?}");
    };
    assert!(!p.far("d").exists());
    // Without a connection the rest has to wait.
    remote::set_open(&p.name, None);
    o.sweep().unwrap();
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 1);
    // Something else that looks like ours, from another computer.
    fs::create_dir(p.far(".fm-tmp-0123456789abcdef")).unwrap();
    p.connect("");
    o.sweep().unwrap();
    assert!(p.far(".fm-tmp-0123456789abcdef").exists());
    assert_eq!(fs::read_dir(p.far("")).unwrap().count(), 1);
    // And trying again finishes the job.
    q.lock().unwrap().retry().unwrap();
    run(&q, &mut o, &GO, |_| {}).unwrap();
    assert_eq!(tree(&p.far("d")).len(), 41);
    assert_eq!(o.bytes().moved.load(Ordering::Relaxed), 3 << 20);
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
