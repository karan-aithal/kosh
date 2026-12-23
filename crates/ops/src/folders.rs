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
    )
}

impl Folders {
    pub fn open(ops: &Ops) -> io::Result<Folders> {
        let c = db(Connection::open(ops.db.path().unwrap_or_default()))?;
        db(c.execute_batch("PRAGMA synchronous=NORMAL;"))?;
        Ok(Folders { db: c })
    }

    /// Every folder with a sort order of its own.
    pub fn sorts(&self) -> io::Result<Vec<(PathBuf, String)>> {
        let mut q = db(self.db.prepare("SELECT path,sort FROM folders"))?;
        let rows = db(q.query_map([], |r| Ok((path(r.get(0)?), r.get(1)?))))?;
        db(rows.collect())
    }

    /// `None` forgets the folder: it has the usual order again.
    pub fn set_sort(&self, dir: &Path, sort: Option<&str>) -> io::Result<()> {
        // "/a/b/" and "/a/b" are one folder.
        let dir: PathBuf = dir.components().collect();
        db(match sort {
            Some(s) => self.db.execute(
                "INSERT INTO folders(path,sort) VALUES(?1,?2)
                 ON CONFLICT(path) DO UPDATE SET sort=?2",
                params![blob(&dir), s],
            ),
            None => self
                .db
                .execute("DELETE FROM folders WHERE path=?1", [blob(&dir)]),
        })?;
        Ok(())
    }
}
