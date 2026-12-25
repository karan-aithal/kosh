//! Archives made by the usual programs and by hand, unpacked and packed through the queue as the
//! app does it, with the real worker in its sandbox.
use ops::{run, Event, Limits, Ops, Queue, TrashCfg};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::{self, File},
    os::unix::{
        ffi::OsStrExt,
        fs::{symlink, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
    time::Instant,
};
use worker::{archive, Trouble};

struct Place {
    dir: PathBuf,
    ops: Ops,
    queue: Mutex<Queue>,
}
impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn worker() -> PathBuf {
    env!("CARGO_BIN_EXE_worker").into()
}

impl Place {
    fn new(name: &str) -> Place {
        let dir = std::env::temp_dir().join(format!("archives-{name}-{}", std::process::id()));
        fs::create_dir_all(dir.join("out")).unwrap();
        let cfg = TrashCfg {
            home: dir.join("trash"),
            uid: 1,
        };
        let (mut ops, _) = Ops::open(&dir.join("j.db"), cfg).unwrap();
        ops.set_worker(worker());
        let queue = Mutex::new(Queue::open(&ops).unwrap());
        Place { dir, ops, queue }
    }
    fn at(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.at(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }
    fn sh(&self, line: &str) {
        let mut sh = Command::new("sh");
        // Without it `7z` spoils names that are not English.
        let sh = sh.args(["-ec", line]).env("LC_ALL", "C.UTF-8");
        let sh = sh.current_dir(&self.dir);
        let out = sh.output().unwrap();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        assert!(out.status.success(), "{line}: {said}");
    }
    /// How many were made, and what was said.
    fn go(&mut self) -> (i64, Vec<String>) {
        let mut end = (0, vec![]);
        let tell = |e| {
            if let Event::JobEnd { done, notes, .. } = e {
                end = (done, notes);
            }
        };
        run(&self.queue, &mut self.ops, &AtomicBool::new(false), tell).unwrap();
        self.queue.lock().unwrap().discard().unwrap();
        end
    }
    fn extract(&mut self, archive: &str, l: Limits, wanted: &[&str]) -> (i64, Vec<String>) {
        let wanted: Vec<_> = wanted.iter().map(|w| w.as_bytes().to_vec()).collect();
        let (from, to) = ([self.at(archive)], self.at("out"));
        let mut q = self.queue.lock().unwrap();
        q.extract(&from, &to, &l, &wanted).unwrap();
        drop(q);
        self.go()
    }
    fn all(&mut self, archive: &str) -> (i64, Vec<String>) {
        self.extract(archive, Limits::default(), &[])
    }
    fn compress(&mut self, names: &[OsString], to: &str) -> (i64, Vec<String>) {
        let mut q = self.queue.lock().unwrap();
        q.compress(&self.dir, names, to.as_ref()).unwrap();
        drop(q);
        self.go()
    }
    /// It failed for this reason and nothing is left of it.
    fn refused(&mut self, archive: &str, l: Limits, why: &str) {
        let (done, notes) = self.extract(archive, l, &[]);
        assert_eq!(done, 0, "{archive}: {notes:?}");
        assert!(notes[0].contains(why), "{archive}: {notes:?}");
        assert_eq!(tree(&self.at("out")), BTreeMap::new(), "{archive}");
    }
}

/// Everything below: folders end in a slash, links with "@".
fn tree(d: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(d: &Path, base: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            let name = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            let m = p.symlink_metadata().unwrap();
            if m.is_dir() {
                out.insert(name + "/", vec![]);
                walk(&p, base, out);
            } else if m.is_file() {
                out.insert(name, fs::read(&p).unwrap());
            } else if m.is_symlink() {
                out.insert(name + "@", vec![]);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(d, d, &mut out);
    out
}
fn names(d: &Path) -> Vec<String> {
    tree(d).into_keys().collect()
}

fn noise(n: usize) -> Vec<u8> {
    let mut x = 88_172_645_463_325_252u64;
    let next = |_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x as u8
    };
    (0..n).map(next).collect()
}

/// A folder "demo" with something of everything.
fn demo(p: &Place) {
    p.put("demo/read me.txt", b"hello\n");
    p.put("demo/deep/er/\u{e4}\u{1f600}.bin", &noise(3 << 20));
    p.put("demo/deep/zeros", &vec![0; 1 << 20]);
    p.put("demo/nothing", b"");
    p.put("demo/run.sh", b"#!/bin/sh\n");
    fs::create_dir_all(p.at("demo/empty")).unwrap();
    let mode = |n: &str, m| fs::set_permissions(p.at(n), fs::Permissions::from_mode(m)).unwrap();
    mode("demo/run.sh", 0o755);
    mode("demo/read me.txt", 0o600);
    p.sh("touch -d 2001-02-03T04:05:06Z 'demo/read me.txt'");
}

const MADE: [(&str, &str); 8] = [
    ("a.zip", "zip -qr a.zip demo"),
    ("a.tar", "tar cf a.tar demo"),
    ("a.tar.gz", "tar czf a.tar.gz demo"),
    ("a.tar.bz2", "tar cjf a.tar.bz2 demo"),
    ("a.tar.xz", "tar cJf a.tar.xz demo"),
    // Two frames, as programs make them that use several threads.
    (
        "a.tar.zst",
        "tar cf z demo; (head -c 9999 z | zstd -qc; tail -c +10000 z | zstd -qc) >a.tar.zst",
    ),
    ("a.7z", "7z a a.7z demo"),
    ("b.7z", "7z a -ms=off b.7z demo"),
];

#[test]
fn of_every_kind() {
    let mut p = Place::new("kinds");
    demo(&p);
    let want = tree(&p.at("demo"));
    for (name, make) in MADE {
        p.sh(make);
        let file = File::open(p.at(name)).unwrap();
        let (all, more) = archive::list(&worker(), file, 10, &|| false).unwrap();
        assert!(!more, "{name}");
        let listed = all.iter().map(|e| {
            let slash = if e.is_dir { "/" } else { "" };
            let n = String::from_utf8(archive::plain(&e.name)).unwrap();
            (n + slash, e.size)
        });
        let sizes = want
            .iter()
            .map(|(n, b)| (format!("demo/{n}"), b.len() as u64));
        let sizes: BTreeMap<_, _> = sizes.chain([("demo/".into(), 0)]).collect();
        assert_eq!(listed.collect::<BTreeMap<_, _>>(), sizes, "{name}");

        assert_eq!(p.all(name), (1, vec![]), "{name}");
        let out = p.at("out").join(&name[..1]);
        assert_eq!(tree(&out.join("demo")), want, "{name}");
        let m = out.join("demo/read me.txt").metadata().unwrap();
        let (mode, time) = (m.mode() & 0o777, m.mtime());
        // The clock on the wall of a ZIP file counts in steps of two seconds.
        assert_eq!((mode, time & !1), (0o600, 981_173_106), "{name}");
        let m = out.join("demo/run.sh").metadata().unwrap();
        assert_eq!(m.mode() & 0o700, 0o700, "{name}");
        assert_eq!(fs::read_dir(p.at("out")).unwrap().count(), 1, "no staging");
        // Undo puts the folder into the trash, redo brings it back.
        p.ops.undo().unwrap();
        assert!(!out.exists());
        p.ops.redo().unwrap();
        assert_eq!(tree(&out.join("demo")), want, "{name}");
        p.ops.undo().unwrap();
    }
}

#[test]
fn only_what_was_chosen() {
    let mut p = Place::new("some");
    demo(&p);
    for (name, make) in MADE {
        p.sh(make);
        let some = ["demo/deep/er", "demo/run.sh"];
        assert_eq!(p.extract(name, Limits::default(), &some), (1, vec![]));
        let big = "demo/deep/er/\u{e4}\u{1f600}.bin";
        let want = ["demo/", "demo/deep/", "demo/deep/er/", big, "demo/run.sh"];
        assert_eq!(names(&p.at("out").join(&name[..1])), want, "{name}");
        p.ops.undo().unwrap();
        let (done, notes) = p.extract(name, Limits::default(), &["demo/run"]);
        assert!(done == 0 && notes[0].contains("not in the archive"));
    }
}

#[test]
fn into_a_new_folder() {
    let mut p = Place::new("folder");
    p.put("demo/f", b"1");
    p.sh("tar cf demo.tar demo");
    // Not "demo/demo". Never into what is there.
    for name in ["demo", "demo (copy)", "demo (copy 2)"] {
        assert_eq!(p.all("demo.tar"), (1, vec![]));
        assert_eq!(fs::read(p.at("out").join(name).join("f")).unwrap(), b"1");
    }
}

/// One entry of a TAR file with a name that no library would write.
fn entry(name: &[u8], kind: u8, mode: u32, to: &[u8], data: &[u8]) -> Vec<u8> {
    let mut h = vec![0; 512];
    h[..name.len()].copy_from_slice(name);
    h[100..107].copy_from_slice(format!("{mode:07o}").as_bytes());
    h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
    h[136..147].copy_from_slice(b"00000000001");
    h[156] = kind;
    h[157..157 + to.len()].copy_from_slice(to);
    h[257..265].copy_from_slice(b"ustar\x0000");
    seal(&mut h);
    h.extend(data);
    h.resize(h.len().next_multiple_of(512), 0);
    h
}
fn seal(h: &mut [u8]) {
    h[148..156].fill(b' ');
    let sum: u32 = h[..512].iter().map(|b| u32::from(*b)).sum();
    h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
}

#[test]
fn nothing_gets_out() {
    let mut p = Place::new("out");
    let outside = p.put("o/kept", b"old");
    let abs = p.at("o/abs");
    let dir = p.at("o");
    let f = |n: &[u8]| entry(n, b'0', 0o644, b"", b"evil");
    let all = [
        f(b"good"),
        f(b"../up"),
        f(b"a/../../up"),
        f(abs.as_os_str().as_bytes()),
        f(b".."),
        // A link, and then through it.
        entry(b"way", b'2', 0o777, dir.as_os_str().as_bytes(), b""),
        f(b"way/kept"),
        entry(b"up", b'2', 0o777, b"..", b""),
        f(b"up/new"),
        entry(b"hard", b'1', 0o644, outside.as_os_str().as_bytes(), b""),
        entry(b"pipe", b'6', 0o644, b"", b""),
        entry(b"disk", b'4', 0o644, b"", b""),
        // Rights of others, and twice the same name.
        entry(b"root.sh", b'0', 0o7755, b"", b"x"),
        entry(b"sticky/", b'5', 0o7777, b"", b""),
        f(b"good"),
        f(b"good/below"),
        entry(b"root.sh/", b'5', 0o755, b"", b""),
        entry(b"no/way/in/", b'5', 0, b"", b""),
        f(b"no/way/in/there"),
    ];
    p.put("e.tar", &all.concat());
    let (done, notes) = p.all("e.tar");
    assert_eq!(done, 1, "{notes:?}");
    let out = p.at("out/e");
    let want =
        "good no/ no/way/ no/way/in/ no/way/in/there root.sh sticky/ up/ up/new way/ way/kept";
    assert_eq!(names(&out), want.split(' ').collect::<Vec<_>>());
    assert_eq!(fs::read(&outside).unwrap(), b"old");
    assert_eq!(names(&dir), ["kept"]);
    assert!(!p.at("up").exists() && !p.at("out/up").exists());
    for (n, mode) in [("root.sh", 0o100_755), ("sticky", 0o040_755)] {
        let is = out.join(n).metadata().unwrap().mode();
        assert_eq!(is & !0o022, mode & !0o022, "{n}: {is:o}");
    }
    let said = notes.join("\n");
    let left = [
        "“../up” would leave",
        "“a/../../up” would leave",
        "/abs” has a path from the root",
        "“..” would leave",
        "“way” is a link",
        "“up” is a link",
        "“hard” is a link",
        "“pipe” is not a file",
        "“disk” is not a file",
        "“good” is there twice",
        "“good/below” is both",
        "“root.sh/” is both",
    ];
    for what in left {
        assert!(said.contains(what), "{what}: {said}");
    }
    assert_eq!(notes.len(), left.len(), "{said}");
}

#[test]
fn bombs_and_limits() {
    let mut p = Place::new("bombs");
    p.sh(
        "mkdir b; head -c 300000000 /dev/zero >b/zeros; tar czf a.tar.gz b & zip -q a.zip b/zeros &
          7z a a.7z b >y & wait; : >b/zeros",
    );
    for name in ["a.tar.gz", "a.zip", "a.7z"] {
        p.refused(name, Limits::default(), "more than 100 times its size");
        let l = Limits {
            bytes: 5_000_000,
            ..Limits::default()
        };
        p.refused(name, l, "more than 0.0 GB");
    }
    // Asked for, it works.
    let l = Limits {
        ratio: 100_000,
        ..Limits::default()
    };
    assert_eq!(p.extract("a.zip", l, &[]), (1, vec![]));
    p.ops.undo().unwrap();
    // Folders without a line of their own count too.
    let many: Vec<_> = (0..40)
        .map(|i| entry(format!("{i}/a/b/f").as_bytes(), b'0', 0o644, b"", b""))
        .collect();
    p.put("many.tar", &many.concat());
    let few = |entries| Limits {
        entries,
        ..Limits::default()
    };
    p.refused("many.tar", few(159), "more than 159");
    assert_eq!(p.extract("many.tar", few(160), &[]), (1, vec![]));
}

#[test]
fn lies_and_locks() {
    let mut p = Place::new("lies");
    p.put("f", b"some text that is stored as it is");
    p.put("g", b"another one");
    p.sh(
        "zip -q0 s.zip f g; zip -q -P secret locked.zip f; zip -q mixed.zip g
          zip -q -P x mixed.zip f; zip -q0 t.zip g
          7z a -psecret l.7z f; 7z a -psecret -mhe=on h.7z f; 7z a -mx=0 c.7z f",
    );
    let limits = Limits::default();
    // A wrong checksum: the other file is there, this one is not.
    for name in ["s.zip", "c.7z"] {
        let mut b = fs::read(p.at(name)).unwrap();
        let at = b.windows(6).position(|w| w == b"stored").unwrap();
        b[at] ^= 1;
        p.put(name, &b);
    }
    assert_eq!(p.all("s.zip"), (1, vec!["“f” is damaged".into()]));
    assert_eq!(names(&p.at("out/s")), ["g"]);
    p.ops.undo().unwrap();
    p.refused("c.7z", limits, "“f” is damaged");
    for name in ["locked.zip", "l.7z", "h.7z"] {
        p.refused(name, limits, "is protected with a password");
    }
    let (done, notes) = p.all("mixed.zip");
    assert!(done == 1 && notes[0].contains("“f” is protected"));
    p.ops.undo().unwrap();

    // 4 GB in a tiny file.
    let mut t = entry(b"big", b'0', 0o644, b"", b"");
    t[124..135].copy_from_slice(b"40000000000");
    seal(&mut t);
    let good = entry(b"good", b'0', 0o644, b"", b"x");
    p.put("t.tar", &[good, t, vec![1; 5000]].concat());
    let (done, notes) = p.all("t.tar");
    assert_eq!(done, 1);
    assert!(notes[0].contains("“big” is damaged"), "{notes:?}");
    assert_eq!(names(&p.at("out/t")), ["good"]);
    p.ops.undo().unwrap();
    let b = fs::read(p.at("t.zip")).unwrap();
    let central = b.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
    for (packed, name) in [(true, "t.zip"), (false, "u.zip")] {
        let (mut b, size) = (b.clone(), 0xffff_fff0u32.to_le_bytes());
        b[central + 24..central + 28].copy_from_slice(&size);
        if packed {
            b[central + 20..central + 24].copy_from_slice(&size);
        }
        p.put(name, &b);
        p.refused(name, limits, "damaged");
    }

    // The same bytes as two files.
    let (line, mut end) = (&b[central..b.len() - 22], b[b.len() - 22..].to_vec());
    let mut other = line.to_vec();
    other[46] = b'h';
    end[8..12].copy_from_slice(&[2, 0, 2, 0]);
    end[12..16].copy_from_slice(&(2 * line.len() as u32).to_le_bytes());
    p.put("o.zip", &[&b[..central], line, &other, &end].concat());
    p.refused("o.zip", limits, "on top of each other");

    p.put("no.zip", b"just some words");
    p.refused("no.zip", limits, "not an archive");
    p.put("empty.tar", &[0; 1024]);
    p.refused("empty.tar", limits, "the archive is empty");
}

#[test]
fn packed_and_unpacked() {
    let mut p = Place::new("pack");
    demo(&p);
    let mut want = tree(&p.at("demo"));
    symlink("read me.txt", p.at("demo/link")).unwrap();
    p.sh("mkfifo demo/pipe");
    let demo = ["demo".into()];
    for (name, there) in [("x.zip", "u"), ("x.tar", "v")] {
        let (done, notes) = p.compress(&demo, name);
        assert!(done == 1 && notes.len() == 1 && notes[0].contains("demo/pipe"));
        // What others make of it, with the link.
        p.sh(match name {
            "x.zip" => "unzip -tq x.zip; mkdir u; cd u; unzip -q ../x.zip",
            _ => "mkdir v; cd v; tar xf ../x.tar",
        });
        want.insert("link@".into(), vec![]);
        assert_eq!(tree(&p.at(there).join("demo")), want, "{name}");
        let m = p.at(there).join("demo/read me.txt").metadata().unwrap();
        assert_eq!((m.mode() & 0o777, m.mtime() & !1), (0o600, 981_173_106));
        let (_, notes) = p.all(name);
        assert_eq!(notes, ["“demo/link” is a link"]);
        want.remove("link@");
        assert_eq!(tree(&p.at("out/x/demo")), want, "{name}");
        p.ops.undo().unwrap();
        // Nothing is replaced, and undo takes back only the new one.
        assert_eq!(p.compress(&demo, name).0, 1);
        let new = p.at(&name.replace('.', " (copy)."));
        assert!(new.exists());
        p.ops.undo().unwrap();
        assert!(!new.exists() && p.at(name).exists());
    }
    let odd = OsStr::from_bytes(b"\xff\xfe").to_owned();
    fs::write(p.dir.join(&odd), "x").unwrap();
    let (done, notes) = p.compress(std::slice::from_ref(&odd), "odd.zip");
    assert!(done == 0 && notes[0].contains("Choose TAR"), "{notes:?}");
    assert_eq!(p.compress(std::slice::from_ref(&odd), "odd.tar").0, 1);
    p.all("odd.tar");
    assert_eq!(fs::read(p.at("out/odd").join(&odd)).unwrap(), b"x");
    assert_eq!(p.compress(&["../demo".into()], "up.zip").0, 0);
    assert!(!names(&p.dir).iter().any(|n| n.starts_with(".fm-tmp")));
}

#[test]
fn cancel_leaves_nothing() {
    let mut p = Place::new("cancel");
    p.put("demo/noise", &noise(20 << 20));
    p.sh("tar czf a.tar.gz demo");
    let stop = AtomicBool::new(false);
    let mut q = p.queue.lock().unwrap();
    q.extract(&[p.at("a.tar.gz")], &p.at("out"), &Limits::default(), &[])
        .unwrap();
    drop(q);
    let bytes = p.ops.bytes();
    let mut cancelled = false;
    std::thread::scope(|s| {
        s.spawn(|| {
            let start = Instant::now();
            while bytes.moved.load(Relaxed) == 0 && start.elapsed().as_secs() < 10 {
                std::hint::spin_loop();
            }
            stop.store(true, Relaxed);
        });
        let tell = |e| {
            if let Event::JobEnd { cancelled: c, .. } = e {
                cancelled = c;
            }
        };
        run(&p.queue, &mut p.ops, &stop, tell).unwrap();
    });
    assert!(cancelled);
    assert_eq!(names(&p.at("out")), [""; 0]);
}

#[test]
fn damaged_ones_end_well() {
    let mut p = Place::new("damaged");
    p.put("demo/a", &noise(3000));
    p.put("demo/b", &vec![b'b'; 9000]);
    p.put("outside", b"kept");
    let mut dice = noise(100_000).into_iter();
    let mut number = move || {
        let b: Vec<u8> = dice.by_ref().take(4).collect();
        u32::from_le_bytes(b.try_into().unwrap()) as usize
    };
    for (name, make) in MADE {
        p.sh(make);
        let good = fs::read(p.at(name)).unwrap();
        for i in 0..12 {
            let mut b = good.clone();
            match i % 3 {
                0 => b.truncate(number() % good.len()),
                // The end holds the lists of ZIP and 7z files.
                1 => (0..3).for_each(|_| {
                    let at = b.len() - 1 - number() % b.len().min(300);
                    b[at] = number() as u8;
                }),
                _ => (0..5).for_each(|_| b[number() % good.len()] = number() as u8),
            }
            p.put(name, &b);
            let file = File::open(p.at(name)).unwrap();
            let r = archive::list(&worker(), file, 10, &|| false);
            assert!(!matches!(r, Err(Trouble::NoSandbox(_) | Trouble::TooSlow)));
            let start = Instant::now();
            let (done, notes) = p.all(name);
            assert!(start.elapsed().as_secs() < 20, "{name} {i}");
            assert!(done == 1 || !notes.is_empty(), "{name} {i}");
            if done == 1 {
                p.ops.undo().unwrap();
            }
            assert_eq!(names(&p.at("out")), [""; 0], "{name} {i}: {notes:?}");
        }
    }
    assert_eq!(fs::read(p.at("outside")).unwrap(), b"kept");
}
