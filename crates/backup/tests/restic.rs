//! With the real `restic`. Where it is not installed nothing is tested, unless `FM_TEST_RESTIC`
//! names it: then it has to be there.
use backup::{installed, place, restored, Entry, Place, Restic, Trouble};
use rustix::fs::{lgetxattr, setxattr, XattrFlags};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::{self, File, FileTimes, Permissions},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{symlink, FileTypeExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    time::{Duration, SystemTime},
};

const PASSWORD: &str = "päss wörd-of-the-test";

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("backup-{name}-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        Tmp(d.canonicalize().unwrap())
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0.join("src/locked"), Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn program() -> Option<OsString> {
    let named = std::env::var_os("FM_TEST_RESTIC");
    let p = named.clone().unwrap_or("restic".into());
    match installed(&p) {
        Ok(()) => Some(p),
        Err(e) if named.is_some() => panic!("{e}"),
        Err(e) => {
            println!("not tested: {e}");
            None
        }
    }
}

fn restic(program: &OsStr, dir: &Path) -> Restic {
    Restic::new(program, dir, PASSWORD.to_owned().into())
}

struct Dice(u64);
impl Dice {
    fn roll(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Files, folders, links, pipes, times, permissions, attributes and names of all kinds.
fn grow(root: &Path, dice: &mut Dice, n: usize) {
    fs::create_dir_all(root).unwrap();
    let mut dirs = vec![root.to_owned()];
    let mut files: Vec<PathBuf> = vec![];
    for i in 0..n {
        let dir = dirs[dice.roll(dirs.len() as u64) as usize].clone();
        let odd: [&[u8]; 9] = [
            b"plain",
            b"\xff\xfe",
            b"new\nline",
            b"we[i]r*d?",
            b"-r",
            b"\\",
            b" ",
            b"{\"a\":1}",
            "é\u{301}\u{202e}".as_bytes(),
        ];
        let mut name = odd[dice.roll(9) as usize].to_vec();
        name.extend(i.to_string().bytes());
        let p = dir.join(OsString::from_vec(name));
        match dice.roll(12) {
            0 | 1 => {
                fs::create_dir(&p).unwrap();
                dirs.push(p);
                continue;
            }
            2 => {
                symlink("no/where\n", &p).unwrap();
                continue;
            }
            3 => {
                assert!(Command::new("mkfifo")
                    .arg("--")
                    .arg(&p)
                    .status()
                    .unwrap()
                    .success());
                continue;
            }
            4 if !files.is_empty() => {
                let of = &files[dice.roll(files.len() as u64) as usize];
                fs::hard_link(of, &p).unwrap();
                continue;
            }
            _ => {}
        }
        let size = [0, 1, 300, 70_000, 3_000_000][dice.roll(5) as usize];
        let salt = dice.roll(250) as u8;
        let bytes: Vec<u8> = (0..size)
            .map(|i: u32| (i.wrapping_mul(i) / 7) as u8 ^ salt)
            .collect();
        fs::write(&p, bytes).unwrap();
        let _ = setxattr(&p, "user.test", b"kept\0x", XattrFlags::empty());
        let mode = [0o644, 0o600, 0o755, 0o400, 0o666][dice.roll(5) as usize];
        let then = SystemTime::UNIX_EPOCH + Duration::new(dice.roll(2_000_000_000), 123_456_789);
        let f = File::open(&p).unwrap();
        f.set_times(FileTimes::new().set_modified(then)).unwrap();
        fs::set_permissions(&p, Permissions::from_mode(mode)).unwrap();
        files.push(p);
    }
}

/// All that has to come back, for each item.
fn look(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut names: BTreeMap<u64, PathBuf> = BTreeMap::new();
    let mut todo = vec![root.to_owned()];
    while let Some(d) = todo.pop() {
        let mut inside: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        inside.sort();
        for p in inside {
            let m = p.symlink_metadata().unwrap();
            let t = m.file_type();
            let short = p.strip_prefix(root).unwrap().to_owned();
            let mut buf = [0; 100];
            // `restic` 0.12 does not restore them on files that can't be written, and doesn't say so.
            let n = match m.mode() & 0o200 {
                0 => 0,
                _ => lgetxattr(&p, "user.test", &mut buf[..]).unwrap_or(0),
            };
            let what = match () {
                _ if t.is_dir() => {
                    todo.push(p.clone());
                    "dir".into()
                }
                _ if t.is_symlink() => format!("{:?}", fs::read_link(&p).unwrap()),
                _ if t.is_fifo() => "pipe".into(),
                _ => {
                    let bytes = fs::read(&p).unwrap();
                    let sum = bytes
                        .iter()
                        .fold(7u64, |a, b| a.wrapping_mul(31).wrapping_add(u64::from(*b)));
                    format!("{} {sum}", bytes.len())
                }
            };
            let first = names.entry(m.ino()).or_insert(short.clone()).clone();
            let time = (m.mtime(), m.mtime_nsec());
            out.insert(
                short,
                format!(
                    "{what} {:o} {time:?} {:?} {first:?} {}",
                    m.mode(),
                    &buf[..n],
                    m.uid()
                ),
            );
        }
    }
    out
}

#[test]
fn everything_comes_back_as_it_was() {
    let Some(program) = program() else { return };
    let t = Tmp::new("all");
    let (src, to) = (t.0.join("src"), t.0.join("repo"));
    let mut dice = Dice(0x5eed_1234);
    grow(&src, &mut dice, 400);
    let before = look(&src);
    let no = AtomicBool::new(false);
    let r = restic(&program, &to);
    r.create(&no).unwrap();
    // One that is there is not made again.
    assert!(matches!(r.create(&no), Err(Trouble::Other(_))));
    let mut last = Default::default();
    let first = r
        .backup(std::slice::from_ref(&src), &no, |p| last = p)
        .unwrap();
    assert_eq!(first.missing.count, 0);
    let files = before
        .values()
        .filter(|v| v.as_bytes()[0].is_ascii_digit())
        .count() as u64;
    assert_eq!((first.new, first.changed, first.same), (files, 0, 0));
    assert_eq!((last.files, last.of_files), (files, files));

    // What the window says beforehand is what is in it.
    let said = search::usage(&src, &no, &Default::default()).unwrap();
    let above = src.components().count() as u64 - 1;
    let all = r.count(&first.id, &[], &no).unwrap();
    assert_eq!(u64::from(said.nodes[0].items), before.len() as u64);
    assert_eq!(all.0, before.len() as u64 + above);

    // The second one says what is different, and the first stays as it is.
    fs::write(src.join("more"), "new").unwrap();
    let second = r.backup(std::slice::from_ref(&src), &no, |_| {}).unwrap();
    assert_eq!((second.new, second.changed, second.same), (1, 0, files));
    let list = r.snapshots(&no).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0].id.starts_with(&second.id) && list[1].id.starts_with(&first.id));
    assert_eq!(list[0].folders, [src.to_str().unwrap()]);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(now.abs_diff(list[0].time as u64) < 300);

    let out = t.0.join("out");
    assert_eq!(r.restore(&list[1].id, &[], &out, &no).unwrap().count, 0);
    let back = look(&restored(&out, src.to_str().unwrap()));
    for (p, was) in &before {
        assert_eq!(back.get(p), Some(was), "{p:?}");
    }
    assert_eq!(back.len(), before.len());
    // Never into a folder that is there.
    assert!(r.restore(&list[1].id, &[], &out, &no).is_err());
    assert_eq!(look(&restored(&out, src.to_str().unwrap())), back);
    r.check(&no).unwrap();

    // Neither names nor contents nor the password can be read in it.
    let mut todo = vec![to];
    let secrets: [&[u8]; 3] = [b"we[i]r*d?", PASSWORD.as_bytes(), b"kept\0x"];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            match e.is_dir() {
                true => todo.push(e),
                false => {
                    let b = fs::read(&e).unwrap();
                    let found = secrets.iter().any(|s| b.windows(s.len()).any(|w| w == *s));
                    assert!(!found, "{e:?}");
                }
            }
        }
    }
}

#[test]
fn single_items_come_back_whatever_their_names() {
    let Some(program) = program() else { return };
    let t = Tmp::new("some");
    let src = t.0.join("src");
    let deep = src.join("we[i]r*d? \\");
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("in"), "1").unwrap();
    fs::create_dir(src.join("weird")).unwrap();
    fs::write(src.join("weird/no"), "2").unwrap();
    let raw = OsStr::from_bytes(b"b\xff\xfe");
    fs::write(src.join(raw), "3").unwrap();
    fs::write(src.join("other"), "4").unwrap();
    let no = AtomicBool::new(false);
    let r = restic(&program, &t.0.join("repo"));
    r.create(&no).unwrap();
    let id = r
        .backup(std::slice::from_ref(&src), &no, |_| {})
        .unwrap()
        .id;
    let at = src.to_str().unwrap();
    let list = r.list(&id, at, &no).unwrap();
    let names: Vec<_> = list.iter().map(|e| (e.name(), e.is_dir)).collect();
    let want = [
        ("we[i]r*d? \\", true),
        ("weird", true),
        ("b\u{fffd}\u{fffd}", false),
        ("other", false),
    ];
    assert_eq!(names, want);
    assert!(list[2].unclear() && !list[0].unclear());
    // From the top, folder by folder.
    let top = r.list(&id, "/", &no).unwrap();
    assert_eq!(top.len(), 1);
    assert!(top[0].is_dir && at.starts_with(&top[0].path));
    let inside = r.list(&id, &list[0].path, &no).unwrap();
    assert_eq!((inside.len(), inside[0].name()), (1, "in"));

    let pick: Vec<Entry> = [0, 2].map(|i| list[i].clone()).into();
    // The folder, what is in it, and the file.
    assert_eq!(r.count(&id, &pick, &no).unwrap(), (3, 2));
    let out = t.0.join("out");
    assert_eq!(r.restore(&id, &pick, &out, &no).unwrap().count, 0);
    let back: Vec<_> = look(&restored(&out, at)).into_keys().collect();
    let odd = PathBuf::from("we[i]r*d? \\");
    assert_eq!(back, [raw.into(), odd.clone(), odd.join("in")]);
}

#[test]
fn says_what_is_wrong() {
    let Some(program) = program() else { return };
    let t = Tmp::new("wrong");
    let (src, to) = (t.0.join("src"), t.0.join("repo"));
    fs::create_dir_all(src.join("locked")).unwrap();
    fs::write(src.join("locked/x"), "x").unwrap();
    fs::write(src.join("y"), "y").unwrap();
    fs::set_permissions(src.join("locked"), Permissions::from_mode(0o0)).unwrap();
    let no = AtomicBool::new(false);
    let r = restic(&program, &to);
    assert!(matches!(r.snapshots(&no), Err(Trouble::Other(_))));
    r.create(&no).unwrap();
    let bad = Restic::new(&program, &to, "no".to_owned().into());
    assert_eq!(bad.snapshots(&no), Err(Trouble::WrongPassword));
    let bad = bad.backup(std::slice::from_ref(&src), &no, |_| {});
    assert_eq!(bad, Err(Trouble::WrongPassword));
    let gone = restic(OsStr::new("/no/restic"), &to);
    assert_eq!(gone.snapshots(&no), Err(Trouble::NotInstalled));
    assert_eq!(
        installed(OsStr::new("/no/restic")),
        Err(Trouble::NotInstalled)
    );
    // `root` can read everything.
    if !rustix::process::geteuid().is_root() {
        let s = r.backup(std::slice::from_ref(&src), &no, |_| {}).unwrap();
        let locked = src.join("locked").to_str().unwrap().to_owned();
        assert_eq!((s.new, s.missing.count), (1, 1));
        assert_eq!(s.missing.named, [locked]);
    }
    assert!(r.backup(&[t.0.join("gone")], &no, |_| {}).is_err());
    assert_eq!(r.snapshots(&AtomicBool::new(true)), Err(Trouble::Stopped));
}

#[test]
fn finds_a_good_place() {
    let t = Tmp::new("place");
    let own = t.0.join(backup::FOLDER);
    assert_eq!(place(&t.0), Ok(Place::New(own.clone())));
    assert!(place(&t.0.join("gone")).is_err());
    fs::create_dir(&own).unwrap();
    assert_eq!(place(&t.0), Ok(Place::New(own.clone())));
    assert_eq!(place(&own), Ok(Place::New(own.clone())));
    fs::write(own.join("mine"), "").unwrap();
    assert!(place(&t.0).is_err());
    fs::write(own.join("config"), "").unwrap();
    fs::create_dir(own.join("keys")).unwrap();
    assert_eq!(place(&t.0), Ok(Place::Has(own.clone())));
    assert_eq!(place(&own), Ok(Place::Has(own)));
}

#[test]
fn damage_is_found_and_the_rest_comes_back() {
    let Some(program) = program() else { return };
    let t = Tmp::new("damage");
    let (src, to) = (t.0.join("src"), t.0.join("repo"));
    fs::create_dir_all(&src).unwrap();
    let no = AtomicBool::new(false);
    let r = restic(&program, &to);
    r.create(&no).unwrap();
    // Two backups, so that their contents are in two files.
    let packs = || {
        let sub = fs::read_dir(to.join("data"))
            .unwrap()
            .map(|e| e.unwrap().path());
        let all = sub.flat_map(|d| fs::read_dir(d).unwrap().map(|e| e.unwrap().path()));
        let mut all: Vec<_> = all.map(|p| (p.metadata().unwrap().len(), p)).collect();
        all.sort();
        all
    };
    fs::write(src.join("a"), vec![1; 400_000]).unwrap();
    r.backup(std::slice::from_ref(&src), &no, |_| {}).unwrap();
    let (_, first) = packs().pop().unwrap();
    fs::write(src.join("b"), [2, 3].repeat(150_000)).unwrap();
    let id = r
        .backup(std::slice::from_ref(&src), &no, |_| {})
        .unwrap()
        .id;
    r.check(&no).unwrap();
    fs::set_permissions(&first, Permissions::from_mode(0o600)).unwrap();
    let mut bytes = fs::read(&first).unwrap();
    bytes[1000] ^= 1;
    fs::write(&first, bytes).unwrap();
    assert!(matches!(r.check(&no), Err(Trouble::Other(_))));
    let out = t.0.join("out");
    let m = r.restore(&id, &[], &out, &no).unwrap();
    assert!(m.count > 0 && m.named[0].contains("/src/a: "), "{m:?}");
    let back = restored(&out, src.to_str().unwrap());
    assert_eq!(fs::read(back.join("b")).unwrap(), [2, 3].repeat(150_000));
}

#[test]
fn goes_on_after_a_stop_or_a_crash() {
    let Some(program) = program() else { return };
    let t = Tmp::new("stop");
    let src = t.0.join("src");
    grow(&src, &mut Dice(99), 150);
    let no = AtomicBool::new(false);
    let to = t.0.join("repo");
    let r = restic(&program, &to);
    r.create(&no).unwrap();
    let mut dice = Dice(4711);
    let (mut stopped, asked) = (0, AtomicU64::new(0));
    for i in 0..8 {
        fs::write(src.join(format!("n{i}")), vec![i as u8; 2_000_000]).unwrap();
        let after = Duration::from_millis(300 + dice.roll(900));
        let stop = AtomicBool::new(false);
        let end = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(after);
                match i % 2 {
                    0 => stop.store(true, Relaxed),
                    // As if the power went: it leaves its lock behind.
                    _ => {
                        let mut k = Command::new("pkill");
                        k.args(["-KILL", "-f"])
                            .arg(format!("restic.*{}", to.display()));
                        asked.fetch_add(u64::from(k.status().unwrap().success()), Relaxed);
                    }
                }
            });
            // A check takes the lock that keeps all others out.
            match i % 4 {
                3 => r.check(&stop),
                _ => r
                    .backup(std::slice::from_ref(&src), &stop, |_| {})
                    .map(|_| ()),
            }
        });
        stopped += u32::from(end.is_err());
    }
    assert!(stopped > 2 && asked.into_inner() > 0, "{stopped}");
    let id = r
        .backup(std::slice::from_ref(&src), &no, |_| {})
        .unwrap()
        .id;
    r.check(&no).unwrap();
    let out = t.0.join("out");
    assert_eq!(r.restore(&id, &[], &out, &no).unwrap().count, 0);
    assert_eq!(look(&restored(&out, src.to_str().unwrap())), look(&src));
}

#[test]
fn the_password_shows_nowhere() {
    let Some(program) = program() else { return };
    let t = Tmp::new("secret");
    let r = restic(&program, &t.0.join("repo"));
    let no = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let seen = AtomicU64::new(0);
    let to = t.0.to_str().unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Relaxed) {
                for p in fs::read_dir("/proc").unwrap().flatten().map(|e| e.path()) {
                    let args = fs::read(p.join("cmdline")).unwrap_or_default();
                    if !String::from_utf8_lossy(&args).contains(to) {
                        continue;
                    }
                    seen.fetch_add(1, Relaxed);
                    let vars = fs::read(p.join("environ")).unwrap_or_default();
                    for b in [args, vars] {
                        assert!(!String::from_utf8_lossy(&b).contains(PASSWORD));
                    }
                }
            }
        });
        r.create(&no).unwrap();
        done.store(true, Relaxed);
    });
    assert!(seen.into_inner() > 0);
}
