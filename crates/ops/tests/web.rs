//! Copying from a server with WebDAV: `rclone`, on 127.0.0.1. Where it is not installed nothing is
//! tested, unless `FM_TEST_RCLONE` names it: then it has to be there.
use ops::{Ops, Policy, TrashCfg};
use remote::{connect_web, Address, Event, Way};
use std::{
    fs,
    net::{TcpListener, TcpStream},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{atomic::AtomicBool, mpsc::channel, Arc},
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

#[test]
fn copying_from_a_server() {
    let named = std::env::var_os("FM_TEST_RCLONE");
    let program = named.clone().unwrap_or("rclone".into());
    let root = std::env::temp_dir().join(format!("fm-ops-web-{}", std::process::id()));
    let far = root.join("far");
    fs::create_dir_all(far.join("t/deep/empty")).unwrap();
    fs::create_dir(root.join("near")).unwrap();
    let mut p = Place(root.clone(), None);
    fs::write(far.join("t/a b%41"), "x").unwrap();
    fs::write(far.join("t/deep/none"), "").unwrap();
    fs::write(far.join("t/deep/large"), vec![7; 3 << 20]).unwrap();
    let f = fs::File::open(far.join("t/deep/large")).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(784_111_777))
        .unwrap();
    let before = tree(&far);

    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let mut c = Command::new(&program);
    c.args(["--config", "/dev/null", "serve", "webdav"])
        .arg(&far);
    c.args(["--addr", &format!("127.0.0.1:{port}")]);
    match c.stderr(Stdio::null()).spawn() {
        Ok(c) => p.1 = Some(c),
        Err(e) => {
            assert!(named.is_none(), "{e}");
            return println!("not tested: no rclone");
        }
    }
    let end = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < end, "rclone did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let name = Address::parse(&format!("dav://127.0.0.1:{port}")).unwrap();
    let (tx, rx) = channel();
    let _c = connect_web(&name, root.join("known"), move |e| drop(tx.send(e))).unwrap();
    let Event::Ready(Way::Files(files)) = rx.recv_timeout(Duration::from_secs(20)).unwrap() else {
        panic!("not connected");
    };
    remote::set_open(&name, Some(Arc::new(*files)));

    let mut cfg = TrashCfg::for_user();
    cfg.home = root.join("Trash");
    let (mut o, _) = Ops::open(&root.join("journal.db"), cfg).unwrap();
    let there = |p: &str| remote::at(&name, Path::new(p));
    let near = root.join("near");
    let r = o.copy(&there("/t"), &near, Policy::Skip, &GO).unwrap();
    assert!(r.warnings.is_empty(), "{r:?}");
    assert_eq!(tree(&near), before);

    // Nothing is changed on the server, whoever asks for it.
    let from = near.join("t/a b%41");
    o.copy(&from, &there("/t/deep"), Policy::Skip, &GO)
        .unwrap_err();
    o.mv(&from, &there("/"), Policy::Replace, &GO).unwrap_err();
    let _ = o.mv(&there("/t/deep/none"), &near, Policy::Skip, &GO);
    assert_eq!(tree(&far), before);
    assert!(from.exists());
    remote::set_open(&name, None);
}
