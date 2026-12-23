//! How each folder is shown, kept in the app's database and never in the folder.
//! One row per folder, so two windows do not overwrite each other's choices.
use crate::{blob, db, path, Ops};
use rusqlite::{params, Connection};
use std::{
    io,
    path::{Path, PathBuf},
};

pub struct Folders {
    db: Connection,
}

pub(crate) fn create_table(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS folders(path BLOB PRIMARY KEY, sort TEXT NOT NULL);",
    )?;
    // Added later, so an older database does not have it yet.
    match c.prepare("SELECT view FROM folders") {
        Ok(_) => Ok(()),
        Err(_) => c.execute_batch("ALTER TABLE folders ADD COLUMN view TEXT NOT NULL DEFAULT '';"),
    }
}

impl Folders {
    pub fn open(ops: &Ops) -> io::Result<Folders> {
        let c = db(Connection::open(ops.db.path().unwrap_or_default()))?;
        db(c.execute_batch("PRAGMA synchronous=NORMAL;"))?;
        Ok(Folders { db: c })
    }

    /// Every folder with a sort order or a view of its own: path, order, view.
    pub fn all(&self) -> io::Result<Vec<(PathBuf, String, String)>> {
        let mut q = db(self.db.prepare("SELECT path,sort,view FROM folders"))?;
        let rows = db(q.query_map([], |r| Ok((path(r.get(0)?), r.get(1)?, r.get(2)?))))?;
        db(rows.collect())
    }

    /// Empty means the usual one. A folder with nothing of its own is forgotten.
    pub fn set(&self, dir: &Path, sort: &str, view: &str) -> io::Result<()> {
        // "/a/b/" and "/a/b" are one folder.
        let dir: PathBuf = dir.components().collect();
        db(if sort.is_empty() && view.is_empty() {
            self.db
                .execute("DELETE FROM folders WHERE path=?1", [blob(&dir)])
        } else {
            self.db.execute(
                "INSERT INTO folders(path,sort,view) VALUES(?1,?2,?3)
                 ON CONFLICT(path) DO UPDATE SET sort=?2, view=?3",
                params![blob(&dir), sort, view],
            )
        })?;
        Ok(())
    }
}
