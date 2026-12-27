//! Copying to and from, and changing, a server with WebDAV: `rclone`, on 127.0.0.1. Where it is
//! not installed nothing is tested, unless `FM_TEST_RCLONE` names it: then it has to be there.
use ops::{Ops, Policy, TrashCfg};
use remote::{connect_web, Address, Event, Way};
use std::{
    fs,
    net::{TcpListener, TcpStream},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{atomic::AtomicBool, mpsc::channel, Arc, Mutex},
    time::{Duration, Instant},
};

struct Place(PathBuf, Option<Child>);
impl Drop for Place {
    fn drop(&mut self) {
        if let Some(c) = &mut self.1 {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

static GO: AtomicBool = AtomicBool::new(false);

/// Names, contents and times, without the folder itself.
fn tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>, i64)> {
    let (mut all, mut todo) = (vec![], vec![root.to_owned()]);
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            let m = p.symlink_metadata().unwrap();
            let name = p.strip_prefix(root).unwrap().to_owned();
            if m.is_dir() {
                all.push((name, None, 0));
                todo.push(p);
            } else {
                assert_eq!(m.mode() & 0o600, 0o600, "one can't use it");
                all.push((name, Some(fs::read(&p).unwrap()), m.mtime()));
            }
        }
    }
    all.sort();
    all
}

/// `cache`: for how long the server goes on with what it knows of a folder.
fn with_server(
    name: &str,
    cache: &str,
    test: impl FnOnce(&mut Ops, &Path, &dyn Fn(&str) -> PathBuf),
) {
    let named = std::env::var_os("FM_TEST_RCLONE");
    let program = named.clone().unwrap_or("rclone".into());
    let root = std::env::temp_dir().join(format!("fm-ops-web-{name}-{}", std::process::id()));
    let far = root.join("far");
    fs::create_dir_all(far.join("t/deep/empty")).unwrap();
    fs::create_dir(root.join("near")).unwrap();
    fs::create_dir(root.join("home")).unwrap();
    let mut p = Place(root.clone(), None);
    fs::write(far.join("t/a b%41"), "x").unwrap();
    fs::write(far.join("t/deep/none"), "").unwrap();
    fs::write(far.join("t/deep/large"), vec![7; 3 << 20]).unwrap();
    let f = fs::File::open(far.join("t/deep/large")).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(784_111_777))
        .unwrap();

    // One after the other: a program that starts holds for a moment what is open here, so the port
    // of another test could still seem to answer.
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap();
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let mut c = Command::new(&program);
    c.args(["--config", "/dev/null", "serve", "webdav"])
        .arg(&far);
    c.args(["--addr", &format!("127.0.0.1:{port}")]);
    c.args(["--dir-cache-time", cache]);
    match c.stderr(Stdio::null()).spawn() {
        Ok(c) => p.1 = Some(c),
        Err(e) => {
            assert!(named.is_none(), "{e}");
            return println!("not tested: no rclone");
        }
    }
    drop(one);
    let end = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < end, "rclone did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let name = Address::parse(&format!("dav://127.0.0.1:{port}")).unwrap();
    let (tx, rx) = channel();
    let _c = connect_web(&name, root.join("known"), move |e| drop(tx.send(e))).unwrap();
    let files = match rx.recv_timeout(Duration::from_secs(20)).unwrap() {
        Event::Ready(Way::Files(files)) => files,
        Event::Ended(e) => panic!("not connected: {e:?}"),
        _ => panic!("not connected"),
    };
    remote::set_open(&name, Some(Arc::new(*files)));

    let mut cfg = TrashCfg::for_user();
    cfg.home = root.join("Trash");
    let (mut o, _) = Ops::open(&root.join("journal.db"), cfg).unwrap();
    let there = |p: &str| remote::at(&name, Path::new(p));
    test(&mut o, &root, &there);
    remote::set_open(&name, None);
    // Whatever happened, none of our own folders is left.
    for d in ["near", "far"] {
        let all = names(&root.join(d));
        assert!(all.iter().all(|n| !n.contains(".fm-")), "{all:?}");
    }
}

fn names(root: &Path) -> Vec<String> {
    let all = tree(root).into_iter();
    all.map(|e| e.0.to_string_lossy().into_owned()).collect()
}

#[test]
fn copying_both_ways() {
    with_server("both", "0s", |o, root, there| {
        let (near, far) = (root.join("near"), root.join("far"));
        let before = tree(&far);
        let r = o.copy(&there("/t"), &near, Policy::Skip, &GO).unwrap();
        assert!(r.warnings.is_empty(), "{r:?}");
        assert_eq!(tree(&near), before);

        // And back, under another name. This server keeps no times, and that is said once.
        fs::rename(near.join("t"), near.join("u")).unwrap();
        std::os::unix::fs::symlink("a b%41", near.join("u/link")).unwrap();
        let r = o.copy(&near.join("u"), &there("/"), Policy::Skip, &GO);
        let w = r.unwrap().warnings;
        assert!(w.iter().any(|w| w.contains("link: not a regular")), "{w:?}");
        assert!(w.len() <= 2, "{w:?}");
        fs::remove_file(near.join("u/link")).unwrap();
        let plain = |p: PathBuf| tree(&p).into_iter().map(|e| (e.0, e.1)).collect::<Vec<_>>();
        assert_eq!(plain(far.join("u")), plain(near.join("u")));
        assert_eq!(tree(&far.join("t")), tree(&near.join("u")), "as before");

        // A name that is taken.
        fs::write(near.join("f"), "new").unwrap();
        fs::write(far.join("f"), "old").unwrap();
        let at = |p| fs::read_to_string(far.join(p)).unwrap();
        let mut put = |how| o.copy(&near.join("f"), &there("/"), how, &GO);
        put(Policy::Skip).unwrap();
        assert_eq!(at("f"), "old");
        put(Policy::KeepBoth).unwrap();
        assert_eq!(at("f"), "old");
        assert_eq!(names(&far).iter().filter(|n| n.starts_with('f')).count(), 2);
        put(Policy::Replace).unwrap();
        assert_eq!(at("f"), "new");
        let e = o.copy(&near.join("u"), &there("/"), Policy::Replace, &GO);
        assert!(e.unwrap_err().to_string().contains("not replaced"));
    });
}

#[test]
fn moving_renaming_and_deleting() {
    with_server("move", "0s", |o, root, there| {
        let (near, far) = (root.join("near"), root.join("far"));
        let before = tree(&far);
        o.mv(&there("/t"), &near, Policy::Skip, &GO).unwrap();
        assert_eq!((tree(&near), names(&far).len()), (before, 0));
        o.mv(&near.join("t"), &there("/"), Policy::Skip, &GO)
            .unwrap();
        assert_eq!((names(&near).len(), names(&far).len()), (0, 6));
        // What was left out keeps its original.
        fs::create_dir(near.join("l")).unwrap();
        std::os::unix::fs::symlink("x", near.join("l/link")).unwrap();
        let w = o.mv(&near.join("l"), &there("/"), Policy::Skip, &GO);
        assert!(w.unwrap().warnings.iter().any(|w| w.contains("kept")));
        assert!(near.join("l/link").symlink_metadata().is_ok());
        fs::remove_file(near.join("l/link")).unwrap();

        // On the server itself.
        // This program goes wrong with folders in one that it has renamed itself, so a new one.
        fs::rename(far.join("t/deep"), far.join("deep")).unwrap();
        o.mv(&there("/deep"), &there("/l"), Policy::Skip, &GO)
            .unwrap();
        o.rename(&there("/l/deep"), "ä b".as_ref()).unwrap();
        assert_eq!(fs::read(far.join("l/ä b/large")).unwrap(), vec![7; 3 << 20]);
        let taken = o.rename(&there("/l"), "t".as_ref());
        assert!(taken.unwrap_err().to_string().contains("taken"));
        let (files, l) = remote::for_copying(&there("/l")).unwrap();
        files.remove(&l, &GO).unwrap();
        assert_eq!(names(&far), ["t", "t/a b%41"]);
    });
}

/// The server and this computer show the same folder, and the server remembers for an hour how a
/// folder looked. Moving something onto itself must not remove it.
#[test]
fn the_same_folder_on_both_sides() {
    with_server("same", "1h", |o, root, there| {
        let far = root.join("far");
        let before = tree(&far);
        for p in ["/", "/t", "/t/deep"] {
            let (files, at) = remote::find(&there(p)).unwrap();
            files.list(&at, &GO).unwrap();
        }
        let all = [
            Policy::Merge,
            Policy::Skip,
            Policy::KeepBoth,
            Policy::Replace,
        ];
        for how in all {
            for (from, to) in [(there("/t"), far.clone()), (far.join("t"), there("/"))] {
                let e = o.mv(&from, &to, how, &GO).unwrap_err();
                assert!(e.to_string().contains("same folder"), "{how:?}: {e}");
                assert_eq!(tree(&far), before, "{how:?}");
            }
        }
    });
}

#[test]
fn saving_an_opened_file() {
    with_server("edit", "0s", |o, root, there| {
        let (far, bytes) = (root.join("far/t/a b%41"), ops::Bytes::default());
        let from = there("/t/a b%41");
        let mut e = ops::Edit::fetch(&root.join("home/edits"), &from, &GO, &bytes).unwrap();
        fs::write(e.file(), "changed here").unwrap();
        assert!(matches!(o.put(&mut e, &GO).unwrap(), ops::Put::Done));
        assert_eq!(fs::read_to_string(&far).unwrap(), "changed here");
        assert!(!e.is_changed());
        // Somebody else was there meanwhile.
        fs::write(&far, "changed there").unwrap();
        fs::write(e.file(), "again").unwrap();
        let r = o.put(&mut e, &GO).unwrap();
        assert!(matches!(r, ops::Put::Differs(Some(_))));
        assert_eq!(fs::read_to_string(&far).unwrap(), "changed there");
    });
}
