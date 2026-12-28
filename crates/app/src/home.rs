//! The program's own folders for settings, data and what can be made again. Before the first
//! release they were called `filemanager-dev`; what is in those moves along, once.
use crate::ID;
use gtk::glib;
use rustix::fs::{flock, renameat_with, FlockOperation, RenameFlags, CWD};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

const OLD: &str = "filemanager-dev";

struct Home {
    config: PathBuf,
    data: PathBuf,
    cache: PathBuf,
}

/// The same for as long as the program runs.
fn home() -> &'static Home {
    static HOME: OnceLock<Home> = OnceLock::new();
    HOME.get_or_init(|| {
        let bases = [
            glib::user_config_dir(),
            glib::user_cache_dir(),
            glib::user_data_dir(),
        ];
        let [config, cache, data] = settle(bases.each_ref().map(|b| b.as_path()));
        Home {
            config,
            data,
            cache,
        }
    })
}

pub fn config() -> &'static Path {
    &home().config
}

pub fn data() -> &'static Path {
    &home().data
}

pub fn cache() -> &'static Path {
    &home().cache
}

fn there(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

/// The folders to use. The one with the history comes last in `bases`, so that a move that was
/// interrupted goes on at the next start.
fn settle(bases: [&Path; 3]) -> [PathBuf; 3] {
    let old = bases[2].join(OLD);
    let mut free = None;
    // Another window may be moving them at this moment.
    for _ in 0..10 {
        free = unused(&old);
        if free.is_some() || there(&bases[2].join(ID)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    // `free` holds the lock until all of them have moved.
    bases.map(|base| {
        let (old, new) = (base.join(OLD), base.join(ID));
        if there(&new) || !there(&old) {
            return new;
        }
        if free.is_none() {
            return old;
        }
        match renameat_with(CWD, &old, CWD, &new, RenameFlags::NOREPLACE) {
            Ok(()) => new,
            Err(_) if there(&new) => new,
            Err(e) => {
                eprintln!("{} keeps its old name: {e}", old.display());
                old
            }
        }
    })
}

/// Holds off other windows. Nothing if one is using the history in this folder: it goes on
/// opening files there by their path.
fn unused(data: &Path) -> Option<Option<File>> {
    match File::open(data.join("journal.lock")) {
        Ok(f) => flock(&f, FlockOperation::NonBlockingLockExclusive)
            .is_ok()
            .then_some(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

/// Made if it is missing.
pub fn data_dir() -> PathBuf {
    let _ = fs::create_dir_all(data());
    data().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three empty places, for the settings, the cache and the data.
    fn places(name: &str) -> [PathBuf; 3] {
        let top = std::env::temp_dir().join(format!("fm-home-{name}-{}", std::process::id()));
        ["config", "cache", "data"].map(|p| {
            fs::create_dir_all(top.join(p)).unwrap();
            top.join(p)
        })
    }

    fn fill(at: &[PathBuf; 3]) {
        for p in at {
            fs::create_dir(p.join(OLD)).unwrap();
            fs::write(p.join(OLD).join("mine"), "kept").unwrap();
        }
        fs::write(at[2].join(OLD).join("journal.lock"), "").unwrap();
    }

    fn go(at: &[PathBuf; 3]) -> [PathBuf; 3] {
        let got = settle(at.each_ref().map(|p| p.as_path()));
        got.map(|p| p.strip_prefix(at[0].parent().unwrap()).unwrap().into())
    }

    fn named(name: &str) -> [PathBuf; 3] {
        ["config", "cache", "data"].map(|p| Path::new(p).join(name))
    }

    #[test]
    fn a_new_user_gets_the_new_names() {
        let at = places("none");
        assert_eq!(go(&at), named(ID));
        assert!(at.iter().all(|p| fs::read_dir(p).unwrap().count() == 0));
    }

    #[test]
    fn what_was_there_comes_along() {
        let at = places("move");
        fill(&at);
        for _ in 0..2 {
            assert_eq!(go(&at), named(ID));
            for p in &at {
                assert_eq!(fs::read_to_string(p.join(ID).join("mine")).unwrap(), "kept");
                assert!(!there(&p.join(OLD)));
            }
        }
    }

    #[test]
    fn nothing_moves_while_an_old_window_is_open() {
        let at = places("busy");
        fill(&at);
        let lock = File::open(at[2].join(OLD).join("journal.lock")).unwrap();
        flock(&lock, FlockOperation::LockShared).unwrap();
        assert_eq!(go(&at), named(OLD));
        assert!(at.iter().all(|p| there(&p.join(OLD).join("mine"))));
        drop(lock);
        assert_eq!(go(&at), named(ID));
    }

    #[test]
    fn an_interrupted_move_goes_on() {
        let at = places("half");
        fill(&at);
        fs::rename(at[0].join(OLD), at[0].join(ID)).unwrap();
        assert_eq!(go(&at), named(ID));
        assert!(at.iter().all(|p| there(&p.join(ID).join("mine"))));
    }

    #[test]
    fn a_new_folder_is_never_replaced() {
        let at = places("both");
        fill(&at);
        for p in &at {
            fs::create_dir(p.join(ID)).unwrap();
        }
        assert_eq!(go(&at), named(ID));
        assert!(at.iter().all(|p| there(&p.join(OLD).join("mine"))));
    }

    #[test]
    fn two_windows_at_once_agree() {
        for round in 0..20 {
            let at = places(&format!("two-{round}"));
            fill(&at);
            std::thread::scope(|s| {
                let all: Vec<_> = (0..4).map(|_| s.spawn(|| go(&at))).collect();
                for t in all {
                    assert_eq!(t.join().unwrap(), named(ID));
                }
            });
            assert!(at.iter().all(|p| there(&p.join(ID).join("mine"))));
        }
    }
}
