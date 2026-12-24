use organizer::{Category, Drive, Fate, Item, Outcome};
use std::{
    fs::{self, File},
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

struct Tmp(PathBuf);
impl Tmp {
    fn new(n: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("review-{n}-{}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn put(&self, name: &str) -> Item {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, name).unwrap();
        self.item(name)
    }
    fn item(&self, name: &str) -> Item {
        let m = fs::metadata(self.0.join(name)).unwrap();
        let (size, mtime) = (m.len(), m.mtime());
        let path = name.into();
        Item { path, size, mtime }
    }
    /// All into the first category, or the one that is given.
    fn fates(&self, groups: &[(Vec<Item>, usize)], cats: &[&str]) -> Vec<(PathBuf, Fate)> {
        let cats: Vec<_> = cats.iter().map(Category::new).collect();
        let groups: Vec<_> = groups.iter().map(|g| (&g.0[..], g.1.into())).collect();
        let d = Drive::open(&self.0).unwrap();
        d.arrange(&groups, &cats, &AtomicBool::new(false)).unwrap()
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn says_what_would_happen() {
    let t = Tmp::new("fates");
    t.put("D/there.txt");
    let there = t.put("in/there.txt");
    let (a, b) = (t.put("in/same.txt"), t.put("other/same.txt"));
    let (film, text) = (t.put("in/film.mkv"), t.put("in/film.srt"));
    let mut changed = t.put("in/changed");
    changed.size += 1;
    let mut gone = changed.clone();
    gone.path = "in/gone".into();
    let home = t.item("D/there.txt");
    let groups = [
        (vec![there], 0),
        (vec![a], 0),
        (vec![b.clone()], 0),
        (vec![film, text], 1),
        (vec![changed], 0),
        (vec![gone], 0),
        (vec![home], 0),
        // Not in the way of the one with the same name elsewhere.
        (vec![b], 1),
    ];
    let got = t.fates(&groups, &["D", "New/Deep"]);
    let went = |f: &Fate| match f {
        Fate::Moves(m) => m.iter().map(|m| m.to.display().to_string()).collect(),
        f => vec![format!("{f:?}").split('(').next().unwrap().to_owned()],
    };
    let got: Vec<_> = got.iter().map(|g| went(&g.1).join(" ")).collect();
    let want = [
        "Taken",
        "D/same.txt",
        "Twice",
        "New/Deep/film.mkv New/Deep/film.srt",
        "Changed",
        "Changed",
        "InPlace",
        "New/Deep/same.txt",
    ];
    assert_eq!(got, want);
    assert!(!t.0.join("New").exists(), "nothing is made");
}

/// Windows could open only one of the two.
#[test]
fn capital_letters_where_windows_may_read() {
    let t = Tmp::new("capitals");
    t.put("D/Case.txt");
    let got = t.fates(&[(vec![t.put("in/case.TXT")], 0)], &["D"]);
    const LINUX: [u64; 4] = [0xef53, 0x0102_1994, 0x9123_683e, 0x5846_5342];
    let linux = LINUX.contains(&(rustix::fs::statfs(&t.0).unwrap().f_type as u64));
    assert_eq!(matches!(got[0].1, Fate::Moves(_)), linux);
    assert_eq!(matches!(got[0].1, Fate::Taken(_)), !linux);
}

/// One file of a group that can't go keeps all of it.
#[test]
fn all_of_a_group_or_nothing() {
    let t = Tmp::new("group");
    t.put("D/film.srt");
    let group = vec![t.put("in/film.mkv"), t.put("in/film.srt")];
    let got = t.fates(&[(group, 0)], &["D"]);
    assert_eq!(got[0].1, Fate::Taken("film.srt".into()));
}

#[test]
fn folders_that_cannot_be_used() {
    let t = Tmp::new("bad");
    let f = t.put("in/a");
    t.put("file");
    symlink("in", t.0.join("link")).unwrap();
    fs::create_dir(t.0.join("shut")).unwrap();
    let mode = |m| fs::set_permissions(t.0.join("shut"), fs::Permissions::from_mode(m)).unwrap();
    mode(0o500);
    // What is shut for others is open for root, and the checks on GitHub run as root. Some drives
    // for Windows know no permissions.
    let shut = File::create(t.0.join("shut/x")).is_err();
    let groups = [0, 1, 2, 3].map(|c| (vec![f.clone()], c));
    let got = t.fates(&groups, &["file", "link", "shut", "shut/new"]);
    mode(0o700);
    for (i, (folder, fate)) in got.iter().enumerate() {
        let refused = matches!(fate, Fate::Not(why) if why.contains("can't go there"));
        assert_eq!(refused, i < 2 || shut, "{folder:?} {fate:?}");
    }
    let d = Drive::open(&t.0).unwrap();
    for bad in ["../x", "/etc", ""] {
        let groups = [(&[f.clone()][..], 0.into())];
        let r = d.arrange(&groups, &[Category::new(bad)], &AtomicBool::new(false));
        assert!(r.is_err(), "{bad:?}");
    }
}

/// What was looked at is what is moved, and nothing else.
#[test]
fn a_reviewed_move_is_the_one_that_happens() {
    let t = Tmp::new("moves");
    let (a, b) = (t.put("in/a"), t.put("in/b"));
    let got = t.fates(&[(vec![a], 0), (vec![b], 0)], &["D"]);
    let moves = got.into_iter().flat_map(|g| match g.1 {
        Fate::Moves(m) => m,
        f => panic!("{f:?}"),
    });
    let moves: Vec<_> = moves.collect();
    fs::write(t.0.join("in/b"), "written since").unwrap();
    let d = Drive::open(&t.0).unwrap();
    let mut journal = File::create(t.0.join("journal")).unwrap();
    let done = d.apply(&moves, &mut journal).unwrap();
    assert!(matches!(done[..], [Outcome::Moved, Outcome::Skipped(_)]));
    assert!(t.0.join("D/a").exists() && t.0.join("in/b").exists());
    assert!(!Path::new(&t.0.join("D/b")).exists());
}
