//! The durable queue: jobs and their items live in the journal database, so work
//! that was cut short by a crash or a logout can be finished later.
//!
//! An item is marked `running` before the operation writes its journal row, and
//! the row names the item. Both go through one write-ahead log, in order, so after
//! a crash the journal tells whether a `running` item really finished.
use crate::part::lost;
use crate::{
    archive, blob, db, open_parent, path, present, sync, wait_while_paused, Limits, Ops, Policy,
    Report, SyncItem,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Copy,
    Move,
    Trash,
    Delete,
    /// A symbolic link in `dst` to each item.
    Link,
    /// Items in the trash go back to where they were.
    Restore,
    /// Items in the trash are deleted for good.
    Purge,
    /// Each archive into a new folder in `dst`.
    Extract,
    /// Several items of the folder `dst` into one new file there, which is the only item.
    Compress,
    /// Files that have a copy elsewhere, which is compared with them first. See `add_copies`.
    TrashCopy,
    /// Makes the folder `dst` like another. See `add_sync`.
    Sync,
}
const KINDS: [(Kind, &str); 11] = [
    (Kind::Copy, "copy"),
    (Kind::Move, "move"),
    (Kind::Trash, "trash"),
    (Kind::Delete, "delete"),
    (Kind::Link, "link"),
    (Kind::Restore, "restore"),
    (Kind::Purge, "purge"),
    (Kind::Extract, "extract"),
    (Kind::Compress, "compress"),
    (Kind::TrashCopy, "trash copy"),
    (Kind::Sync, "sync"),
];
const POLICIES: [(Policy, &str); 4] = [
    (Policy::Skip, "skip"),
    (Policy::KeepBoth, "both"),
    (Policy::Replace, "replace"),
    (Policy::Merge, "merge"),
];
fn text<T: PartialEq>(all: &[(T, &'static str)], x: &T) -> &'static str {
    all.iter().find(|(k, _)| k == x).map_or("", |(_, s)| s)
}
fn parse<T: Copy>(all: &[(T, &str)], s: &str) -> io::Result<T> {
    all.iter()
        .find(|(_, t)| *t == s)
        .map(|(k, _)| *k)
        .ok_or_else(|| crate::msg(format!("unknown queue entry {s:?}")))
}

/// Told to the caller while `run` works.
#[derive(Debug)]
pub enum Event {
    Step {
        kind: Kind,
        n: i64,
        total: i64,
        src: PathBuf,
        /// Empty if nothing goes anywhere.
        dst: PathBuf,
    },
    JobEnd {
        kind: Kind,
        done: i64,
        skipped: i64,
        failed: i64,
        cancelled: bool,
        notes: Vec<String>,
        /// Not moved to the trash because their drive has none. They are untouched, and
        /// counted as skipped.
        no_trash: Vec<PathBuf>,
    },
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// Items left over from an earlier run, waiting for the user to say resume.
    pub unfinished: i64,
    /// Items that failed and can be retried.
    pub failed: i64,
    /// Those of them that `go_on` takes up once their server is connected again.
    pub waiting: usize,
}

/// A copy or move that ended with the connection to a server.
struct Cut {
    job: i64,
    item: i64,
    /// All that it needs: which of them was lost is not known.
    servers: Vec<remote::Address>,
}

pub struct Queue {
    db: Connection,
    /// Two windows share the database; each runs only the jobs it owns.
    me: u32,
    /// Only in memory: after a new start nothing runs until the user asks for it.
    cut: Vec<Cut>,
}

struct Job {
    id: i64,
    kind: Kind,
    dst: PathBuf,
    /// Only for archives.
    how: Vec<Vec<u8>>,
    total: i64,
    finished: i64,
}
struct Item {
    id: i64,
    src: PathBuf,
    policy: Policy,
}

/// On start: nothing left over runs until the user asks for it.
pub(crate) fn restore(c: &Connection) -> rusqlite::Result<()> {
    c.execute("UPDATE jobs SET state='paused' WHERE state='queued'", [])?;
    Ok(())
}

impl Queue {
    pub fn open(ops: &Ops) -> io::Result<Queue> {
        // NORMAL is enough: a lost last write here only makes us look in the journal.
        let c = ops.store.connect("NORMAL")?;
        Ok(Queue {
            db: c,
            me: std::process::id(),
            cut: vec![],
        })
    }

    /// Takes these names out of the archives, or everything if there are none.
    pub fn extract(
        &mut self,
        archives: &[PathBuf],
        dst: &Path,
        limits: &Limits,
        wanted: &[Vec<u8>],
    ) -> io::Result<()> {
        let items: Vec<_> = archives
            .iter()
            .map(|a| (a.clone(), Policy::KeepBoth))
            .collect();
        let how = archive::write_how(limits, wanted);
        self.add_with(Kind::Extract, dst, &items, Some(&how))
    }

    /// Packs these items of the folder `dir` into a new file there.
    pub fn compress(&mut self, dir: &Path, names: &[OsString], archive: &OsStr) -> io::Result<()> {
        let how: Vec<_> = names.iter().map(|n| n.as_bytes().to_vec()).collect();
        let item = (dir.join(archive), Policy::KeepBoth);
        self.add_with(Kind::Compress, dir, &[item], Some(&how))
    }

    /// To the trash with the first file of each pair, if the second is there with the same
    /// contents when it is its turn.
    pub fn add_copies(&mut self, dir: &Path, pairs: &[(PathBuf, PathBuf)]) -> io::Result<()> {
        let go: HashSet<&PathBuf> = pairs.iter().map(|p| &p.0).collect();
        if pairs.iter().any(|p| go.contains(&p.1)) {
            return Err(crate::msg("of every file one copy has to stay"));
        }
        let items: Vec<_> = pairs.iter().map(|p| (p.0.clone(), Policy::Skip)).collect();
        let both = pairs.iter().flat_map(|p| [&p.0, &p.1]);
        let how: Vec<_> = both.map(|p| p.as_os_str().as_bytes().to_vec()).collect();
        self.add_with(Kind::TrashCopy, dir, &items, Some(&how))
    }

    /// Makes the folder `to` like `from`, but only what is on the list. What is to be removed has
    /// to come last: it stays if anything before it could not be done.
    pub fn add_sync(&mut self, from: &Path, to: &Path, list: &[SyncItem]) -> io::Result<()> {
        if !list.is_sorted_by_key(|i| i.from.is_none()) {
            return Err(crate::msg("what is removed has to come last"));
        }
        let how = sync::write_how(from, to, list)?;
        let item = |i: &SyncItem| match i.from {
            Some(_) => (from.join(&i.path), Policy::Replace),
            None => (to.join(&i.path), Policy::Skip),
        };
        let items: Vec<_> = list.iter().map(item).collect();
        self.add_with(Kind::Sync, to, &items, Some(&how))
    }

    /// Whether an item of this job was not done.
    fn missed(&self, job: i64) -> io::Result<bool> {
        db(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM items WHERE job=?1 AND state IN ('skipped','failed'))",
            [job],
            |r| r.get(0),
        ))
    }

    /// `dst` matters only for copy, move and link.
    pub fn add(&mut self, kind: Kind, dst: &Path, items: &[(PathBuf, Policy)]) -> io::Result<()> {
        self.add_with(kind, dst, items, None)
    }

    fn add_with(
        &mut self,
        kind: Kind,
        dst: &Path,
        items: &[(PathBuf, Policy)],
        how: Option<&[Vec<u8>]>,
    ) -> io::Result<()> {
        // No name has this byte in it.
        let how = how.map(|h| h.join(&0));
        let t = db(self.db.transaction())?;
        db(t.execute(
            "INSERT INTO jobs(kind,dst,state,owner,how) VALUES(?1,?2,'queued',?3,?4)",
            params![text(&KINDS, &kind), blob(dst), self.me, how],
        ))?;
        let job = t.last_insert_rowid();
        {
            let mut q =
                db(t.prepare("INSERT INTO items(job,src,policy,state) VALUES(?1,?2,?3,'todo')"))?;
            for (p, policy) in items {
                db(q.execute(params![job, blob(p), text(&POLICIES, policy)]))?;
            }
        }
        db(t.commit())
    }

    /// Lets work left over from an earlier run continue.
    pub fn resume(&mut self) -> io::Result<()> {
        db(self.db.execute(
            "UPDATE jobs SET state='queued', owner=?1 WHERE state='paused'",
            [self.me],
        ))?;
        Ok(())
    }

    /// Queues what a lost connection cut off, if its servers are connected again. Other failures
    /// wait for the user. Never a delete: what is there may have changed since it was confirmed.
    pub fn go_on(&mut self) -> io::Result<()> {
        let all = std::mem::take(&mut self.cut);
        let (now, later): (Vec<_>, _) = all
            .into_iter()
            .partition(|c| c.servers.iter().all(remote::is_open));
        self.cut = later;
        let t = db(self.db.transaction())?;
        for c in now {
            db(t.execute(
                "UPDATE items SET state='todo' WHERE id=?1 AND job=?2 AND state='failed'
                   AND job IN (SELECT id FROM jobs WHERE state='failed')",
                [c.item, c.job],
            ))?;
        }
        db(t.execute(
            "UPDATE jobs SET state='queued', owner=?1 WHERE state='failed'
               AND id IN (SELECT job FROM items WHERE state='todo')",
            [self.me],
        ))?;
        db(t.commit())
    }

    /// Queues the failed items again.
    pub fn retry(&mut self) -> io::Result<()> {
        self.cut.clear();
        let t = db(self.db.transaction())?;
        db(t.execute(
            "UPDATE items SET state='todo' WHERE state='failed'
               AND job IN (SELECT id FROM jobs WHERE state='failed')",
            [],
        ))?;
        db(t.execute(
            "UPDATE jobs SET state='queued', owner=?1 WHERE state='failed'",
            [self.me],
        ))?;
        db(t.commit())
    }

    /// Forgets left-over and failed work. Files are not touched.
    pub fn discard(&mut self) -> io::Result<()> {
        self.cut.clear();
        db(self.db.execute_batch(
            "BEGIN;
             DELETE FROM items WHERE job IN (SELECT id FROM jobs WHERE state IN ('paused','failed'));
             DELETE FROM jobs WHERE state IN ('paused','failed');
             COMMIT;",
        ))
    }

    pub fn status(&self) -> io::Result<Status> {
        let count = |job: &str, item: &str| {
            db(self.db.query_row(
                &format!(
                    "SELECT count(*) FROM items JOIN jobs ON jobs.id=items.job
                     WHERE jobs.state='{job}' AND items.state IN ({item})"
                ),
                [],
                |r| r.get(0),
            ))
        };
        Ok(Status {
            unfinished: count("paused", "'todo','running'")?,
            failed: count("failed", "'failed'")?,
            waiting: self.cut.len(),
        })
    }

    fn next_job(&mut self) -> io::Result<Option<Job>> {
        let row = db(self
            .db
            .query_row(
                "SELECT id,kind,dst,how FROM jobs WHERE state='queued' AND owner=?1 ORDER BY id LIMIT 1",
                [self.me],
                |r| {
                    let how: Option<Vec<u8>> = r.get(3)?;
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get(2)?, how))
                },
            )
            .optional())?;
        let Some((id, kind, dst, how)) = row else {
            return Ok(None);
        };
        let how = how.map_or(vec![], |h| h.split(|b| *b == 0).map(Vec::from).collect());
        let (kind, dst) = (parse(&KINDS, &kind)?, path(dst));
        self.reconcile(id, kind, &dst)?;
        let (total, finished) = db(self.db.query_row(
            "SELECT count(*), COALESCE(SUM(state!='todo'),0) FROM items WHERE job=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ))?;
        Ok(Some(Job {
            id,
            kind,
            dst,
            how,
            total,
            finished,
        }))
    }

    /// An item still marked `running` was cut short. Did it finish?
    fn reconcile(&mut self, job: i64, kind: Kind, dst: &Path) -> io::Result<()> {
        let row = db(self
            .db
            .query_row(
                "SELECT id,src FROM items WHERE job=?1 AND state='running'",
                [job],
                |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)),
            )
            .optional())?;
        let Some((id, src)) = row else { return Ok(()) };
        let logged: Option<String> = db(self
            .db
            .query_row(
                "SELECT state FROM journal WHERE item=?1 ORDER BY id DESC LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional())?;
        // Killed between the last rename and its journal entry: the source is
        // gone from a folder that is still there, and a move has arrived.
        let vanished = || {
            let src = path(src);
            // What a sync copies is not removed where it comes from.
            if kind == Kind::Sync && !src.starts_with(dst) {
                return false;
            }
            let gone = open_parent(&src).is_ok_and(|(d, n)| !present(&d, &n));
            let arrived = || {
                src.file_name()
                    .and_then(|n| open_parent(&dst.join(n)).ok())
                    .is_some_and(|(d, n)| present(&d, &n))
            };
            match kind {
                Kind::Copy | Kind::Link | Kind::Extract | Kind::Compress => false,
                Kind::Move => gone && arrived(),
                Kind::Trash
                | Kind::TrashCopy
                | Kind::Sync
                | Kind::Delete
                | Kind::Restore
                | Kind::Purge => gone,
            }
        };
        let state = match logged.as_deref() {
            Some("done" | "undone" | "final") => "done",
            Some("skipped") => "skipped",
            Some(_) if vanished() => "done",
            _ => "todo",
        };
        self.mark(id, state)
    }

    fn next_item(&mut self, job: i64) -> io::Result<Option<Item>> {
        let row = db(self
            .db
            .query_row(
                "SELECT id,src,policy FROM items WHERE job=?1 AND state='todo' ORDER BY id LIMIT 1",
                [job],
                |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get::<_, String>(2)?)),
            )
            .optional())?;
        let Some((id, src, policy)) = row else {
            return Ok(None);
        };
        let policy = parse(&POLICIES, &policy)?;
        self.mark(id, "running")?;
        Ok(Some(Item {
            id,
            src: path(src),
            policy,
        }))
    }

    fn mark(&self, item: i64, state: &str) -> io::Result<()> {
        db(self.db.execute(
            "UPDATE items SET state=?1 WHERE id=?2",
            params![state, item],
        ))?;
        Ok(())
    }

    /// Returns (done, skipped, failed). Only failed items are kept, for a retry.
    fn close(&mut self, job: i64, cancelled: bool) -> io::Result<(i64, i64, i64)> {
        let t = db(self.db.transaction())?;
        let n = db(t.query_row(
            "SELECT COALESCE(SUM(state='done'),0), COALESCE(SUM(state='skipped'),0),
                    COALESCE(SUM(state='failed'),0) FROM items WHERE job=?1",
            [job],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ))?;
        let keep = !cancelled && n.2 > 0;
        db(t.execute(
            "DELETE FROM items WHERE job=?1 AND (state!='failed' OR ?2)",
            params![job, !keep],
        ))?;
        if keep {
            db(t.execute("UPDATE jobs SET state='failed' WHERE id=?1", [job]))?;
        } else {
            db(t.execute("DELETE FROM jobs WHERE id=?1", [job]))?;
        }
        db(t.commit())?;
        if !keep {
            self.cut.retain(|c| c.job != job);
        }
        Ok(n)
    }
}

fn lock(q: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    q.lock().unwrap_or_else(|e| e.into_inner())
}

/// Works through the queue until it is empty. Call it on a worker thread, one at
/// a time. The queue is locked only for moments, so jobs can be added meanwhile.
/// Setting `stop` cancels the current job; `Ops::pause_flag` holds everything.
pub fn run(
    q: &Mutex<Queue>,
    ops: &mut Ops,
    stop: &AtomicBool,
    mut tell: impl FnMut(Event),
) -> io::Result<()> {
    let pause = ops.pause_flag();
    loop {
        let Some(job) = lock(q).next_job()? else {
            return Ok(());
        };
        stop.store(false, Ordering::Relaxed);
        let (mut n, mut notes, mut no_trash) = (job.finished, Vec::new(), Vec::new());
        let stays: HashMap<&[u8], &[u8]> = match job.kind {
            Kind::TrashCopy => {
                let pairs = job.how.as_chunks::<2>().0.iter();
                pairs.map(|[go, stays]| (&**go, &**stays)).collect()
            }
            _ => HashMap::new(),
        };
        let how = (job.kind == Kind::Sync).then(|| sync::read_how(&job.how, &job.dst));
        let (folders, looks) = how.flatten().unzip();
        let looks: HashMap<_, _> = looks.into_iter().flatten().collect();
        let (mut missed, mut stayed) = (lock(q).missed(job.id)?, 0);
        let cancelled = loop {
            wait_while_paused(&pause, stop);
            if stop.load(Ordering::Relaxed) {
                break true;
            }
            let Some(it) = lock(q).next_item(job.id)? else {
                break false;
            };
            n += 1;
            tell(Event::Step {
                kind: job.kind,
                n,
                total: job.total,
                src: it.src.clone(),
                dst: job.dst.clone(),
            });
            ops.job = Some((job.id, it.id));
            ops.bytes.size.store(0, Ordering::Relaxed);
            let moved = |r: Report| (r.dest.is_some(), r.warnings);
            let r = match job.kind {
                Kind::Copy => ops.copy(&it.src, &job.dst, it.policy, stop).map(moved),
                Kind::Move => ops.mv(&it.src, &job.dst, it.policy, stop).map(moved),
                Kind::Trash => ops.trash(&it.src).map(|_| (true, vec![])),
                Kind::TrashCopy => match stays.get(it.src.as_os_str().as_bytes()) {
                    Some(k) => ops
                        .trash_copy(&it.src, Path::new(OsStr::from_bytes(k)), stop)
                        .map(|_| (true, vec![])),
                    None => Err(crate::msg("which copy stays is not known")),
                },
                Kind::Sync if missed && it.policy == Policy::Skip => {
                    stayed += 1;
                    Ok((false, vec![]))
                }
                Kind::Sync => match &folders {
                    Some(f) => ops.sync_one(&it.src, f, &looks, stop).map(moved),
                    None => Err(crate::msg("the folders are not known")),
                },
                Kind::Delete if crate::far::is_far(&it.src) => {
                    ops.delete_far(&it.src, stop).map(|()| (true, vec![]))
                }
                Kind::Delete => ops.delete_permanently(&it.src).map(|()| (true, vec![])),
                Kind::Link => ops.link(&it.src, &job.dst).map(|_| (true, vec![])),
                Kind::Restore => ops.restore(&it.src, stop).map(moved),
                Kind::Purge => ops.purge(&it.src).map(|()| (true, vec![])),
                Kind::Extract => archive::read_how(&job.how)
                    .and_then(|(l, wanted)| ops.extract(&it.src, &job.dst, l, &wanted, stop))
                    .map(moved),
                Kind::Compress => {
                    let names = job.how.iter().cloned().map(OsString::from_vec);
                    let names: Vec<_> = names.collect();
                    let archive = it.src.file_name().unwrap_or_default();
                    ops.compress(&job.dst, &names, archive, stop).map(moved)
                }
            };
            ops.job = None;
            let state = match r {
                Ok((placed, warnings)) => {
                    notes.extend(warnings);
                    if placed {
                        "done"
                    } else {
                        "skipped"
                    }
                }
                Err(_) if stop.load(Ordering::Relaxed) => "todo",
                Err(e) => {
                    notes.push(format!("{}: {}", remote::shown(&it.src), crate::why(&e)));
                    // Trying again would not help: the user has to decide.
                    if job.kind == Kind::Trash && e.kind() == io::ErrorKind::Unsupported {
                        no_trash.push(it.src);
                        "skipped"
                    } else if job.kind == Kind::TrashCopy
                        || job.kind == Kind::Sync
                            && (e.raw_os_error().is_none()
                                || e.kind() == io::ErrorKind::Unsupported)
                    {
                        // Not offered for deleting either: that would not compare them.
                        "skipped"
                    } else {
                        let servers = [&it.src, &job.dst].into_iter();
                        let servers = servers.filter_map(|p| remote::split(p)).map(|s| s.0);
                        let servers: Vec<_> = servers.collect();
                        let copies = matches!(job.kind, Kind::Copy | Kind::Move);
                        if !servers.is_empty() && copies && lost(&e) {
                            lock(q).cut.push(Cut {
                                job: job.id,
                                item: it.id,
                                servers,
                            });
                        }
                        "failed"
                    }
                }
            };
            missed |= matches!(state, "skipped" | "failed");
            lock(q).mark(it.id, state)?;
        };
        if stayed > 0 {
            notes.push(format!(
                "Not everything could be copied, so {stayed} item(s) that should go stayed"
            ));
        }
        let (done, skipped, failed) = lock(q).close(job.id, cancelled)?;
        tell(Event::JobEnd {
            kind: job.kind,
            done,
            skipped,
            failed,
            cancelled,
            notes,
            no_trash,
        });
    }
}
