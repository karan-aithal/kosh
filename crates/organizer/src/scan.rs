//! Finds the files that may be proposed for sorting. Reads folders only, never a file.
use crate::{plain, Drive, Move};
use rustix::{
    fs::{self, Access, AtFlags, FileType},
    process::getuid,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// Seconds without a change before a file counts as finished.
const SETTLED: i64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Project,
    Library,
    System,
    NoPermission,
    OtherOwner,
    Unfinished,
    JustChanged,
    InUse,
    /// A web page whose folder can't be moved with it.
    HasFolder,
    /// It belongs to another file that stays.
    Together,
    Unreadable,
}

impl Why {
    /// Follows the name of the file or folder.
    pub fn text(self) -> &'static str {
        match self {
            Why::Project => "belongs to a project",
            Why::Library => "belongs to a program or a library",
            Why::System => "belongs to the system",
            Why::NoPermission => "can't be changed by you",
            Why::OtherOwner => "belongs to someone else",
            Why::Unfinished => "is not finished downloading",
            Why::JustChanged => "was changed in the last two minutes",
            Why::InUse => "is open in a program",
            Why::HasFolder => "has a folder that belongs to it",
            Why::Together => "belongs to another file that stays",
            Why::Unreadable => "could not be read",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// On its drive.
    pub path: PathBuf,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Debug, Default)]
pub struct Scan {
    /// Files that belong together are one group: all of them move, or none.
    pub groups: Vec<Vec<Item>>,
    /// Hidden files and links are not even listed here.
    pub skipped: Vec<(PathBuf, Why)>,
}

pub struct How<'a> {
    /// Also the folders inside. Otherwise they stay as they are.
    pub inside: bool,
    /// The home folder on this drive. Programs leave things in it that look like a project.
    pub home: Option<&'a Path>,
    /// Seconds since 1970.
    pub now: i64,
    /// See `in_use`.
    pub in_use: &'a HashSet<PathBuf>,
}

pub(crate) fn is_hidden(name: &OsStr) -> bool {
    name.as_bytes().starts_with(b".")
}

/// Folders of programs, games, photo managers, mail and virtual machines, by name.
#[rustfmt::skip]
pub(crate) fn is_library(name: &OsStr) -> bool {
    const NAMES: &[&str] = &[
        "appdata", "applications", "battle.net", "calibre library", "dist-packages", "drive_c",
        "ea games", "efi", "epic games", "game", "games", "gog games", "lost+found", "maildir", "msocache",
        "my games", "node_modules", "origin games", "perflogs", "program files", "program files (arm)",
        "program files (x86)", "programdata", "rainmeter", "recovery", "riot games", "saved games", "site-packages", "snap",
        "steam", "steamapps", "steamlibrary", "system volume information", "system32", "syswow64",
        "temp", "thunderbird", "tmp", "ubisoft", "virtualbox vms", "vmware", "windows", "windows.old",
        "windowsapps", "winsxs", "xboxgames",
    ];
    const ENDS: &[&str] = &[
        ".app", ".aplibrary", ".band", ".fcpbundle", ".imovielibrary", ".logicx", ".lrdata",
        ".lrlibrary", ".mbox", ".photoslibrary", ".utm", ".vmwarevm",
    ];
    let name = name.as_bytes().to_ascii_lowercase();
    // `$Recycle.Bin`, `$WinREAgent` and others that Windows makes.
    name.starts_with(b"$")
        || NAMES.iter().any(|n| n.as_bytes() == name)
        || ENDS.iter().any(|e| name.ends_with(e.as_bytes()))
}

/// Single files of the system or of an installed program, wherever they are.
#[rustfmt::skip]
pub(crate) fn is_part(name: &OsStr) -> bool {
    const NAMES: &[&str] = &[
        "autorun.inf", "boot.ini", "bootmgr", "bootnxt", "desktop.ini", "iconcache.db",
        "ntdetect.com", "ntldr", "ntuser.ini", "thumbs.db",
    ];
    const ENDS: &[&str] = &[
        "cpl", "desktop", "dll", "drv", "efi", "jar", "lnk", "mui", "ocx", "so", "sys",
    ];
    let name = name.as_bytes().to_ascii_lowercase();
    let end = parts(&name).1;
    NAMES.iter().any(|n| n.as_bytes() == name)
        || ENDS.iter().any(|e| e.as_bytes() == end)
        || name.starts_with(b"ntuser.dat")
        || is_shared(&name)
}

/// `libx.so` and `libx.so.1.2`. The name is in small letters.
fn is_shared(name: &[u8]) -> bool {
    let (mut stem, mut end) = parts(name);
    while is_number(&end) {
        (stem, end) = parts(stem);
    }
    end == b"so"
}

/// Folders at the top of a drive that belong to the system on it. None if there is no system.
#[rustfmt::skip]
fn system_folders(top: &Names) -> &'static [&'static str] {
    let has = |name: &str| top.iter().any(|n| n.0.as_bytes().eq_ignore_ascii_case(name.as_bytes()));
    if has("etc") && has("usr") {
        return &[
            "bin", "boot", "cdrom", "dev", "etc", "lib", "lib32", "lib64", "libx32", "opt", "proc",
            "root", "run", "sbin", "srv", "sys", "tmp", "usr", "var",
        ];
    }
    if has("windows") {
        return &["amd", "boot", "drivers", "inetpub", "intel", "nvidia"];
    }
    &[]
}

/// Whether a program is installed or unpacked in a folder with these names.
fn is_program(names: &Names) -> bool {
    let all: HashSet<_> = names
        .iter()
        .map(|n| n.0.as_bytes().to_ascii_lowercase())
        .collect();
    let has = |list: &[&str]| list.iter().any(|n| all.contains(n.as_bytes()));
    has(&[
        "unins000.exe",
        "uninst.exe",
        "uninstall.exe",
        "apprun",
        "pyvenv.cfg",
        "conda-meta",
    ]) || has(&["bin"]) && has(&["include", "lib", "lib64", "libexec", "sbin", "share"])
}

/// Weaker signs of the same, and of games, servers and the source of programs. In Downloads these
/// may lie about.
#[rustfmt::skip]
fn has_parts(names: &Names) -> bool {
    const NAMES: &[&str] = &[
        "androidmanifest.xml", "build.gradle", "build.gradle.kts", "copying", "eboot.bin",
        "extension.js", "level.dat", "licence", "licence.txt", "license", "license.md",
        "license.txt", "manifest.json", "param.sfo", "pkg-info", "pom.xml", "ps3_disc.sfb",
        "ps3_game", "server.properties", "setup.cfg", "setup.py",
    ];
    const ENDS: &[&str] = &[
        "adm", "adml", "admx", "csproj", "dll", "jar", "nupkg", "nuspec", "uproject", "vcxproj",
        "xpr",
    ];
    const BESIDE: &[&str] = &["bin", "cfg", "config", "dat", "ini", "manifest", "pak", "pdb"];
    let is = |list: &[&str], n: &[u8]| list.iter().any(|l| l.as_bytes() == n);
    // A program with folders of its own. Installers mostly lie side by side.
    let mut beside = names.iter().any(|n| n.1.is_dir() && !is_hidden(&n.0));
    let mut runs = false;
    for (name, _) in names {
        let name = name.as_bytes().to_ascii_lowercase();
        let end = parts(&name).1;
        if is(NAMES, &name) || is(ENDS, &end) || is_shared(&name) {
            return true;
        }
        runs |= end == b"exe";
        beside |= is(BESIDE, &end) && name != b"desktop.ini";
    }
    runs && beside
}

/// Folders where people collect files of all kinds.
fn collects(folder: &Path, home: Option<&Path>) -> bool {
    let Some(name) = folder.file_name() else {
        return true;
    };
    let usual = |n: &str| name.as_bytes().eq_ignore_ascii_case(n.as_bytes());
    home.is_some_and(|h| folder == h || folder.parent() == Some(h))
        || usual("downloads")
        || usual("desktop")
        || crate::cats::Takes::of(name).is_some()
}

pub(crate) type Names = Vec<(OsString, FileType)>;

/// The folder of a person on a drive of Windows. Like the home folder, programs leave things in it
/// that look like a project or a program.
pub(crate) fn is_person(names: &Names) -> bool {
    let has = |l: &str| {
        names
            .iter()
            .any(|n| n.0.as_bytes().eq_ignore_ascii_case(l.as_bytes()))
    };
    has("ntuser.dat") && has("appdata")
}

/// What a folder belongs to, by the names in it. Capitals don't matter.
#[rustfmt::skip]
pub(crate) fn owner_of(names: &Names) -> Option<Why> {
    const PROJECT: &[&str] = &[
        ".git", "cargo.toml", "package.json", "pyproject.toml", "go.mod", "cmakelists.txt",
        "makefile", ".idea", ".vscode", "project.godot", "projectsettings", "settings.gradle",
        "settings.gradle.kts",
    ];
    const PROJECT_ENDS: &[&str] = &[".sln", ".xcodeproj", ".xcworkspace", ".uproject"];
    // Editors of video and sound find what they use by its place too.
    const EDITING: &[&str] = &[
        ".aep", ".aepx", ".als", ".ardour", ".aup", ".cpr", ".flp", ".kdenlive", ".mlt", ".osp",
        ".prproj", ".rpp", ".sesx", ".veg",
    ];
    const LIBRARY: &[&str] = &["metadata.db", "digikam4.db", "libraryfolder.vdf"];
    let mut all: Vec<_> = names.iter().map(|n| n.0.as_bytes().to_ascii_lowercase()).collect();
    if is_person(names) {
        // Settings of an editor.
        all.retain(|n| n != b".vscode" && n != b".idea");
    }
    let has = |list: &[&str], ends: &[&str]| {
        all.iter().any(|n| {
            list.iter().any(|l| l.as_bytes() == n) || ends.iter().any(|e| n.ends_with(e.as_bytes()))
        })
    };
    // A scene of Blender finds its pictures by their place. Without them it is an ordinary file.
    let scene = has(&[], &[".blend"]) && has(&["textures", "assets", "materials"], &[]);
    if scene || has(PROJECT, PROJECT_ENDS) || has(&[], EDITING) {
        return Some(Why::Project);
    }
    has(LIBRARY, &[".vbox", ".vmx", ".lrcat"]).then_some(Why::Library)
}

/// Files on the drive mounted at `drive` that programs of this user have open. Can miss some.
pub fn in_use(drive: &Path) -> HashSet<PathBuf> {
    let own = std::process::id().to_string();
    let all = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten();
    let is_process = |n: &OsStr| n != &*own && is_number(n.as_bytes());
    all(Path::new("/proc"))
        .filter(|p| is_process(&p.file_name()))
        .flat_map(|p| all(&p.path().join("fd")).collect::<Vec<_>>())
        // Not opened or followed: that could wait for a network drive that is gone.
        .filter_map(|fd| std::fs::read_link(fd.path()).ok())
        .filter_map(|p| Some(p.strip_prefix(drive).ok()?.to_owned()))
        .collect()
}

/// `a.b.TXT` to `a.b` and `txt`.
pub(crate) fn parts(name: &[u8]) -> (&[u8], Vec<u8>) {
    match name.iter().rposition(|b| *b == b'.').filter(|d| *d > 0) {
        Some(d) => (&name[..d], name[d + 1..].to_ascii_lowercase()),
        None => (name, vec![]),
    }
}

pub(crate) fn is_number(t: &[u8]) -> bool {
    !t.is_empty() && t.iter().all(u8::is_ascii_digit)
}

/// The same for all parts of one archive. Nothing for other files.
fn archive(name: &[u8]) -> Option<Vec<u8>> {
    let (stem, end) = parts(name);
    let key = |kind: &[u8], stem: &[u8]| Some([kind, &stem.to_ascii_lowercase()].concat());
    match &end[..] {
        b"rar" => match parts(stem) {
            (first, part) if part.strip_prefix(b"part").is_some_and(is_number) => {
                key(b"rar/", first)
            }
            _ => key(b"rar/", stem),
        },
        b"zip" => key(b"zip/", stem),
        [b'r', n @ ..] if n.len() == 2 && is_number(n) => key(b"rar/", stem),
        [b'z', n @ ..] if n.len() == 2 && is_number(n) => key(b"zip/", stem),
        n if n.len() == 3 && is_number(n) => key(b"cut/", stem),
        _ => None,
    }
}

/// For each name in one folder a key that is the same for files that belong together.
fn keys(names: &[&[u8]]) -> Vec<Vec<u8>> {
    let there: HashSet<Vec<u8>> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let kind = |n: &[u8]| listing::kind(n, false).0;
    let stem = |n: &[u8]| parts(n).0.to_ascii_lowercase();
    let films = names.iter().filter(|n| kind(n) == "Video");
    let films: HashSet<_> = films.map(|n| stem(n)).collect();
    // Subtitles: `film.srt` or `film.en.srt`.
    let film_of = |n: &[u8]| {
        let mut s = stem(n);
        while !films.contains(&s) {
            let dot = s.iter().rposition(|b| *b == b'.')?;
            s = s[..dot].to_vec();
        }
        Some(s)
    };
    // Notes of a photo program: `a.xmp` or `a.jpg.xmp`.
    let photo_of = |n: &[u8]| match stem(n) {
        s if there.contains(&s) => stem(&s),
        s => s,
    };
    let (mut with_text, mut with_notes) = (HashSet::new(), HashSet::new());
    let mut lead = vec![];
    for n in names {
        let (s, all) = match &parts(n).1[..] {
            b"srt" | b"sub" | b"idx" | b"ass" | b"ssa" | b"vtt" => (film_of(n), &mut with_text),
            b"xmp" | b"aae" | b"thm" => (Some(photo_of(n)), &mut with_notes),
            _ => (None, &mut with_notes),
        };
        all.extend(s.clone());
        lead.push(s);
    }
    let all = names.iter().zip(lead).map(|(n, lead)| {
        let (s, k) = (stem(n), kind(n));
        let film = k == "Video" && with_text.contains(&s);
        let photo = matches!(k, "Video" | "Image") && with_notes.contains(&s);
        if let Some(s) = lead.or((film || photo).then_some(s)) {
            return [b"media/", &s[..]].concat();
        }
        // No key above begins with a slash, and no name holds one.
        archive(n).unwrap_or_else(|| [b"/", *n].concat())
    });
    all.collect()
}

impl Drive {
    pub(crate) fn names(&self, dir: &Path) -> io::Result<Names> {
        let mut all = vec![];
        for e in fs::Dir::new(self.dir(dir)?)? {
            let e = e?;
            let name = e.file_name().to_bytes();
            if name != b"." && name != b".." {
                all.push((OsString::from_vec(name.to_vec()), e.file_type()));
            }
        }
        all.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(all)
    }

    /// Why nothing goes into or out of this folder, by its name and place.
    pub(crate) fn named(&self, folder: &Path) -> Option<Why> {
        let name = folder.file_name()?;
        if is_library(name) {
            return Some(Why::Library);
        }
        if let Some(above) = folder.parent().filter(|p| !p.as_os_str().is_empty()) {
            let is = |n: &OsStr, l: &str| n.as_bytes().eq_ignore_ascii_case(l.as_bytes());
            let within = |l: &str| above.file_name().is_some_and(|n| is(n, l));
            // What apps keep on a phone, in a copy of it.
            let app = within("android") && (is(name, "data") || is(name, "obb"));
            // Windows has these for all users, and programs put their examples there.
            let shared = within("users") && (is(name, "public") || is(name, "default"));
            return (app || shared).then_some(Why::Library);
        }
        let top = self.names(Path::new("")).unwrap_or_default();
        let is = |s: &&str| name.as_bytes().eq_ignore_ascii_case(s.as_bytes());
        system_folders(&top).iter().any(is).then_some(Why::System)
    }

    /// The same, and by what is in it.
    pub(crate) fn installed(
        &self,
        folder: &Path,
        names: &Names,
        home: Option<&Path>,
    ) -> Option<Why> {
        // The top of a drive with a system has `bin` and `lib` too. See `system_folders`.
        let top = folder.as_os_str().is_empty() && !system_folders(names).is_empty();
        let own = home == Some(folder) || is_person(names);
        let is = !top && !own && is_program(names)
            || !own && !collects(folder, home) && has_parts(names);
        self.named(folder).or(is.then_some(Why::Library))
    }

    /// The last check before a move, whoever planned it. By names only.
    pub(crate) fn allowed(&self, m: &Move) -> io::Result<()> {
        let no =
            |p: &Path, why: Why| Err(io::Error::other(format!("{} {}", p.display(), why.text())));
        if m.from.file_name().is_some_and(is_part) {
            return no(&m.from, Why::Library);
        }
        for p in m.from.ancestors().skip(1).chain(m.to.ancestors().skip(1)) {
            if let Some(why) = self.named(p) {
                return no(p, why);
            }
        }
        Ok(())
    }

    pub(crate) fn may_change(&self, dir: &Path) -> bool {
        let both = Access::WRITE_OK | Access::EXEC_OK;
        let may = |d| fs::accessat(d, ".", both, AtFlags::EACCESS).is_ok();
        self.dir(dir).is_ok_and(may)
    }

    /// The folder that keeps files in `folder` from being sorted, and why: this one, or one above
    /// it. `home` as in `How`.
    pub fn left_alone<'a>(
        &self,
        folder: &'a Path,
        home: Option<&Path>,
    ) -> io::Result<Option<(&'a Path, &'static str)>> {
        for p in folder.ancestors() {
            if p.file_name().is_some_and(is_hidden) {
                return Ok(Some((p, "is hidden")));
            }
            let names = match self.names(p) {
                Err(e) if p == folder => return Err(e),
                // One above that can't be read says nothing about this one.
                r => r.unwrap_or_default(),
            };
            let own = p != folder && (home == Some(p) || is_person(&names));
            let why = owner_of(&names).filter(|_| !own);
            if let Some(why) = why.or_else(|| self.installed(p, &names, home)) {
                return Ok(Some((p, why.text())));
            }
        }
        Ok(None)
    }

    /// Looks through `folder` for files that may be sorted. Changes nothing. An error means that
    /// nothing in this folder may be, and says why.
    pub fn scan(&self, folder: &Path, how: &How, stop: &AtomicBool) -> io::Result<Scan> {
        if !folder.as_os_str().is_empty() {
            plain(folder)?;
        }
        let refuse = |p: &Path, why: &str| {
            let name = match p.as_os_str().is_empty() {
                true => "This drive".into(),
                false => p.display().to_string(),
            };
            Err(io::Error::other(format!("{name} {why}")))
        };
        if let Some((p, why)) = self.left_alone(folder, how.home)? {
            return refuse(p, why);
        }
        if !self.may_change(folder) {
            return refuse(folder, Why::NoPermission.text());
        }
        let mut found = Scan::default();
        let mut folders = vec![folder.to_owned()];
        while let Some(dir) = folders.pop() {
            if stop.load(Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            match self.scan_one(&dir, dir != folder, how, &mut found) {
                Ok(below) => folders.extend(below.into_iter().rev()),
                Err(why) => found.skipped.push((dir, why)),
            }
        }
        Ok(found)
    }

    /// Gives the folders in it that are to be looked through too, or why all of it stays.
    fn scan_one(
        &self,
        dir: &Path,
        below: bool,
        how: &How,
        found: &mut Scan,
    ) -> Result<Vec<PathBuf>, Why> {
        let names = self.names(dir).map_err(|e| match e.kind() {
            io::ErrorKind::PermissionDenied => Why::NoPermission,
            _ => Why::Unreadable,
        })?;
        if below {
            if let Some(why) = owner_of(&names) {
                return Err(why);
            }
            let own = is_person(&names);
            // Parts of programs lie about in Downloads and the like of a person.
            let of_person =
                |p: &Path| how.home == Some(p) || self.names(p).is_ok_and(|n| is_person(&n));
            let usual = || collects(dir, None) && dir.parent().is_some_and(of_person);
            if !own && (is_program(&names) || has_parts(&names) && !usual()) {
                return Err(Why::Library);
            }
            if !self.may_change(dir) {
                return Err(Why::NoPermission);
            }
        }
        let at = self.dir(dir).map_err(|_| Why::Unreadable)?;
        let there: HashSet<&[u8]> = names.iter().map(|n| n.0.as_bytes()).collect();
        let beside = |stem: &[u8], ends: &[&str]| {
            let is = |e: &&str| there.contains(&[stem, e.as_bytes()].concat()[..]);
            ends.iter().any(is)
        };
        let system = dir.as_os_str().is_empty() && !system_folders(&names).is_empty();
        let dll = names.iter().any(|n| parts(n.0.as_bytes()).1 == b"dll");
        let before = found.skipped.len();
        let (mut files, mut folders) = (vec![], vec![]);
        for name in names.iter().map(|n| &n.0).filter(|n| !is_hidden(n)) {
            let path = dir.join(name);
            // Not the kind from the list of names: some drives leave it out.
            let Ok(st) = fs::statat(&at, name, AtFlags::SYMLINK_NOFOLLOW) else {
                found.skipped.push((path, Why::Unreadable));
                continue;
            };
            match FileType::from_raw_mode(st.st_mode) {
                FileType::RegularFile => {}
                FileType::Directory if how.inside => {
                    match self.named(&path) {
                        Some(why) => found.skipped.push((path, why)),
                        // Another drive mounted here ends as "could not be read".
                        None => folders.push(path),
                    }
                    continue;
                }
                _ => continue,
            }
            let b = name.as_bytes();
            let (stem, end) = parts(b);
            let page = matches!(&end[..], b"html" | b"htm" | b"xhtml");
            let part = matches!(&end[..], b"part" | b"crdownload" | b"download" | b"tmp");
            // Drives for Windows show every file as one that can be run.
            let runs = !self.windows && st.st_mode & 0o111 != 0;
            let runs = runs && matches!(&end[..], b"" | b"appimage");
            if runs && below && end.is_empty() {
                // All of this folder is a program, and what was found in it goes with it.
                found.skipped.truncate(before);
                return Err(Why::Library);
            }
            let why = if system {
                Some(Why::System)
            } else if runs || is_part(name) || dll && end == b"exe" {
                Some(Why::Library)
            } else if st.st_uid != getuid().as_raw() {
                Some(Why::OtherOwner)
            } else if part || beside(b, &[".part", ".crdownload"]) {
                // Firefox puts an empty file beside the one it is loading.
                Some(Why::Unfinished)
            } else if page && beside(stem, &["_files", ".files"]) {
                Some(Why::HasFolder)
            } else if (how.now - st.st_mtime).abs() < SETTLED {
                Some(Why::JustChanged)
            } else {
                how.in_use.contains(&path).then_some(Why::InUse)
            };
            let item = Item {
                path,
                size: st.st_size as u64,
                mtime: st.st_mtime,
            };
            files.push((b, item, why));
        }

        let own: Vec<_> = files.iter().map(|f| f.0).collect();
        let mut groups: Vec<Vec<(Item, Option<Why>)>> = vec![];
        let mut known = HashMap::new();
        for (key, (_, item, why)) in keys(&own).into_iter().zip(files) {
            let n = *known.entry(key).or_insert(groups.len());
            if n == groups.len() {
                groups.push(vec![]);
            }
            groups[n].push((item, why));
        }
        for group in groups {
            if group.iter().all(|f| f.1.is_none()) {
                found.groups.push(group.into_iter().map(|f| f.0).collect());
            } else {
                let of = |(i, why): (Item, Option<Why>)| (i.path, why.unwrap_or(Why::Together));
                found.skipped.extend(group.into_iter().map(of));
            }
        }
        Ok(folders)
    }
}
