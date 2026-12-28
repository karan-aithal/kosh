//! Which folders can be categories, and what they may be called.
use organizer::{starters, Category, Drive, Found, Kind, Takes};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Tmp {
    fn new(n: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("cats-{n}-{}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn files(&self, names: &str) {
        for n in names.split(' ') {
            let p = self.0.join(n);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
    }
}

#[test]
fn folders_that_are_there() {
    let t = Tmp::new("there");
    t.files("Photos/a.jpg Work/2024/b.txt Films/.hidden top.txt Deep/er/still/c.txt");
    fs::create_dir(t.0.join("Empty")).unwrap();
    let f = Found {
        path: t.0.clone(),
        uuid: "1".into(),
        kind: Kind::Ext4,
        system_name: "ext4".into(),
    };
    let d = Drive::open(&t.0).unwrap();
    let nowhere = Path::new("/none");
    let found = d.categories(&f.offers(nowhere, &[]).unwrap());
    let short: Vec<_> = found
        .iter()
        .map(|c| (c.folder.to_str().unwrap(), c.takes))
        .collect();
    assert_eq!(short, [("Photos", Some(Takes::Pictures)), ("Work", None)]);
    // What is covered is not suggested again.
    let names = |v: &[Category]| -> Vec<_> {
        let n = |c: &Category| c.folder.display().to_string();
        v.iter().map(n).collect()
    };
    let rest = starters(Path::new(""), &found);
    let want = ["Documents", "Videos", "Music", "Archives", "Installers"];
    assert_eq!(names(&rest), want);
    assert!(rest.iter().all(|c| c.takes.is_some()));
    let mut albums = Category::new("Sound");
    albums.takes = Some(Takes::Albums);
    let rest = starters(Path::new("me"), &[albums]);
    assert!(!names(&rest).contains(&"me/Music".into()));
    assert!(names(&rest).contains(&"me/Pictures".into()));

    assert_eq!(f.base(nowhere), Some("".into()));
    assert_eq!(f.base(&t.0.join("Work")), Some("Work".into()));
    let system = Found {
        path: "/".into(),
        ..f
    };
    assert_eq!(system.base(Path::new("/none")), None);
}

#[test]
fn typed_by_the_user() {
    let t = Tmp::new("typed");
    t.files("me/Documents/a me/code/Cargo.toml me/file me/Steam/x");
    t.files("me/tool/unins000.exe me/game/a.dll");
    symlink("Documents", t.0.join("me/link")).unwrap();
    let d = Drive::open(&t.0).unwrap();
    let ok = |typed: &str| {
        let r = d.category_folder(Path::new("me"), typed);
        r.map(|p| p.to_str().unwrap().to_owned())
    };
    assert_eq!(ok("Documents").unwrap(), "me/Documents");
    assert_eq!(ok(" documents/Bills ").unwrap(), "me/Documents/Bills");
    assert_eq!(ok("New/Two").unwrap(), "me/New/Two");
    for (bad, why) in [
        ("", "needs a name"),
        ("/etc", "needs a name"),
        ("Documents/", "needs a name"),
        ("../x", "begins with a dot"),
        ("Documents/../../x", "begins with a dot"),
        ("New/Two/Three", "more than two new folders"),
        ("code", "belongs to a project"),
        ("code/docs", "belongs to a project"),
        ("steam", "a program or a library"),
        ("tool", "a program or a library"),
        ("game/saves", "a program or a library"),
        ("New/node_modules", "programs use"),
        ("file", "is no folder"),
        ("link", "is no folder"),
        ("link/x", "is no folder"),
        ("a\nb", "can't be seen"),
    ] {
        let e = ok(bad).unwrap_err();
        assert!(e.contains(why), "{bad:?}: {e}");
        assert!(!e.contains('\n'));
    }
    assert_eq!(
        fs::read_dir(t.0.join("me")).unwrap().count(),
        7,
        "nothing is made"
    );
    // What Windows can't open is refused, except on drives that only Linux reads: ext4, tmpfs,
    // btrfs and xfs. The checks on GitHub run on an overlay, which counts as unknown.
    const LINUX: [u64; 4] = [0xef53, 0x0102_1994, 0x9123_683e, 0x5846_5342];
    let linux = LINUX.contains(&(rustix::fs::statfs(&t.0).unwrap().f_type as u64));
    for windows in ["a:b", "nul", "end."] {
        assert_eq!(ok(windows).is_ok(), linux, "{windows}");
    }
    // Root may do everything, and the checks on GitHub run as root.
    if !rustix::process::getuid().is_root() {
        let mode = |m| {
            let p = t.0.join("me/Documents");
            fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
        };
        mode(0o500);
        let r = (ok("Documents"), ok("Documents/new"), ok("Other"));
        mode(0o700);
        assert!(r.0.is_err() && r.1.is_err() && r.2.is_ok());
    }
}
