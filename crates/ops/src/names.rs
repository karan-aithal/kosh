//! Renames many items of one folder as one action: all of them, or none.
//!
//! The new name of one can be the old name of another, even in a circle. So each waits until its
//! name is free, and one of a circle goes to a name of its own in between. Every step is in the
//! journal before the first begins: kind "rename", and "rename step" for the name in between. What
//! goes wrong half way, and what was cut off, is taken back step by step.
use crate::{
    blob, db, far, io_err, lstat, msg, open_dir_path, path, present, rename_noreplace, sync,
    valid_name, why, Ops,
};
use rusqlite::{params, TransactionBehavior};
use rustix::{
    fd::OwnedFd,
    fs::{FileType, Stat},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io,
    path::Path,
};

/// One rename, in the direction it was first done.
struct Step {
    id: i64,
    from: OsString,
    to: OsString,
    mark: String,
    /// To the name in between.
    aside: bool,
}

/// Which item it is. The contents may change, that is no reason to refuse an undo.
fn mark(s: &Stat) -> String {
    let kind = FileType::from_raw_mode(s.st_mode).as_raw_mode();
    let time = (s.st_mtime, s.st_mtime_nsec);
    format!("{} {kind} {} {}.{}", s.st_ino, s.st_size, time.0, time.1)
}

/// By its number on the drive. Drives without numbers of their own (FAT) give new ones after they
/// were unplugged, then the rest has to be the same.
fn is(s: &Stat, old: &str) -> bool {
    let now = mark(s);
    let part = |m: &str| {
        m.split_once(' ')
            .map(|(n, rest)| (n.to_owned(), rest.to_owned()))
    };
    let (Some(a), Some(b)) = (part(&now), part(old)) else {
        return false;
    };
    a.0 == b.0 || a.1 == b.1
}

/// The order in which every name is free when it is needed: which item goes, and whether it goes
/// aside first or comes from there.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Straight,
    Aside,
    FromAside,
}

fn order(list: &[(&OsStr, &OsStr)], aside: impl Fn(usize) -> bool) -> Vec<(usize, Way)> {
    let at: HashMap<&OsStr, usize> = list.iter().enumerate().map(|(i, l)| (l.0, i)).collect();
    let mut seen = vec![false; list.len()];
    let mut out = vec![];
    for start in 0..list.len() {
        let (mut row, mut next) = (vec![], Some(start));
        // Each waits for the one that has its name now.
        while let Some(i) = next.filter(|i| !seen[*i]) {
            seen[i] = true;
            row.push(i);
            next = at.get(list[i].1).copied();
        }
        let circle = next == row.first().copied() && !row.is_empty();
        if circle || row.len() == 1 && aside(start) {
            out.push((row[0], Way::Aside));
            out.extend(row[1..].iter().rev().map(|&i| (i, Way::Straight)));
            out.push((row[0], Way::FromAside));
        } else {
            out.extend(row.iter().rev().map(|&i| (i, Way::Straight)));
        }
    }
    out
}

/// One after the other. Gives back how many were done, and what was wrong with the next.
fn carry<'a>(
    dir: &OwnedFd,
    steps: impl Iterator<Item = (&'a OsStr, &'a OsStr, &'a str)>,
) -> (usize, Option<io::Error>) {
    for (n, (from, to, mark)) in steps.enumerate() {
        let shown = from.to_string_lossy();
        let failed = match lstat(dir, from) {
            Ok(s) if is(&s, mark) => match rename_noreplace(dir, from, dir, to) {
                Ok(()) => continue,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    format!("“{}” is there already", to.to_string_lossy())
                }
                Err(e) => format!("“{shown}”: {}", why(&e)),
            },
            Ok(_) => format!("“{shown}” is another item now"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => format!("“{shown}” is not there"),
            Err(e) => format!("“{shown}”: {}", why(&e)),
        };
        return (n, Some(msg(failed)));
    }
    (usize::MAX, None)
}

impl Ops {
    /// Gives items of `folder` new names, from the first to the second of each pair. An error
    /// means that all have their old names, unless it says something else.
    pub fn rename_many(
        &mut self,
        folder: &Path,
        list: &[(OsString, OsString)],
    ) -> io::Result<usize> {
        if let Some(p) = &self.problem {
            return Err(io_err(p));
        }
        if far::is_far(folder) {
            return Err(msg("on a server only one item can be renamed at a time"));
        }
        let list: Vec<(&OsStr, &OsStr)> = list
            .iter()
            .filter(|l| l.0 != l.1)
            .map(|l| (&*l.0, &*l.1))
            .collect();
        if list.is_empty() {
            return Err(msg("no name would change"));
        }
        let old: HashSet<&OsStr> = list.iter().map(|l| l.0).collect();
        let new: HashSet<&OsStr> = list.iter().map(|l| l.1).collect();
        if old.len() < list.len() || new.len() < list.len() {
            return Err(msg("two items would have the same name"));
        }
        let dir = open_dir_path(folder)?;
        let mut stats = Vec::with_capacity(list.len());
        let mut case = HashSet::new();
        for (i, (from, to)) in list.iter().enumerate() {
            valid_name(from).and_then(|()| valid_name(to))?;
            let s = lstat(&dir, from)
                .map_err(|e| msg(format!("“{}”: {}", from.to_string_lossy(), why(&e))))?;
            if !old.contains(to) {
                match lstat(&dir, to) {
                    // On drives that take "A" and "a" for the same name it is this item itself.
                    Ok(t) if (t.st_dev, t.st_ino) == (s.st_dev, s.st_ino) => {
                        case.insert(i);
                    }
                    Ok(_) => {
                        return Err(msg(format!("“{}” is there already", to.to_string_lossy())))
                    }
                    Err(_) => {}
                }
            }
            stats.push(mark(&s));
        }
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        let aside = |i: usize| OsString::from(format!(".fm-rename-{}-{i}", now.as_nanos()));
        let steps = order(&list, |i| case.contains(&i)).into_iter();
        let mut steps: Vec<Step> = steps
            .map(|(i, way)| Step {
                id: 0,
                from: match way {
                    Way::FromAside => aside(i),
                    _ => list[i].0.to_owned(),
                },
                to: match way {
                    Way::Aside => aside(i),
                    _ => list[i].1.to_owned(),
                },
                mark: stats[i].clone(),
                aside: way == Way::Aside,
            })
            .collect();
        self.write_steps(folder, &mut steps, now.as_secs() as i64)?;
        let all: Vec<&Step> = steps.iter().collect();
        self.carry_out(&dir, &all, false, "aborted", "done", None)?;
        Ok(list.len())
    }

    fn write_steps(&mut self, folder: &Path, steps: &mut [Step], at: i64) -> io::Result<()> {
        let t = db(self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate))?;
        db(t.execute("UPDATE journal SET turn=NULL WHERE turn IS NOT NULL", []))?;
        let mut group = None;
        for s in steps {
            db(t.prepare_cached(
                "INSERT INTO journal(kind,a,b,stage,sig,state,grp,at)
                 VALUES(?1,?2,?3,?4,?5,'intent',?6,?7)",
            )
            .and_then(|mut q| {
                q.execute(params![
                    if s.aside { "rename step" } else { "rename" },
                    blob(&folder.join(&s.from)),
                    blob(&folder.join(&s.to)),
                    blob(folder),
                    s.mark,
                    group,
                    at
                ])
            }))?;
            s.id = t.last_insert_rowid();
            if group.is_none() {
                db(t.execute("UPDATE journal SET grp=id WHERE id=?1", [s.id]))?;
                group = Some(s.id);
            }
        }
        db(t.commit())
    }

    fn mark_all(&mut self, ids: &[(i64, &str)], turn: Option<i64>) -> io::Result<()> {
        let t = db(self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate))?;
        for (id, state) in ids {
            db(
                t.prepare_cached("UPDATE journal SET state=?1, turn=?2 WHERE id=?3")
                    .and_then(|mut q| q.execute(params![state, turn, id])),
            )?;
        }
        db(t.commit())
    }

    /// Does the steps, which are in the journal as under way, in this order. If one fails, those
    /// before it are taken back. `old` and `end` are the states before and after; `back` turns
    /// each step round.
    fn carry_out(
        &mut self,
        dir: &OwnedFd,
        steps: &[&Step],
        back: bool,
        old: &str,
        end: &str,
        turn: Option<i64>,
    ) -> io::Result<()> {
        let ends = |s: &Step, back: bool| match back {
            true => (s.to.clone(), s.from.clone()),
            false => (s.from.clone(), s.to.clone()),
        };
        let pairs: Vec<_> = steps.iter().map(|s| ends(s, back)).collect();
        let (n, failed) = carry(
            dir,
            pairs
                .iter()
                .zip(steps)
                .map(|(p, s)| (&*p.0, &*p.1, &*s.mark)),
        );
        sync(dir);
        let failed = match failed {
            Some(e) => e,
            None => {
                let ids: Vec<_> = steps.iter().map(|s| (s.id, end)).collect();
                match self.mark_all(&ids, turn) {
                    Ok(()) => return Ok(()),
                    // Without that it could never be undone.
                    Err(e) => e,
                }
            }
        };
        let mut ids: Vec<_> = steps.iter().map(|s| (s.id, old)).collect();
        let mut stuck = 0;
        for i in (0..n.min(steps.len())).rev() {
            let (from, to) = &pairs[i];
            let one = [(&**to, &**from, &*steps[i].mark)];
            if carry(dir, one.into_iter()).1.is_some() {
                ids[i].1 = end;
                stuck += 1;
            }
        }
        sync(dir);
        // If this fails too, the next start finds out.
        let _ = self.mark_all(&ids, None);
        Err(match stuck {
            0 => msg(format!("{}. All names are as before", why(&failed))),
            n => msg(format!(
                "{}. {n} items could not get their old names back; the history shows them",
                why(&failed)
            )),
        })
    }

    pub(crate) fn is_renaming(&self, group: i64) -> io::Result<bool> {
        db(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM journal WHERE grp=?1 AND kind='rename')",
            [group],
            |r| r.get(0),
        ))
    }

    fn steps_of(&self, group: i64, states: &str) -> io::Result<(std::path::PathBuf, Vec<Step>)> {
        let mut q = db(self.db.prepare(&format!(
            "SELECT id,a,b,sig,kind,stage FROM journal
             WHERE grp=?1 AND state IN ({states}) AND kind IN ('rename','rename step') ORDER BY id"
        )))?;
        let rows = db(q.query_map([group], |r| {
            let name = |b| path(b).file_name().unwrap_or_default().to_owned();
            let step = Step {
                id: r.get(0)?,
                from: name(r.get(1)?),
                to: name(r.get(2)?),
                mark: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                aside: r.get::<_, String>(4)? == "rename step",
            };
            Ok((path(r.get(5)?), step))
        }))?;
        let all: Vec<_> = db(rows.collect())?;
        let folder = all.first().map(|a| a.0.clone()).unwrap_or_default();
        Ok((folder, all.into_iter().map(|a| a.1).collect()))
    }

    /// Takes a renaming back, with a `turn`, or does it again: all of it or nothing.
    pub(crate) fn rename_again(&mut self, group: i64, turn: Option<i64>) -> io::Result<String> {
        self.trouble.clear();
        let (back, old, way, end, word) = match turn {
            Some(_) => (true, "done", "undoing", "undone", "Undone"),
            None => (false, "undone", "redoing", "done", "Done again"),
        };
        let (folder, steps) = self.steps_of(group, &format!("'{old}'"))?;
        if steps.is_empty() {
            return Err(msg("there is nothing left of it to do"));
        }
        let dir = open_dir_path(&folder)
            .map_err(|e| msg(format!("{}: {}", folder.display(), why(&e))))?;
        let ids: Vec<_> = steps.iter().map(|s| (s.id, way)).collect();
        self.mark_all(&ids, None)?;
        let mut order: Vec<&Step> = steps.iter().collect();
        if back {
            order.reverse();
        }
        self.carry_out(&dir, &order, back, old, end, turn)?;
        let n = steps.iter().filter(|s| !s.aside).count();
        Ok(match (n, steps.first()) {
            (1, Some(s)) => format!("{word}: rename {}", folder.join(&s.from).display()),
            _ => format!("{word}: {n} new names"),
        })
    }

    /// After a crash: all get their old names. A folder that can't be opened now, perhaps on a
    /// drive that is not connected, waits for the next start.
    pub(crate) fn settle_names(&mut self) -> io::Result<Vec<String>> {
        let states = "'intent','undoing','redoing'";
        let groups: Vec<(i64, bool)> = {
            let mut q = db(self.db.prepare(&format!(
                "SELECT grp, MAX(state='intent') FROM journal
                 WHERE state IN ({states}) AND kind IN ('rename','rename step') GROUP BY grp"
            )))?;
            let it = db(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))))?;
            db(it.collect())?
        };
        let mut notes = vec![];
        for (group, new) in groups {
            let (folder, steps) = self.steps_of(group, states)?;
            let Ok(dir) = open_dir_path(&folder) else {
                continue;
            };
            let number = |s: &Stat| s.st_ino.to_string();
            let numbers: HashSet<&str> = steps
                .iter()
                .filter_map(|s| s.mark.split(' ').next())
                .collect();
            // On some drives the numbers are new after a restart, see `is`. But if any is known,
            // all are, and two items that look alike are not mixed up.
            let known = steps.iter().any(|s| {
                let at = [&s.from, &s.to].map(|n| lstat(&dir, n));
                at.iter().flatten().any(|s| numbers.contains(&*number(s)))
            });
            let arrived = |s: &Step| {
                lstat(&dir, &s.to).is_ok_and(|now| match known {
                    true => s.mark.split(' ').next() == Some(&number(&now)),
                    false => is(&now, &s.mark),
                })
            };
            let mut ends = vec![];
            for s in steps.iter().rev() {
                let mut end = if new { "aborted" } else { "undone" };
                if arrived(s)
                    && (present(&dir, &s.from)
                        || rename_noreplace(&dir, &s.to, &dir, &s.from).is_err())
                {
                    end = "done";
                }
                ends.push((s.id, end));
            }
            sync(&dir);
            let stuck = ends.iter().any(|e| e.1 == "done");
            self.mark_all(&ends, None)?;
            notes.push(match stuck {
                false => format!(
                    "Renaming in {} was interrupted. All items have their old names.",
                    folder.display()
                ),
                true => format!(
                    "Renaming in {} was interrupted. Some items could not get their old names \
                     back; the history shows them.",
                    folder.display()
                ),
            });
        }
        Ok(notes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Follows the order with plain names and checks that nothing is ever in the way.
    #[test]
    fn every_name_is_free_when_it_is_needed() {
        for list in [
            "a>b b>a",
            "a>b b>c c>d",
            "c>d b>c a>b",
            "a>b b>c c>a x>y",
            "b>c c>a a>b d>e e>d",
            "a>x b>a c>b",
            "a>b",
        ] {
            let pairs: Vec<(&OsStr, &OsStr)> = list
                .split(' ')
                .map(|p| p.split_once('>').unwrap())
                .map(|(a, b)| (a.as_ref(), b.as_ref()))
                .collect();
            let mut now: HashMap<String, usize> = HashMap::new();
            for (i, p) in pairs.iter().enumerate() {
                now.insert(p.0.to_str().unwrap().into(), i);
            }
            for (i, way) in order(&pairs, |_| false) {
                let (from, to) = (pairs[i].0.to_str().unwrap(), pairs[i].1.to_str().unwrap());
                let from = if way == Way::FromAside { "~" } else { from };
                let to = if way == Way::Aside { "~" } else { to };
                assert_eq!(now.remove(from), Some(i), "{list}: {from}");
                assert_eq!(now.insert(to.into(), i), None, "{list}: {to}");
            }
            for (i, p) in pairs.iter().enumerate() {
                assert_eq!(now[p.1.to_str().unwrap()], i, "{list}");
            }
        }
        let one: [(&OsStr, &OsStr); 1] = [("a".as_ref(), "A".as_ref())];
        let ways: Vec<_> = order(&one, |_| true).into_iter().map(|o| o.1).collect();
        assert_eq!(ways, [Way::Aside, Way::FromAside]);
    }
}
