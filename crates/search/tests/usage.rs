//! Room on the drive: every total compared with `du -x`.
use search::{usage, usage_up_to, Counted, Usage};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::symlink, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tmp(n: &str) -> Tmp {
    let p = std::env::temp_dir().join(format!("usage-{n}-{}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    Tmp(p)
}
fn go(p: &Path) -> Usage {
    usage(p, &AtomicBool::new(false), &Counted::default()).unwrap()
}
/// What `du` says of every folder, by its path below `root`.
fn du(root: &Path) -> HashMap<PathBuf, u64> {
    let out = Command::new("du")
        .args(["-x0", "--block-size=1"])
        .arg(root)
        .output()
        .unwrap();
    let lines = out.stdout.split(|b| *b == 0).filter(|l| !l.is_empty());
    let line = |l: &[u8]| {
        let tab = l.iter().position(|b| *b == b'\t').unwrap();
        let path = Path::new(OsStr::from_bytes(&l[tab + 1..]));
        let size = std::str::from_utf8(&l[..tab]).unwrap().parse().unwrap();
        (path.strip_prefix(root).unwrap().to_owned(), size)
    };
    lines.map(line).collect()
}
fn folders(u: &Usage) -> HashMap<PathBuf, u64> {
    let all = (0..u.nodes.len() as u32).filter(|i| u.nodes[*i as usize].is_dir);
    all.map(|i| (u.path(i), u.nodes[i as usize].size)).collect()
}

#[test]
fn every_folder_agrees_with_du() {
    let t = tmp("du");
    let mut seed = 5u64;
    let mut any = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut dirs = vec![t.0.clone()];
    for i in 0..600 {
        let dir = dirs[any(dirs.len())].clone();
        let name = [&b"d"[..], b"\xff\n", b".h"][any(3)];
        let mut name = OsStr::from_bytes(name).to_owned();
        name.push(i.to_string());
        let p = dir.join(name);
        match any(8) {
            0 | 1 => {
                fs::create_dir(&p).unwrap();
                dirs.push(p);
            }
            2 => symlink("/usr", p).unwrap(),
            // Large and nearly empty: only what is allocated counts.
            3 => {
                let f = fs::File::create(p).unwrap();
                f.set_len(1 << 32).unwrap();
            }
            _ => fs::write(p, vec![1u8; any(30_000)]).unwrap(),
        }
    }
    let u = go(&t.0);
    assert_eq!(folders(&u), du(&t.0));
    assert_eq!(u.nodes[0].items, 600);
    assert!(!u.partial() && !u.folded);
    // The largest first, everywhere, and all of them once.
    let mut seen = 1;
    for i in 0..u.nodes.len() as u32 {
        let sizes: Vec<u64> = u
            .children(i)
            .iter()
            .map(|c| u.nodes[*c as usize].size)
            .collect();
        assert!(sizes.is_sorted_by(|a, b| a >= b));
        assert!(u
            .children(i)
            .iter()
            .all(|c| u.nodes[*c as usize].parent == i));
        seen += sizes.len();
    }
    assert_eq!(seen, u.nodes.len());

    // With fewer names kept the sums stay.
    let few = usage_up_to(100, &t.0, &AtomicBool::new(false), &Counted::default()).unwrap();
    assert!(few.folded && few.nodes.len() < u.nodes.len());
    assert_eq!(folders(&few), du(&t.0));
    assert_eq!(few.nodes[0].items, 600);
}

#[test]
fn links_count_once() {
    let t = tmp("links");
    fs::create_dir(t.0.join("d")).unwrap();
    fs::write(t.0.join("a"), vec![1; 50_000]).unwrap();
    for n in ["b", "d/c"] {
        fs::hard_link(t.0.join("a"), t.0.join(n)).unwrap();
    }
    let u = go(&t.0);
    assert_eq!(u.nodes[0].size, du(&t.0)[Path::new("")]);
    assert_eq!(u.nodes.iter().filter(|n| n.again && n.size == 0).count(), 2);
}

#[test]
fn a_part_is_called_a_part() {
    let t = tmp("part");
    fs::create_dir(t.0.join("shut")).unwrap();
    fs::write(t.0.join("shut/x"), "x").unwrap();
    fs::set_permissions(t.0.join("shut"), fs::Permissions::from_mode(0o0)).unwrap();
    let u = go(&t.0);
    // The super-user may read it.
    if fs::read_dir(t.0.join("shut")).is_err() {
        assert!(u.partial() && u.skipped == 1, "{:?}", u.list);
        assert_eq!(u.nodes[0].size, du(&t.0)[Path::new("")]);
    }
    fs::set_permissions(t.0.join("shut"), fs::Permissions::from_mode(0o700)).unwrap();
    let u = usage(&t.0, &AtomicBool::new(true), &Counted::default()).unwrap();
    assert!(u.stopped && u.partial());
    assert!(usage(
        &t.0.join("gone"),
        &AtomicBool::new(false),
        &Counted::default()
    )
    .is_err());
}

/// A large tree that is there on every computer, with mounts from the top.
#[test]
fn the_system_agrees_with_du() {
    let root = Path::new("/usr/share");
    let u = go(root);
    assert_eq!(u.nodes[0].size, du(root)[Path::new("")]);
    // Every drive but the one of `/` is left out: /proc, /dev and more.
    let etc = go(Path::new("/dev"));
    assert!(etc.nodes.len() < 100_000);
}
