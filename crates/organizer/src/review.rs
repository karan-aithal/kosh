//! What would happen to the files, for the user to look at before anything moves. Only looks.
use crate::{plain, split, Category, Drive, Item, Move, Place, Why};
use rustix::{
    fs::{self, AtFlags, FileType},
    io::Errno,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// What becomes of files that belong together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    Moves(Vec<Move>),
    /// They could move, but files earlier in the list want the same name. Only one can have it.
    Twice(Vec<Move>),
    /// The new folder has something with this name already.
    Taken(OsString),
    InPlace,
    Changed,
    /// Follows the name of the file.
    Not(String),
}

/// A folder that files are to go into.
struct Into {
    /// As names are compared on this drive. Those that are there, and those that are to come.
    there: HashSet<OsString>,
    coming: HashSet<OsString>,
    problem: Option<String>,
}

impl Drive {
    /// For Windows names that differ in capital letters only are the same.
    fn compared(&self, name: &OsStr) -> OsString {
        match name.to_str() {
            Some(n) if self.windows => n.to_lowercase().into(),
            _ => name.into(),
        }
    }

    fn into(&self, folder: &Path) -> Into {
        let mut new = Into {
            there: HashSet::new(),
            coming: HashSet::new(),
            problem: None,
        };
        // The folder itself, or the one it will be made in.
        for at in folder.ancestors() {
            match self.names(at) {
                Ok(names) => {
                    if at == folder {
                        new.there = names.iter().map(|n| self.compared(&n.0)).collect();
                        let why = self.installed(at, &names, None);
                        new.problem = why.map(|w| w.text().into());
                    }
                    if !self.may_change(at) {
                        new.problem = Some(Why::NoPermission.text().into());
                    }
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    new.problem = Some(format!("can't be used: {e}"));
                    break;
                }
            }
        }
        if let Some(why) = folder.ancestors().find_map(|p| self.named(p)) {
            new.problem = Some(why.text().into());
        }
        if let Some(p) = &mut new.problem {
            *p = format!("can't go there: the folder {p}");
        }
        new
    }

    /// For each group the new folder and what would happen, in the same order. An error means
    /// that it was stopped, or that a category is not a folder of this drive.
    pub fn arrange(
        &self,
        groups: &[(&[Item], Place)],
        cats: &[Category],
        stop: &AtomicBool,
    ) -> io::Result<Vec<(PathBuf, Fate)>> {
        let (mut spelled, mut folders) = (HashMap::new(), HashMap::new());
        let mut all = Vec::with_capacity(groups.len());
        for (group, place) in groups {
            if stop.load(Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let cat = cats.get(place.category);
            let cat = cat.ok_or_else(|| io::Error::other("this category is gone"))?;
            plain(&cat.folder)?;
            let folder = self.folder_of(cat, place, &mut spelled);
            let into = folders
                .entry(folder.clone())
                .or_insert_with(|| self.into(&folder));
            let fate = self.fate(group, &folder, into);
            all.push((folder, fate));
        }
        Ok(all)
    }

    fn fate(&self, group: &[Item], folder: &Path, into: &mut Into) -> Fate {
        let mut moves = vec![];
        for item in group {
            match self.pinned(item, folder) {
                Ok(m) => moves.extend(m),
                Err(fate) => return fate,
            }
        }
        if moves.is_empty() {
            return Fate::InPlace;
        }
        if let Some(why) = &into.problem {
            return Fate::Not(why.clone());
        }
        let names = moves.iter().filter_map(|m| m.to.file_name());
        let names: Vec<_> = names.map(|n| (self.compared(n), n)).collect();
        if let Some((_, n)) = names.iter().find(|n| into.there.contains(&n.0)) {
            return Fate::Taken((*n).into());
        }
        let twice = names.iter().any(|n| into.coming.contains(&n.0));
        into.coming.extend(names.into_iter().map(|n| n.0));
        match twice {
            true => Fate::Twice(moves),
            false => Fate::Moves(moves),
        }
    }

    /// The move of one file that is still the one that was listed. Nothing if it is there already.
    fn pinned(&self, item: &Item, folder: &Path) -> Result<Option<Move>, Fate> {
        let not = |e: io::Error| Fate::Not(format!("could not be read: {e}"));
        let (parent, name) = split(&item.path).map_err(not)?;
        if parent == folder {
            return Ok(None);
        }
        let dir = self.dir(parent).map_err(not)?;
        let st = match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => return Err(Fate::Changed),
            r => r.map_err(|e| not(e.into()))?,
        };
        let same = (st.st_size as u64, st.st_mtime) == (item.size, item.mtime);
        if !same || !FileType::from_raw_mode(st.st_mode).is_file() {
            return Err(Fate::Changed);
        }
        Ok(Some(Move {
            from: item.path.clone(),
            to: folder.join(name),
            ino: st.st_ino,
            size: st.st_size,
            mtime: st.st_mtime,
        }))
    }
}

/// A name as it can be shown: what turns the direction of the text round or can't be seen is
/// written as its number, so that `gpj.exe` can't look like `exe.jpg`.
pub fn visible(name: &OsStr) -> String {
    let mut out = String::new();
    for c in name.to_string_lossy().chars() {
        match c.is_control() || crate::cats::hides(c) {
            true => out.push_str(&format!("[U+{:04X}]", u32::from(c))),
            false => out.push(c),
        }
    }
    out
}

#[test]
fn nothing_hides_in_a_name() {
    let shown = |n: &str| visible(OsStr::new(n));
    assert_eq!(shown("a\u{202e}gpj.exe"), "a[U+202E]gpj.exe");
    assert_eq!(shown("a\nb"), "a[U+000A]b");
    assert_eq!(shown("été 請求書.pdf"), "été 請求書.pdf");
}
