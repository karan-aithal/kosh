//! Searching on a server: with its own `find` and `grep` if they understand what is asked of
//! them, otherwise by reading folders and files from here.
//!
//! The two commands below are all that a server is ever asked to run. What the user typed and the
//! names of files are not part of them: they go to `xargs` through its input, each ended by a
//! zero byte, so no shell sees them, whichever the server has.
use super::{gone, is_name, kind, lock, odd, status, wait, Answer, Body, Entry, Parts, Sftp};
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use std::{
    collections::VecDeque,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, RecvTimeoutError},
        Arc, Condvar, Mutex, OnceLock, PoisonError,
    },
    time::{Duration, Instant},
};

/// Runs one of the commands on the server.
pub(super) type Shell = Arc<dyn Fn(&'static str) -> Command + Send + Sync>;

const FIND: &str = "env LC_ALL=C xargs -0 -x -n 1000 find";
/// Runs `grep` once for every `GROUP` words of its input.
const GREP: &str = "env LC_ALL=C xargs -0 -x -n 64 grep";
const GROUP: usize = 64;
/// Bytes of names in one group. Together with the rest it must fit what `xargs` allows.
const MOST_NAMES: usize = 20 << 10;
/// Kind, size, time, drive, and the path below the folder.
const ITEM: &str = "%y %s %T@ %D %P\\0";
/// A folder that can't be entered.
const SHUT: &str = "x %P\\0";
/// Longer than any answer of `find` or `grep` can be.
const MOST_ANSWER: u64 = 64 << 10;
/// More folders to leave out than this are not left to `find`.
const MOST_EXCLUDED: usize = 100;
/// Folders read at the same time without `find`.
const WALKERS: usize = 8;
/// Linux allows no longer paths. A server could make up folders without end.
const LONGEST: usize = 4096;
const SYSTEM: [&[u8]; 3] = [b"proc", b"sys", b"dev"];

/// What to go through below a folder.
pub struct Walk<'a> {
    pub subfolders: bool,
    pub hidden: bool,
    pub other_drives: bool,
    /// Folders with these names are not entered.
    pub excluded: &'a [String],
}

/// Paths are below the folder.
pub enum Step<'a> {
    /// Hidden ones are always among them, but what is inside them only if asked for.
    Item {
        path: &'a [u8],
        is_dir: bool,
        is_file: bool,
        size: u64,
        mtime: i64,
    },
    Skipped(&'a [u8], &'a str),
}

impl Walk<'_> {
    fn enters(&self, name: &[u8]) -> bool {
        (self.hidden || name.first() != Some(&b'.'))
            && !self.excluded.iter().any(|x| x.as_bytes() == name)
    }

    /// The words for `find`. None of them can make it do more than print.
    fn words(&self, root: &Path, depth: Option<&str>) -> Vec<Vec<u8>> {
        // Absolute, so never an option. With the dot a link is followed, and the name of the
        // folder itself is not compared.
        let mut w = vec![[root.as_os_str().as_bytes(), b"/."].concat()];
        if root == Path::new("/") {
            w[0].remove(0);
        }
        let mut add = |all: &[&str]| w.extend(all.iter().map(|a| a.as_bytes().to_vec()));
        if !self.other_drives {
            add(&["-xdev"]);
        }
        if let Some(d) = depth {
            add(&["-maxdepth", d]);
        }
        add(&["-printf", ITEM]);
        if !self.subfolders {
            return w;
        }
        add(&["-type", "d", "("]);
        let mut or = "(";
        if !self.hidden {
            add(&[or, "-name", ".?*"]);
            or = "-o";
        }
        for name in self.excluded {
            // No folder is called so, but it would fit the one that is searched.
            if !is_name(name.as_bytes()) {
                continue;
            }
            let mut exact = String::new();
            for c in name.chars() {
                if "*?[]\\".contains(c) {
                    exact.push('\\');
                }
                exact.push(c);
            }
            add(&[or, "-name", &exact]);
            or = "-o";
        }
        if root == Path::new("/") {
            for path in ["/./proc", "/./sys", "/./dev"] {
                add(&[or, "-path", path]);
                or = "-o";
            }
        }
        if or == "-o" {
            add(&[")", "-prune", "-o"]);
        }
        add(&["(", "!", "-readable", "-o", "!", "-executable", ")"]);
        add(&["-printf", SHUT, "-prune", ")"]);
        w
    }
}

/// Of the system, and endless in part.
fn is_system(root: &Path, path: &[u8]) -> bool {
    root == Path::new("/") && SYSTEM.contains(&path)
}

/// As `xargs -0` reads them. The one place where words for the server are put together.
fn joined(words: &[impl AsRef<[u8]>]) -> io::Result<Vec<u8>> {
    let mut all = vec![];
    for w in words {
        let w = w.as_ref();
        // It would be two words, and the second could be anything.
        if w.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a zero byte can't be searched for",
            ));
        }
        all.extend_from_slice(w);
        all.push(0);
    }
    Ok(all)
}

/// The words before the names of files. `grep` compares bytes, so it does not matter which
/// alphabet the server is set to; letters outside of ASCII are written out in both cases.
fn grep_words(text: &str, case: bool) -> io::Result<Vec<String>> {
    // `grep` would take each line for a text of its own.
    if text.contains('\n') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut w: Vec<String> = ["-cHZsI", "-m", "1", "-D", "skip"].map(String::from).into();
    if !case {
        w.push("-i".into());
    }
    let (how, text) = match case || text.is_ascii() {
        true => ("-F", text.to_owned()),
        false => ("-E", both_cases(text)),
    };
    w.extend([how.into(), "-e".into(), text, "--".into()]);
    Ok(w)
}

fn both_cases(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii() {
            if r"\.[(){*+?|^$".contains(c) {
                out.push('\\');
            }
            out.push(c);
            continue;
        }
        let mut all = vec![
            c.to_string(),
            c.to_lowercase().collect(),
            c.to_uppercase().collect(),
        ];
        all.sort();
        all.dedup();
        out.push_str(&format!("({})", all.join("|")));
    }
    out
}

/// Gone when dropped, and with it what runs on the server: that writes to nobody then.
struct Tool(Child);

impl Drop for Tool {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Tool {
    fn start(shell: &Shell, what: &'static str) -> io::Result<(Tool, ChildStdin, ChildStdout)> {
        let mut c = shell(what);
        c.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = c.stderr(Stdio::null()).spawn()?;
        let ends = (child.stdin.take(), child.stdout.take());
        let tool = Tool(child);
        match ends {
            (Some(to), Some(from)) => Ok((tool, to, from)),
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// Once its output has ended. `None` if it was ended by force.
    fn code(&mut self, stop: &AtomicBool) -> Option<i32> {
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until && !stop.load(Relaxed) {
            if let Ok(Some(s)) = self.0.try_wait() {
                return s.code();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }
}

/// All that a program is to know. If it ended without reading that, its answer and its code say
/// more than the broken pipe does.
fn tell(mut to: ChildStdin, words: &[u8]) -> io::Result<()> {
    match to.write_all(words) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        r => r,
    }
}

/// Ends as soon as nobody waits for it any more.
struct Output<'a> {
    from: ChildStdout,
    stop: &'a AtomicBool,
    until: Option<Instant>,
}

impl Read for Output<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let short = Timespec {
            tv_sec: 0,
            tv_nsec: 50_000_000,
        };
        loop {
            if self.stop.load(Relaxed) || self.until.is_some_and(|u| Instant::now() > u) {
                return Ok(0);
            }
            match poll(&mut [PollFd::new(&self.from, PollFlags::IN)], Some(&short)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => {}
                Ok(_) => return self.from.read(buf),
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// Up to this byte, which is left out. `None` at the end, also in the middle of an answer.
fn next(from: &mut impl BufRead, end: u8) -> io::Result<Option<Vec<u8>>> {
    let mut all = vec![];
    from.take(MOST_ANSWER).read_until(end, &mut all)?;
    match all.pop() {
        Some(b) if b == end => Ok(Some(all)),
        _ if all.len() as u64 >= MOST_ANSWER - 1 => Err(odd()),
        _ => Ok(None),
    }
}

/// Whether the server's programs are good enough. Asked once for each connection.
#[derive(Default)]
pub(super) struct Tools {
    pub shell: Option<Shell>,
    find: OnceLock<bool>,
    grep: OnceLock<bool>,
}

impl Tools {
    fn check(
        &self,
        known: &OnceLock<bool>,
        what: &'static str,
        words: io::Result<Vec<u8>>,
        stop: &AtomicBool,
        good: impl Fn(&[u8]) -> bool,
    ) -> Option<&Shell> {
        let shell = self.shell.as_ref()?;
        let ask = || {
            let (mut tool, to, from) = Tool::start(shell, what)?;
            tell(to, &words?)?;
            let until = Some(Instant::now() + Duration::from_secs(10));
            let mut said = vec![];
            let from = Output { from, stop, until };
            from.take(MOST_ANSWER).read_to_end(&mut said)?;
            Ok::<_, io::Error>((good(&said), tool.code(stop)))
        };
        if known.get().is_none() {
            match ask() {
                // 255: `ssh` itself failed. That says nothing about the server's programs.
                Ok((_, Some(255))) | Err(_) => return None,
                _ if stop.load(Relaxed) => return None,
                Ok((good, _)) => drop(known.set(good)),
            }
        }
        known.get().is_some_and(|g| *g).then_some(shell)
    }

    fn find(&self, stop: &AtomicBool) -> Option<&Shell> {
        let how = Walk {
            subfolders: true,
            hidden: false,
            other_drives: false,
            excluded: &["x".into()],
        };
        let words = joined(&how.words(Path::new("/"), Some("0")));
        self.check(&self.find, FIND, words, stop, |said| {
            said.starts_with(b"d ")
                && said.ends_with(b" \0")
                && said.iter().filter(|b| **b == 0).count() == 1
        })
    }

    fn grep(&self, stop: &AtomicBool) -> Option<&Shell> {
        let words = grep_words("é", false).and_then(|mut w| {
            // The one file that every server has, and would otherwise be passed over.
            w.iter_mut()
                .filter(|w| *w == "skip")
                .for_each(|w| *w = "read".into());
            w.push("/dev/null".into());
            joined(&w)
        });
        let good = |said: &[u8]| said == b"/dev/null\x000\n";
        self.check(&self.grep, GREP, words, stop, good)
    }
}

impl Sftp {
    /// Lets it run programs on the server too. The words given to it are always the same.
    pub fn with_shell(
        mut self,
        run: impl Fn(&'static str) -> Command + Send + Sync + 'static,
    ) -> Sftp {
        self.tools.shell = Some(Arc::new(run));
        self
    }

    pub fn can_open(&self, dir: &Path, stop: &AtomicBool) -> io::Result<()> {
        let a = self.ask(kind::OPENDIR, &[dir.as_os_str().as_bytes()])?;
        if let Some(a) = wait(&a, stop)? {
            let a = a.expect(kind::HANDLE)?;
            let _ = self.ask(kind::CLOSE, &[Parts(&a).text()?]);
        }
        Ok(())
    }

    /// Goes through everything below a folder until `each` returns false. Links are not followed.
    pub fn walk(
        &self,
        root: &Path,
        how: &Walk,
        stop: &AtomicBool,
        each: &(dyn Fn(Step) -> bool + Sync),
    ) -> io::Result<()> {
        let few = how.excluded.len() <= MOST_EXCLUDED;
        match self.tools.find(stop).filter(|_| few) {
            Some(shell) => find(shell, root, how, stop, each),
            None => self.walk_from_here(root, how, stop, each),
        }
    }

    /// Without `find` it can't be told what is another drive.
    fn walk_from_here(
        &self,
        root: &Path,
        how: &Walk,
        stop: &AtomicBool,
        each: &(dyn Fn(Step) -> bool + Sync),
    ) -> io::Result<()> {
        // Folders still to be read, below the root, and how many are being read.
        let work = Mutex::new((vec![PathBuf::new()], 0));
        let (more, done) = (Condvar::new(), AtomicBool::new(false));
        let read = |dir: &Path| -> io::Result<Vec<PathBuf>> {
            let mut below = vec![];
            let at = dir.as_os_str().as_bytes();
            let all = match self.entries(&root.join(dir), stop, |_| ()) {
                Ok(all) => all.unwrap_or_default(),
                Err(e) if e.kind() == io::ErrorKind::NotConnected => return Err(e),
                Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
                Err(e) => {
                    let why = match e.kind() {
                        io::ErrorKind::PermissionDenied => {
                            "you don't have permission to open it".into()
                        }
                        _ => format!("could not be read: {e}"),
                    };
                    if !each(Step::Skipped(at, &why)) {
                        done.store(true, Relaxed);
                    }
                    vec![]
                }
            };
            for Entry { name, attrs } in all {
                let path = dir.join(std::ffi::OsStr::from_bytes(&name));
                let bytes = path.as_os_str().as_bytes();
                let is_dir = attrs.is_dir();
                let mut go_on = each(Step::Item {
                    path: bytes,
                    is_dir,
                    is_file: attrs.mode.is_some_and(|m| m & 0o170_000 == 0o100_000),
                    size: attrs.size,
                    mtime: attrs.mtime,
                });
                if is_dir && how.subfolders && how.enters(&name) {
                    if is_system(root, bytes) {
                        go_on &= each(Step::Skipped(bytes, "belongs to the system"));
                    } else if bytes.len() > LONGEST {
                        go_on &= each(Step::Skipped(bytes, "is too deep inside other folders"));
                    } else {
                        below.push(path);
                    }
                }
                if !go_on {
                    done.store(true, Relaxed);
                    break;
                }
            }
            Ok(below)
        };
        let over = || stop.load(Relaxed) || done.load(Relaxed);
        let walker = || loop {
            let mut w = lock(&work);
            let dir = loop {
                if over() || w.0.is_empty() && w.1 == 0 {
                    return Ok(());
                }
                if let Some(d) = w.0.pop() {
                    break d;
                }
                let short = Duration::from_millis(50);
                w = more
                    .wait_timeout(w, short)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            };
            w.1 += 1;
            drop(w);
            let below = read(&dir);
            let mut w = lock(&work);
            w.1 -= 1;
            match below {
                Ok(b) => w.0.extend(b),
                Err(e) => {
                    done.store(true, Relaxed);
                    return Err(e);
                }
            }
            more.notify_all();
        };
        std::thread::scope(|s| {
            let all: Vec<_> = (0..WALKERS).map(|_| s.spawn(walker)).collect();
            all.into_iter()
                .map(|t| t.join().unwrap_or_else(|_| Err(odd())))
                .fold(Ok(()), Result::and)
        })
    }

    /// Whether the server itself can look for a text in files.
    pub fn has_grep(&self, stop: &AtomicBool) -> bool {
        self.tools.grep(stop).is_some()
    }

    /// Has the server look for a text in files, which come with their full paths. `each` hears
    /// for each whether it has the text, or `None` if it could not be read, and returns false to
    /// stop. A file with a zero byte in it counts as one without the text.
    pub fn matching<T: Send>(
        &self,
        (text, case): (&str, bool),
        files: Receiver<(PathBuf, T)>,
        stop: &AtomicBool,
        each: &dyn Fn(T, Option<bool>) -> bool,
    ) -> io::Result<()> {
        let words = grep_words(text, case)?;
        let start = joined(&words)?;
        let room = GROUP - words.len();
        let shell = self.tools.grep(stop).ok_or_else(gone)?;
        let (mut tool, mut to, from) = Tool::start(shell, GREP)?;
        // In the order in which the answers come.
        let asked = Mutex::new(VecDeque::new());
        let list = &asked;
        let give = move || {
            loop {
                let mut group = match files.recv_timeout(Duration::from_millis(50)) {
                    Ok(f) => vec![f],
                    Err(RecvTimeoutError::Timeout) if !stop.load(Relaxed) => continue,
                    Err(_) => return,
                };
                let len = |f: &(PathBuf, T)| f.0.as_os_str().len();
                let mut size = len(&group[0]);
                while group.len() < room && size < MOST_NAMES {
                    // Not for long: what is there already is wanted too.
                    let Ok(f) = files.recv_timeout(Duration::from_millis(20)) else {
                        break;
                    };
                    size += len(&f);
                    group.push(f);
                }
                let mut names: Vec<_> = group
                    .iter()
                    .map(|f| f.0.as_os_str().as_bytes().to_vec())
                    .collect();
                // `xargs` waits for a full group. This one is passed over.
                names.resize(room, b"/dev/null".to_vec());
                let Ok(names) = joined(&names) else { return };
                lock(list).extend(group.into_iter().map(|(p, t)| (p.into_os_string(), t)));
                if to
                    .write_all(&start)
                    .and_then(|()| to.write_all(&names))
                    .is_err()
                {
                    return;
                }
            }
        };
        std::thread::scope(|s| {
            s.spawn(give);
            let until = None;
            let mut from = BufReader::new(Output { from, stop, until });
            // Whether it came to an end by itself.
            let mut hear = || {
                while let Some(name) = next(&mut from, 0)? {
                    let Some(count) = next(&mut from, b'\n')? else {
                        break;
                    };
                    let mut of = lock(&asked);
                    // The server can't bring in a file that was not asked about.
                    let Some(at) = of.iter().position(|a| a.0.as_bytes() == name) else {
                        continue;
                    };
                    let passed: Vec<_> = of.drain(..=at).collect();
                    drop(of);
                    for (i, (_, t)) in passed.into_iter().enumerate() {
                        if !each(t, (i == at).then_some(count != b"0")) {
                            return Ok(false);
                        }
                    }
                }
                Ok::<_, io::Error>(true)
            };
            let heard = hear();
            let code = match heard {
                Ok(true) => tool.code(stop),
                _ => None,
            };
            // Whoever still writes to it must not wait for ever.
            let _ = tool.0.kill();
            match code {
                _ if stop.load(Relaxed) || !heard? => Ok(()),
                // 123: some `grep` found nothing, or could not read a file.
                Some(0 | 123) => {
                    for (_, t) in std::mem::take(&mut *lock(&asked)) {
                        each(t, None);
                    }
                    Ok(())
                }
                _ => Err(gone()),
            }
        })
    }

    /// Reads a file from its start, up to the size it has now. Also gives that size.
    pub fn reader<'a>(
        &'a self,
        path: &Path,
        stop: &'a AtomicBool,
    ) -> io::Result<(Reader<'a>, u64)> {
        // Opening a pipe would hold up everything else.
        let a = self.stat(path, stop)?;
        if a.kind() != super::Kind::File {
            return Err(io::ErrorKind::NotFound.into());
        }
        // As much ahead as is worth it when most files are read only in part.
        let mut r = self.reader_from(path, a.size, 0, stop)?;
        r.ahead = 8;
        Ok((r, a.size))
    }

    /// Reads a regular file of this size from `start` on.
    pub fn reader_from<'a>(
        &'a self,
        path: &Path,
        size: u64,
        start: u64,
        stop: &'a AtomicBool,
    ) -> io::Result<Reader<'a>> {
        const READ: u32 = 1;
        let how = Body::default().text(path.as_os_str().as_bytes());
        let opened = wait(&self.ask_with(kind::OPEN, how.u32(READ).u32(0))?, stop)?;
        let opened = opened
            .ok_or(io::ErrorKind::TimedOut)?
            .expect(kind::HANDLE)?;
        Ok(Reader {
            files: self,
            handle: Parts(&opened).text()?.to_vec(),
            stop,
            size,
            next: start,
            ahead: super::transfer::UNDER_WAY / self.chunk.0,
            asked: VecDeque::new(),
            have: vec![],
            at: 0,
        })
    }
}

fn find(
    shell: &Shell,
    root: &Path,
    how: &Walk,
    stop: &AtomicBool,
    each: &(dyn Fn(Step) -> bool + Sync),
) -> io::Result<()> {
    let words = joined(&how.words(root, (!how.subfolders).then_some("1")))?;
    let (mut tool, to, from) = Tool::start(shell, FIND)?;
    // It reads all of them before it says anything, so this does not wait for long.
    tell(to, &words).map_err(|_| gone())?;
    let mut from = BufReader::new(Output {
        from,
        stop,
        until: None,
    });
    let mut home = None;
    while let Some(said) = next(&mut from, 0)? {
        if let Some(path) = said.strip_prefix(b"x ") {
            let real = path.is_empty() || path.split(|b| *b == b'/').all(is_name);
            if real && !each(Step::Skipped(path, "you don't have permission to open it")) {
                return Ok(());
            }
            continue;
        }
        let mut parts = said.splitn(5, |b| *b == b' ');
        let mut part = || parts.next().ok_or_else(odd);
        let (what, size, time, drive, path) = (part()?, part()?, part()?, part()?, part()?);
        if path.is_empty() {
            home = Some(drive.to_vec());
            continue;
        }
        let number = |b: &[u8]| std::str::from_utf8(b).ok().and_then(|t| t.parse().ok());
        let time = time.split(|b| *b == b'.').next().unwrap_or_default();
        let (Some(size), Some(mtime)) = (number(size), number(time)) else {
            return Err(odd());
        };
        if !path.split(|b| *b == b'/').all(is_name) {
            eprintln!(
                "left out, not a possible path: {:?}",
                String::from_utf8_lossy(path)
            );
            continue;
        }
        let is_dir = what == b"d";
        let mut go_on = each(Step::Item {
            path,
            is_dir,
            is_file: what == b"f",
            size: u64::try_from(size).unwrap_or_default(),
            mtime,
        });
        let name = path.rsplit(|b| *b == b'/').next().unwrap_or_default();
        if go_on && is_dir && how.subfolders && how.enters(name) {
            if is_system(root, path) {
                go_on = each(Step::Skipped(path, "belongs to the system"));
            } else if !how.other_drives && home.as_deref().is_some_and(|h| h != drive) {
                go_on = each(Step::Skipped(path, "is another drive"));
            }
        }
        if !go_on {
            return Ok(());
        }
    }
    match tool.code(stop) {
        _ if stop.load(Relaxed) => {}
        Some(0) => {}
        Some(123) => {
            let why = "holds something that the server could not read";
            each(Step::Skipped(b"", why));
        }
        _ => return Err(gone()),
    }
    Ok(())
}

/// A file on the server, read ahead of what is asked for.
pub struct Reader<'a> {
    files: &'a Sftp,
    handle: Vec<u8>,
    stop: &'a AtomicBool,
    size: u64,
    next: u64,
    /// Requests under way at once.
    ahead: usize,
    asked: VecDeque<(u64, usize, Receiver<Answer>)>,
    have: Vec<u8>,
    at: usize,
}

impl Reader<'_> {
    fn ask(&self, at: u64, n: usize) -> io::Result<(u64, usize, Receiver<Answer>)> {
        let what = Body::default().text(&self.handle).u64(at).u32(n as u32);
        Ok((at, n, self.files.ask_with(kind::READ, what)?))
    }
}

impl Read for Reader<'_> {
    /// Ends when nobody waits for it any more.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at == self.have.len() {
            while self.next < self.size && self.asked.len() < self.ahead {
                let n = (self.size - self.next).min(self.files.chunk.0 as u64);
                self.asked.push_back(self.ask(self.next, n as usize)?);
                self.next += n;
            }
            let Some((at, n, a)) = self.asked.pop_front() else {
                return Ok(0);
            };
            let Some(a) = wait(&a, self.stop)? else {
                return Ok(0);
            };
            if a.kind == kind::STATUS && !status(&a.body)? {
                // Shorter than it was.
                self.asked.clear();
                self.next = self.size;
                return Ok(0);
            }
            let a = a.expect(kind::DATA)?;
            let data = Parts(&a).text()?;
            if data.is_empty() || data.len() > n {
                return Err(odd());
            }
            if data.len() < n {
                let rest = self.ask(at + data.len() as u64, n - data.len())?;
                self.asked.push_front(rest);
            }
            self.have = data.to_vec();
            self.at = 0;
        }
        let n = buf.len().min(self.have.len() - self.at);
        buf[..n].copy_from_slice(&self.have[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        let _ = self.files.ask(kind::CLOSE, &[&self.handle]);
    }
}

#[test]
fn words_stay_words() {
    assert!(joined(&["a\0-delete"]).is_err());
    assert_eq!(joined(&["a b", "'; x"]).unwrap(), b"a b\0'; x\0");
    let excluded = ["*".into(), ".".into(), "a/b".into(), "-delete".into()];
    let how = Walk {
        subfolders: true,
        hidden: true,
        other_drives: true,
        excluded: &excluded,
    };
    let words = how.words(Path::new("/-x"), None);
    let words: Vec<_> = words.iter().map(|w| String::from_utf8_lossy(w)).collect();
    assert_eq!(words[0], "/-x/.");
    let tests = "-type d ( ( -name \\* -o -name -delete ) -prune -o (";
    assert!(words.join(" ").contains(tests), "{words:?}");
    let grep = |t, case| grep_words(t, case).unwrap()[5..].join(" ");
    assert_eq!(grep("-v (é", true), "-F -e -v (é --");
    assert_eq!(grep("-v (", false), "-i -F -e -v ( --");
    assert_eq!(grep("a(é", false), "-i -E -e a\\((É|é) --");
    assert!(grep_words("a\nb", true).is_err());
}
