//! Encrypted backups, made by the program `restic`. Nothing here invents a format or a cipher:
//! this only starts `restic`, gives it the password through a pipe, and reads what it says.
//!
//! Backups are only added, and restored into a new folder. Nothing here removes one, and
//! nothing writes over a file of the user.
use rustix::process::{kill_process, Pid, Signal};
use serde_json::Value;
use std::{
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, DirBuilder},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{sync_channel, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// The one in Ubuntu 22.04.
const OLDEST: (u32, u32) = (0, 12);
/// The folder made for a backup where the user chose a place for it.
pub const FOLDER: &str = "Encrypted backup";
/// So many places with a problem are named. All are counted.
const MOST_NAMED: usize = 200;

#[derive(Debug, PartialEq)]
pub enum Trouble {
    NotInstalled,
    TooOld(String),
    WrongPassword,
    /// Another program is working with this backup.
    InUse,
    Full,
    Stopped,
    /// In the words of `restic` or the system.
    Other(String),
}
impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Trouble::NotInstalled => write!(f, "The program restic is not installed"),
            Trouble::TooOld(v) => write!(f, "restic {v} is too old, it has to be 0.12 or newer"),
            Trouble::WrongPassword => write!(f, "That is not the password of this backup"),
            Trouble::InUse => write!(f, "Another program is working with this backup"),
            Trouble::Full => write!(f, "The drive is full"),
            Trouble::Stopped => write!(f, "Stopped"),
            Trouble::Other(why) => f.write_str(why),
        }
    }
}
impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Trouble {
        match e.kind() {
            io::ErrorKind::StorageFull => Trouble::Full,
            _ => Trouble::Other(e.to_string()),
        }
    }
}

/// What is at the place the user chose.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// Nothing yet, a backup can be made here.
    New(PathBuf),
    /// There is one.
    Has(PathBuf),
}

/// The chosen folder if it is a backup, or else a folder of its own in there. Blocks.
pub fn place(chosen: &Path) -> Result<Place, String> {
    let is = |d: &Path| d.join("config").is_file() && d.join("keys").is_dir();
    if is(chosen) {
        return Ok(Place::Has(chosen.into()));
    }
    let own = match chosen.file_name() {
        Some(n) if n == FOLDER => chosen.into(),
        _ => chosen.join(FOLDER),
    };
    if is(&own) {
        return Ok(Place::Has(own));
    }
    match fs::read_dir(&own).map(|mut d| d.next().is_none()) {
        Ok(true) => Ok(Place::New(own)),
        Ok(false) => Err(format!(
            "The folder “{FOLDER}” there has something else in it"
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound && chosen.is_dir() => Ok(Place::New(own)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err("This folder isn't there now".into()),
        Err(e) => Err(format!("This folder can't be read: {e}")),
    }
}

/// Whether a backup at `to` would be a part of itself, or one of the folders lies in it.
pub fn within(folders: &[PathBuf], to: &Path) -> bool {
    folders
        .iter()
        .any(|f| to.starts_with(f) || f.starts_with(to))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub files: u64,
    pub of_files: u64,
    pub bytes: u64,
    pub of_bytes: u64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Saved {
    pub id: String,
    pub new: u64,
    pub changed: u64,
    pub same: u64,
    /// How much the backup grew.
    pub added: u64,
    pub missing: Missing,
}

/// What could not be read or written.
#[derive(Debug, Default, PartialEq)]
pub struct Missing {
    pub count: usize,
    pub named: Vec<String>,
}
impl Missing {
    fn add(&mut self, what: String) {
        // `restic` tries again and says it again.
        if self.named.contains(&what) {
            return;
        }
        self.count += 1;
        if self.named.len() < MOST_NAMED {
            self.named.push(what);
        }
    }
}

/// One backup of the past.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub id: String,
    /// In seconds since 1970.
    pub time: i64,
    pub folders: Vec<String>,
    pub host: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// From the root of the computer. `restic` writes U+FFFD for what is not UTF-8.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub time: i64,
}
impl Entry {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or_default()
    }
    /// The real name is not known, so it can be restored but not looked into.
    pub fn unclear(&self) -> bool {
        self.path.contains('\u{fffd}')
    }
}

pub struct Restic {
    program: OsString,
    dir: PathBuf,
    password: Zeroizing<String>,
}

fn field<'a>(v: &'a Value, name: &str) -> &'a str {
    v[name].as_str().unwrap_or_default()
}
fn number(v: &Value, name: &str) -> u64 {
    v[name].as_u64().unwrap_or(0)
}
fn seconds(v: &Value, name: &str) -> i64 {
    let t = field(v, name).parse::<jiff::Timestamp>();
    t.map_or(0, |t| t.as_second())
}

/// Matches exactly this path, for `--include`. What `restic` could not write is any one letter:
/// at worst something more is restored.
fn pattern(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        match c {
            '\u{fffd}' => out.push('?'),
            '*' | '?' | '[' | ']' | '\\' => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
    out
}

/// Without a password: whether `restic` is there and new enough. Blocks.
pub fn installed(program: &OsStr) -> Result<(), Trouble> {
    let out = match Command::new(program).arg("version").output() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Trouble::NotInstalled),
        r => r?,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text.split_whitespace().nth(1).unwrap_or("?");
    let mut parts = version.split('.').map(|p| p.parse().unwrap_or(0));
    let v = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    match v >= OLDEST {
        true => Ok(()),
        false => Err(Trouble::TooOld(version.into())),
    }
}

fn why(said: &str, code: Option<i32>) -> Trouble {
    let has = |t: &str| said.contains(t);
    if has("wrong password or no key found") {
        return Trouble::WrongPassword;
    }
    if has("already locked") {
        return Trouble::InUse;
    }
    if has("no space left on device") {
        return Trouble::Full;
    }
    let fatal = said.lines().rev().find_map(|l| l.strip_prefix("Fatal: "));
    let last = fatal.or_else(|| said.lines().rfind(|l| !l.trim().is_empty()));
    Trouble::Other(match last {
        Some(l) => l.trim().to_owned(),
        None => format!("restic ended with {code:?}"),
    })
}

/// Sends each line. Not all output is UTF-8.
fn read(from: impl Read, errors: bool, to: SyncSender<(bool, String)>) {
    let mut from = BufReader::new(from);
    let mut line = vec![];
    while from.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        let text = String::from_utf8_lossy(&line);
        if to.send((errors, text.trim_end().to_owned())).is_err() {
            return;
        }
        line.clear();
    }
}

impl Restic {
    /// `dir` is where the backup is or will be.
    pub fn new(program: &OsStr, dir: &Path, password: Zeroizing<String>) -> Restic {
        Restic {
            program: program.into(),
            dir: dir.into(),
            password,
        }
    }

    /// Runs it until its end, and gives what it was. `line` gets everything it says; from
    /// `true` lines what is said as an error. Exit code 3 is not a trouble, see `backup`.
    fn run(
        &self,
        args: &[&OsStr],
        stop: &AtomicBool,
        mut line: impl FnMut(bool, &str),
    ) -> Result<i32, Trouble> {
        if stop.load(Relaxed) {
            return Err(Trouble::Stopped);
        }
        // If this program ends, `setpriv` has arranged that `restic` is asked to end too. The
        // thread that starts it has to stay, and it does: it waits here.
        let mut c = Command::new("setpriv");
        c.args(["--pdeathsig", "INT", "--"]).arg(&self.program);
        // A cache would put more on the drive of the user, and a local backup needs none.
        c.args(["--no-cache", "--password-file", "/dev/stdin", "--repo"]);
        c.arg(&self.dir).args(args);
        for (name, _) in std::env::vars_os() {
            // They would change where, what and how.
            if name.as_bytes().starts_with(b"RESTIC_") {
                c.env_remove(name);
            }
        }
        c.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = c.stderr(Stdio::piped()).spawn()?;
        let pid = Pid::from_child(&child);
        if let Some(mut to) = child.stdin.take() {
            // If it is gone already, its exit code says why.
            let _ = to.write_all(self.password.as_bytes());
            let _ = to.write_all(b"\n");
        }
        let (send, lines) = sync_channel(1000);
        let (out, err, send2) = (child.stdout.take(), child.stderr.take(), send.clone());
        let mut said = String::new();
        let mut asked: Option<Instant> = None;
        std::thread::scope(|s| {
            s.spawn(move || out.map(|o| read(o, false, send)));
            s.spawn(move || err.map(|e| read(e, true, send2)));
            loop {
                match lines.recv_timeout(Duration::from_millis(100)) {
                    Ok((errors, l)) => {
                        if errors && said.len() < 100_000 {
                            said.push_str(&l);
                            said.push('\n');
                        } else if errors && l.starts_with("Fatal: ") {
                            said.push_str(&l);
                        }
                        line(errors, &l);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if !stop.load(Relaxed) {
                    continue;
                }
                // Asked nicely it takes its lock with it. It was not waited for yet, so the
                // number is still its own.
                match asked {
                    None => {
                        let _ = kill_process(pid, Signal::INT);
                        asked = Some(Instant::now());
                    }
                    Some(t) if t.elapsed() > Duration::from_secs(10) => {
                        let _ = kill_process(pid, Signal::KILL);
                    }
                    _ => {}
                }
            }
        });
        let code = child.wait()?.code();
        match code {
            Some(c @ (0 | 3)) => Ok(c),
            _ if asked.is_some() => Err(Trouble::Stopped),
            Some(127) => Err(Trouble::NotInstalled),
            c => Err(why(&said, c)),
        }
    }

    /// The same, but a lock whose program is gone does not stay in the way. `restic` itself
    /// knows which those are.
    fn run_locked(
        &self,
        args: &[&OsStr],
        stop: &AtomicBool,
        mut line: impl FnMut(bool, &str),
    ) -> Result<i32, Trouble> {
        match self.run(args, stop, &mut line) {
            Err(Trouble::InUse) => {
                self.run(&["unlock".as_ref()], stop, |_, _| {})?;
                self.run(args, stop, line)
            }
            r => r,
        }
    }

    /// A new one, with this password.
    pub fn create(&self, stop: &AtomicBool) -> Result<(), Trouble> {
        self.run(&["init".as_ref()], stop, |_, _| {}).map(|_| ())
    }

    /// Adds a backup of these folders. Other drives in them are left out.
    pub fn backup(
        &self,
        folders: &[PathBuf],
        stop: &AtomicBool,
        mut tell: impl FnMut(Progress),
    ) -> Result<Saved, Trouble> {
        let mut args: Vec<&OsStr> = ["backup", "--json", "--one-file-system", "--"]
            .map(OsStr::new)
            .into();
        args.extend(folders.iter().map(|f| f.as_os_str()));
        let mut saved = Saved::default();
        let code = self.run_locked(&args, stop, |_, l| {
            let Ok(v) = serde_json::from_str::<Value>(l) else {
                return;
            };
            match field(&v, "message_type") {
                "status" => tell(Progress {
                    files: number(&v, "files_done"),
                    of_files: number(&v, "total_files"),
                    bytes: number(&v, "bytes_done"),
                    of_bytes: number(&v, "total_bytes"),
                }),
                // What it could not count at first it tries again.
                "error" if field(&v, "during") != "scan" => {
                    saved.missing.add(field(&v, "item").into());
                }
                "summary" => {
                    saved.id = field(&v, "snapshot_id").into();
                    saved.new = number(&v, "files_new");
                    saved.changed = number(&v, "files_changed");
                    saved.same = number(&v, "files_unmodified");
                    saved.added = number(&v, "data_added");
                }
                _ => {}
            }
        })?;
        if saved.id.is_empty() {
            return Err(Trouble::Other("restic did not say what it saved".into()));
        }
        if code == 3 && saved.missing.count == 0 {
            saved
                .missing
                .add("Something that restic did not name".into());
        }
        Ok(saved)
    }

    /// All backups, the newest first. Works on a drive that can't be written too.
    pub fn snapshots(&self, stop: &AtomicBool) -> Result<Vec<Snapshot>, Trouble> {
        let mut all = vec![];
        let args = ["snapshots", "--json", "--no-lock"].map(OsStr::new);
        self.run(&args, stop, |errors, l| {
            let Ok(Value::Array(list)) = serde_json::from_str(l) else {
                return;
            };
            if errors {
                return;
            }
            all.extend(list.iter().map(|v| {
                Snapshot {
                    id: field(v, "id").into(),
                    time: seconds(v, "time"),
                    folders: v["paths"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p.as_str().map(String::from))
                        .collect(),
                    host: field(v, "hostname").into(),
                }
            }));
        })?;
        all.sort_by_key(|s| std::cmp::Reverse(s.time));
        Ok(all)
    }

    fn ls(
        &self,
        id: &str,
        dirs: &[&str],
        deep: bool,
        stop: &AtomicBool,
        mut each: impl FnMut(Entry),
    ) -> Result<(), Trouble> {
        let mut args = vec!["ls", "--json", "--no-lock"];
        if deep {
            args.push("--recursive");
        }
        args.extend(["--", id]);
        args.extend(dirs);
        let args: Vec<_> = args.into_iter().map(OsStr::new).collect();
        self.run(&args, stop, |errors, l| {
            let Ok(v) = serde_json::from_str::<Value>(l) else {
                return;
            };
            if errors || field(&v, "struct_type") != "node" {
                return;
            }
            each(Entry {
                path: field(&v, "path").into(),
                is_dir: field(&v, "type") == "dir",
                size: number(&v, "size"),
                time: seconds(&v, "mtime"),
            });
        })
        .map(|_| ())
    }

    /// What is in a folder of a backup, folders first.
    pub fn list(&self, id: &str, dir: &str, stop: &AtomicBool) -> Result<Vec<Entry>, Trouble> {
        let mut all = vec![];
        self.ls(id, &[dir], false, stop, |e| {
            if e.path != dir {
                all.push(e);
            }
        })?;
        all.sort_by(|a, b| (b.is_dir, &a.path).cmp(&(a.is_dir, &b.path)));
        Ok(all)
    }

    /// How many items these are with all in them, and how large. Everything if there are none.
    pub fn count(
        &self,
        id: &str,
        items: &[Entry],
        stop: &AtomicBool,
    ) -> Result<(u64, u64), Trouble> {
        let files = items.iter().filter(|e| !e.is_dir || e.unclear());
        let mut sum = files.fold((0, 0), |(n, size), e| (n + 1, size + e.size));
        let known = items.iter().filter(|e| e.is_dir && !e.unclear());
        let dirs: Vec<_> = known.map(|e| &*e.path).collect();
        if !dirs.is_empty() || items.is_empty() {
            self.ls(id, &dirs, true, stop, |e| {
                sum = (sum.0 + 1, sum.1 + e.size);
            })?;
        }
        Ok(sum)
    }

    /// Writes these items, or everything if there are none, into the new folder `into`, each in
    /// the folders it was in, and reads all files again to compare them. Fails if `into` exists.
    pub fn restore(
        &self,
        id: &str,
        items: &[Entry],
        into: &Path,
        stop: &AtomicBool,
    ) -> Result<Missing, Trouble> {
        DirBuilder::new().mode(0o700).create(into)?;
        let include: Vec<_> = items.iter().map(|e| pattern(&e.path)).collect();
        let mut args = ["restore", "--no-lock", "--verify", "--target"]
            .map(OsStr::new)
            .to_vec();
        args.push(into.as_os_str());
        for p in &include {
            args.extend([OsStr::new("--include"), OsStr::new(p)]);
        }
        args.extend([OsStr::new("--"), OsStr::new(id)]);
        let mut missing = Missing::default();
        let r = self.run(&args, stop, |errors, l| {
            if let Some(what) = l.strip_prefix("ignoring error for ").filter(|_| errors) {
                missing.add(what.into());
            }
        });
        match r {
            // What could be restored is there, and the rest is known.
            Err(Trouble::Other(_)) if missing.count > 0 => Ok(missing),
            Err(e) => {
                // Only if nothing was written: it takes away empty folders.
                let _ = fs::remove_dir(into);
                Err(e)
            }
            Ok(_) => Ok(missing),
        }
    }

    /// Reads and compares all of the backup.
    pub fn check(&self, stop: &AtomicBool) -> Result<(), Trouble> {
        let args = ["check", "--read-data"].map(OsStr::new);
        self.run_locked(&args, stop, |_, _| {}).map(|_| ())
    }
}

/// Where the user finds a restored item: `restic` keeps the folders above it.
pub fn restored(into: &Path, item: &str) -> PathBuf {
    let plain = Path::new(item).components();
    let plain = plain.filter(|c| matches!(c, Component::Normal(_)));
    into.join(plain.collect::<PathBuf>())
}

#[test]
fn patterns_match_only_themselves() {
    assert_eq!(pattern("/a/we[i]r*d?\\"), r"/a/we\[i\]r\*d\?\\");
    assert_eq!(pattern("/b\u{fffd}d"), "/b?d");
}

#[test]
fn says_why() {
    let t = |s| why(s, Some(1));
    assert_eq!(
        t("Fatal: wrong password or no key found\n"),
        Trouble::WrongPassword
    );
    assert_eq!(
        t("Fatal: unable to save: write /x: no space left on device\n"),
        Trouble::Full
    );
    assert_eq!(t("one\nFatal: two\nthree\n"), Trouble::Other("two".into()));
    assert_eq!(t(""), Trouble::Other("restic ended with Some(1)".into()));
}

#[test]
fn never_a_part_of_itself() {
    let f = [PathBuf::from("/h/me"), PathBuf::from("/d/x")];
    assert!(within(&f, Path::new("/h/me/b")));
    assert!(within(&f, Path::new("/d")));
    assert!(!within(&f, Path::new("/h/mean")));
}
