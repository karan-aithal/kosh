//! Opening the program's database: one version number, numbered steps, a backup before them.
//! If it cannot be used, it is left as it is and the program can only browse: every action on
//! files writes to the journal first, and that fails here.
use crate::{db, io_err};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

/// Step n brings version n to n + 1. Never change a step that was published: add one.
const STEPS: [fn(&Connection) -> rusqlite::Result<()>; 7] =
    [first, second, third, fourth, fifth, sixth, seventh];

/// How each part of the program gets its own handle.
#[derive(Clone)]
pub(crate) enum Store {
    Usable(PathBuf),
    /// Made by a newer version: read, never written.
    Newer(PathBuf),
    /// An empty one in memory that cannot be written either.
    Unusable,
}

impl Store {
    pub fn connect(&self, synchronous: &str) -> io::Result<Connection> {
        match self {
            Store::Usable(p) => {
                let c = db(Connection::open(p))?;
                db(c.execute_batch(&format!("PRAGMA synchronous={synchronous};")))?;
                Ok(c)
            }
            Store::Newer(p) => db(Connection::open_with_flags(
                p,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )),
            Store::Unusable => {
                let c = db(Connection::open_in_memory())?;
                db(STEPS.iter().try_for_each(|step| step(&c)))?;
                db(c.execute_batch("PRAGMA query_only=ON;"))?;
                Ok(c)
            }
        }
    }
}

/// Up to version 1 there were no numbers, so this one starts from any of the older shapes.
fn first(c: &Connection) -> rusqlite::Result<()> {
    // AUTOINCREMENT: ids are never reused, so an old journal row cannot match a new item.
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS journal(
           id INTEGER PRIMARY KEY, kind TEXT NOT NULL, a BLOB, b BLOB, extra BLOB,
           stage BLOB, sig TEXT, state TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS jobs(
           id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, dst BLOB NOT NULL,
           state TEXT NOT NULL, owner INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS items(
           id INTEGER PRIMARY KEY AUTOINCREMENT, job INTEGER NOT NULL, src BLOB NOT NULL,
           policy TEXT NOT NULL, state TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS folders(path BLOB PRIMARY KEY, sort TEXT NOT NULL);",
    )?;
    // at: when it was done. back: where undo put the item. turn: the order of the undoing.
    for (table, column, kind) in [
        ("journal", "grp", "INTEGER"),
        ("journal", "item", "INTEGER"),
        ("journal", "at", "INTEGER"),
        ("journal", "back", "BLOB"),
        ("journal", "turn", "INTEGER"),
        ("folders", "view", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if c.prepare(&format!("SELECT {column} FROM {table}")).is_err() {
            c.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind};"))?;
        }
    }
    c.execute_batch(
        "CREATE INDEX IF NOT EXISTS journal_grp ON journal(grp);
         CREATE INDEX IF NOT EXISTS journal_turn ON journal(turn) WHERE turn IS NOT NULL;
         CREATE INDEX IF NOT EXISTS journal_item ON journal(item);
         CREATE INDEX IF NOT EXISTS items_job ON items(job, state);",
    )
}

/// How far the file is that an item of the queue was copying, see `part.rs`.
fn second(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE parts(
           item INTEGER PRIMARY KEY, key BLOB NOT NULL, sig TEXT NOT NULL,
           safe INTEGER NOT NULL);",
    )
}

/// See `sorting.rs`. `drive` is the number of its file system.
fn third(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE categories(
           drive TEXT NOT NULL, folder BLOB NOT NULL, position INTEGER NOT NULL,
           about TEXT NOT NULL, takes TEXT NOT NULL, PRIMARY KEY(drive, folder));",
    )
}

/// The user's own rules, see `sorting.rs`.
fn fourth(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE rules(
           drive TEXT NOT NULL, position INTEGER NOT NULL, folder BLOB NOT NULL,
           came BLOB NOT NULL, regex INTEGER NOT NULL, name TEXT NOT NULL, endings TEXT NOT NULL,
           kind TEXT NOT NULL, least TEXT NOT NULL, most TEXT NOT NULL, since TEXT NOT NULL,
           until TEXT NOT NULL, PRIMARY KEY(drive, position));",
    )
}

/// The drive of a sorted file, see `tidy.rs`.
fn fifth(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("ALTER TABLE journal ADD COLUMN drive TEXT;")
}

/// Documents the user sorted by hand, see `sorting.rs`.
fn sixth(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE lessons(
           id INTEGER PRIMARY KEY, drive TEXT NOT NULL, path BLOB NOT NULL, folder BLOB NOT NULL,
           UNIQUE(drive, path));",
    )
}

/// What an archive is to be made of, or what to take out of it, see `archive.rs`.
fn seventh(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("ALTER TABLE jobs ADD COLUMN how BLOB;")
}

fn version(c: &Connection) -> io::Result<usize> {
    let v: i64 = db(c.query_row("PRAGMA user_version", [], |r| r.get(0)))?;
    Ok(usize::try_from(v).unwrap_or(usize::MAX)) // negative: not ours, so left alone
}

/// Brings the database up to date. `alone`: no other window uses it. False if it was made by a
/// newer version, and then nothing was written.
pub(crate) fn upgrade(file: &Path, alone: bool) -> io::Result<bool> {
    let mut c = db(Connection::open(file))?;
    let old = version(&c)?;
    if old >= STEPS.len() {
        return Ok(old == STEPS.len());
    }
    if !alone {
        // It could not work with the new shape.
        return Err(io_err(
            "a window of an older version is still open; close all windows and start again",
        ));
    }
    let tables: i64 = db(c.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0)))?;
    if tables > 0 {
        back_up(&c, &file.with_extension(format!("v{old}.bak")))?;
    }
    db(c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;"))?;
    let t = db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
    for step in &STEPS[old..] {
        db(step(&t))?;
    }
    db(t.pragma_update(None, "user_version", STEPS.len() as i64))?;
    db(t.commit())?;
    Ok(true)
}

/// A whole copy, on the disk before anything is changed.
fn back_up(c: &Connection, to: &Path) -> io::Result<()> {
    let tmp = to.with_extension("part");
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    db(c.execute(
        "VACUUM INTO ?1",
        [tmp.to_str()
            .ok_or_else(|| io_err("the path of the database is not valid text"))?],
    ))?;
    File::open(&tmp)?.sync_all()?;
    fs::rename(&tmp, to)?;
    File::open(to.parent().unwrap_or(Path::new(".")))?.sync_all()
}
