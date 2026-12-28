//! Typing an address: what the text means, and folders suggested while typing.
use crate::look;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

const MOST: usize = 100;

/// A shown text and the real path behind it: a name that is not valid UTF-8 cannot be typed.
type Known = (String, PathBuf);

pub struct Address {
    entry: gtk::Entry,
    pop: gtk::Popover,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    known: RefCell<Vec<Known>>,
    rows: RefCell<Vec<Known>>,
    /// Stops the search for the text before this one.
    stop: RefCell<Arc<AtomicBool>>,
}

/// The folder meant by a text. Relative ones start at the open folder.
fn meant(text: &str, known: &[Known], here: &Path, home: &Path) -> PathBuf {
    if let Some(p) = remote::typed(text) {
        return p;
    }
    let after = |start: &str| {
        let rest = text.strip_prefix(start)?;
        (rest.is_empty() || rest.starts_with('/')).then(|| rest.trim_start_matches('/'))
    };
    let p = known
        .iter()
        .rev()
        .find_map(|(shown, p)| after(shown).map(|rest| p.join(rest)))
        .or_else(|| after("~").map(|rest| home.join(rest)))
        .unwrap_or_else(|| here.join(text));
    // "..", "." and a last slash are not kept, so the path can be shown as buttons.
    let mut clean = PathBuf::new();
    for c in p.components() {
        if c == Component::ParentDir {
            clean.pop();
        } else {
            clean.push(c);
        }
    }
    match remote::split(&p) {
        // Not out of the server.
        Some((server, path)) => remote::at(&server, &path),
        None => clean,
    }
}

/// Folders in `dir` whose names begin with `start`, in the order of the file list.
fn folders(dir: &Path, start: &str, stop: &AtomicBool) -> Vec<Vec<u8>> {
    let folded = listing::fold(start.as_bytes());
    let mut found: Vec<Vec<u8>> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .take_while(|_| !stop.load(Ordering::Relaxed))
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.as_bytes();
            (start.starts_with('.') || !name.starts_with(b"."))
                && listing::fold(name).starts_with(&folded)
                && e.file_type()
                    .is_ok_and(|t| t.is_dir() || t.is_symlink() && e.path().is_dir())
        })
        .map(|e| e.file_name().as_bytes().to_vec())
        .collect();
    found.sort_by(|a, b| listing::natural_cmp(a, b));
    found.truncate(MOST);
    found
}

impl Address {
    /// `here` gives the text shown for the open folder and its path. `go` gets the chosen folder,
    /// or nothing if the text was left as it was.
    pub fn new(
        entry: &gtk::Entry,
        here: impl Fn() -> Known + 'static,
        go: impl Fn(Option<PathBuf>) + 'static,
    ) -> Rc<Address> {
        let list = gtk::ListBox::new();
        list.add_css_class("picker");
        look::spoken(&list, "Suggested folders");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(320)
            .build();
        // The cursor stays in the entry, so nothing here may take the focus.
        let pop = gtk::Popover::builder()
            .child(&scroll)
            .autohide(false)
            .has_arrow(false)
            .can_focus(false)
            .halign(gtk::Align::Start)
            .position(gtk::PositionType::Bottom)
            .build();
        pop.set_parent(entry);
        let me = Rc::new(Address {
            entry: entry.clone(),
            pop,
            list: list.clone(),
            scroll,
            known: RefCell::default(),
            rows: RefCell::default(),
            stop: RefCell::default(),
        });
        let here = Rc::new(here);
        let go = Rc::new(go);

        let (a, h) = (Rc::downgrade(&me), here.clone());
        entry.connect_changed(move |_| {
            if let Some(a) = a.upgrade() {
                a.suggest(h.clone());
            }
        });
        let (a, h, g) = (Rc::downgrade(&me), here, go.clone());
        entry.connect_activate(move |e| {
            let Some(a) = a.upgrade() else { return };
            let (text, (shown, path)) = (e.text(), h());
            let to = a.chosen().map(|(_, p)| p).or_else(|| {
                let home = glib::home_dir();
                (text != shown).then(|| meant(&text, &a.known.borrow(), &path, &home))
            });
            a.hide();
            g(to);
        });
        let a = Rc::downgrade(&me);
        list.connect_row_activated(move |_, r| {
            let Some(a) = a.upgrade() else { return };
            let to = a.rows.borrow().get(r.index() as usize).cloned();
            a.hide();
            if let Some((_, p)) = to {
                go(Some(p));
            }
        });
        let a = Rc::downgrade(&me);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, _| {
            use gtk::gdk::Key;
            let Some(a) = a.upgrade().filter(|a| a.pop.is_visible()) else {
                return glib::Propagation::Proceed;
            };
            match key {
                Key::Down | Key::KP_Down => a.step(1),
                Key::Up | Key::KP_Up => a.step(-1),
                Key::Tab => a.complete(),
                Key::Escape => a.hide(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
        me
    }

    fn hide(&self) {
        self.stop.borrow().store(true, Ordering::Relaxed);
        self.pop.popdown();
        self.list.unselect_all();
        look::spoken(&self.entry, "Address");
    }

    /// The text is again that of the open folder.
    pub fn left(&self) {
        self.hide();
        self.known.borrow_mut().clear();
    }

    /// GTK wants this before the entry goes.
    pub fn close(&self) {
        self.pop.unparent();
    }

    fn chosen(&self) -> Option<Known> {
        let r = self.list.selected_row().filter(|_| self.pop.is_visible())?;
        self.rows.borrow().get(r.index() as usize).cloned()
    }

    /// Down from the last row, or up from the first, returns to the typed text.
    fn step(&self, by: i32) {
        let n = self.rows.borrow().len() as i32;
        let at = self.list.selected_row().map_or(-1, |r| r.index());
        let to = (at + 1 + by).rem_euclid(n + 1) - 1;
        let row = (to >= 0).then(|| self.list.row_at_index(to)).flatten();
        self.list.select_row(row.as_ref());
        let words = self.chosen().map_or("Address".into(), |(text, _)| {
            format!("Address. {text}, {} of {n}", to + 1)
        });
        look::spoken(&self.entry, &words);
        if let Some(r) = row {
            if let Some((_, y)) = r.translate_coordinates(&self.list, 0.0, 0.0) {
                let bar = self.scroll.vadjustment();
                bar.clamp_page(y, y + f64::from(r.height()));
            }
        }
    }

    /// Writes the chosen folder, or the first one, and goes on to the folders in it.
    fn complete(&self) {
        let first = || self.rows.borrow().first().cloned();
        if let Some((text, path)) = self.chosen().or_else(first) {
            self.known.borrow_mut().push((text.clone(), path));
            self.entry.set_text(&format!("{text}/"));
            self.entry.set_position(-1);
        }
    }

    fn suggest(self: &Rc<Self>, here: Rc<impl Fn() -> Known + 'static>) {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop
            .replace(stop.clone())
            .store(true, Ordering::Relaxed);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // Setting a text is reported twice; the first of the two is out of date by now.
            let Some(a) = weak.upgrade().filter(|_| !stop.load(Ordering::Relaxed)) else {
                return;
            };
            let text = a.entry.text().to_string();
            let (shown, path) = here();
            // Not while another window is in front.
            let typing = a
                .entry
                .state_flags()
                .contains(gtk::StateFlags::FOCUS_WITHIN);
            if text.is_empty() || text == shown || !typing {
                return a.hide();
            }
            if a.known.borrow().is_empty() {
                a.known.borrow_mut().push((shown, path.clone()));
            }
            let (before, start) = text.split_at(text.rfind('/').map_or(0, |i| i + 1));
            let dir = meant(before, &a.known.borrow(), &path, &glib::home_dir());
            let (d, s, st) = (dir.clone(), start.to_owned(), stop.clone());
            let found = gio::spawn_blocking(move || folders(&d, &s, &st)).await;
            if !stop.load(Ordering::Relaxed) {
                a.show(before, &dir, found.unwrap_or_default());
            }
        });
    }

    fn show(&self, before: &str, dir: &Path, names: Vec<Vec<u8>>) {
        if names.is_empty() {
            return self.hide();
        }
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        let mut rows = vec![];
        for name in names {
            let words = String::from_utf8_lossy(&name).into_owned();
            // set_text, never markup: these are file names.
            let l = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            l.set_text(&listing::plain(&words));
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            line.append(&look::icon("fm-folder-symbolic"));
            line.append(&l);
            self.list.append(&line);
            rows.push((
                format!("{before}{words}"),
                dir.join(OsStr::from_bytes(&name)),
            ));
        }
        let n = rows.len();
        self.rows.replace(rows);
        self.scroll.vadjustment().set_value(0.0);
        self.pop
            .set_size_request(self.entry.width().clamp(200, 560), -1);
        self.pop.popup();
        self.pop.present(); // or it would not shrink for fewer rows
        look::spoken(&self.entry, &format!("Address. {n} suggestions"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_means_the_right_folder() {
        let odd = PathBuf::from(OsStr::from_bytes(b"/a/b\xff"));
        let known = [("/a/b\u{fffd}".to_string(), odd.clone())];
        let m = |t| meant(t, &known, Path::new("/here/x"), Path::new("/home/me"));
        for (text, path) in [
            ("~", "/home/me"),
            ("~/Docs/", "/home/me/Docs"),
            ("~other", "/here/x/~other"),
            ("sub", "/here/x/sub"),
            ("../y", "/here/y"),
            ("/../..", "/"),
            ("/a/./b//c", "/a/b/c"),
            ("ssh://me@web/var/../../etc", "/dev/null/me@web/etc"),
        ] {
            assert_eq!(m(text).as_os_str(), path, "{text}");
        }
        assert_eq!(m("/a/b\u{fffd}/").as_os_str(), odd.as_os_str());
        assert_eq!(m("/a/b\u{fffd}/c"), odd.join("c"));
        assert_eq!(m("/a/b\u{fffd}c"), Path::new("/a/b\u{fffd}c"));
    }

    #[test]
    fn typed_text_does_not_leave_a_server() {
        let here = Path::new("/dev/null/web/var");
        let m = |t| {
            meant(
                t,
                &[("ssh://web/var".into(), here.into())],
                here,
                Path::new("/home/me"),
            )
        };
        for (text, path) in [
            ("www", "/dev/null/web/var/www"),
            ("../../../etc", "/dev/null/web/etc"),
            ("ssh://web/var/../../../etc", "/dev/null/web/etc"),
            ("/etc", "/etc"),
        ] {
            assert_eq!(m(text), Path::new(path), "{text}");
        }
    }

    #[test]
    fn suggests_folders_only() {
        let t = std::env::temp_dir().join(format!("fm-address-{}", std::process::id()));
        for d in ["Doc 10", "doc 2", ".doc", "other"] {
            std::fs::create_dir_all(t.join(d)).unwrap();
        }
        std::fs::write(t.join("doc.txt"), "").unwrap();
        std::os::unix::fs::symlink("other", t.join("docs")).unwrap();
        let go = AtomicBool::new(false);
        let found = |s| folders(&t, s, &go);
        assert_eq!(found("DOC"), [&b"doc 2"[..], b"Doc 10", b"docs"]);
        assert_eq!(found("."), [b".doc"]);
        assert!(folders(&t.join("gone"), "", &go).is_empty());
        std::fs::remove_dir_all(&t).unwrap();
    }
}
