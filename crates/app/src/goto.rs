//! Ctrl+P: type a few letters of a file below this folder, Enter goes to it.
use crate::{
    find::number,
    look, names,
    picker::{self, Row, Show},
    App,
};
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use listing::Listing;
use search::{End, Progress, Report};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
};

/// More names than this are not looked at. Reaching it is said.
const MOST_NAMES: usize = 500_000;
const MOST_ROWS: usize = 100;

struct Goto {
    root: PathBuf,
    hidden: bool,
    all: RefCell<Arc<Listing>>,
    progress: Arc<Progress>,
    /// How reading the folders ended, once it has.
    ended: RefCell<Option<Result<Report, String>>>,
    typed: RefCell<String>,
    show: RefCell<Option<Show>>,
    /// The rows on the screen.
    shown: RefCell<Vec<(PathBuf, bool)>>,
    /// Stops the ranking for what was typed before.
    ranking: RefCell<Arc<AtomicBool>>,
    /// Stops reading the folders.
    closed: Arc<AtomicBool>,
}

pub fn open(app: &Rc<App>) {
    let Some(pane) = app.current() else { return };
    let me = Rc::new(Goto {
        root: pane.path(),
        hidden: pane.shows_hidden(),
        all: RefCell::default(),
        progress: Arc::default(),
        ended: RefCell::default(),
        typed: RefCell::default(),
        show: RefCell::default(),
        shown: RefCell::default(),
        ranking: RefCell::default(),
        closed: Arc::default(),
    });
    let g = me.clone();
    let find = move |typed: &str, show: &Show| {
        typed.clone_into(&mut g.typed.borrow_mut());
        g.show.borrow_mut().get_or_insert_with(|| show.clone());
        g.rank();
    };
    let g = me.clone();
    let go = move |i: usize| {
        let hit = g.shown.borrow().get(i).cloned();
        match hit {
            Some((path, true)) => pane.navigate(path),
            Some((path, false)) => pane.go_to_item(&path),
            None => {}
        }
    };
    let win = picker::open(
        &app.win,
        "Go to file",
        "Type a few letters of its name",
        gtk::pango::EllipsizeMode::Start,
        find,
        go,
    );
    let g = me.clone();
    win.connect_close_request(move |_| {
        g.closed.store(true, Relaxed);
        g.ranking.borrow().store(true, Relaxed);
        // The names can take many megabytes.
        g.all.take();
        look::return_memory();
        g.show.take();
        glib::Propagation::Proceed
    });
    me.read();
}

impl Goto {
    /// Reads the names below the folder. What is there so far can be used meanwhile.
    fn read(self: &Rc<Self>) {
        let hidden = self.hidden;
        let (tx, mut rx) = futures_channel::mpsc::unbounded::<Listing>();
        let (root, stop) = (self.root.clone(), self.closed.clone());
        let progress = self.progress.clone();
        let work = gio::spawn_blocking(move || {
            search::everything(MOST_NAMES, &root, hidden, &stop, &progress, |mut l| {
                l.set_view(true, "");
                tx.unbounded_send(l).is_ok()
            })
        });
        let me = self.clone();
        glib::spawn_future_local(async move {
            while let Some(l) = rx.next().await {
                if me.closed.load(Relaxed) {
                    return;
                }
                *me.all.borrow_mut() = Arc::new(l);
                me.rank();
            }
            let end = work.await;
            let end = end.unwrap_or_else(|_| Err("Reading the folders failed".into()));
            if let Ok(r) = &end {
                names::renew(me.root.clone(), r);
            }
            if !me.closed.load(Relaxed) {
                *me.ended.borrow_mut() = Some(end);
                me.rank();
            }
        });
    }

    fn rank(self: &Rc<Self>) {
        self.ranking.borrow().store(true, Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        *self.ranking.borrow_mut() = stop.clone();
        let (all, typed) = (self.all.borrow().clone(), self.typed.borrow().clone());
        let me = self.clone();
        glib::spawn_future_local(async move {
            let s = stop.clone();
            let (root, listed) = (me.root.clone(), me.list_made() != 0);
            let work = gio::spawn_blocking(move || {
                let (mut found, mut fits) = search::best(&all, &typed, MOST_ROWS, &s)?;
                if listed {
                    // Some may be gone since the list was made.
                    let before = found.len();
                    found.retain(|p| root.join(as_path(&p.path)).symlink_metadata().is_ok());
                    fits -= before - found.len();
                }
                Some((found, fits))
            });
            let Ok(Some((found, fits))) = work.await else {
                return;
            };
            if stop.load(Relaxed) {
                return;
            }
            let Some(show) = me.show.borrow().clone() else {
                return;
            };
            let note = me.note(found.len(), fits);
            let done = me.ended.borrow().is_some();
            *me.shown.borrow_mut() = found
                .iter()
                .map(|p| (me.root.join(as_path(&p.path)), p.is_dir))
                .collect();
            let row = |p: search::Pick| Row {
                side: if p.is_dir { "Folder" } else { "" }.into(),
                text: p.text,
                marks: p.marks,
            };
            show(found.into_iter().map(row).collect(), &note, done);
        });
    }

    fn list_made(&self) -> i64 {
        self.progress.list_made.load(Relaxed)
    }

    /// The line above the rows.
    fn note(&self, shown: usize, fits: usize) -> String {
        let ended = self.ended.borrow();
        let total = number(self.all.borrow().total() as u64);
        let limited = matches!(&*ended, Some(Ok(r)) if r.end == End::Limited);
        let blank = self.typed.borrow().trim().is_empty();
        let mut note = if !blank {
            match fits {
                1 => "1 match".into(),
                n if n > shown => format!("The best {shown} of {} matches", number(n as u64)),
                n => format!("{n} matches"),
            }
        } else if ended.is_some() {
            {
                let out = match self.hidden {
                    true => ".git and node_modules",
                    false => "Hidden files, .git and node_modules",
                };
                let first = if limited { "The first " } else { "" };
                format!("{first}{total} names here and below. {out} are left out")
            }
        } else {
            String::new()
        };
        let more = match &*ended {
            None if self.list_made() != 0 => {
                let (n, made) = (self.progress.looked.load(Relaxed), self.list_made());
                format!(
                    "from a list made {}, still reading names, {} so far",
                    names::ago(made),
                    number(n)
                )
            }
            None => format!("still reading names, {total} so far"),
            Some(Err(why)) => why.clone(),
            Some(Ok(r)) => {
                let mut parts = vec![];
                if limited && !blank {
                    parts.push(format!("only the first {total} names were read"));
                }
                match r.skipped {
                    0 => {}
                    1 => parts.push("1 place was not read".into()),
                    n => parts.push(format!("{} places were not read", number(n as u64))),
                }
                parts.join(" · ")
            }
        };
        if !note.is_empty() && !more.is_empty() {
            note.push_str(" · ");
        }
        note + &more
    }
}

fn as_path(bytes: &[u8]) -> &Path {
    Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(bytes))
}
