//! What may be proposed for sorting, and what is never touched.
use organizer::{in_use, Drive, Found, How, Kind, Scan, Why};
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Tmp {
    fn new(n: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("scan-{n}-{}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    /// A file that was last changed so many seconds ago.
    fn file(&self, name: &str, ago: u64) {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let f = fs::File::create(p).unwrap();
        let then = SystemTime::now() - Duration::from_secs(ago);
        f.set_modified(then).unwrap();
    }
    fn files(&self, names: &str) {
        // `~` stands for a blank.
        names
            .split(' ')
            .for_each(|n| self.file(&n.replace('~', " "), 9999));
    }
    fn scan(&self, folder: &str, inside: bool, home: Option<&str>) -> Result<Scan, String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let how = How {
            inside,
            home: home.map(Path::new),
            now: now.as_secs() as i64,
            in_use: &in_use(&self.0),
        };
        let d = Drive::open(&self.0).unwrap();
        let r = d.scan(Path::new(folder), &how, &AtomicBool::new(false));
        r.map_err(|e| e.to_string())
    }
}

/// Groups with a plus between their files.
fn groups(s: &Scan) -> Vec<String> {
    let name = |i: &organizer::Item| i.path.display().to_string();
    let one = |g: &Vec<organizer::Item>| g.iter().map(name).collect::<Vec<_>>().join("+");
    let mut all: Vec<_> = s.groups.iter().map(one).collect();
    all.sort();
    all
}
fn why(s: &Scan) -> Vec<(String, Why)> {
    let one = |(p, w): &(PathBuf, Why)| (p.display().to_string(), *w);
    let mut all: Vec<_> = s.skipped.iter().map(one).collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

#[test]
fn only_what_is_finished_and_ours() {
    let t = Tmp::new("ours");
    t.files("D/a.pdf D/.hidden D/b.iso.crdownload D/c.zip D/c.zip.part D/d.tmp D/sub/in.txt");
    t.files("D/open.txt D/page.html D/page_files/x.png D/other.html D/sub/.git/x D/noext");
    t.file("D/new.txt", 5);
    symlink("a.pdf", t.0.join("D/link.pdf")).unwrap();
    symlink(".", t.0.join("D/loop")).unwrap();
    let made = Command::new("mkfifo").arg(t.0.join("D/pipe")).status();
    assert!(made.unwrap().success());
    let open = fs::File::open(t.0.join("D/open.txt")).unwrap();
    let mut other = Command::new("sleep").arg("60").stdin(open).spawn().unwrap();
    let s = t.scan("D", false, None);
    other.kill().unwrap();
    other.wait().unwrap();
    let s = s.unwrap();
    assert_eq!(groups(&s), ["D/a.pdf", "D/noext", "D/other.html"]);
    let want = [
        ("D/b.iso.crdownload", Why::Unfinished),
        ("D/c.zip", Why::Unfinished),
        ("D/c.zip.part", Why::Unfinished),
        ("D/d.tmp", Why::Unfinished),
        ("D/new.txt", Why::JustChanged),
        ("D/open.txt", Why::InUse),
        ("D/page.html", Why::HasFolder),
    ];
    assert_eq!(why(&s), want.map(|(p, w)| (p.to_string(), w)));
}

#[test]
fn what_belongs_together_stays_together() {
    let t = Tmp::new("together");
    t.files("film.mkv film.en.srt film.srt film.jpg Film2.MKV film2.sub lone.srt");
    t.files("p.jpg p.jpg.xmp p.cr2 q.heic q.aae r.jpg r.mp4");
    t.files("a.part1.rar a.part02.rar b.rar b.r00 b.r01 c.7z.001 c.7z.002 d.zip d.z01 e.zip e.rar");
    let s = t.scan("", false, None).unwrap();
    let want = [
        "Film2.MKV+film2.sub",
        "a.part02.rar+a.part1.rar",
        "b.r00+b.r01+b.rar",
        "c.7z.001+c.7z.002",
        "d.z01+d.zip",
        "e.rar",
        "e.zip",
        "film.en.srt+film.mkv+film.srt",
        "film.jpg",
        "lone.srt",
        "p.cr2+p.jpg+p.jpg.xmp",
        "q.aae+q.heic",
        "r.jpg",
        "r.mp4",
    ];
    assert_eq!(groups(&s), want);
    // One of them can't move, so none does.
    t.file("b.r01", 3);
    let s = t.scan("", false, None).unwrap();
    assert!(!groups(&s).iter().any(|g| g.contains("b.r")));
    let want = [
        ("b.r00", Why::Together),
        ("b.r01", Why::JustChanged),
        ("b.rar", Why::Together),
    ];
    assert_eq!(why(&s), want.map(|(p, w)| (p.to_string(), w)));
}

#[test]
fn projects_and_libraries_are_left_alone() {
    let t = Tmp::new("projects");
    t.files("ok/a.txt ok/deep/b.txt ok/.dot/c.txt");
    let projects = "git/.git/HEAD rust/Cargo.toml js/package.json py/pyproject.toml go/go.mod \
        cmake/CMakeLists.txt make/Makefile vs/x.sln idea/.idea/x code/.vscode/x \
        godot/project.godot unity/ProjectSettings/x gradle/settings.gradle \
        gradle2/settings.gradle.kts xcode/A.xcodeproj/x xcode2/A.xcworkspace/x unreal/A.uproject \
        blend/textures/x.png blend2/assets/x.png blend3/Materials/x.png \
        make2/makefile";
    t.files("ok/blend/a.blend ok/blend2/a.blend ok/blend3/a.blend");
    // Neither is a project by itself.
    t.files("ok/model/a.blend ok/pictures/textures/x.png");
    let top = |f: &str| format!("ok/{}", f.split('/').next().unwrap());
    for f in projects.split_whitespace() {
        t.files(&format!("ok/{f} {}/in/note.txt", top(f)));
    }
    let libraries = "Steam/x steamlibrary/x cal/metadata.db vm/w.vbox P.photoslibrary/x prog/y.dll";
    for f in libraries.split(' ') {
        t.files(&format!("ok/{f}"));
    }
    t.file("ok/Program Files/x", 9999);
    let s = t.scan("ok", true, None).unwrap();
    let mine = [
        "ok/a.txt",
        "ok/deep/b.txt",
        "ok/model/a.blend",
        "ok/pictures/textures/x.png",
    ];
    assert_eq!(groups(&s), mine);
    let of = |w| s.skipped.iter().filter(|x| x.1 == w).count();
    assert_eq!((of(Why::Project), of(Why::Library)), (21, 7));
    assert_eq!(s.skipped.len(), 28);
    // Chosen by hand, at the project or below it.
    for f in projects.split_whitespace() {
        for p in [top(f), format!("{}/in", top(f))] {
            let e = t.scan(&p, false, None).unwrap_err();
            assert_eq!(e, format!("{} belongs to a project", top(f)));
        }
    }
    let e = t.scan("ok/Steam", false, None).unwrap_err();
    assert!(e.contains("a program or a library"), "{e}");
    let e = t.scan("ok/.dot", false, None).unwrap_err();
    assert!(e.contains("is hidden"), "{e}");
    // Settings of an editor in the home folder don't make a project of everything in it.
    t.files("ok/.vscode/x");
    assert!(t.scan("ok/deep", false, None).is_err());
    let s = t.scan("ok/deep", false, Some("ok")).unwrap();
    assert_eq!(groups(&s), ["ok/deep/b.txt"]);
    assert!(t.scan("ok", false, Some("ok")).is_err());
}

/// Editors of video and sound find what they use by its place.
#[test]
fn never_out_of_a_project_with_video_or_sound() {
    let t = Tmp::new("editing");
    let ends = "PRPROJ prproj aep aepx veg kdenlive mlt osp sesx aup als flp cpr rpp ardour";
    let mut tops = vec![];
    for end in ends.split(' ') {
        let top = format!("ok/{end} film");
        for f in [
            &format!("a.{end}"),
            "beside.mp4",
            "Media/a.mp4",
            "Media/in/b.wav",
        ] {
            t.file(&format!("{top}/{f}"), 9999);
        }
        tops.push(top);
    }
    // These are folders that look like one file on a Mac.
    let bundles = "a.fcpbundle a.imovielibrary a.logicx a.band";
    bundles
        .split(' ')
        .for_each(|b| t.files(&format!("ok/{b}/in/a.mov")));
    t.files("ok/a.mp4 ok/holiday/b.mp4 ok/holiday/b.jpg ok/holiday/prproj");
    let s = t.scan("ok", true, None).unwrap();
    let mine = [
        "ok/a.mp4",
        "ok/holiday/b.jpg",
        "ok/holiday/b.mp4",
        "ok/holiday/prproj",
    ];
    assert_eq!(groups(&s), mine);
    let of = |w| s.skipped.iter().filter(|x| x.1 == w).count();
    assert_eq!((of(Why::Project), of(Why::Library)), (tops.len(), 4));
    // Chosen by hand, at the project or below it.
    for top in &tops {
        for p in [top.clone(), format!("{top}/Media/in")] {
            let e = t.scan(&p, true, None).unwrap_err();
            assert_eq!(e, format!("{top} belongs to a project"));
        }
    }
}

/// Programs keep their examples in the folder that Windows has for all users.
#[test]
fn never_the_shared_folder_of_windows() {
    let t = Tmp::new("shared");
    let shared = "Documents/Adobe/x/a.mp4 Pictures/a.jpg a.txt";
    for top in ["Users/Public", "old/USERS/public"] {
        shared
            .split(' ')
            .for_each(|f| t.files(&format!("{top}/{f}")));
        for p in [top.to_string(), format!("{top}/Documents/Adobe")] {
            let e = t.scan(&p, true, None).unwrap_err();
            assert_eq!(e, format!("{top} belongs to a program or a library"));
        }
    }
    // Elsewhere it is an ordinary name, and Ubuntu makes one too.
    t.files("Users/me/Documents/a.pdf Users/me/Public/b.txt Public/c.txt home/me/Public/d.txt");
    let s = t.scan("", true, None).unwrap();
    let mine = [
        "Public/c.txt",
        "Users/me/Documents/a.pdf",
        "Users/me/Public/b.txt",
        "home/me/Public/d.txt",
    ];
    assert_eq!(groups(&s), mine);
    // The report on labelled files asks the same about one folder.
    let d = Drive::open(&t.0).unwrap();
    let of = |p| d.left_alone(Path::new(p), None);
    let (at, _) = of("Users/Public/Documents/Adobe/x").unwrap().unwrap();
    assert_eq!(at, Path::new("Users/Public"));
    assert_eq!(of("Users/me/Documents").unwrap(), None);
    assert!(of("gone").is_err());
    let left = ["Users/Public", "old/USERS/public"];
    assert_eq!(why(&s), left.map(|p| (p.to_string(), Why::Library)));
}

#[test]
fn never_out_of_the_drive() {
    let (t, out) = (Tmp::new("in"), Tmp::new("out"));
    out.files("secret.txt");
    t.files("a.txt");
    symlink(&out.0, t.0.join("away")).unwrap();
    for bad in ["away", "../", "/etc", "none", "a.txt"] {
        assert!(t.scan(bad, true, None).is_err(), "{bad}");
    }
    let s = t.scan("", true, None).unwrap();
    assert_eq!((groups(&s), s.skipped.len()), (vec!["a.txt".into()], 0));
    // Root may do everything, and the checks on GitHub run as root.
    if !rustix::process::getuid().is_root() {
        t.files("shut/a.txt locked/b.txt");
        let mode = |f, m| fs::set_permissions(t.0.join(f), fs::Permissions::from_mode(m)).unwrap();
        mode("shut", 0o000);
        mode("locked", 0o500);
        let (s, one) = (t.scan("", true, None), t.scan("locked", false, None));
        mode("shut", 0o700);
        mode("locked", 0o700);
        let left = ["locked", "shut"].map(|f| (f.to_string(), Why::NoPermission));
        assert_eq!(why(&s.unwrap()), left);
        assert!(one.unwrap_err().contains("can't be changed by you"));
    }
    let how = How {
        inside: true,
        home: None,
        now: 0,
        in_use: &HashSet::new(),
    };
    let d = Drive::open(&t.0).unwrap();
    let stopped = d.scan(Path::new(""), &how, &AtomicBool::new(true));
    assert!(stopped.is_err());
}

#[test]
fn the_probe_leaves_nothing() {
    let t = Tmp::new("probe");
    t.files("d/keep");
    let d = Drive::open(&t.0).unwrap();
    d.probe(Path::new("")).unwrap();
    d.probe(Path::new("d")).unwrap();
    assert_eq!(fs::read_dir(&t.0).unwrap().count(), 1);
    assert_eq!(fs::read_dir(t.0.join("d")).unwrap().count(), 1);
    // A folder that has its name already is left alone.
    let taken = format!(".fm-probe-{}-0/a", std::process::id());
    t.files(&taken);
    d.probe(Path::new("")).unwrap();
    assert!(t.0.join(taken).exists());
    assert!(d.probe(Path::new("none")).is_err());
}

#[test]
fn folders_that_are_offered() {
    let t = Tmp::new("offers");
    t.files("me/Downloads/x me/Pictures/x me/.hid/x Steam/x Films/x top.txt");
    symlink("Films", t.0.join("link")).unwrap();
    let f = Found {
        path: t.0.clone(),
        uuid: "1".into(),
        kind: Kind::Ext4,
        system_name: "ext4".into(),
    };
    let names = |v: Vec<PathBuf>| -> Vec<_> { v.iter().map(|p| p.display().to_string()).collect() };
    // A drive for files.
    let elsewhere = Path::new("/none");
    assert_eq!(
        names(f.offers(elsewhere, &[]).unwrap()),
        ["", "Films", "me"]
    );
    // With the home folder on it. One is gone, one is not set up, one is on another drive.
    let home = t.0.join("me");
    let mut usual = ["Pictures", "Downloads", "gone"]
        .map(|n| home.join(n))
        .to_vec();
    usual.extend([home.clone(), "/none/Videos".into()]);
    let offered = names(f.offers(&home, &usual).unwrap());
    assert_eq!(offered, ["me/Downloads", "me/Pictures"]);
}

#[test]
fn never_the_system_or_installed_programs() {
    let t = Tmp::new("installed");
    // Each is a program or the system. The note in it, and the one further down, stay too.
    let programs = "setup/unins000.exe game/Game.EXE+game.ini game2/a.exe+data.pak old/x.DLL \
        lin/libx.so.1.2 lin2/plug.so tree/bin/x+lib/y env/pyvenv.cfg conda/conda-meta/x img/AppRun \
        Windows.old/x $WinREAgent/x PerfLogs/x Riot~Games/x System32/x drive_c/x \
        tool/Tool.exe+assets/a.png mc/server.properties mc2/paper.jar PS/PS3_GAME/x src/LICENSE \
        ext/manifest.json";
    let mut tops = vec![];
    for p in programs.split_whitespace() {
        let p = p.replace('~', " ");
        let (top, all) = p.split_once('/').unwrap();
        for f in all.split('+').chain(["note.txt", "in/deep/note.txt"]) {
            t.file(&format!("ok/{top}/{f}"), 9999);
        }
        tops.push(format!("ok/{top}"));
    }
    t.files("ok/a.txt ok/sets/setup.exe ok/sets/readme.txt");
    // Of a copy of a phone only what the apps keep.
    t.files("phone/Android/data/app/a.jpg phone/Android/obb/x phone/Android/media/b.jpg");
    let s = t.scan("phone", true, None).unwrap();
    assert_eq!(groups(&s), ["phone/Android/media/b.jpg"]);
    assert!(t.scan("phone/Android/data/app", true, None).is_err());
    let s = t.scan("ok", true, None).unwrap();
    let mine = ["ok/a.txt", "ok/sets/readme.txt", "ok/sets/setup.exe"];
    assert_eq!(groups(&s), mine);
    tops.sort();
    let left: Vec<_> = why(&s).into_iter().map(|w| w.0).collect();
    assert_eq!(left, tops);
    // Chosen by hand, at the program or far below it.
    for top in &tops {
        for p in [top.clone(), format!("{top}/in/deep")] {
            let e = t.scan(&p, true, None).unwrap_err();
            assert_eq!(e, format!("{top} belongs to a program or a library"));
        }
    }

    // Parts that lie about in Downloads stay, and the rest of Downloads is still sorted.
    t.files("Downloads/a.pdf Downloads/x.dll Downloads/x.exe Downloads/driver.sys");
    t.files("Downloads/desktop.ini Downloads/Thumbs.db Downloads/app.desktop Downloads/app.lnk");
    t.files("Downloads/NTUSER.DAT{1}.x Downloads/lib.so.6 Downloads/a.sorted.txt");
    let s = t.scan("Downloads", true, None).unwrap();
    assert_eq!(groups(&s), ["Downloads/a.pdf", "Downloads/a.sorted.txt"]);
    assert_eq!(s.skipped.len(), 9);
}

#[test]
fn never_a_file_that_is_set_up_to_run() {
    // Drives for Windows show every file as one that can be run.
    const LINUX: [u64; 4] = [0xef53, 0x0102_1994, 0x9123_683e, 0x5846_5342];
    let t = Tmp::new("run");
    if !LINUX.contains(&(rustix::fs::statfs(&t.0).unwrap().f_type as u64)) {
        return;
    }
    t.files(
        "D/new.AppImage D/used.AppImage D/tool D/plain D/a.pdf D/unpacked/tool D/unpacked/a.txt",
    );
    for f in ["used.AppImage", "tool", "a.pdf", "unpacked/tool"] {
        let p = t.0.join("D").join(f);
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let s = t.scan("D", true, None).unwrap();
    assert_eq!(groups(&s), ["D/a.pdf", "D/new.AppImage", "D/plain"]);
    let left = ["D/tool", "D/unpacked", "D/used.AppImage"];
    assert_eq!(why(&s), left.map(|p| (p.to_string(), Why::Library)));
}

#[test]
fn a_drive_with_a_system_on_it() {
    for (name, system, mine) in [
        (
            "win",
            "Windows/x Boot/x Intel/x pagefile.sys bootmgr loose.txt",
            "Users/me/a.txt",
        ),
        (
            "lin",
            "etc/x usr/x opt/x var/x root/x bin/x lib/x swapfile",
            "home/me/a.txt",
        ),
    ] {
        let t = Tmp::new(name);
        t.files(system);
        t.files(mine);
        t.files("Users/me/ntuser.ini");
        assert_eq!(groups(&t.scan("", true, None).unwrap()), [mine], "{name}");
        let own = Path::new(mine).parent().unwrap().to_str().unwrap();
        assert_eq!(groups(&t.scan(own, true, None).unwrap()), [mine]);
        let f = Found {
            path: t.0.clone(),
            uuid: "1".into(),
            kind: Kind::Ext4,
            system_name: "ext4".into(),
        };
        let offers = f.offers(Path::new("/none"), &[]).unwrap();
        for s in system.split(' ').filter_map(|s| s.split_once('/')) {
            assert!(t.scan(s.0, true, None).is_err(), "{s:?}");
            assert!(!offers.contains(&s.0.into()), "{s:?}");
        }
    }
    // Without a system next to them these are ordinary names.
    let t = Tmp::new("plain");
    t.files("Intel/a.txt opt/b.txt loose.txt");
    let s = t.scan("", true, None).unwrap();
    assert_eq!(groups(&s), ["Intel/a.txt", "loose.txt", "opt/b.txt"]);
}

/// Programs leave the same things in the folder of a person on Windows as in the home folder.
#[test]
fn a_person_on_a_drive_of_windows() {
    let t = Tmp::new("person");
    let me = "Users/me";
    t.files("Users/me/NTUSER.DAT Users/me/AppData/Local/x.txt Users/me/.vscode/x");
    t.files("Users/me/bin/tool.txt Users/me/lib/x.txt Users/me/loose.pdf");
    t.files("Users/me/Downloads/a.pdf Users/me/Downloads/b.jar Users/me/Downloads/setup.exe");
    t.files("Users/me/Downloads/dir/c.pdf Users/me/Documents/d.pdf");
    // These stay, in there too.
    t.files("Users/me/code/.git/x Users/me/code/readme.txt Users/me/web/.vscode/x");
    t.files("Users/me/web/page.txt Users/me/Downloads/app/x.dll Users/me/Downloads/app/a.txt");
    t.files("Users/me/Saved~Games/a.txt Users/me/Documents/My~Games/b.txt");
    t.files("Users/me/Documents/Rainmeter/Skins/a.png");
    let near = ["Downloads/a.pdf", "Downloads/setup.exe"].map(|f| format!("{me}/{f}"));
    let s = t.scan("Users/me/Downloads", false, None).unwrap();
    assert_eq!(groups(&s), near);
    let mine = [
        "Documents/d.pdf",
        "Downloads/a.pdf",
        "Downloads/dir/c.pdf",
        "Downloads/setup.exe",
        "bin/tool.txt",
        "lib/x.txt",
        "loose.pdf",
    ];
    let mine = mine.map(|f| format!("{me}/{f}"));
    // By itself, and on the way down from the top.
    for from in [me, "Users", ""] {
        let s = t.scan(from, true, None).unwrap();
        assert_eq!(groups(&s), mine, "{from}");
        let left = [
            ("AppData", Why::Library),
            ("Documents/My Games", Why::Library),
            ("Documents/Rainmeter", Why::Library),
            ("Downloads/app", Why::Library),
            ("Downloads/b.jar", Why::Library),
            ("NTUSER.DAT", Why::Library),
            ("Saved Games", Why::Library),
            ("code", Why::Project),
            ("web", Why::Project),
        ];
        assert_eq!(why(&s), left.map(|(p, w)| (format!("{me}/{p}"), w)));
    }
    let d = Drive::open(&t.0).unwrap();
    let to = d.category_folder(Path::new(""), "Users/me/Documents");
    assert_eq!(to, Ok("Users/me/Documents".into()));
    // Offered by name, without looking for them. Not of the one that Windows copies for new people.
    t.files("Users/Default/NTUSER.DAT Users/Default/AppData/x Users/Default/Documents/x");
    let f = Found {
        path: t.0.clone(),
        uuid: "1".into(),
        kind: Kind::Ntfs,
        system_name: "fuseblk".into(),
    };
    let want = ["", "Users", "Users/me/Documents", "Users/me/Downloads"].map(PathBuf::from);
    assert_eq!(f.offers(Path::new("/none"), &[]).unwrap(), want);
    // One of the two signs is not enough, and a project itself is still one.
    t.files("other/NTUSER.DAT other/.vscode/x other/a.txt");
    assert!(t.scan("other", true, None).is_err());
    t.files("Users/me/package.json");
    assert!(t.scan(me, true, None).is_err());
}

#[test]
fn never_out_of_a_temp_folder() {
    let t = Tmp::new("temp");
    t.files("temp/a.pdf D/Temp/b.pdf D/TMP/in/c.pdf D/temperature/d.pdf D/temp.pdf");
    let s = t.scan("", true, None).unwrap();
    assert_eq!(groups(&s), ["D/temp.pdf", "D/temperature/d.pdf"]);
    let left = ["D/TMP", "D/Temp", "temp"];
    assert_eq!(why(&s), left.map(|p| (p.to_string(), Why::Library)));
    assert!(t.scan("D/TMP/in", true, None).is_err());
}
