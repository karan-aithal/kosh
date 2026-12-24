//! Files of a server that are open here. The server is the real `sftp-server` of OpenSSH, as in
//! `far.rs`. These tests replace files: run them in the sandbox described in PROGRESS.md.
use ops::{Bytes, Edit, Ops, Put, TrashCfg};
use remote::{Address, Sftp};
use std::{
    ffi::OsStr,
    fs,
    io::ErrorKind,
    os::unix::{ffi::OsStrExt, fs::symlink, fs::MetadataExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{atomic::AtomicBool, Arc},
};

struct Place {
    root: PathBuf,
    name: Address,
}
impl Drop for Place {
    fn drop(&mut self) {
        remote::set_open(&self.name, None);
        let _ = fs::set_permissions(self.root.join("far"), fs::Permissions::from_mode(0o700));
        fs::remove_dir_all(&self.root).unwrap();
    }
}
static GO: AtomicBool = AtomicBool::new(false);

impl Place {
    fn new(name: &str) -> (Place, Ops) {
        let root = std::env::temp_dir().join(format!("fm-edit-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("far")).unwrap();
        let name = Address::parse(name).unwrap();
        let p = Place { root, name };
        p.connect("");
        let mut cfg = TrashCfg::for_user();
        cfg.home = p.root.join("Trash");
        let o = Ops::open(&p.root.join("journal.db"), cfg).unwrap().0;
        (p, o)
    }
    fn connect(&self, options: &str) {
        let options = options.to_owned();
        let files = Sftp::over(move || {
            let mut c = Command::new("sh");
            c.args([
                "-c",
                &format!("exec /usr/lib/openssh/sftp-server {options}"),
            ]);
            c
        });
        remote::set_open(&self.name, Some(Arc::new(files.unwrap())));
    }
    fn far(&self, p: impl AsRef<Path>) -> PathBuf {
        self.root.join("far").join(p)
    }
    fn edits(&self) -> PathBuf {
        self.root.join("edits")
    }
    fn open(&self, p: impl AsRef<Path>) -> std::io::Result<Edit> {
        let far = remote::at(&self.name, &self.far(p));
        Edit::fetch(&self.edits(), &far, &GO, &Bytes::default())
    }
    /// What is there, without our own folders, which must be gone.
    fn names(&self) -> Vec<String> {
        let all = fs::read_dir(self.far("")).unwrap();
        let mut all: Vec<_> = all
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        all.sort();
        all
    }
}
fn read(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap()
}
fn differs(r: std::io::Result<Put>) -> Option<ops::Look> {
    match r.unwrap() {
        Put::Differs(l) => l,
        Put::Done => panic!("it was sent"),
    }
}
fn sent(r: std::io::Result<Put>) {
    assert!(matches!(r.unwrap(), Put::Done));
}
fn set_time(p: &Path, secs: u64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    fs::File::open(p).unwrap().set_modified(t).unwrap();
}

#[test]
fn saved_and_sent() {
    let (p, mut o) = Place::new("sent");
    let big: Vec<u8> = (0..3_000_001u32).map(|i| (i * 7 / 3) as u8).collect();
    for name in [&b"a.txt"[..], b"$(touch x)\n'; \xff", b"-rf", b"big"] {
        let name = OsStr::from_bytes(name);
        let old: &[u8] = if name == "big" { &big } else { b"one" };
        fs::write(p.far(name), old).unwrap();
        fs::set_permissions(p.far(name), fs::Permissions::from_mode(0o666)).unwrap();
        let mut e = p.open(name).unwrap();
        assert_eq!(fs::read(e.file()).unwrap(), old);
        assert_eq!(e.file().file_name(), Some(name));
        // Nobody else can look at it.
        for (f, mode) in [(p.edits(), 0o700), (e.file(), 0o600)] {
            assert_eq!(f.metadata().unwrap().mode() & 0o777, mode);
        }
        assert!(!e.is_changed());
        // Written into the same file, then a new file in its place, as programs do.
        for (i, text) in [b"two".to_vec(), [&big[..], b"x"].concat(), vec![]]
            .iter()
            .enumerate()
        {
            // The clock of a drive goes in steps, and nobody saves that fast.
            std::thread::sleep(std::time::Duration::from_millis(20));
            if i == 1 {
                let new = e.file().with_file_name("new");
                fs::write(&new, text).unwrap();
                fs::rename(new, e.file()).unwrap();
            } else {
                fs::write(e.file(), text).unwrap();
            }
            assert!(e.is_changed());
            sent(o.put(&mut e, &GO));
            assert!(!e.is_changed());
            assert!(fs::read(p.far(name)).unwrap() == *text);
            // More than the server gives to a new file.
            assert_eq!(p.far(name).metadata().unwrap().mode() & 0o777, 0o666);
        }
        e.remove().unwrap();
    }
    assert_eq!(p.names().len(), 4);
    assert_eq!(fs::read_dir(p.edits()).unwrap().count(), 0);
    let past = o.history(1).unwrap().remove(0);
    assert_eq!((past.kind.as_str(), past.can_undo), ("upload", false));
}

#[test]
fn changed_on_both_sides() {
    let (p, mut o) = Place::new("both");
    fs::write(p.far("f.txt"), "one").unwrap();
    let mut e = p.open("f.txt").unwrap();
    let time = p.far("f.txt").metadata().unwrap().mtime() as u64;
    fs::write(e.file(), "mine").unwrap();
    // Same length and same second: only the contents tell.
    fs::write(p.far("f.txt"), "two").unwrap();
    set_time(&p.far("f.txt"), time);
    let seen = differs(o.put(&mut e, &GO));
    assert!(seen.is_some());
    differs(o.put(&mut e, &GO));
    assert_eq!(read(p.far("f.txt")), "two");
    // Agreed, but by then it is another one again.
    fs::write(p.far("f.txt"), "three").unwrap();
    e.accept(seen);
    let seen = differs(o.put(&mut e, &GO));
    assert_eq!(read(p.far("f.txt")), "three");
    e.accept(seen);
    sent(o.put(&mut e, &GO));
    assert_eq!(read(p.far("f.txt")), "mine");

    // Another time, but the same contents, is no change.
    set_time(&p.far("f.txt"), 1_000_000_000);
    fs::write(e.file(), "mine 2").unwrap();
    sent(o.put(&mut e, &GO));

    // Beside it, and from then on there.
    fs::write(p.far("f.txt"), "theirs").unwrap();
    fs::write(p.far("f (copy).txt"), "taken").unwrap();
    fs::write(e.file(), "mine 3").unwrap();
    differs(o.put(&mut e, &GO));
    e.beside(&GO).unwrap();
    sent(o.put(&mut e, &GO));
    fs::write(e.file(), "mine 4").unwrap();
    sent(o.put(&mut e, &GO));
    let texts = ["f (copy 2).txt", "f (copy).txt", "f.txt"].map(|n| read(p.far(n)));
    assert_eq!(texts, ["mine 4", "taken", "theirs"]);

    // Deleted there: only sent again when agreed, and never over a new one.
    fs::remove_file(p.far("f (copy 2).txt")).unwrap();
    fs::write(e.file(), "mine 5").unwrap();
    assert_eq!(differs(o.put(&mut e, &GO)), None);
    e.accept(None);
    fs::write(p.far("f (copy 2).txt"), "new").unwrap();
    assert!(differs(o.put(&mut e, &GO)).is_some());
    assert_eq!(read(p.far("f (copy 2).txt")), "new");
    fs::remove_file(p.far("f (copy 2).txt")).unwrap();
    sent(o.put(&mut e, &GO));
    assert_eq!(read(p.far("f (copy 2).txt")), "mine 5");
    // A folder in its place is not touched.
    fs::remove_file(p.far("f (copy 2).txt")).unwrap();
    fs::create_dir(p.far("f (copy 2).txt")).unwrap();
    fs::write(e.file(), "mine 6").unwrap();
    assert!(o.put(&mut e, &GO).is_err());
    assert_eq!(p.names().len(), 3);
}

#[test]
fn where_it_cannot_be_replaced() {
    // Root may write everywhere, and the checks on GitHub run as root.
    if rustix::process::getuid().is_root() {
        return;
    }
    let (p, mut o) = Place::new("place");
    for (name, mode) in [("open", 0o644), ("shut", 0o444)] {
        fs::write(p.far(name), "a longer text").unwrap();
        fs::set_permissions(p.far(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    // A protected file stays, although its folder would let it be replaced.
    let mut e = p.open("shut").unwrap();
    fs::write(e.file(), "new").unwrap();
    let err = o.put(&mut e, &GO).err().unwrap();
    assert_eq!(err.kind(), ErrorKind::PermissionDenied);
    assert_eq!(read(p.far("shut")), "a longer text");
    // Nothing can be made in this folder, so it is written into the file.
    let mut e = p.open("open").unwrap();
    let number = p.far("open").metadata().unwrap().ino();
    fs::set_permissions(p.far(""), fs::Permissions::from_mode(0o500)).unwrap();
    fs::write(e.file(), "short").unwrap();
    sent(o.put(&mut e, &GO));
    assert_eq!(read(p.far("open")), "short");
    assert_eq!(p.far("open").metadata().unwrap().ino(), number);
    assert!(!e.is_changed());
    fs::set_permissions(p.far(""), fs::Permissions::from_mode(0o700)).unwrap();
    // A server that can't replace in one step.
    p.connect("-P posix-rename");
    fs::write(e.file(), "again").unwrap();
    sent(o.put(&mut e, &GO));
    assert_eq!(read(p.far("open")), "again");
    assert_eq!(p.names(), ["open", "shut"]);
}

#[test]
fn links_and_what_is_no_file() {
    let (p, mut o) = Place::new("links");
    fs::create_dir(p.far("d")).unwrap();
    fs::write(p.far("d/real"), "one").unwrap();
    symlink("d/real", p.far("link.txt")).unwrap();
    symlink("nowhere", p.far("broken")).unwrap();
    assert!(Command::new("mkfifo")
        .arg(p.far("pipe"))
        .status()
        .unwrap()
        .success());
    let mut e = p.open("link.txt").unwrap();
    assert_eq!(e.file().file_name(), Some(OsStr::new("link.txt")));
    fs::write(e.file(), "two").unwrap();
    sent(o.put(&mut e, &GO));
    assert_eq!(read(p.far("d/real")), "two");
    assert_eq!(
        fs::read_link(p.far("link.txt")).unwrap(),
        Path::new("d/real")
    );
    let before = fs::read_dir(p.edits()).unwrap().count();
    for bad in ["d", "broken", "pipe", "none"] {
        assert!(p.open(bad).is_err(), "{bad}");
    }
    assert_eq!(fs::read_dir(p.edits()).unwrap().count(), before);
    // A link put in the place of the copy here must not send another file.
    fs::write(p.root.join("secret"), "secret").unwrap();
    fs::remove_file(e.file()).unwrap();
    symlink(p.root.join("secret"), e.file()).unwrap();
    assert!(o.put(&mut e, &GO).is_err());
    assert_eq!(read(p.far("d/real")), "two");
}

#[test]
fn after_a_restart() {
    let (p, mut o) = Place::new("restart");
    for n in ["a", "b"] {
        fs::write(p.far(n), "one").unwrap();
    }
    let (a, b) = (p.open("a").unwrap(), p.open("b").unwrap());
    fs::write(a.file(), "mine").unwrap();
    // Those of a window that is still there are left to it.
    assert_eq!(Edit::all(&p.edits()).unwrap().len(), 0);
    drop((a, b));
    // A download that was cut off, and something that is not ours to judge.
    for (d, about) in [("cut", None), ("odd", Some("2\0what"))] {
        let d = p.edits().join(d);
        fs::create_dir_all(d.join("copy")).unwrap();
        fs::write(d.join("lock"), "").unwrap();
        about.inspect(|t| fs::write(d.join("about"), t).unwrap());
    }
    // A server that another test starts right now holds the locks for a moment.
    let mut all = vec![];
    while all.len() < 2 || p.edits().join("cut").exists() {
        all.append(&mut Edit::all(&p.edits()).unwrap());
    }
    all.sort_by_key(|e| e.far().to_owned());
    assert!(!p.edits().join("cut").exists() && p.edits().join("odd").exists());
    let changed: Vec<_> = all.iter().map(Edit::is_changed).collect();
    assert_eq!(changed, [true, false]);
    // Without a connection nothing is lost, and it goes on later.
    remote::set_open(&p.name, None);
    let e = o.put(&mut all[0], &GO).err().unwrap();
    assert_eq!(e.kind(), ErrorKind::NotConnected);
    p.connect("");
    sent(o.put(&mut all[0], &GO));
    assert_eq!(read(p.far("a")), "mine");

    // Opened once more: the newer one from the server, but never over a change here.
    let n = Bytes::default();
    fs::write(p.far("b"), "newer").unwrap();
    all[1].renew(&GO, &n).unwrap();
    assert_eq!(read(all[1].file()), "newer");
    assert!(!all[1].is_changed());
    fs::write(all[1].file(), "mine").unwrap();
    fs::write(p.far("b"), "newest").unwrap();
    all[1].renew(&GO, &n).unwrap();
    assert_eq!(read(all[1].file()), "mine");
    assert!(differs(o.put(&mut all[1], &GO)).is_some());
    assert_eq!(all[1].others(), 0);
    fs::write(all[1].file().with_file_name("x"), "").unwrap();
    assert_eq!(all[1].others(), 1);
}

#[test]
fn a_server_that_goes_or_is_full() {
    let (p, mut o) = Place::new("goes");
    fs::write(p.far("f"), "old").unwrap();
    let mut e = p.open("f").unwrap();
    fs::write(e.file(), vec![7; 6 << 20]).unwrap();
    // It ends in the middle of the file, whatever it was doing.
    for blocks in [1, 9, 40] {
        let files = Sftp::over(move || {
            let mut c = Command::new("sh");
            let cut = format!("stdbuf -o0 head -c {blocks}00000 | /usr/lib/openssh/sftp-server");
            c.args(["-c", &cut]);
            c
        });
        remote::set_open(&p.name, Some(Arc::new(files.unwrap())));
        assert!(o.put(&mut e, &GO).is_err(), "{blocks}");
        assert_eq!(read(p.far("f")), "old");
        assert!(e.is_changed());
    }
    // What it left goes away with the next connection.
    p.connect("");
    o.sweep().unwrap();
    assert_eq!(p.names(), ["f"]);
    let stop = AtomicBool::new(true);
    assert!(o.put(&mut e, &stop).is_err());
    sent(o.put(&mut e, &GO));
    assert_eq!(p.far("f").metadata().unwrap().len(), 6 << 20);
    assert_eq!(p.names(), ["f"]);
}
