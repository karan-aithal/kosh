//! Carries out a reviewed sorting. Each move is in the journal before it happens, like every other
//! action, so undo, the history and the repair after a crash know it. The moves themselves are
//! those of `organizer`: they never leave the drive and never replace anything.
//!
//! In the journal: kind "sort" for a file and "sort folder" for a folder that was made for one.
//! `a` and `b` are whole paths as they were then, `stage` is where the drive was mounted and
//! `drive` is its identity: it may be mounted elsewhere when the move is taken back.
use crate::{blob, db, io_err, msg, path, Ops};
use organizer::{At, Drive, Move};
use rusqlite::{params, Transaction, TransactionBehavior};
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc,
    },
};

/// So many groups of files are written into the journal at once. Each time waits for the disk.
const AT_ONCE: usize = 32;

/// How a sorting went.
#[derive(Debug, Default)]
pub struct Tidied {
    /// For `undo_group`. Nothing if nothing was moved.
    pub group: Option<i64>,
    pub moved: usize,
    /// Files that stayed, and why.
    pub left: Vec<(PathBuf, String)>,
    /// The user stopped it.
    pub stopped: bool,
    /// Why it could not go on.
    pub problem: Option<String>,
}

/// A drive that was looked up, by its identity and where it was.
pub(crate) type Known = (String, PathBuf, Arc<Drive>);

/// One line of the journal.
pub(crate) struct Line {
    pub id: i64,
    pub folder: bool,
    pub a: PathBuf,
    pub b: PathBuf,
    pub mark: String,
    pub mount: PathBuf,
    pub drive: String,
}

impl Line {
    /// On its drive.
    fn to_move(&self) -> io::Result<Move> {
        let on = |p: &Path| p.strip_prefix(&self.mount).map(Path::to_owned);
        let ends = on(&self.a).ok().zip(on(&self.b).ok());
        let m = ends.and_then(|(a, b)| Move::from_mark(a, b, &self.mark));
        m.ok_or_else(|| msg("this entry of the journal is damaged"))
    }
}

struct Run<'a> {
    drive: &'a Drive,
    uuid: &'a str,
    mount: &'a Path,
    group: Option<i64>,
    /// Folders that are in the journal already.
    made: HashSet<PathBuf>,
}

impl Run<'_> {
    /// Writes down what is about to happen.
    fn write(&mut self, t: &Transaction, kind: &str, m: (&Path, &Path, &str)) -> io::Result<i64> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let (a, b) = (self.mount.join(m.0), self.mount.join(m.1));
        db(t.execute(
            "INSERT INTO journal(kind,a,b,stage,sig,state,grp,at,drive)
             VALUES(?1,?2,?3,?4,?5,'intent',?6,?7,?8)",
            params![
                kind,
                blob(&a),
                blob(&b),
                blob(self.mount),
                m.2,
                self.group,
                now,
                self.uuid
            ],
        ))?;
        let id = t.last_insert_rowid();
        if self.group.is_none() {
            db(t.execute("UPDATE journal SET grp=id WHERE id=?1", [id]))?;
            self.group = Some(id);
        }
        Ok(id)
    }
}

type Group<'a> = (&'a [Move], Vec<i64>);

impl Ops {
    /// Moves these files on the drive that is mounted at `mount`. Files that belong together are
    /// one group: all of them move, or none. `stop` ends it after the group that is under way.
    /// An error means that nothing was moved at all.
    pub fn tidy(
        &mut self,
        uuid: &str,
        mount: &Path,
        groups: &[Vec<Move>],
        stop: &AtomicBool,
        done: &AtomicUsize,
    ) -> io::Result<Tidied> {
        if let Some(p) = &self.problem {
            return Err(io_err(p));
        }
        let drive = Drive::open(mount)?;
        let mut out = Tidied::default();
        let Some(first) = groups.iter().flatten().next() else {
            return Ok(out);
        };
        // In the folder that is there already.
        let mut near = first.to.parent().unwrap_or(Path::new(""));
        while !near.as_os_str().is_empty() && !drive.is_there(near)? {
            near = near.parent().unwrap_or(Path::new(""));
        }
        drive.probe(near).map_err(|e| {
            io_err(format!(
                "Sorting isn't available on this drive, because it can't guarantee safe moves: {e}"
            ))
        })?;
        db(self
            .db
            .execute("UPDATE journal SET turn=NULL WHERE turn IS NOT NULL", []))?;
        let mut run = Run {
            drive: &drive,
            uuid,
            mount,
            group: None,
            made: HashSet::new(),
        };
        for batch in groups.chunks(AT_ONCE) {
            if stop.load(Relaxed) {
                out.stopped = true;
                break;
            }
            if let Err(e) = self.batch(&mut run, batch, stop, done, &mut out) {
                out.problem = Some(crate::why(&e));
                break;
            }
        }
        out.group = run.group;
        if out.moved == 0 && out.problem.is_none() {
            // Takes away the folders that were made for nothing.
            if let Some(g) = out.group.take() {
                let _ = self.undo_group(g);
            }
        }
        Ok(out)
    }

    fn batch(
        &mut self,
        run: &mut Run,
        batch: &[Vec<Move>],
        stop: &AtomicBool,
        done: &AtomicUsize,
        out: &mut Tidied,
    ) -> io::Result<()> {
        let now = TransactionBehavior::Immediate;
        let t = db(self.db.transaction_with_behavior(now))?;
        let (mut folders, mut going): (Vec<(i64, PathBuf)>, Vec<Group>) = (vec![], vec![]);
        for group in batch {
            // What is taken now is never tried, so one file under both names can only be a move
            // that was cut off.
            let taken = |m: &Move| run.drive.is_there(&m.to).unwrap_or(false);
            if group.iter().any(taken) {
                let why = "the folder has something with this name already";
                leave(group, why, out);
                done.fetch_add(group.len(), Relaxed);
                continue;
            }
            let mut ids = vec![];
            for m in group {
                let folder = m.to.parent().unwrap_or(Path::new(""));
                for new in run.drive.missing(folder).unwrap_or_default() {
                    if run.made.insert(new.clone()) {
                        let id = run.write(&t, "sort folder", (&new, &new, ""))?;
                        folders.push((id, new));
                    }
                }
                ids.push(run.write(&t, "sort", (&m.from, &m.to, &m.mark()))?);
            }
            going.push((group, ids));
        }
        db(t.commit())?;

        let mut ends = vec![];
        for (group, ids) in going {
            if stop.load(Relaxed) {
                out.stopped = true;
                ends.extend(ids.into_iter().map(|id| (id, "aborted")));
                continue;
            }
            ends.extend(together(run.drive, group, ids, out));
            done.fetch_add(group.len(), Relaxed);
        }
        for (id, folder) in folders {
            let there = run.drive.is_there(&folder).unwrap_or(true);
            ends.push((id, if there { "done" } else { "aborted" }));
        }
        let t = db(self.db.transaction_with_behavior(now))?;
        for (id, state) in ends {
            let set = "UPDATE journal SET state=?1 WHERE id=?2";
            db(t.execute(set, params![state, id]))?;
        }
        db(t.commit())
    }

    /// The drive of this entry, wherever it is mounted now.
    fn drive_of(&mut self, l: &Line) -> io::Result<Arc<Drive>> {
        if let Some((uuid, mount, d)) = &self.drive {
            if (uuid, mount) == (&l.drive, &l.mount) {
                return Ok(d.clone());
            }
        }
        let at = if l.drive.is_empty() {
            l.mount.clone()
        } else {
            let all = organizer::drives()?.into_iter();
            let mut all: Vec<_> = all.filter(|d| d.uuid == l.drive).collect();
            // It can be mounted twice.
            all.sort_by_key(|d| d.path != l.mount);
            let first = all.into_iter().next();
            first
                .ok_or_else(|| msg("the drive of these files is not connected"))?
                .path
        };
        let d = Arc::new(Drive::open(&at)?);
        self.drive = Some((l.drive.clone(), l.mount.clone(), d.clone()));
        Ok(d)
    }

    fn line(&self, id: i64) -> io::Result<Line> {
        db(self.db.query_row(
            "SELECT kind,a,b,sig,stage,drive FROM journal WHERE id=?1",
            [id],
            |r| {
                let kind: String = r.get(0)?;
                Ok(Line {
                    id,
                    folder: kind == "sort folder",
                    a: path(r.get(1)?),
                    b: path(r.get(2)?),
                    mark: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    mount: path(r.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default()),
                    drive: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                })
            },
        ))
    }

    /// Takes one entry back, or does it again without a `turn`. Says nothing about a folder: one
    /// with other files in it stays, and that is no failure.
    pub(crate) fn sort_again(&mut self, id: i64, turn: Option<i64>) -> io::Result<String> {
        let l = self.line(id)?;
        let drive = self.drive_of(&l)?;
        let (word, way, end, old) = match turn {
            Some(_) => ("undo", "undoing", "undone", "done"),
            None => ("redo", "redoing", "done", "undone"),
        };
        let set = |state: &str| {
            db(self.db.execute(
                "UPDATE journal SET state=?1, turn=?2 WHERE id=?3",
                params![state, turn.filter(|_| state == end), id],
            ))
        };
        if l.folder {
            if turn.is_some() {
                let folder = l.a.strip_prefix(&l.mount).map_err(io::Error::other)?;
                drive.remove_empty(folder)?;
            }
            // Doing it again makes it when a file needs it.
            set(end)?;
            return Ok(String::new());
        }
        let m = l.to_move()?;
        set(way)?;
        let r = match turn {
            Some(_) => drive.go_back(&m),
            None => drive.go(&m),
        };
        let want = if turn.is_some() { At::From } else { At::To };
        // It may have arrived although something failed after that.
        let arrived = r.is_ok() || drive.find(&m).is_ok_and(|at| at == want);
        set(if arrived { end } else { old })?;
        let now = if turn.is_some() { &l.b } else { &l.a };
        match r {
            Err(e) if !arrived => Err(msg(match e.kind() {
                io::ErrorKind::NotFound => {
                    format!(
                        "{} is no longer there, so {word} was refused",
                        now.display()
                    )
                }
                _ => format!("{}: {word} was refused, because {e}", now.display()),
            })),
            _ => Ok(format!("sort {}", l.a.display())),
        }
    }

    /// After a crash: where is each file? With `states` those that were under way then, or whose
    /// drive was not connected after it.
    pub(crate) fn settle_sorted(&mut self, states: &[&str]) -> io::Result<Vec<String>> {
        let list = states.iter().map(|s| format!("'{s}'"));
        let list = list.collect::<Vec<_>>().join(",");
        let ids: Vec<(i64, String)> = {
            let mut q = db(self.db.prepare(&format!(
                "SELECT id,state FROM journal
                 WHERE state IN ({list}) AND kind IN ('sort','sort folder') ORDER BY id"
            )))?;
            let it = db(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))))?;
            db(it.collect())?
        };
        let mut notes = vec![];
        if !ids.is_empty() && !states.contains(&"litter") {
            notes.push(
                "Sorting was interrupted. Every file is in its old or in its new folder. \
                 What was moved can be put back with Undo or in the history."
                    .into(),
            );
        }
        self.drive = None;
        for (id, state) in ids {
            let l = self.line(id)?;
            // Not begun, or it was being taken back or done again.
            let new = matches!(&state[..], "intent" | "litter");
            let end = match self.where_now(&l, state == "undoing") {
                Ok(At::To | At::Both) => "done",
                Ok(At::From) if new => "aborted",
                Ok(At::From) => "undone",
                Ok(At::Neither) => {
                    if !l.folder {
                        let (a, b) = (l.a.display(), l.b.display());
                        notes.push(format!(
                            "{a} was being sorted. It is neither there nor at {b} as it was then."
                        ));
                    }
                    "aborted"
                }
                // Later, when the drive is back.
                Err(_) if new => "litter",
                Err(_) => "adrift",
            };
            self.state(l.id, end);
        }
        self.drive = None;
        Ok(notes)
    }

    fn where_now(&mut self, l: &Line, undoing: bool) -> io::Result<At> {
        let drive = self.drive_of(l)?;
        if l.folder {
            let folder = l.a.strip_prefix(&l.mount).map_err(io::Error::other)?;
            return Ok(match drive.is_there(folder)? {
                true => At::To,
                false => At::From,
            });
        }
        let Ok(m) = l.to_move() else {
            return Ok(At::Neither);
        };
        match undoing {
            false => drive.finish(&m),
            true => Ok(match drive.finish(&m.back())? {
                At::To => At::From,
                At::From => At::To,
                at => at,
            }),
        }
    }
}

fn leave(group: &[Move], why: &str, out: &mut Tidied) {
    let all = group.iter().map(|m| (m.from.clone(), why.to_owned()));
    out.left.extend(all);
}

/// All files of the group, or none. How each entry ended.
fn together(
    drive: &Drive,
    group: &[Move],
    ids: Vec<i64>,
    out: &mut Tidied,
) -> Vec<(i64, &'static str)> {
    let mut failed = None;
    let mut there = 0;
    for m in group {
        match drive.go(m) {
            Ok(()) => there += 1,
            // It arrived, but something failed after that.
            Err(_) if drive.find(m).is_ok_and(|at| at == At::To) => there += 1,
            Err(e) => {
                failed = Some(match e.kind() {
                    io::ErrorKind::NotFound => "it is no longer there".to_owned(),
                    _ => crate::why(&e),
                });
                break;
            }
        }
    }
    let Some(why) = failed else {
        out.moved += group.len();
        return ids.into_iter().map(|id| (id, "done")).collect();
    };
    let mut ends = vec![];
    for (i, (m, id)) in group.iter().zip(ids).enumerate() {
        let back = i >= there || drive.go_back(m).is_ok();
        if back {
            leave(std::slice::from_ref(m), &why, out);
        } else {
            // Not where it belongs, but it can be found and undone.
            out.moved += 1;
        }
        ends.push((id, if back { "aborted" } else { "done" }));
    }
    ends
}
