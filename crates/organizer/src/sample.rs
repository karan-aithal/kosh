//! Files the owner has sorted by hand, to measure how good suggestions are. Kept in one file of
//! the user, one line for each answer, and never part of the program or its source.
use crate::{Category, Item, Note, Pick, Reason, Takes};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::{self, OpenOptions},
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
};

/// One answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    /// Its UUID.
    pub drive: String,
    pub item: Item,
    /// The folder of a category, or none of them.
    pub belongs: Option<PathBuf>,
}

/// Names can hold anything, so all but plain characters are written as numbers.
fn plain(p: &Path) -> String {
    let mut s = String::new();
    for b in p.as_os_str().as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => {
                s.push(char::from(*b));
            }
            _ => s.push_str(&format!("%{b:02x}")),
        }
    }
    s
}

fn unplain(s: &str) -> Option<PathBuf> {
    let mut out = vec![];
    let mut parts = s.split('%');
    out.extend(parts.next()?.bytes());
    for p in parts {
        out.push(u8::from_str_radix(p.get(..2)?, 16).ok()?);
        out.extend(p.get(2..)?.bytes());
    }
    Some(OsString::from_vec(out).into())
}

impl Label {
    fn line(&self) -> String {
        let Item { path, size, mtime } = &self.item;
        let to = self.belongs.as_deref().map_or("?".into(), plain);
        // The end shows that a line is whole.
        format!("{}\t{size}\t{mtime}\t{}\t{to}\t.", self.drive, plain(path))
    }

    fn parse(line: &str) -> Option<Label> {
        let all: Vec<_> = line.split('\t').collect();
        let [drive, size, mtime, path, to, "."] = all[..] else {
            return None;
        };
        Some(Label {
            drive: drive.into(),
            item: Item {
                path: unplain(path)?,
                size: size.parse().ok()?,
                mtime: mtime.parse().ok()?,
            },
            belongs: match to {
                "?" => None,
                to => Some(unplain(to)?),
            },
        })
    }

    /// A third is only for the final score, and always the same third. Nothing may be tuned on it.
    pub fn held_back(&self) -> bool {
        let path = self.item.path.as_os_str().as_bytes();
        // FNV-1a: the same in every version of the program.
        let hash = path.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
        });
        (hash >> 32).is_multiple_of(3)
    }

    /// Adds it to the file, which only the user can read.
    pub fn keep(&self, file: &Path) -> io::Result<()> {
        let mut o = OpenOptions::new();
        let mut f = o.append(true).create(true).mode(0o600).open(file)?;
        // The line break comes first, so that half a line from before spoils nothing.
        f.write_all(format!("\n{}", self.line()).as_bytes())?;
        f.sync_data()
    }
}

/// The last answer for each file.
pub fn labels(file: &Path) -> io::Result<Vec<Label>> {
    let text = match fs::read_to_string(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        r => r?,
    };
    let mut all: Vec<Label> = vec![];
    let mut at = HashMap::new();
    for l in text.lines().filter_map(Label::parse) {
        match at.get(&(l.drive.clone(), l.item.path.clone())) {
            Some(i) => all[*i] = l,
            None => {
                at.insert((l.drive.clone(), l.item.path.clone()), all.len());
                all.push(l);
            }
        }
    }
    Ok(all)
}

/// The rules know at most that it is a document, so whatever reads it could say more.
pub fn needs_reading(p: &Pick) -> bool {
    match p {
        Pick::To(_, why) => *why == Reason::Kind(Takes::Documents),
        Pick::NotSure(n) => *n == Note::NoRule || *n == Note::NoCategory(Takes::Documents),
    }
}

/// Which groups to ask about, by chance. Every second one is a file that has to be read: among
/// thousands of photos there would be too few of them.
pub fn draw(groups: &[Vec<Item>], picks: &[Pick], known: &HashSet<PathBuf>) -> Vec<usize> {
    let chance = RandomState::new();
    let mut all: Vec<_> = (0..groups.len().min(picks.len())).collect();
    all.retain(|i| {
        let settled = matches!(
            picks[*i],
            Pick::NotSure(Note::InPlace | Note::Empty | Note::Changed | Note::Unread(_))
        );
        // ponytail: files that belong together are left out, the rules treat them as one.
        !settled && groups[*i].len() == 1 && !known.contains(&groups[*i][0].path)
    });
    all.sort_by_key(|i| chance.hash_one(i));
    let (read, other): (Vec<_>, Vec<_>) = all.into_iter().partition(|i| needs_reading(&picks[*i]));
    let (mut a, mut b) = (read.into_iter(), other.into_iter());
    let mut out = vec![];
    loop {
        let two = [a.next(), b.next()];
        if two == [None, None] {
            return out;
        }
        out.extend(two.into_iter().flatten());
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Score {
    pub files: usize,
    pub suggested: usize,
    pub right: usize,
}

impl Score {
    /// `truth` is the number of the category, or none of them.
    pub fn count(&mut self, truth: Option<usize>, pick: &Pick) {
        self.files += 1;
        if let Pick::To(place, _) = pick {
            self.suggested += 1;
            self.right += usize::from(truth == Some(place.category));
        }
    }

    pub fn text(&self) -> String {
        let part = |a: usize, b: usize| match b {
            0 => "none".into(),
            b => format!("{:.0}%", 100.0 * a as f64 / b as f64),
        };
        format!(
            "{} files, {} suggested ({}), {} of these right ({})",
            self.files,
            self.suggested,
            part(self.suggested, self.files),
            self.right,
            part(self.right, self.suggested)
        )
    }
}

/// The number of the category the owner chose, or `Some(None)` for none of them. Nothing if the
/// folder is no category any more.
#[allow(clippy::option_option)]
pub fn truth(l: &Label, cats: &[Category]) -> Option<Option<usize>> {
    match &l.belongs {
        None => Some(None),
        Some(f) => cats.iter().position(|c| c.folder == *f).map(Some),
    }
}
