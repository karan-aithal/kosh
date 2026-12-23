//! Going on with a copy to or from a server after the connection or the program was cut off.
//!
//! The hidden folder in which it was put together stays, and its journal row gets the state
//! `part`, for as long as its item is in the queue. For the file that was under way the table
//! `parts` says up to where it is known to be saved on the drive, not only sent: after a power
//! cut the rest could have holes although the size looks right.
use crate::*;

/// The file that was under way.
pub(crate) struct Part {
    /// Where it was going, to tell it from others of the same item.
    key: Vec<u8>,
    /// How the original looked.
    sig: String,
    safe: u64,
}

/// What an earlier try of an item left.
pub(crate) struct Left {
    pub id: i64,
    /// As in the journal: our folder on a server, or the folder that holds ours here.
    pub stage: PathBuf,
    pub part: Option<Part>,
}

/// The connection was lost, so what is there stays for the next try.
pub(crate) fn lost(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotConnected && e.raw_os_error().is_none()
}

/// The name of an item in our folder: the same one at each try.
pub(crate) fn entry(shown: &Path) -> OsString {
    use std::hash::{DefaultHasher, Hasher};
    let mut h = DefaultHasher::new();
    h.write(shown.as_os_str().as_bytes());
    format!("{:016x}", h.finish()).into()
}

impl Ctx<'_> {
    pub(crate) fn keeps(&self, e: &io::Error) -> bool {
        self.item.is_some() && lost(e)
    }

    /// Is this the file that was under way last time?
    pub(crate) fn is_part(&self, shown: &Path) -> bool {
        let key = shown.as_os_str().as_bytes();
        self.part.as_ref().is_some_and(|p| p.key == key)
    }

    /// From where to go on with this file, if that is possible.
    pub(crate) fn go_on(&mut self, shown: &Path, sig: &str) -> Option<u64> {
        if !self.is_part(shown) {
            return None;
        }
        let part = self.part.take()?;
        if part.sig == sig && part.safe > 0 {
            return Some(part.safe);
        }
        self.forget();
        if part.sig != sig {
            self.start_over(shown, "changed in the meantime");
        }
        None
    }

    pub(crate) fn start_over(&mut self, shown: &Path, why: &str) {
        self.forget();
        self.warnings.push(format!(
            "{} {why}, so it was copied from the beginning",
            remote::shown(shown)
        ));
    }

    /// All before `safe` is on the drive for good.
    pub(crate) fn save(&self, shown: &Path, sig: &str, safe: u64) {
        // If it cannot be written, less is known the next time. That is no reason to stop.
        let _ = self.db.execute(
            "INSERT OR REPLACE INTO parts(item,key,sig,safe) SELECT ?1,?2,?3,?4
             WHERE ?1 IS NOT NULL",
            params![self.item, blob(shown), sig, safe as i64],
        );
    }

    /// Something of that name is there. After an interruption it can be from the last try, if only
    /// its last answer was lost.
    pub(crate) fn skip(&mut self, shown: &Path) {
        self.skipped += 1;
        if self.resumed && !self.staged {
            self.warnings.push(format!(
                "{} is already there, perhaps complete from the last try. The original was kept",
                remote::shown(shown)
            ));
        }
    }

    pub(crate) fn forget(&self) {
        let _ = self
            .db
            .execute("DELETE FROM parts WHERE item=?1", [self.item]);
    }
}

impl Ops {
    /// What the last try of the current item left, if there is something.
    pub(crate) fn left(&self, kind: &str, src: &Path) -> io::Result<Option<Left>> {
        let Some((_, item)) = self.job else {
            return Ok(None);
        };
        let row = db(self
            .db
            .query_row(
                "SELECT id,stage FROM journal WHERE item=?1 AND state='part' AND kind=?2 AND a=?3
                 ORDER BY id DESC LIMIT 1",
                params![item, kind, blob(src)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional())?;
        let Some((id, stage)) = row else {
            return Ok(None);
        };
        let part = db(self
            .db
            .query_row(
                "SELECT key,sig,safe FROM parts WHERE item=?1",
                [item],
                |r| {
                    Ok(Part {
                        key: r.get(0)?,
                        sig: r.get(1)?,
                        safe: r.get::<_, i64>(2)?.max(0) as u64,
                    })
                },
            )
            .optional())?;
        let stage = path(stage);
        Ok(Some(Left { id, stage, part }))
    }

    /// It is of no use. The next `sweep` removes it. There may be an older one that is.
    pub(crate) fn give_up(&self, left: &Left) {
        self.state(left.id, "litter");
    }

    /// The action is done, but its folder on the server is still there.
    pub(crate) fn sweep_later(&self, id: i64) {
        let _ = self.db.execute(
            "INSERT INTO journal(kind,a,b,stage,state)
             SELECT kind,a,b,stage,'litter' FROM journal WHERE id=?1",
            [id],
        );
    }

    /// How a try ended that did not reach its goal.
    pub(crate) fn failed(&self, id: i64, kept: bool, clean: bool, e: io::Error) -> io::Error {
        self.state(
            id,
            match (kept, clean) {
                (true, _) => "part",
                (_, true) => "failed",
                _ => "litter",
            },
        );
        match kept {
            true => io::Error::new(
                e.kind(),
                format!("{e}. Trying again goes on where it stopped"),
            ),
            false => e,
        }
    }

    /// After a crash: can this action go on when the user resumes its job?
    pub(crate) fn may_go_on(&self, id: i64) -> io::Result<bool> {
        db(self.db.query_row(
            "SELECT count(*)>0 FROM journal j JOIN items i ON i.id=j.item
             WHERE j.id=?1 AND i.state='running'",
            [id],
            |r| r.get(0),
        ))
    }

    /// What nobody can go on with any more, because its item has left the queue.
    pub(crate) fn drop_parts(&self) -> io::Result<()> {
        db(self.db.execute_batch(
            "UPDATE journal SET state='litter' WHERE state='part'
               AND (item IS NULL OR item NOT IN (SELECT id FROM items));
             DELETE FROM parts WHERE item NOT IN (SELECT id FROM items);",
        ))
    }
}
