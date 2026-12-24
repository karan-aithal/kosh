//! The folders each drive is sorted into, and the user's rules for it. Belongs to the drive and not to the place where it is
//! mounted. One drive never sees those of another.
use crate::{blob, db, path, Ops};
use rusqlite::{params, Connection, TransactionBehavior};
use std::{
    io,
    path::{Path, PathBuf},
};

/// Folder on the drive, a line about it, and what the built-in rules put there. In their order.
pub type Kept = (PathBuf, String, String);

/// A rule as the user typed it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeptRule {
    /// One of the categories. It stays when that is taken away: the user decides what happens.
    pub folder: PathBuf,
    /// Only files from here, or empty.
    pub from: PathBuf,
    pub regex: bool,
    /// Name, endings, kind, smallest and largest size, first and last day.
    pub words: [String; 7],
}

/// So many documents of one folder are remembered, the newest.
pub const LESSONS: usize = 30;

/// Where a document lies that the user sorted by hand, and the category that was chosen. Nothing
/// of what is in it: it is read again when needed, and counts for as long as it lies there.
pub type Lesson = (PathBuf, PathBuf);

pub struct Sorting {
    db: Connection,
}

impl Sorting {
    pub fn open(ops: &Ops) -> io::Result<Sorting> {
        Ok(Sorting {
            db: ops.store.connect("NORMAL")?,
        })
    }

    pub fn categories(&self, drive: &str) -> io::Result<Vec<Kept>> {
        let all = "SELECT folder,about,takes FROM categories WHERE drive=?1 ORDER BY position";
        let mut q = db(self.db.prepare(all))?;
        let rows = db(q.query_map([drive], |r| Ok((path(r.get(0)?), r.get(1)?, r.get(2)?))))?;
        db(rows.collect())
    }

    /// Instead of all this drive had. All or nothing.
    pub fn set_categories(&mut self, drive: &str, all: &[Kept]) -> io::Result<()> {
        let now = TransactionBehavior::Immediate;
        let t = db(self.db.transaction_with_behavior(now))?;
        db(t.execute("DELETE FROM categories WHERE drive=?1", [drive]))?;
        for (i, (folder, about, takes)) in all.iter().enumerate() {
            db(t.execute(
                "INSERT INTO categories(drive,folder,position,about,takes) VALUES(?1,?2,?3,?4,?5)",
                params![drive, blob(folder), i as i64, about, takes],
            ))?;
        }
        db(t.commit())
    }

    /// In their order: the first one that fits decides.
    pub fn rules(&self, drive: &str) -> io::Result<Vec<KeptRule>> {
        let mut q = db(self.db.prepare(
            "SELECT folder,came,regex,name,endings,kind,least,most,since,until
             FROM rules WHERE drive=?1 ORDER BY position",
        ))?;
        let rows = db(q.query_map([drive], |r| {
            let mut words: [String; 7] = Default::default();
            for (i, w) in words.iter_mut().enumerate() {
                *w = r.get(i + 3)?;
            }
            Ok(KeptRule {
                folder: path(r.get(0)?),
                from: path(r.get(1)?),
                regex: r.get(2)?,
                words,
            })
        }))?;
        db(rows.collect())
    }

    /// Instead of all this drive had. All or nothing.
    pub fn set_rules(&mut self, drive: &str, all: &[KeptRule]) -> io::Result<()> {
        let now = TransactionBehavior::Immediate;
        let t = db(self.db.transaction_with_behavior(now))?;
        db(t.execute("DELETE FROM rules WHERE drive=?1", [drive]))?;
        for (i, r) in all.iter().enumerate() {
            let [name, endings, kind, least, most, since, until] = &r.words;
            let (folder, from) = (blob(&r.folder), blob(&r.from));
            db(t.execute(
                "INSERT INTO rules VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![
                    drive, i as i64, folder, from, r.regex, name, endings, kind, least, most,
                    since, until
                ],
            ))?;
        }
        db(t.commit())
    }

    /// The newest first.
    pub fn lessons(&self, drive: &str) -> io::Result<Vec<Lesson>> {
        let all = "SELECT path,folder FROM lessons WHERE drive=?1 ORDER BY id DESC";
        let mut q = db(self.db.prepare(all))?;
        let rows = db(q.query_map([drive], |r| Ok((path(r.get(0)?), path(r.get(1)?)))))?;
        db(rows.collect())
    }

    pub fn learn(&mut self, drive: &str, new: &[Lesson]) -> io::Result<()> {
        let now = TransactionBehavior::Immediate;
        let t = db(self.db.transaction_with_behavior(now))?;
        for (file, folder) in new {
            let (file, folder) = (blob(file), blob(folder));
            db(t.execute(
                "INSERT OR REPLACE INTO lessons(drive,path,folder) VALUES(?1,?2,?3)",
                params![drive, file, folder],
            ))?;
            db(t.execute(
                "DELETE FROM lessons WHERE id IN (SELECT id FROM lessons
                 WHERE drive=?1 AND folder=?2 ORDER BY id DESC LIMIT -1 OFFSET ?3)",
                params![drive, folder, LESSONS as i64],
            ))?;
        }
        db(t.commit())
    }

    /// One document, or all of this drive.
    pub fn forget(&mut self, drive: &str, file: Option<&Path>) -> io::Result<()> {
        db(self.db.execute(
            "DELETE FROM lessons WHERE drive=?1 AND (?2 IS NULL OR path=?2)",
            params![drive, file.map(blob)],
        ))?;
        Ok(())
    }
}
