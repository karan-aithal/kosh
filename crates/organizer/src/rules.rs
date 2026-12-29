//! Where each file belongs: first by the user's own rules (`own.rs`), then by the built-in ones: where a file belongs by its kind, its name, and what a picture or a piece
//! of music says about itself. The kind comes from the contents too. This program only compares
//! the first bytes; everything more is read by the worker in its sandbox.
use crate::{
    cats::clean,
    scan::{is_number, parts},
    split, Category, Drive, Item, Own, Takes,
};
use rustix::fs::{self, Mode, OFlags};
use std::{
    fs::File,
    io,
    os::unix::{ffi::OsStrExt, fs::FileExt, fs::MetadataExt},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Mutex, PoisonError,
    },
};
use worker::{Facts, Trouble};

/// A category, and folders below it that are cleaned names and never a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub category: usize,
    below: Vec<String>,
}

impl From<usize> for Place {
    fn from(category: usize) -> Place {
        let below = vec![];
        Place { category, below }
    }
}

impl Place {
    pub fn below(&self) -> &[String] {
        &self.below
    }

    /// In a folder with this name, if anything is left of it.
    fn with(mut self, name: &str) -> Place {
        self.below.extend(clean(name));
        self
    }
}

/// Which rule decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A rule of the user, in a few words.
    Own(String),
    /// With the year.
    Taken(u16),
    Camera,
    NamedScreenshot,
    ScreenSize,
    Tags,
    /// The language model chose it, by the text of the file. The app asks it, not this program.
    Contents,
    /// The same from LM Studio or llama.cpp, programs of their own. The user turned that on.
    Local,
    /// For documents this is only a last resort: whatever looks into them has to be asked before.
    Kind(Takes),
}

impl Reason {
    /// A language model said so. How often that is right isn't known, so the user has to say yes.
    pub fn is_guess(&self) -> bool {
        matches!(self, Reason::Contents | Reason::Local)
    }

    /// It is only suggested, and the user has to tick it. Archives too: of 26 that the owner
    /// labelled 5 belonged with archives, and most of the others with what is packed in them.
    pub fn asks_first(&self) -> bool {
        self.is_guess() || *self == Reason::Kind(Takes::Archives)
    }

    /// Stands beside the name of the file.
    pub fn text(&self) -> String {
        match self {
            Reason::Own(rule) => format!("Your rule: {rule}"),
            Reason::Taken(year) => format!("Taken with a camera in {year}"),
            Reason::Camera => "Taken with a camera".into(),
            Reason::NamedScreenshot => "Named like a screenshot".into(),
            Reason::ScreenSize => "As large as a screen, and not from a camera".into(),
            Reason::Contents => "Judged by its text (experimental)".into(),
            Reason::Local => "Local model (experimental)".into(),
            Reason::Tags => "Artist and album in the file".into(),
            Reason::Kind(t) => format!("Is {}", noun(*t)),
        }
    }
}

/// Why there is no suggestion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// What the name says, and what is inside if that is known.
    Disagrees(&'static str, Option<&'static str>),
    Empty,
    /// No category is for this.
    NoCategory(Takes),
    NoRule,
    /// It is in a folder of its category.
    InPlace,
    Changed,
    Unread(String),
}

impl Note {
    /// Follows the name of the file.
    pub fn text(&self) -> String {
        match self {
            Note::Disagrees(name, Some(inside)) => {
                format!("is named like {name}, but it is {inside}")
            }
            Note::Disagrees(name, None) => format!("is named like {name}, but it isn't one"),
            Note::Empty => "is empty".into(),
            Note::NoCategory(t) => format!("is {}, and no folder is for that", noun(*t)),
            Note::NoRule => "matches no rule".into(),
            Note::InPlace => "is in its folder already".into(),
            Note::Changed => "changed since then".into(),
            Note::Unread(why) => why.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    To(Place, Reason),
    NotSure(Note),
}

pub struct Rules<'a> {
    pub cats: &'a [Category],
    /// Asked first. The first one that fits decides.
    pub own: &'a Own,
    /// The program that reads pictures and music, see `worker::beside`.
    pub worker: &'a Path,
    /// Seconds since 1970.
    pub now: i64,
    /// Counts the groups that are done.
    pub seen: &'a AtomicUsize,
}

fn noun(t: Takes) -> &'static str {
    match t {
        Takes::Documents => "a document",
        Takes::Pictures => "a picture",
        Takes::Videos => "a video",
        Takes::Music | Takes::Albums => "music or a recording",
        Takes::Archives => "an archive",
        Takes::Installers => "an installer",
        Takes::Fonts => "a font",
        Takes::Models => "a 3D model",
        Takes::Books => "an e-book",
    }
}

/// What a name promises.
#[derive(Clone, Copy, PartialEq)]
struct Named {
    takes: Takes,
    /// Files of this kind can always be told by their first bytes.
    sure: bool,
    /// They can begin like a file of another kind, so that says nothing.
    any: bool,
}

#[rustfmt::skip]
fn by_name(name: &[u8]) -> Option<Named> {
    const SURE: &str = "jpg jpeg png gif webp tif tiff heic heif avif psd mp4 m4v mkv webm avi \
        flv flac ogg oga opus wav m4a zip gz tgz bz2 xz zst 7z rar deb exe msi appimage pdf docx \
        xlsx pptx odt ods odp epub ttf otf woff woff2";
    let (stem, end) = parts(name);
    let end = std::str::from_utf8(&end).ok()?;
    let takes = match end {
        "deb" | "appimage" | "exe" | "msi" | "dmg" | "iso" => Takes::Installers,
        "stl" | "obj" | "3mf" | "ply" | "step" | "stp" | "blend" | "fbx" | "glb" | "gltf" => {
            Takes::Models
        }
        "epub" | "mobi" | "azw" | "azw3" | "fb2" | "djvu" | "cbz" | "cbr" => Takes::Books,
        // Packages for programs, not something to unpack.
        "jar" | "rpm" => return None,
        // `a.7z.001`
        n if n.len() == 3 && is_number(n.as_bytes()) => {
            let whole = by_name(stem).filter(|w| w.takes == Takes::Archives)?;
            return Some(Named { sure: false, ..whole });
        }
        _ => match listing::kind(name, false).0 {
            "Image" => Takes::Pictures,
            "Video" => Takes::Videos,
            "Audio" => Takes::Music,
            "Archive" => Takes::Archives,
            "Font" => Takes::Fonts,
            "Document" | "PDF" | "Presentation" | "Spreadsheet" | "Plain text" => Takes::Documents,
            _ => return None,
        },
    };
    let sure = SURE.split_whitespace().any(|e| e == end);
    Some(Named { takes, sure, any: matches!(end, "dmg" | "iso") })
}

/// What the first bytes say: in words, and which kinds of file look like this.
/// Only what can't begin a text by chance.
#[rustfmt::skip]
fn by_bytes(b: &[u8]) -> Option<(&'static str, &'static [Takes])> {
    use Takes::*;
    let at = |i: usize, what: &[u8]| b.get(i..i + what.len()) == Some(what);
    let begins = |all: &[&[u8]]| all.iter().any(|w| at(0, w));
    let picture: (_, &[Takes]) = ("a picture", &[Pictures]);
    let film: (_, &[Takes]) = ("a video or a recording", &[Videos, Music]);
    let sound: (_, &[Takes]) = ("a recording", &[Music]);
    if begins(&[b"\xff\xd8\xff", b"\x89PNG\r\n\x1a\n", b"GIF87a", b"GIF89a", b"II*\0", b"MM\0*",
        b"8BPS\0\x01"]) || at(0, b"BM") && at(6, &[0; 4]) || at(0, b"RIFF") && at(8, b"WEBP")
    {
        return Some(picture);
    }
    if at(4, b"ftyp") {
        let photo: [&[u8]; 9] = [b"heic", b"heix", b"hevc", b"heim", b"mif1", b"msf1", b"avif",
            b"avis", b"crx "];
        return Some(if photo.iter().any(|p| at(8, p)) { picture } else { film });
    }
    if begins(&[b"\x1a\x45\xdf\xa3", b"OggS\0", b"\x30\x26\xb2\x75\x8e\x66\xcf\x11"]) {
        return Some(film);
    }
    if at(0, b"RIFF") && at(8, b"AVI ") || begins(&[b"FLV\x01", b"\0\0\x01\xba", b"\0\0\x01\xb3"])
        || [&b"moov"[..], b"mdat", b"wide"].iter().any(|w| at(4, w))
    {
        return Some(("a video", &[Videos]));
    }
    if begins(&[b"fLaC\0", b"MThd\0", b"ID3\x02", b"ID3\x03", b"ID3\x04"])
        || at(0, b"RIFF") && at(8, b"WAVE")
    {
        return Some(sound);
    }
    if begins(&[b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"]) {
        // New Office files, e-books and others are archives inside.
        return Some(match at(30, b"mimetypeapplication/epub+zip") {
            true => ("an e-book", &[Books]),
            false => ("an archive", &[Archives, Documents, Books, Models]),
        });
    }
    if begins(&[b"Rar!\x1a\x07", b"7z\xbc\xaf\x27\x1c", b"\x1f\x8b\x08", b"\xfd7zXZ\0",
        b"\x28\xb5\x2f\xfd"]) || at(0, b"BZh") && at(4, b"1AY&SY") || at(257, b"ustar")
    {
        return Some(("an archive", &[Archives, Books, Models]));
    }
    if b[..b.len().min(1024)].windows(5).any(|w| w == b"%PDF-") {
        return Some(("a PDF", &[Documents, Books]));
    }
    if begins(&[b"!<arch>\ndebian", b"\x7fELF"])
        || at(0, b"MZ") && b[..b.len().min(64)].contains(&0)
    {
        return Some(("a program", &[Installers]));
    }
    if at(0, b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        return Some(("an Office file or an installer", &[Documents, Installers]));
    }
    if begins(&[b"\0\x01\0\0\0", b"OTTO\0", b"true\0", b"ttcf\0", b"wOFF", b"wOF2"]) {
        return Some(("a font", &[Fonts]));
    }
    let start = b.trim_ascii_start();
    let start = start[..start.len().min(14)].to_ascii_lowercase();
    // Often saved instead of a file that is gone.
    (start.starts_with(b"<!doctype html") || start.starts_with(b"<html"))
        .then_some(("a web page", &[Documents]))
}

/// As the usual programs name them, in some languages.
fn is_screenshot(name: &str) -> bool {
    let name = name.to_lowercase();
    let starts = [
        "screenshot",
        "screen shot",
        "screen_shot",
        "screen-shot",
        "bildschirmfoto",
        "capture d’écran",
        "capture d'écran",
        "captura de pantalla",
        "captura de tela",
        "captura de ecrã",
        "schermata",
        "schermafbeelding",
        "schermafdruk",
        "zrzut ekranu",
        "снимок экрана",
        "スクリーンショット",
        "屏幕截图",
        "截图",
    ];
    starts.iter().any(|s| name.starts_with(s))
}

/// Of computers and phones, upright or not.
fn is_screen((w, h): (u32, u32)) -> bool {
    #[rustfmt::skip]
    const SCREENS: &[(u32, u32)] = &[
        (1280, 720), (1280, 800), (1280, 1024), (1366, 768), (1440, 900), (1600, 900),
        (1680, 1050), (1920, 1080), (1920, 1200), (2160, 1440), (2256, 1504), (2560, 1080),
        (2560, 1440), (2560, 1600), (2880, 1800), (2880, 1920), (3000, 2000), (3024, 1964),
        (3200, 1800), (3440, 1440), (3456, 2234), (3840, 2160), (3840, 2400), (5120, 1440),
        (5120, 2880), (6016, 3384),
        (1334, 750), (1792, 828), (2160, 1080), (2220, 1080), (2280, 1080), (2340, 1080),
        (2400, 1080), (2412, 1080), (2436, 1125), (2532, 1170), (2556, 1179), (2622, 1206),
        (2688, 1242), (2778, 1284), (2796, 1290), (2868, 1320), (3088, 1440), (3120, 1440),
        (3200, 1440),
    ];
    SCREENS.contains(&(w.max(h), w.min(h)))
}

impl Rules<'_> {
    fn category(&self, takes: Takes) -> Option<usize> {
        self.cats.iter().position(|c| c.takes == Some(takes))
    }

    /// Where each group belongs, in the same order. Only looks. Blocks, for long if there are
    /// many pictures. An error means that it was stopped, or that one of the user's rules can't be
    /// used: without it others would take its files.
    pub fn picks(
        &self,
        drive: &Drive,
        groups: &[Vec<Item>],
        stop: &AtomicBool,
    ) -> io::Result<Vec<Pick>> {
        if let Some((i, why)) = self.own.problems().next() {
            return Err(io::Error::other(format!("Rule {}: {why}", i + 1)));
        }
        let next = AtomicUsize::new(0);
        let all = Mutex::new(vec![None; groups.len()]);
        let lock = || all.lock().unwrap_or_else(PoisonError::into_inner);
        let work = || loop {
            let i = next.fetch_add(1, Relaxed);
            let Some(group) = groups.get(i).filter(|_| !stop.load(Relaxed)) else {
                return;
            };
            let pick = self.pick(drive, group, stop);
            lock()[i] = Some(pick);
            self.seen.fetch_add(1, Relaxed);
        };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        std::thread::scope(|s| (0..threads).for_each(|_| drop(s.spawn(work))));
        // One is missing if it was stopped.
        let done = lock().drain(..).collect::<Option<_>>();
        let done = done.filter(|_| !stop.load(Relaxed));
        done.ok_or(io::ErrorKind::Interrupted.into())
    }

    /// One place for the whole group: that of the file that says most.
    fn pick(&self, drive: &Drive, group: &[Item], stop: &AtomicBool) -> Pick {
        if let Some((category, rule)) = self.own.first(group) {
            let folder = &self.cats[category].folder;
            return match group.iter().all(|i| i.path.starts_with(folder)) {
                true => Pick::NotSure(Note::InPlace),
                false => Pick::To(category.into(), Reason::Own(rule)),
            };
        }
        let part = group.len() > 1;
        let all = group.iter().map(|i| self.one(drive, i, part, stop));
        let mut best = Pick::NotSure(Note::NoRule);
        for p in all {
            let better = match (&p, &best) {
                // Something is odd here: nothing of it moves.
                (Pick::NotSure(Note::Disagrees(..) | Note::Changed | Note::Unread(_)), _) => {
                    return p
                }
                (Pick::To(a, _), Pick::To(b, _)) => a.below.len() > b.below.len(),
                (Pick::To(..), _) => true,
                (Pick::NotSure(_), Pick::NotSure(Note::NoRule)) => true,
                _ => false,
            };
            if better {
                best = p;
            }
        }
        best
    }

    fn one(&self, drive: &Drive, item: &Item, part: bool, stop: &AtomicBool) -> Pick {
        self.look(drive, item, part, stop)
            .unwrap_or_else(Pick::NotSure)
    }

    fn look(
        &self,
        drive: &Drive,
        item: &Item,
        part: bool,
        stop: &AtomicBool,
    ) -> Result<Pick, Note> {
        let name = item.path.file_name().unwrap_or_default();
        let named = by_name(name.as_bytes());
        let bare = parts(name.as_bytes()).1.is_empty();
        if named.is_none() && !bare {
            return Err(Note::NoRule);
        }
        if item.size == 0 {
            return Err(Note::Empty);
        }
        let unread = |e: io::Error| Note::Unread(format!("could not be read: {e}"));
        let file = drive
            .open_same(item)
            .map_err(unread)?
            .ok_or(Note::Changed)?;
        let mut head = [0; 4096];
        let n = file.read_at(&mut head, 0).map_err(unread)?;
        let head = &head[..n];
        let inside = by_bytes(head).filter(|_| !named.is_some_and(|n| n.any));
        let takes = match (named, inside) {
            (Some(n), Some((what, kinds))) if !kinds.contains(&n.takes) => {
                return Err(Note::Disagrees(noun(n.takes), Some(what)));
            }
            // Later parts of an archive begin anywhere.
            (Some(n), None) if n.sure && !(part && n.takes == Takes::Archives) => {
                return Err(Note::Disagrees(noun(n.takes), None));
            }
            (Some(n), _) => n.takes,
            // Without an ending the contents alone decide, if they can.
            (None, Some((_, [one]))) => *one,
            (None, _) => return Err(Note::NoRule),
        };
        let mut found = self.category(takes);
        let albums = takes == Takes::Music && found.is_none();
        if albums {
            found = self.category(Takes::Albums);
        }
        let category = found.ok_or(Note::NoCategory(takes))?;
        // The user has put it there, maybe into a folder with a name of its own.
        let folder = &self.cats[category].folder;
        let dir = item.path.parent().unwrap_or(Path::new(""));
        if dir != folder && dir.starts_with(folder) {
            return Err(Note::InPlace);
        }
        let place = Place::from(category);
        let (place, why) = match takes {
            Takes::Pictures if is_screenshot(&name.to_string_lossy()) => {
                (place.with("Screenshots"), Reason::NamedScreenshot)
            }
            Takes::Pictures if can_tell(head) => {
                let f = self.facts(file, head, stop)?;
                // Before the first ones, or from a camera whose clock is wrong.
                let this = 1970 + self.now / 31_556_952;
                let year = f.year.filter(|y| (1990..=this).contains(&i64::from(*y)));
                match (f.camera, year) {
                    (true, Some(y)) => (place.with(&y.to_string()), Reason::Taken(y)),
                    (true, None) => (place, Reason::Camera),
                    _ if f.size.is_some_and(is_screen) => {
                        (place.with("Screenshots"), Reason::ScreenSize)
                    }
                    _ => (place, Reason::Kind(takes)),
                }
            }
            Takes::Music if albums => {
                let f = self.facts(file, head, stop)?;
                match (clean(&f.artist), clean(&f.album)) {
                    (Some(a), Some(b)) => (place.with(&a).with(&b), Reason::Tags),
                    _ => (place, Reason::Kind(takes)),
                }
            }
            _ => (place, Reason::Kind(takes)),
        };
        if dir == folder && place.below.is_empty() {
            return Err(Note::InPlace);
        }
        Ok(Pick::To(place, why))
    }

    fn facts(&self, file: File, head: &[u8], stop: &AtomicBool) -> Result<Facts, Note> {
        // Photos say it at their begin. The rest can have a large picture before it.
        // ponytail: what comes after 8 MB is missed, such as tags at the end of a long recording.
        let begin = head.starts_with(b"\xff\xd8") || head.starts_with(b"\x89PNG");
        let most = if begin { 1 << 20 } else { 8 << 20 };
        let read = worker::facts(self.worker, file, most, &|| stop.load(Relaxed));
        read.map_err(|e: Trouble| Note::Unread(e.to_string()))
    }
}

/// Pictures of these kinds can come from a camera or be a screenshot.
fn can_tell(head: &[u8]) -> bool {
    let begins: [&[u8]; 4] = [b"\xff\xd8", b"\x89PNG", b"II*\0", b"MM\0*"];
    let inside = head
        .get(4..12)
        .is_some_and(|b| b.starts_with(b"ftyp") || b.ends_with(b"WEBP"));
    begins.iter().any(|b| head.starts_with(b)) || inside
}

impl Drive {
    /// Open for reading only. Nothing if it is not the file any more that was listed.
    pub fn open_same(&self, item: &Item) -> io::Result<Option<File>> {
        let Some(file) = self.open_file(&item.path)? else {
            return Ok(None);
        };
        let m = file.metadata()?;
        let same = (m.len(), m.mtime()) == (item.size, item.mtime);
        Ok(same.then_some(file))
    }

    /// Open for reading only. Nothing if there is no regular file with this name.
    pub fn open_file(&self, path: &Path) -> io::Result<Option<File>> {
        let (parent, name) = split(path)?;
        // Without waiting, should it be a pipe by now.
        let how = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = match fs::openat(self.dir(parent)?, name, how, Mode::empty()) {
            Ok(f) => File::from(f),
            Err(rustix::io::Errno::LOOP | rustix::io::Errno::NOENT) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let is_file = file.metadata()?.is_file();
        Ok(is_file.then_some(file))
    }
}
