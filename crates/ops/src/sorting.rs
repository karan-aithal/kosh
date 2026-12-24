//! The folders each drive is sorted into. Belongs to the drive and not to the place where it is
//! mounted. One drive never sees those of another.
use crate::{blob, db, path, Ops};
use rusqlite::{params, Connection, TransactionBehavior};
use std::{io, path::PathBuf};

/// Folder on the drive, a line about it, and what the built-in rules put there. In their order.
pub type Kept = (PathBuf, String, String);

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
}
