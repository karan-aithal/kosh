//! "Go to file": the names that fit a few typed letters, best first.
use listing::Listing;
use std::{
    cmp::Reverse,
    ops::Range,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

pub struct Pick {
    /// Below the searched folder.
    pub path: Vec<u8>,
    pub is_dir: bool,
    /// The path as text to show.
    pub text: String,
    /// The bytes of `text` that were typed.
    pub marks: Vec<Range<usize>>,
}

/// How a word fits, best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Fit {
    /// The whole name, with or without its ending.
    Exact,
    Prefix,
    /// The start of a word in the name.
    Word,
    /// The first letters of words: "mr" for "my report".
    Initials,
    Inside,
    /// Not in the name, but in one of the folders it is in.
    Folder,
    Scattered,
}

/// Smaller is better: the worst word, all words, letters between scattered ones, then short
/// names before long ones, and places near the top before deep ones.
type Rank = (Fit, usize, usize, usize, usize);

struct Letter {
    /// Lower case, without accent.
    c: char,
    /// Begins a word.
    first: bool,
    /// Where it is in the shown text.
    at: usize,
}

/// `None` for an accent that stands alone.
fn plain(c: char) -> Option<char> {
    if c.is_ascii() {
        return Some(c.to_ascii_lowercase());
    }
    let bare = std::iter::once(c).nfd().filter(|c| !is_combining_mark(*c));
    bare.nfc().next()?.to_lowercase().next()
}

fn shown(path: &[u8]) -> String {
    let text = String::from_utf8_lossy(path);
    match text.is_ascii() {
        true => text.into_owned(),
        false => text.nfc().collect(),
    }
}

fn letters(text: &str, from: usize) -> Vec<Letter> {
    let mut before = ' ';
    let all = text.char_indices().filter_map(|(i, c)| {
        // "myReport" and "scan12" are two words each.
        let first = c.is_alphanumeric()
            && (!before.is_alphanumeric()
                || c.is_uppercase() && !before.is_uppercase()
                || c.is_numeric() != before.is_numeric());
        before = c;
        Some(Letter {
            c: plain(c)?,
            first,
            at: from + i,
        })
    });
    all.collect()
}

fn starts(l: &[Letter], word: &[char]) -> bool {
    l.len() >= word.len() && l.iter().zip(word).all(|(l, w)| l.c == *w)
}

/// The places of the word's letters in order, as close together as the first possible end allows.
fn scattered(l: &[Letter], word: &[char], ok: impl Fn(&Letter) -> bool) -> Option<Vec<usize>> {
    let mut end = 0;
    for w in word {
        end += l[end..].iter().position(|l| l.c == *w && ok(l))? + 1;
    }
    let mut found = vec![];
    for w in word.iter().rev() {
        end = l[..end].iter().rposition(|l| l.c == *w && ok(l))?;
        found.push(end);
    }
    found.reverse();
    Some(found)
}

/// How a word fits a name, and which letters.
fn fit(name: &[Letter], word: &[char]) -> Option<(Fit, Vec<usize>)> {
    let mut best = None;
    for i in 0..name.len() {
        if !starts(&name[i..], word) {
            continue;
        }
        let end = i + word.len();
        let ending = name.iter().rposition(|l| l.c == '.');
        let fit = match i {
            0 if end == name.len() || Some(end) == ending => Fit::Exact,
            0 => Fit::Prefix,
            _ if name[i].first => Fit::Word,
            _ => Fit::Inside,
        };
        if best.as_ref().is_none_or(|(b, _)| fit < *b) {
            best = Some((fit, (i..end).collect()));
        }
    }
    if best.as_ref().is_some_and(|(b, _)| *b < Fit::Initials) {
        return best;
    }
    let initials = scattered(name, word, |l| l.first).map(|at| (Fit::Initials, at));
    initials
        .or(best)
        .or_else(|| scattered(name, word, |_| true).map(|at| (Fit::Scattered, at)))
}

struct Asked {
    /// Each has to be in the name or in the folders.
    words: Vec<Vec<char>>,
    /// Each has to be in the folders: what stood before a slash.
    folders: Vec<Vec<char>>,
    /// All that was typed, if it has spaces: a name may have the same ones.
    whole: Option<Vec<char>>,
}

impl Asked {
    fn new(typed: &str) -> Asked {
        let even = |t: &str| t.nfc().filter_map(plain).collect::<Vec<char>>();
        let (mut words, mut folders) = (vec![], vec![]);
        for word in typed.split_whitespace() {
            let mut parts: Vec<&str> = word.split('/').collect();
            words.extend(parts.pop().map(even));
            folders.extend(parts.into_iter().map(even));
        }
        words.retain(|w| !w.is_empty());
        folders.retain(|w| !w.is_empty());
        let whole = (words.len() > 1 && folders.is_empty()).then(|| even(typed.trim()));
        Asked {
            words,
            folders,
            whole,
        }
    }

    /// The rank of a path, and the places of the typed letters in its text.
    fn rank(&self, text: &str) -> Option<(Rank, Vec<usize>)> {
        let cut = text.rfind('/').map_or(0, |i| i + 1);
        let name = letters(&text[cut..], cut);
        let end = |fit: Fit, sum, gaps| (fit, sum, gaps, name.len(), text.matches('/').count());
        if let Some((fit, at)) = self.whole.as_ref().and_then(|w| fit(&name, w)) {
            if fit < Fit::Initials {
                let marks = at.iter().map(|i| name[*i].at).collect();
                return Some((end(fit, fit as usize, 0), marks));
            }
        }
        let (mut worst, mut sum, mut gaps, mut marks) = (Fit::Exact, 0, 0, vec![]);
        // Most names have no use for it.
        let mut above = None;
        let mut in_folder = |word: &[char]| {
            let above = above.get_or_insert_with(|| letters(&text[..cut], 0));
            let i = (0..above.len()).rfind(|i| starts(&above[*i..], word))?;
            Some(above[i..i + word.len()].iter().map(|l| l.at).collect())
        };
        for word in &self.folders {
            marks.append(&mut in_folder(word)?);
        }
        for word in &self.words {
            let mut found = fit(&name, word);
            if found.as_ref().is_none_or(|(f, _)| *f > Fit::Folder) {
                if let Some(mut at) = in_folder(word) {
                    marks.append(&mut at);
                    found = Some((Fit::Folder, vec![]));
                }
            }
            let (fit, at) = found?;
            worst = worst.max(fit);
            sum += fit as usize;
            if let (Fit::Scattered, Some(a), Some(b)) = (fit, at.first(), at.last()) {
                gaps += b + 1 - a - at.len();
            }
            marks.extend(at.iter().map(|i| name[*i].at));
        }
        Some((end(worst, sum, gaps), marks))
    }
}

/// Neighbouring letters as one range.
fn ranges(text: &str, mut at: Vec<usize>) -> Vec<Range<usize>> {
    at.sort_unstable();
    at.dedup();
    let mut out: Vec<Range<usize>> = vec![];
    for i in at {
        let end = i + text[i..].chars().next().map_or(0, char::len_utf8);
        match out.last_mut() {
            Some(r) if r.end == i => r.end = end,
            _ => out.push(i..end),
        }
    }
    out
}

/// The best `most` of the names that fit, and how many fit. `None` if cancelled.
pub fn best(
    all: &Listing,
    typed: &str,
    most: usize,
    cancel: &AtomicBool,
) -> Option<(Vec<Pick>, usize)> {
    let asked = Asked::new(typed);
    if asked.words.is_empty() && asked.folders.is_empty() {
        return Some((vec![], 0));
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    let part = all.len().div_ceil(threads).max(1000);
    let rank = |from: usize| {
        let mut found = vec![];
        for i in from..(from + part).min(all.len()) {
            if i % 1024 == 0 && cancel.load(Relaxed) {
                break;
            }
            found.extend(asked.rank(&shown(all.name(i))).map(|(r, _)| (r, i)));
        }
        found
    };
    let mut found: Vec<(Rank, usize)> = std::thread::scope(|s| {
        let parts = (0..all.len()).step_by(part);
        let running: Vec<_> = parts.map(|from| s.spawn(move || rank(from))).collect();
        let done = running.into_iter().flat_map(|t| t.join().expect("ranking"));
        done.collect()
    });
    if cancel.load(Relaxed) {
        return None;
    }
    let fits = found.len();
    // Equal ones stay in the order of the list; a folder goes before a file of the same name.
    let key = |f: &(Rank, usize)| (f.0, Reverse(all.row(f.1).is_dir), f.1);
    if fits > most {
        found.select_nth_unstable_by_key(most, key);
        found.truncate(most);
    }
    found.sort_unstable_by_key(key);
    let pick = |(_, i): (Rank, usize)| {
        let text = shown(all.name(i));
        let marks = asked.rank(&text).map(|(_, at)| ranges(&text, at));
        Pick {
            path: all.name(i).to_vec(),
            is_dir: all.row(i).is_dir,
            marks: marks.unwrap_or_default(),
            text,
        }
    };
    Some((found.into_iter().map(pick).collect(), fits))
}

#[test]
fn best_first() {
    let order = |typed: &str, names: &[&[u8]]| {
        let mut all = Listing::default();
        // The wanted order backwards, so that keeping it as it was is not enough.
        for n in names.iter().rev() {
            assert!(all.push(n, false, 0, 0));
        }
        let (found, fits) = best(&all, typed, 100, &AtomicBool::new(false)).unwrap();
        assert_eq!(fits, found.len());
        let found: Vec<_> = found.into_iter().map(|p| p.path).collect();
        assert_eq!(found, names, "{typed:?}");
    };
    // Exact, prefix, word start, initials, inside, folder, scattered.
    order(
        "man",
        &[
            b"deep/down/here/man",
            b"deep/man.txt",
            b"manual.txt",
            b"a/old manual.txt",
            b"a/oldManual with a long name.txt",
            b"my article notes.txt",
            b"human.txt",
            b"man/x",
            b"mean.txt",
            b"mxaxxn.txt",
        ],
    );
    order(
        "my report",
        &[b"My Report.pdf", b"report of my day", b"my/report"],
    );
    order("app/main", &[b"app/src/main.rs", b"app/src/maintain.rs"]);
    order("cafe", &["Café".as_bytes(), "Cafe\u{301}s".as_bytes()]);
    order("나라", &["나라.txt".as_bytes()]);
    order("tail", &[b"\xff tail"]);
    let mut all = Listing::default();
    for n in ["b/été.txt", "xyz"] {
        assert!(all.push(n.as_bytes(), false, 0, 0));
    }
    let find = |typed, most| best(&all, typed, most, &AtomicBool::new(false)).unwrap();
    let marks = |typed| find(typed, 9).0.remove(0).marks;
    assert_eq!(marks("ETE").first(), Some(&(2..7)));
    assert_eq!(marks("b/tt"), [0..1, 4..5, 8..9]);
    for nothing in ["", " ", "/", "q", "ete q", "x/xyz"] {
        assert_eq!(find(nothing, 9).1, 0, "{nothing:?}");
    }
    assert!(best(&all, "x", 9, &AtomicBool::new(true)).is_none());
    // More fit than are wanted.
    let (few, fits) = find("t", 1);
    assert_eq!((few.len(), fits), (1, 1));
    let (few, fits) = find("y", 0);
    assert_eq!((few.len(), fits), (0, 1));
}
