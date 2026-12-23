//! Looks for text inside files, with the libraries of ripgrep.
use crate::Query;
use grep_matcher::Matcher as _;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkFinish, SinkMatch};
use rustix::{
    fs::{fstat, open, FileType, Mode, OFlags},
    io::Errno,
};
use std::{
    fs::File,
    io::{self, Read},
    ops::Range,
    path::Path,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// Larger text files are left out, and that is reported.
const MOST_BYTES: u64 = 256 << 20;
/// For one line, because a line is held in memory as a whole.
const MOST_LINE: usize = 32 << 20;
/// Of one line, how much is shown before the first match and in all.
const BEFORE: usize = 60;
const SHOWN: usize = 400;

/// What is in one file.
#[derive(Debug, PartialEq)]
pub(crate) enum Look {
    Hit,
    Nothing,
    /// Pictures, programs, but also PDF: no plain text.
    NotText,
    /// Gone, or not a regular file any more.
    NoFile,
    Skipped(String),
}

/// A line with a match, shortened if it is long.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub number: u64,
    pub text: String,
    /// The matches, as bytes in `text`.
    pub marks: Vec<Range<usize>>,
}

/// Ends the reading of a large file as soon as nobody waits for it.
struct Stoppable<'a>(File, [&'a AtomicBool; 2]);
impl Read for Stoppable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.1.iter().any(|s| s.load(Relaxed)) {
            true => Ok(0),
            false => self.0.read(buf),
        }
    }
}

/// `line` gets each match and says whether to go on.
struct Take<F> {
    line: F,
    any: bool,
    binary: bool,
}
impl<F: FnMut(&SinkMatch) -> bool> Sink for Take<F> {
    type Error = io::Error;
    fn matched(&mut self, _: &Searcher, m: &SinkMatch) -> io::Result<bool> {
        self.any = true;
        Ok((self.line)(m))
    }
    fn finish(&mut self, _: &Searcher, end: &SinkFinish) -> io::Result<()> {
        self.binary = end.binary_byte_offset().is_some();
        Ok(())
    }
}

/// One for each thread: it owns the buffer.
#[derive(Clone)]
pub(crate) struct Inside {
    text: RegexMatcher,
    searcher: Searcher,
}

impl Inside {
    /// The text as it stands, or a regular expression, which can stand between slashes.
    pub fn new(q: &Query, numbers: bool) -> Result<Inside, String> {
        crate::name::not_too_long(q)?;
        let inner = q.text.strip_prefix('/').and_then(|t| t.strip_suffix('/'));
        let pattern = inner.filter(|_| q.regex).unwrap_or(&q.text);
        let text = RegexMatcherBuilder::new()
            .case_insensitive(!q.case)
            .fixed_strings(!q.regex)
            .line_terminator(Some(b'\n'))
            .size_limit(10 << 20)
            .build(pattern)
            .map_err(|e| crate::name::not_valid(&e.to_string()))?;
        let searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .line_number(numbers)
            .heap_limit(Some(MOST_LINE))
            .build();
        Ok(Inside { text, searcher })
    }

    fn read(
        &mut self,
        path: &Path,
        stop: [&AtomicBool; 2],
        line: impl FnMut(&SinkMatch) -> bool,
    ) -> Look {
        // Never waits, as opening a pipe would, and never follows a link put there meanwhile.
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = match open(path, flags, Mode::empty()) {
            Ok(f) => f,
            Err(e) => return failed(&e.into()),
        };
        match fstat(&file) {
            Ok(s) if FileType::from_raw_mode(s.st_mode) != FileType::RegularFile => {
                return Look::NoFile
            }
            Ok(s) if s.st_size as u64 > MOST_BYTES => {
                return Look::Skipped("is larger than 256 MB".into())
            }
            Ok(_) => {}
            Err(e) => return failed(&e.into()),
        }
        let mut take = Take {
            line,
            any: false,
            binary: false,
        };
        let from = Stoppable(file.into(), stop);
        let done = self.searcher.search_reader(&self.text, from, &mut take);
        match done {
            _ if take.any => Look::Hit,
            // The searcher only says it in words.
            Err(e) if e.to_string().contains("allocation limit") => {
                Look::Skipped("has a line longer than 32 MB".into())
            }
            Err(e) => failed(&e),
            Ok(()) if take.binary => Look::NotText,
            Ok(()) => Look::Nothing,
        }
    }

    /// Reads only up to the first match.
    pub fn look(&mut self, path: &Path, stop: [&AtomicBool; 2]) -> Look {
        self.read(path, stop, |_| false)
    }
}

fn failed(e: &io::Error) -> Look {
    match e.kind() {
        // A link in its place is no longer the file that was listed.
        io::ErrorKind::NotFound => Look::NoFile,
        _ if e.raw_os_error() == Some(Errno::LOOP.raw_os_error()) => Look::NoFile,
        io::ErrorKind::PermissionDenied => {
            Look::Skipped("you don't have permission to read it".into())
        }
        _ => Look::Skipped(format!("could not be read: {e}")),
    }
}

/// The lines of one file that match, at most `most`, and whether there are more.
pub fn lines(
    path: &Path,
    q: &Query,
    most: usize,
    cancel: &AtomicBool,
) -> Result<(Vec<Line>, bool), String> {
    let mut inside = Inside::new(q, true)?;
    let (text, mut found, mut more) = (inside.text.clone(), vec![], false);
    let look = inside.read(path, [cancel, cancel], |m| {
        more = found.len() == most;
        if !more {
            found.push(cut(&text, m.bytes(), m.line_number().unwrap_or(0)));
        }
        !more
    });
    match look {
        Look::Hit | Look::Nothing => Ok((found, more)),
        Look::NotText => Err("This file is not plain text".into()),
        Look::NoFile => Err("This file is not there any more".into()),
        Look::Skipped(why) => Err(format!("This file {why}")),
    }
}

/// The part of a line around its first match, with everything that matches in that part.
fn cut(matcher: &RegexMatcher, line: &[u8], number: u64) -> Line {
    let line = line.trim_ascii_end();
    let letter = |i: usize| line.get(i).is_none_or(|b| b & 0xC0 != 0x80);
    let first = matcher.find(line).ok().flatten().map_or(0, |m| m.start());
    let mut from = match first {
        f if f <= BEFORE => 0,
        f => f - BEFORE,
    };
    // Not in the middle of a letter. In bytes that are not text there may be no better place.
    from = (from..first).find(|i| letter(*i)).unwrap_or(first);
    if from == 0 {
        from = line.iter().take_while(|b| b.is_ascii_whitespace()).count();
        from = from.min(first);
    }
    let to = line.len().min(from + SHOWN);
    let to = (to..line.len().min(to + 4))
        .find(|i| letter(*i))
        .unwrap_or(to);
    let mut out = Line {
        number,
        text: if from > BEFORE { "…" } else { "" }.into(),
        marks: vec![],
    };
    let add = |text: &mut String, part: &[u8]| {
        let part = String::from_utf8_lossy(part);
        text.extend(part.chars().map(|c| if c.is_control() { ' ' } else { c }));
    };
    let mut at = from;
    // In the whole line, or `^` and `\b` would match at the cut.
    let _ = matcher.find_iter(line, |m| {
        let (start, end) = (m.start().max(at), m.end().min(to));
        if start < end {
            add(&mut out.text, &line[at..start]);
            let mark = out.text.len();
            add(&mut out.text, &line[start..end]);
            out.marks.push(mark..out.text.len());
            at = end;
        }
        m.end() < to
    });
    add(&mut out.text, &line[at..to]);
    if to < line.len() {
        out.text.push('…');
    }
    out
}

#[test]
fn lines_are_cut_and_marked() {
    let q = |text: &str, regex| Query {
        text: text.into(),
        regex,
        ..Query::default()
    };
    let marked = |q: &Query, line: &[u8]| {
        let l = cut(&Inside::new(q, true).unwrap().text, line, 7);
        let marks: Vec<String> = l.marks.iter().map(|m| l.text[m.clone()].into()).collect();
        (l.text, marks.join("|"))
    };
    let is = |a: &str, b: &str| (a.to_string(), b.to_string());
    let foo = q("foo", false);
    assert_eq!(
        marked(&foo, b"\t a Foo\tfoo \r\n"),
        is("a Foo foo", "Foo|foo")
    );
    assert_eq!(
        marked(&foo, b"\xff foo \xff"),
        is("\u{fffd} foo \u{fffd}", "foo")
    );
    assert_eq!(marked(&q("a.c", false), b"abc a.c"), is("abc a.c", "a.c"));
    assert_eq!(marked(&q("/^a+/", true), b"aab aa"), is("aab aa", "aa"));
    assert_eq!(marked(&q("É", false), "un é".as_bytes()), is("un é", "é"));
    assert_eq!(marked(&q("  b", false), b"  b"), is("  b", "  b"));
    let long = "é".repeat(5000) + "foo" + &"é".repeat(5000);
    let (text, marks) = marked(&foo, long.as_bytes());
    assert!(
        text.starts_with("…é") && text.ends_with("é…") && text.len() < 420,
        "{text}"
    );
    assert_eq!(marks, "foo");
    // Longer than what is shown.
    let (text, _) = marked(&q("é+", true), long.as_bytes());
    assert!(text.ends_with('…') && text.len() < 420);
}
