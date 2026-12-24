//! Looks for text inside files, with the libraries of ripgrep. PDF and Office files are turned
//! into text by the worker, never here.
use crate::{memory, Query};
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
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Condvar, Mutex,
    },
    time::Duration,
};

/// Larger text files are left out, and that is reported.
pub(crate) const MOST_BYTES: u64 = 256 << 20;
pub(crate) const TOO_LARGE: &str = "is larger than 256 MB";
/// The worker reads from a file here, and all of it would have to be fetched for that.
pub(crate) const FAR_DOCUMENT: &str = "is a PDF or Office file, which is not read on a server";
/// For one line, because a line is held in memory as a whole.
const MOST_LINE: usize = 32 << 20;
/// Of one line, how much is shown before the first match and in all.
const BEFORE: usize = 60;
const SHOWN: usize = 400;

/// Read by the worker. The last three are from before 2007: it can only say so.
const DOCUMENTS: [&str; 23] = [
    "pdf", "docx", "docm", "dotx", "dotm", "xlsx", "xlsm", "xltx", "xltm", "pptx", "pptm", "ppsx",
    "ppsm", "potx", "odt", "ott", "ods", "ots", "odp", "otp", "doc", "xls", "ppt",
];
/// Of the text of a document. Reaching it is reported.
const MOST_TEXT: u32 = 32 << 20;
/// Workers at a time: each may take 1 GB of memory before it is ended.
const MOST_WORKERS: usize = 4;

/// What is in one file.
#[derive(Debug, PartialEq)]
pub(crate) enum Look {
    Hit,
    Nothing,
    /// Pictures, programs, and scanned pages in a PDF: no text.
    NotText,
    /// Gone, or not a regular file any more.
    NoFile,
    Skipped(String),
}

/// A line with a match, shortened if it is long.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// `None` in a document, which has no lines that could be counted.
    pub number: Option<u64>,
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

/// Adds up what came over the connection.
struct Counted<'a, R>(R, &'a AtomicU64);
impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.fetch_add(n as u64, Relaxed);
        Ok(n)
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
    worker: Option<PathBuf>,
}

/// One of the few that may run at a time.
struct Turn;
static RUNNING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());
impl Turn {
    /// `None` if nobody waits for it any more.
    fn wait(stop: &dyn Fn() -> bool) -> Option<Turn> {
        let mut n = RUNNING.0.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= MOST_WORKERS {
            if stop() {
                return None;
            }
            let short = Duration::from_millis(20);
            let woken = RUNNING.1.wait_timeout(n, short);
            n = woken.unwrap_or_else(|e| e.into_inner()).0;
        }
        *n += 1;
        Some(Turn)
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        *RUNNING.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        RUNNING.1.notify_one();
    }
}

/// By its name: the worker has to read it.
pub fn is_document(path: &Path) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    ending.is_some_and(|e| DOCUMENTS.iter().any(|d| d.eq_ignore_ascii_case(e)))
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
        Ok(Inside {
            text,
            searcher,
            worker: worker::beside(),
        })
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
        let document = is_document(path);
        match fstat(&file) {
            Ok(s) if FileType::from_raw_mode(s.st_mode) != FileType::RegularFile => {
                return Look::NoFile
            }
            // Another size holds for documents, and the worker knows it.
            Ok(s) if !document && s.st_size as u64 > MOST_BYTES => {
                return Look::Skipped(TOO_LARGE.into())
            }
            Ok(_) => {}
            Err(e) => return failed(&e.into()),
        }
        if document {
            let take = Take {
                line,
                any: false,
                binary: false,
            };
            return self.document(file.into(), stop, take);
        }
        self.plain(Stoppable(file.into(), stop), line)
    }

    /// Plain text from anywhere.
    fn plain(&mut self, from: impl Read, line: impl FnMut(&SinkMatch) -> bool) -> Look {
        let mut take = Take {
            line,
            any: false,
            binary: false,
        };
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

    fn document(
        &mut self,
        file: File,
        stop: [&AtomicBool; 2],
        mut take: Take<impl FnMut(&SinkMatch) -> bool>,
    ) -> Look {
        let stop = || stop.iter().any(|s| s.load(Relaxed));
        let Some(worker) = &self.worker else {
            return Look::Skipped(
                "could not be read: this program does not know where it is".into(),
            );
        };
        let (text, cut) = match document(worker, file, &stop) {
            Ok(Some(read)) => read,
            Ok(None) => return Look::Nothing,
            Err(e) => return Look::Skipped(e),
        };
        let done = self
            .searcher
            .search_slice(&self.text, text.as_bytes(), &mut take);
        match done {
            _ if take.any => Look::Hit,
            Err(e) => failed(&e),
            // Not finding it means little then.
            Ok(()) if cut => {
                Look::Skipped("could be read only in part, and that part has no match".into())
            }
            Ok(()) if text.trim().is_empty() || take.binary => Look::NotText,
            Ok(()) => Look::Nothing,
        }
    }

    /// A file of a server, which is read from here.
    fn far(
        &mut self,
        (files, path): (&remote::Sftp, &Path),
        cancel: &AtomicBool,
        fetched: &AtomicU64,
        line: impl FnMut(&SinkMatch) -> bool,
    ) -> Look {
        if is_document(path) {
            return Look::Skipped(FAR_DOCUMENT.into());
        }
        match files.reader(path, cancel) {
            Ok((_, size)) if size > MOST_BYTES => Look::Skipped(TOO_LARGE.into()),
            Ok((from, _)) => self.plain(Counted(from, fetched), line),
            Err(e) => failed(&e),
        }
    }

    pub fn look_far(
        &mut self,
        file: (&remote::Sftp, &Path),
        cancel: &AtomicBool,
        fetched: &AtomicU64,
    ) -> Look {
        self.far(file, cancel, fetched, |_| false)
    }

    /// Reads only up to the first match.
    pub fn look(&mut self, path: &Path, stop: [&AtomicBool; 2]) -> Look {
        self.read(path, stop, |_| false)
    }
}

/// The text of a PDF or Office file, kept or read by the worker, and whether some is missing.
/// `None` if nobody waits for it any more; what went wrong is to be read after the name.
pub fn document(
    worker: &Path,
    file: File,
    stop: &dyn Fn() -> bool,
) -> Result<Option<(String, bool)>, String> {
    let name = memory::name(&file);
    let kept = name.as_ref().and_then(|n| memory::get(n, MOST_TEXT));
    if kept.is_some() {
        return Ok(kept);
    }
    let Some(turn) = Turn::wait(stop) else {
        return Ok(None);
    };
    let same = file.try_clone();
    let read = worker::text(worker, file, MOST_TEXT, stop);
    drop(turn);
    let (text, cut) = read.map_err(|e| e.to_string())?;
    if let (Some(name), Ok(file)) = (name, same) {
        memory::put(&file, &name, &text, cut);
    }
    Ok(Some((text, cut)))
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
    let line = |m: &SinkMatch| {
        more = found.len() == most;
        if !more {
            let number = m.line_number().filter(|_| !is_document(path));
            found.push(cut(&text, m.bytes(), number));
        }
        !more
    };
    let look = match remote::split(path) {
        None => inside.read(path, [cancel, cancel], line),
        Some(_) => match remote::find(path) {
            Ok((files, at)) => inside.far((&files, &at), cancel, &AtomicU64::new(0), line),
            Err(e) => failed(&e),
        },
    };
    match look {
        Look::Hit | Look::Nothing => Ok((found, more)),
        Look::NotText => Err("There is no text in this file".into()),
        Look::NoFile => Err("This file is not there any more".into()),
        Look::Skipped(why) => Err(format!("This file {why}")),
    }
}

/// The part of a line around its first match, with everything that matches in that part.
fn cut(matcher: &RegexMatcher, line: &[u8], number: Option<u64>) -> Line {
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
        let l = cut(&Inside::new(q, true).unwrap().text, line, Some(7));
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
