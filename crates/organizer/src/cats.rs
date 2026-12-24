//! The folders of one drive that files are sorted into, and which names they may have.
use crate::{plain, scan, Drive};
use rustix::fs::{self, AtFlags, FileType};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

/// Letters in the name of a folder.
const MOST_LETTERS: usize = 80;
/// Bytes. Drives stop at 255.
const MOST_BYTES: usize = 240;
/// Folders that are made for one category.
const MOST_NEW: usize = 2;

/// What the built-in rules put into a category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    Documents,
    Pictures,
    Videos,
    Music,
    /// Music in folders by artist and album.
    Albums,
    Archives,
    Installers,
    Fonts,
    Models,
    Books,
}

impl Takes {
    pub const ALL: [Takes; 10] = [
        Takes::Documents,
        Takes::Pictures,
        Takes::Videos,
        Takes::Music,
        Takes::Albums,
        Takes::Archives,
        Takes::Installers,
        Takes::Fonts,
        Takes::Models,
        Takes::Books,
    ];

    /// For the settings. Never changes.
    pub fn id(self) -> &'static str {
        match self {
            Takes::Documents => "documents",
            Takes::Pictures => "pictures",
            Takes::Videos => "videos",
            Takes::Music => "music",
            Takes::Albums => "albums",
            Takes::Archives => "archives",
            Takes::Installers => "installers",
            Takes::Fonts => "fonts",
            Takes::Models => "models",
            Takes::Books => "books",
        }
    }

    pub fn from_id(id: &str) -> Option<Takes> {
        Takes::ALL.into_iter().find(|t| t.id() == id)
    }

    pub fn text(self) -> &'static str {
        match self {
            Takes::Documents => "Documents",
            Takes::Pictures => "Pictures",
            Takes::Videos => "Videos",
            Takes::Music => "Music",
            Takes::Albums => "Music, by artist and album",
            Takes::Archives => "Archives",
            Takes::Installers => "Installers",
            Takes::Fonts => "Fonts",
            Takes::Models => "3D models",
            Takes::Books => "E-books",
        }
    }

    /// What a folder is for, by its name.
    #[rustfmt::skip]
    fn of(folder: &OsStr) -> Option<Takes> {
        let name = folder.to_str()?.to_lowercase();
        Some(match &name[..] {
            "documents" | "docs" | "my documents" => Takes::Documents,
            "pictures" | "photos" | "images" | "my pictures" => Takes::Pictures,
            "videos" | "movies" | "films" | "my videos" => Takes::Videos,
            "music" | "songs" | "my music" => Takes::Music,
            "archives" | "zips" => Takes::Archives,
            "installers" | "software" | "setups" => Takes::Installers,
            "fonts" => Takes::Fonts,
            "3d models" | "3d" | "models" | "stl" => Takes::Models,
            "books" | "e-books" | "ebooks" => Takes::Books,
            _ => return None,
        })
    }

    /// Both kinds of music are one.
    fn same(self, other: Takes) -> bool {
        let one = |t| if t == Takes::Albums { Takes::Music } else { t };
        one(self) == one(other)
    }
}

/// A destination the user allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    /// Relative to the drive root.
    pub folder: PathBuf,
    /// A line by the user about what belongs in it.
    pub about: String,
    pub takes: Option<Takes>,
}

impl Category {
    pub fn new(folder: impl Into<PathBuf>) -> Category {
        let folder = folder.into();
        Category {
            about: String::new(),
            takes: folder.file_name().and_then(Takes::of),
            folder,
        }
    }
}

/// Of the usual six those that nothing in `have` is for. They may not exist yet.
/// `base`: see `Found::base`.
pub fn starters(base: &Path, have: &[Category]) -> Vec<Category> {
    let usual = "Documents Pictures Videos Music Archives Installers".split(' ');
    let all = usual.map(|n| Category::new(base.join(n)));
    let covered = |c: &Category| {
        let same = |h: &Category| h.takes.zip(c.takes).is_some_and(|(a, b)| a.same(b));
        have.iter().any(|h| h.folder == c.folder || same(h))
    };
    all.filter(|c| !covered(c)).collect()
}

/// Turns the direction of the text round, or can't be seen at all.
/// Characters that change how text looks without being seen.
pub fn hides(c: char) -> bool {
    matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// Names that stand for devices in Windows, also with an ending.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_uppercase();
    let numbered = |rest: &str| {
        matches!(rest, "¹" | "²" | "³") || {
            rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit()
        }
    };
    matches!(
        &stem[..],
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"]
        .iter()
        .any(|d| stem.strip_prefix(d).is_some_and(numbered))
}

/// Why a folder can't have this name. Follows the name. `windows`: the drive is for Windows too.
fn wrong(name: &str, windows: bool) -> Option<&'static str> {
    Some(match name {
        "" => "needs a name for each folder",
        n if n.starts_with('.') => "would be hidden, because it begins with a dot",
        n if n.trim() != n => "has a space at its begin or end",
        n if n.contains('/') => "has a slash in it",
        n if n.chars().any(|c| c.is_control() || hides(c)) => "has a character that can't be seen",
        n if n.chars().count() > MOST_LETTERS || n.len() > MOST_BYTES => "is too long",
        n if windows && n.ends_with('.') => "ends with a dot, which Windows can't open",
        n if windows && n.contains(['<', '>', ':', '"', '\\', '|', '?', '*']) => {
            "has a character that Windows does not allow: < > : \" \\ | ? *"
        }
        n if windows && is_device(n) => "is a name that Windows keeps for itself",
        _ => return None,
    })
}

/// Makes text by a stranger, such as the name of an album, one folder name that fits every drive.
/// Nothing if nothing is left.
pub(crate) fn clean(text: &str) -> Option<String> {
    let fit = |c: char| match c {
        '/' | '\\' => '-',
        '<' | '>' | ':' | '"' | '|' | '?' | '*' => ' ',
        c if c.is_control() => ' ',
        c => c,
    };
    let text: String = text.chars().filter(|c| !hides(*c)).map(fit).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut text = text.trim_start_matches(['.', ' ']).to_owned();
    if is_device(&text) {
        text.insert(0, '_');
    }
    let mut end = text
        .char_indices()
        .nth(MOST_LETTERS)
        .map_or(text.len(), |c| c.0);
    end = text.floor_char_boundary(end.min(MOST_BYTES));
    let text = text[..end].trim_end_matches(['.', ' ']);
    (!text.is_empty()).then(|| text.to_owned())
}

impl Drive {
    /// Of the folders in `offered` those with files in them, or in a folder just below.
    pub fn categories(&self, offered: &[PathBuf]) -> Vec<Category> {
        let kinds = |dir: &Path| {
            let names = self.names(dir).unwrap_or_default();
            let names = names.into_iter().filter(|n| !scan::is_hidden(&n.0));
            // Some drives leave the kind out of the list of names.
            let all = names.map(|(n, kind)| match kind {
                FileType::Unknown => (n.clone(), self.kind_of(dir, &n)),
                kind => (n, kind),
            });
            all.collect::<Vec<_>>()
        };
        let has_file = |all: &[(OsString, FileType)]| all.iter().any(|n| n.1.is_file());
        let holds = |dir: &PathBuf| {
            let all = kinds(dir);
            let mut below = all.iter().filter(|n| n.1.is_dir());
            has_file(&all) || below.any(|n| has_file(&kinds(&dir.join(&n.0))))
        };
        let real = offered.iter().filter(|p| !p.as_os_str().is_empty());
        real.filter(|p| holds(p)).map(Category::new).collect()
    }

    fn kind_of(&self, dir: &Path, name: &OsStr) -> FileType {
        let st = self
            .dir(dir)
            .and_then(|d| Ok(fs::statat(d, name, AtFlags::SYMLINK_NOFOLLOW)?));
        st.map_or(FileType::Unknown, |s| FileType::from_raw_mode(s.st_mode))
    }

    /// The name in this folder that is the same but for capital letters, which Windows takes for
    /// the same folder. The very same comes first.
    pub(crate) fn spelled(&self, dir: &Path, name: &OsStr) -> Option<OsString> {
        let names = self.names(dir).ok()?;
        if names.iter().any(|n| n.0 == name) {
            return Some(name.into());
        }
        let low = name.to_str()?.to_lowercase();
        let same = |n: &OsStr| n.to_str().is_some_and(|n| n.to_lowercase() == low);
        names.into_iter().map(|n| n.0).find(|n| same(n))
    }

    /// The folder for a category that somebody typed as `Documents/Invoices`, or what is wrong
    /// with it. Changes nothing. `base`: see `Found::base`.
    pub fn category_folder(&self, base: &Path, typed: &str) -> Result<PathBuf, String> {
        let mut at = base.to_owned();
        let mut new = 0;
        for name in typed.trim().split('/') {
            if let Some(why) = wrong(name, self.windows) {
                return Err(match name {
                    "" => why.into(),
                    n => format!("“{}” {why}", n.escape_debug()),
                });
            }
            let there = self.spelled(&at, OsStr::new(name)).filter(|_| new == 0);
            new += usize::from(there.is_none());
            at.push(there.unwrap_or_else(|| name.into()));
            if new == 0 {
                self.may_hold(&at).map_err(|e| format!("“{name}” {e}"))?;
            } else if scan::is_library(OsStr::new(name)) {
                return Err(format!(
                    "“{name}” is a name that programs use for their files"
                ));
            }
        }
        if new > MOST_NEW {
            return Err("makes more than two new folders inside each other".into());
        }
        // The last one that is there has to let new ones in.
        let last = at.ancestors().nth(new).unwrap_or(Path::new(""));
        match self.may_change(last) {
            true => Ok(at),
            false => Err("is in a folder that can't be changed by you".into()),
        }
    }

    /// Whether files may be sorted into this folder that is there.
    fn may_hold(&self, folder: &Path) -> Result<(), &'static str> {
        plain(folder).map_err(|_| "is no folder on this drive")?;
        if folder.file_name().is_some_and(scan::is_library) {
            return Err(scan::Why::Library.text());
        }
        // Not for a file, a link, or another drive.
        let names = self
            .names(folder)
            .map_err(|_| "is no folder on this drive")?;
        match scan::owner_of(&names) {
            Some(why) => Err(why.text()),
            None => Ok(()),
        }
    }
}

#[test]
fn names_by_strangers() {
    let long = "ä".repeat(300);
    for (from, want) in [
        ("Blue Train", Some("Blue Train")),
        ("AC/DC", Some("AC-DC")),
        ("../../etc/passwd", Some("-..-etc-passwd")),
        ("..", None),
        (" . . ", None),
        ("...And Justice", Some("And Justice")),
        ("R.E.M.", Some("R.E.M")),
        ("What?\n Why: \"<b>\"", Some("What Why b")),
        ("a\0b\u{202e}c\u{200b}d", Some("a bcd")),
        ("nul", Some("_nul")),
        ("Con. Air", Some("_Con. Air")),
        ("com1 .x", Some("_com1 .x")),
        ("Conan", Some("Conan")),
        ("", None),
        (&long, Some(&long[..160])),
        ("سلام \u{200c}می", Some("سلام \u{200c}می")),
    ] {
        let got = clean(from);
        assert_eq!(got.as_deref(), want, "{from:?}");
        if let Some(n) = got {
            assert_eq!(wrong(&n, true), None, "{n:?}");
            assert_eq!(
                clean(&n).as_ref(),
                Some(&n),
                "cleaning again changes nothing"
            );
        }
    }
    let four = "𝄞".repeat(80);
    assert!(clean(&four).unwrap().len() <= MOST_BYTES);
}

#[test]
fn names_by_the_user() {
    for bad in [
        "",
        ".x",
        " a",
        "a ",
        "a\nb",
        "a\u{202e}b",
        &"a".repeat(81),
        "..",
    ] {
        assert!(wrong(bad, false).is_some(), "{bad:?}");
        assert!(wrong(bad, true).is_some(), "{bad:?}");
    }
    for windows in ["a.", "a:b", "a?", "a\\b", "CON", "lpt1.txt", "COM²"] {
        assert_eq!(wrong(windows, false), None, "{windows:?}");
        assert!(wrong(windows, true).is_some(), "{windows:?}");
    }
    for good in [
        "Rechnungen 2024",
        "請求書",
        "Tom & Jerry's",
        "Console",
        "a.b",
    ] {
        assert_eq!(wrong(good, true), None, "{good:?}");
    }
}

#[test]
fn ids_stay() {
    for t in Takes::ALL {
        assert_eq!(Takes::from_id(t.id()), Some(t));
    }
    assert_eq!(Takes::from_id("x"), None);
}
