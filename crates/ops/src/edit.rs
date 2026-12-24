//! Files of a server that are open in a program here.
//!
//! Each one is a copy in a folder of its own that only the user can enter. When it was changed
//! here it goes back to the server, but only if the file there is still the one that was fetched
//! or agreed to. If not, the caller has to ask.
//!
//! In that folder are `copy/<name>`, the file itself, `about`, what is needed to go on after a
//! restart, and `lock`, held by the window that takes care of it. `about` is written when all has
//! arrived: without it nobody was ever given the file.
use crate::{far::*, *};
use remote::{Attrs, Kind as Sort, Sftp};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    hash::{DefaultHasher, Hasher},
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    sync::atomic::AtomicBool,
    time::Duration,
};

/// Up to this size the contents are compared. Above, only size and time, and that would miss a
/// change of the same length within the same second.
const SMALL: u64 = 1 << 20;

/// How a file on a server looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub size: u64,
    pub mtime: i64,
    hash: Option<u64>,
}

impl Look {
    fn new(a: &Attrs, small: Option<&[u8]>) -> Look {
        Look {
            size: a.size,
            mtime: a.mtime,
            hash: small.map(hash),
        }
    }
    fn same(&self, o: &Look) -> bool {
        let equal = match (self.hash, o.hash) {
            (Some(a), Some(b)) => a == b,
            _ => self.mtime == o.mtime,
        };
        self.size == o.size && equal
    }
}

fn hash(b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(b);
    h.finish()
}

/// How the copy looks: number, size and time.
pub type Sig = (u64, u64, i64, i64);

fn sig(m: &fs::Metadata) -> Sig {
    (m.ino(), m.size(), m.mtime(), m.mtime_nsec())
}

pub enum Put {
    Done,
    /// Nothing was sent: on the server it is not the file any more that was fetched. `None` if
    /// there is none.
    Differs(Option<Look>),
}

pub struct Edit {
    dir: PathBuf,
    name: OsString,
    far: PathBuf,
    /// The file on the server when both were last the same. `None`: there should be none.
    was: Option<Look>,
    /// The copy at that time.
    sent: Sig,
    _lock: File,
}

/// Both as they are now, or `None` if there is no such file.
fn look(files: &Sftp, p: &Path, stop: &AtomicBool) -> io::Result<Option<(Attrs, Look)>> {
    let a = match files.stat(p, stop) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        a => a?,
    };
    if a.kind() != Sort::File {
        return Err(msg("on the server it is not a regular file"));
    }
    let small = (a.size <= SMALL)
        .then(|| files.part(p, 0, a.size as usize, stop))
        .transpose()?;
    Ok(Some((a, Look::new(&a, small.as_deref()))))
}

/// Brings the file into a new one here. Gives how both look.
fn bring(
    files: &Sftp,
    from: &Path,
    a: &Attrs,
    to: &Path,
    stop: &AtomicBool,
    bytes: &Bytes,
) -> io::Result<(Look, Sig)> {
    bytes.moved.store(0, Ordering::Relaxed);
    bytes.size.store(a.size, Ordering::Relaxed);
    let how = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    files.fetch(from, a, 0, stop, |at, data| {
        how.write_all_at(data, at)?;
        bytes.moved.fetch_add(data.len() as u64, Ordering::Relaxed);
        Ok(())
    })?;
    how.sync_all()?;
    let mut small = vec![0; a.size.min(SMALL + 1) as usize];
    how.read_exact_at(&mut small, 0)?;
    let small = (a.size <= SMALL).then_some(&*small);
    Ok((Look::new(a, small), sig(&how.metadata()?)))
}

impl Edit {
    /// Fetches a file of a server into a new folder in `root`.
    pub fn fetch(root: &Path, far: &Path, stop: &AtomicBool, bytes: &Bytes) -> io::Result<Edit> {
        let (files, path) = remote::for_copying(far)?;
        let name = path.file_name().ok_or_else(|| msg("no file name"))?;
        // What is written back must not take the place of a link.
        let real = files.real(&path, stop)?;
        let a = files.stat(&real, stop)?;
        if a.kind() != Sort::File {
            return Err(msg("it is not a regular file"));
        }
        let (server, _) = remote::split(far).ok_or(io::ErrorKind::InvalidInput)?;
        let private = |p: &Path| DirBuilder::new().mode(0o700).recursive(true).create(p);
        private(root)?;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        let dir = root.join(random_hex()?);
        DirBuilder::new().mode(0o700).create(&dir)?;
        let made = (|| {
            let lock = File::create_new(dir.join("lock"))?;
            lock.lock()?;
            private(&dir.join("copy"))?;
            let copy = dir.join("copy").join(name);
            let (was, sent) = bring(&files, &real, &a, &copy, stop, bytes)?;
            let e = Edit {
                dir: dir.clone(),
                name: name.to_owned(),
                far: remote::at(&server, &real),
                was: Some(was),
                sent,
                _lock: lock,
            };
            e.save()?;
            Ok(e)
        })();
        if made.is_err() {
            let _ = fs::remove_dir_all(&dir); // just made, nobody knows of it
        }
        made
    }

    /// Those left from earlier that no other window takes care of. Folders of downloads that
    /// never finished are removed.
    pub fn all(root: &Path) -> io::Result<Vec<Edit>> {
        let dirs = match fs::read_dir(root) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            d => d?,
        };
        let mut all = vec![];
        for d in dirs.flatten() {
            let dir = d.path();
            let Ok(lock) = File::open(dir.join("lock")) else {
                continue;
            };
            if lock.try_lock().is_err() {
                continue;
            }
            match fs::read(dir.join("about")) {
                Ok(text) => match Edit::parse(dir.clone(), &text, lock) {
                    Some(e) => all.push(e),
                    None => eprintln!("not understood, left alone: {}", dir.display()),
                },
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let _ = fs::remove_dir_all(&dir);
                }
                Err(e) => eprintln!("can't read what {} is: {e}", dir.display()),
            }
        }
        Ok(all)
    }

    /// Fields end with a zero byte, because paths can hold anything else.
    fn save(&self) -> io::Result<()> {
        let was = self.was.map_or(String::new(), |w| {
            let hash = w.hash.map_or("-".into(), |h| h.to_string());
            format!("{} {} {hash}", w.size, w.mtime)
        });
        let (ino, size, sec, nsec) = self.sent;
        let mut out = b"1\0".to_vec();
        for f in [
            self.far.as_os_str().as_bytes(),
            self.name.as_bytes(),
            was.as_bytes(),
            format!("{ino} {size} {sec} {nsec}").as_bytes(),
        ] {
            out.extend_from_slice(f);
            out.push(0);
        }
        let new = self.dir.join("about.new");
        let mut f = File::create(&new)?;
        f.write_all(&out)?;
        f.sync_all()?;
        fs::rename(new, self.dir.join("about"))
    }

    fn parse(dir: PathBuf, text: &[u8], lock: File) -> Option<Edit> {
        let f: Vec<&[u8]> = text.split(|b| *b == 0).collect();
        let [b"1", far, name, was, sent, b""] = f[..] else {
            return None;
        };
        let words = |b| Some(std::str::from_utf8(b).ok()?.split(' ').collect::<Vec<_>>());
        let was = match words(was)?[..] {
            [""] => None,
            [size, mtime, hash] => Some(Look {
                size: size.parse().ok()?,
                mtime: mtime.parse().ok()?,
                hash: match hash {
                    "-" => None,
                    h => Some(h.parse().ok()?),
                },
            }),
            _ => return None,
        };
        let sent = match words(sent)?[..] {
            [a, b, c, d] => (
                a.parse().ok()?,
                b.parse().ok()?,
                c.parse().ok()?,
                d.parse().ok()?,
            ),
            _ => return None,
        };
        let (far, name) = (path(far.to_vec()), OsStr::from_bytes(name).to_owned());
        valid_name(&name).ok()?;
        remote::split(&far)?;
        Some(Edit {
            dir,
            name,
            far,
            was,
            sent,
            _lock: lock,
        })
    }

    /// Where it belongs, as this program names files of a server.
    pub fn far(&self) -> &Path {
        &self.far
    }

    /// The copy here.
    pub fn file(&self) -> PathBuf {
        self.dir.join("copy").join(&self.name)
    }

    /// Something here is not on the server yet. While a program saves, the file can be missing
    /// for a moment; that is no change.
    pub fn is_changed(&self) -> bool {
        self.unsent().is_some()
    }

    /// The same, with how it looks, to tell one change from the next.
    pub fn unsent(&self) -> Option<Sig> {
        let m = self.file().symlink_metadata().ok()?;
        Some(sig(&m)).filter(|s| *s != self.sent)
    }

    /// Other files that a program, or the user, has put beside the copy.
    pub fn others(&self) -> usize {
        fs::read_dir(self.dir.join("copy")).map_or(0, |d| {
            d.flatten().filter(|e| e.file_name() != self.name).count()
        })
    }

    /// How long ago it was opened or sent.
    pub fn idle(&self) -> Duration {
        let m = fs::metadata(self.dir.join("about")).and_then(|m| m.modified());
        m.map_or(Duration::ZERO, |t| t.elapsed().unwrap_or_default())
    }

    /// Fetches it again if the file on the server is another one now. What was changed here
    /// stays as it is.
    pub fn renew(&mut self, stop: &AtomicBool, bytes: &Bytes) -> io::Result<()> {
        let (files, path) = remote::for_copying(&self.far)?;
        let Some((a, now)) = look(&files, &path, stop)? else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "it is not on the server any more",
            ));
        };
        let there = self.file().symlink_metadata().is_ok();
        if self.is_changed() || (there && self.was.is_some_and(|w| w.same(&now))) {
            return self.save(); // for `idle`
        }
        let new = self.dir.join("new");
        let _ = fs::remove_file(&new); // from a try that was cut off
        let r = bring(&files, &path, &a, &new, stop, bytes).and_then(|got| {
            if self.is_changed() {
                return Err(msg("it was changed here meanwhile"));
            }
            fs::rename(&new, self.file())?;
            Ok(got)
        });
        if r.is_err() {
            let _ = fs::remove_file(&new);
        }
        let (was, sent) = r?;
        (self.was, self.sent) = (Some(was), sent);
        self.save()
    }

    /// The user has seen that the file on the server is this one, and wants it replaced.
    pub fn accept(&mut self, there: Option<Look>) {
        self.was = there;
    }

    /// From now on it belongs beside the file on the server, under a name that is free.
    pub fn beside(&mut self, stop: &AtomicBool) -> io::Result<()> {
        let (files, path) = remote::for_copying(&self.far)?;
        let name = path.file_name().ok_or_else(|| msg("no file name"))?;
        for k in 1.. {
            let new = keep_name(name, k);
            if !files.exists(&path.with_file_name(&new), stop)? {
                self.far.set_file_name(new);
                self.was = None;
                break;
            }
        }
        Ok(())
    }

    /// Removes the copy here, with everything beside it, for good.
    pub fn remove(&self) -> io::Result<()> {
        fs::remove_dir_all(&self.dir)
    }
}

impl Ops {
    /// Sends the copy to its place, if the file there is still the one it was made from.
    ///
    /// It is put together beside and then replaces the old one in one step. Where that is not
    /// possible, or would give the file to another owner, it is written into the old one.
    ///
    /// Call it some time after the last change: drives count time in steps of some milliseconds,
    /// and a second change of the same length in the same step is not seen.
    pub fn put(&mut self, e: &mut Edit, stop: &AtomicBool) -> io::Result<Put> {
        let how = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let from = File::from(rfs::open(e.file(), how, Mode::empty())?);
        let m = from.metadata()?;
        if !m.is_file() {
            return Err(msg("the copy here is not a regular file any more"));
        }
        let small = match m.len() <= SMALL {
            true => {
                let mut b = vec![0; m.len() as usize];
                give(&from, 0, &mut b, &e.far)?;
                Some(b)
            }
            false => None,
        };
        let (files, to) = remote::for_copying(&e.far)?;
        not_the_top(&to)?;
        let now = look(&files, &to, stop)?;
        let mine = small.as_deref().map(hash);
        if let Some((_, l)) = now.filter(|n| mine.is_some() && n.1.hash == mine) {
            if l.size == m.len() {
                // Nothing to do. It may have arrived the last time, and only the answer was lost.
                return e.settle(l, &m);
            }
        }
        let same = match (&e.was, &now) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same(&b.1),
            _ => false,
        };
        if !same {
            return Ok(Put::Differs(now.map(|n| n.1)));
        }
        let old = now.map(|n| n.0);
        if old.is_some() {
            // Replacing needs only the folder, but a file that is protected should stay.
            files.may_write(&to, stop)?;
        }
        let stage = format!("{STAGE}{}", random_hex()?);
        let shown = e.far.with_file_name(&stage);
        let id = self.begin("upload", &e.far, &e.far, &shown)?;
        let send = Send {
            files: &files,
            from: &from,
            m: &m,
            to: &to,
            stage: to.with_file_name(&stage),
            old,
            shown: &e.far,
            stop,
        };
        let r = send.run();
        let clean = remove_stage(&shown);
        match r {
            Ok(Ok(a)) => {
                if !clean {
                    self.sweep_later(id);
                }
                self.finish(id, &e.far, None, None)?;
                e.settle(Look::new(&a, small.as_deref()), &m)
            }
            Ok(Err(())) => {
                self.state(id, if clean { "failed" } else { "litter" });
                Ok(Put::Differs(look(&files, &to, stop)?.map(|n| n.1)))
            }
            Err(e) => Err(self.failed(id, false, clean, e)),
        }
    }
}

impl Edit {
    fn settle(&mut self, there: Look, m: &fs::Metadata) -> io::Result<Put> {
        (self.was, self.sent) = (Some(there), sig(m));
        self.save()?;
        Ok(Put::Done)
    }
}

struct Send<'a> {
    files: &'a Sftp,
    from: &'a File,
    m: &'a fs::Metadata,
    to: &'a Path,
    stage: PathBuf,
    old: Option<Attrs>,
    shown: &'a Path,
    stop: &'a AtomicBool,
}

impl Send<'_> {
    /// Gives how the new file looks, or `Err(())` if another one has come to its place.
    fn run(&self) -> io::Result<Result<Attrs, ()>> {
        let (files, stop) = (self.files, self.stop);
        let mode = self.old.and_then(|a| a.mode).unwrap_or(0o666) & 0o777;
        let like = Attrs {
            size: self.m.len(),
            mode: Some(mode),
            mtime: self.m.mtime(),
            owner: None,
        };
        let read = |at: u64, buf: &mut [u8]| give(self.from, at, buf, self.shown);
        if !self.apart()? {
            if !self.is_there()? {
                return Ok(Err(()));
            }
            files
                .overwrite(self.to, &like, stop, read)
                .and_then(|_| self.still())
                .map_err(|e| {
                    let why = "The file on the server may be incomplete now, the copy here is not";
                    io::Error::new(e.kind(), format!("{e}. {why}"))
                })?;
            return Ok(Ok(files.stat(self.to, stop)?));
        }
        let new = self.stage.join("new");
        files.send(&new, &like, 0, stop, read, |_| ())?;
        self.still()?;
        let mut a = files.stat(&new, stop)?;
        if self.old.is_some() && a.mode.is_some_and(|m| m & 0o777 != mode) {
            // The server takes some away from every new file.
            let r = files.set_modes(&[(new.clone(), mode)], stop);
            r.into_iter().try_for_each(|r| r.map(drop))?;
            a = files.stat(&new, stop)?;
        }
        if self.old.is_none() {
            return Ok(files.rename(&new, self.to, stop)?.then_some(a).ok_or(()));
        }
        // ponytail: SFTP can't look and replace in one step, so a change in the moment between
        // these two is not noticed.
        if !self.is_there()? {
            return Ok(Err(()));
        }
        files.replace(&new, self.to, stop)?;
        Ok(Ok(a))
    }

    /// Makes our folder beside, if the new file can be made in it without changing its owner.
    fn apart(&self) -> io::Result<bool> {
        let make = || self.files.make_dir(&self.stage, 0o700, self.stop);
        let Some(old) = self.old else {
            return make().map(|()| true);
        };
        if !self.files.replaces() {
            return Ok(false);
        }
        match make() {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
            r => r?,
        }
        let owner = self.files.stat(&self.stage, self.stop)?.owner;
        Ok(owner.is_none() || old.owner.is_none() || owner == old.owner)
    }

    /// Is the old file still in its place?
    fn is_there(&self) -> io::Result<bool> {
        let looks = |a: &Attrs| (a.kind(), a.size, a.mtime);
        match self.files.stat(self.to, self.stop) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            r => Ok(Some(looks(&r?)) == self.old.as_ref().map(looks)),
        }
    }

    /// Fails if the copy here was changed while it was read.
    fn still(&self) -> io::Result<()> {
        match sig(&self.from.metadata()?) == sig(self.m) {
            true => Ok(()),
            false => Err(changed(self.shown)),
        }
    }
}
