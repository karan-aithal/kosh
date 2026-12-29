//! GTK4 front end. All file logic lives in the `listing` and `ops` crates.
//! Set BENCH=1 to load a folder, scroll, print timings and exit.
mod address;
mod archives;
mod backups;
mod batch;
mod compare;
mod copies;
mod editor;
mod edits;
mod find;
mod folders;
mod goto;
mod history;
mod home;
mod keep;
mod keys;
mod label;
mod language;
mod learned;
mod lines;
mod look;
mod model;
mod names;
mod open;
mod pane;
mod picker;
mod prefs;
mod preview;
mod props;
mod review;
mod rules;
mod saved;
mod servers;
mod session;
mod share;
mod sidebar;
mod sides;
mod sorting;
mod spaces;
mod suggest;
mod sync;
mod terminal;
mod thumbs;
mod trash;
mod usage;

use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use home::data_dir;
use ops::Kind;
use pane::{next_frame, Pane};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{atomic::AtomicBool, atomic::Ordering, Arc, Mutex},
    time::Instant,
};

/// One side of the window: a row of tabs, each with a folder view.
struct Half {
    book: gtk::Notebook,
    panes: RefCell<Vec<Pane>>,
}

impl Half {
    fn shown(&self) -> Option<Pane> {
        let i = self.book.current_page()? as usize;
        self.panes.borrow().get(i).cloned()
    }
}

/// The box at the bottom right about the running job.
struct Card {
    root: gtk::Box,
    title: gtk::Label,
    from: gtk::Label,
    state: gtk::Label,
    bar: gtk::ProgressBar,
    detail: gtk::Label,
}

struct App {
    /// The review of each drive that was looked at, by the identity of the drive.
    drafts: review::Drafts,
    win: gtk::ApplicationWindow,
    /// Left and right. The right one is hidden while it has no tabs.
    halves: [Half; 2],
    /// The half used last: keys, header and sidebar act on it.
    at: Cell<usize>,
    jump: RefCell<listing::Jump>,
    header: gtk::HeaderBar,
    side: sidebar::Sidebar,
    side_box: gtk::Box,
    dual: gtk::Button,
    preview: Rc<preview::Preview>,
    preview_button: gtk::Button,
    /// The window of the Space key, while it is open.
    quick_view: RefCell<Option<preview::Quick>>,
    closed: RefCell<Vec<PathBuf>>,
    spaces: spaces::Spaces,
    backing: backups::Now,
    /// Messages, shown for a while over the lists.
    status: gtk::Label,
    said: Cell<u32>,
    card: Card,
    stop: gtk::Button,
    hold: gtk::Button,
    retry: gtk::Button,
    /// Runs the queue, one item at a time.
    worker: Arc<Mutex<ops::Ops>>,
    /// Rename, new folder and undo, so they do not wait for a long copy.
    quick: Arc<Mutex<ops::Ops>>,
    orders: Rc<pane::Orders>,
    prefs: RefCell<prefs::Prefs>,
    prefs_note: RefCell<String>,
    prefs_saving: Cell<bool>,
    prefs_dirty: Cell<bool>,
    queue: Arc<Mutex<ops::Queue>>,
    pause: Arc<AtomicBool>,
    bytes: Arc<ops::Bytes>,
    /// What is under way comes from a server and goes to one.
    through_here: Cell<bool>,
    /// Items done and items in all, of the running job.
    step: Cell<(i64, i64)>,
    running: Cell<bool>,
    /// A job was added while the worker was busy: look once more before resting.
    again: Cell<bool>,
    /// Copies wait for a lost connection.
    cut: Cell<bool>,
    /// A server was connected again while the worker was busy: `go_on` when it rests.
    owed: Cell<bool>,
    cancel: Arc<AtomicBool>,
    keys: RefCell<keys::Keys>,
    trash: trash::Shown,
    history: history::Shown,
    links: servers::Links,
    edits: edits::Edits,
    editors: editor::Open,
    terminals: terminal::Terminals,
    /// The file keys attached to each open list, so a changed key reaches all of them.
    file_keys: RefCell<Vec<(usize, glib::WeakRef<gtk::Shortcut>)>>,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What the desktop knows the program by: the name of its menu entry, its window and its icon.
/// The files in `packaging/` are named after it.
pub const ID: &str = "io.github.karan_aithal.kosh";

fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS"))?
                .split_whitespace()
                .nth(1)?
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(0)
        / 1024
}

/// Why a file cannot have this name; empty if it can.
fn name_problem(name: &str) -> &'static str {
    match name {
        "" => "Type a name",
        "." | ".." => "That name has a special meaning; choose another",
        n if n.contains('/') => "A name can't contain “/”",
        n if n.len() > 255 => "That name is too long",
        _ => "",
    }
}

/// Trash and delete meet no conflicts, so the policy does not matter.
fn plain(items: Vec<PathBuf>) -> Vec<(PathBuf, ops::Policy)> {
    items.into_iter().map(|i| (i, ops::Policy::Skip)).collect()
}

impl App {
    fn half(&self) -> &Half {
        &self.halves[self.at.get()]
    }

    fn current(&self) -> Option<Pane> {
        self.half().shown().or_else(|| self.halves[0].shown())
    }

    /// Of the other workspaces too, if they are open.
    fn all_panes(&self) -> Vec<Pane> {
        let shown = self.halves.iter();
        let shown = shown.flat_map(|h| h.panes.borrow().clone());
        shown.chain(self.spaces.panes()).collect()
    }

    fn is_dual(&self) -> bool {
        !self.halves[1].panes.borrow().is_empty()
    }

    /// Shows a message for some seconds. An empty one removes the last.
    fn say(self: &Rc<Self>, m: &str) {
        let m = &listing::plain(m);
        self.status.set_text(m);
        self.status.set_visible(!m.is_empty());
        let n = self.said.get().wrapping_add(1);
        self.said.set(n);
        if !m.is_empty() {
            // Screen readers read out a new name of the active window, and nothing else that
            // GTK 4.6 can send. They skip a name they just heard, hence the changing space.
            let end = if n.is_multiple_of(2) { "" } else { " " };
            look::spoken(&self.win, &format!("{m}{end}"));
        }
        let app = Rc::downgrade(self);
        glib::timeout_add_seconds_local_once(8, move || {
            if let Some(a) = app.upgrade().filter(|a| a.said.get() == n) {
                a.status.set_visible(false);
            }
        });
    }

    fn reload_all(self: &Rc<Self>) {
        for p in self.all_panes() {
            p.refresh();
        }
        self.trash.refresh();
        history::refresh(self);
    }

    /// Ctrl+K: type a few letters of a folder you use, Enter goes there.
    fn open_jump(self: &Rc<Self>) {
        let found: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
        let (app, keep) = (self.clone(), found.clone());
        let find = move |q: &str, show: &picker::Show| {
            // No disk access here: a dead network drive must not freeze typing.
            let hits = app.jump.borrow().find(q, unix_now(), 12);
            let rows = hits
                .iter()
                .map(|p| picker::Row {
                    text: listing::visible(p),
                    side: String::new(),
                    marks: vec![],
                })
                .collect();
            *keep.borrow_mut() = hits;
            show(rows, "", true);
        };
        let app = self.clone();
        let go = move |i: usize| {
            let (app, Some(p)) = (app.clone(), found.borrow().get(i).cloned()) else {
                return;
            };
            glib::spawn_future_local(async move {
                let q = p.clone();
                // Gone for good only if its parent is still there; else a drive is unplugged.
                let gone = gio::spawn_blocking(move || {
                    !q.exists() && q.parent().is_some_and(Path::exists)
                });
                if gone.await.unwrap_or(false) {
                    app.jump.borrow_mut().forget(&p);
                    app.jump.borrow().save(&data_dir().join("jump"));
                    app.say(&format!("{} no longer exists", p.display()));
                } else {
                    app.with_pane(|pane| pane.navigate(p));
                }
            });
        };
        let cut = gtk::pango::EllipsizeMode::Start;
        picker::open(
            &self.win,
            "Go to folder",
            "Type part of a folder name",
            cut,
            find,
            go,
        );
    }

    /// Makes the header, sidebar and status line show the active view.
    fn sync(&self) {
        let Some(p) = self.current() else { return };
        if self.header.title_widget().as_ref() != Some(p.0.bar.upcast_ref()) {
            self.header.set_title_widget(Some(&p.0.bar));
        }
        let dual = self.is_dual();
        for (i, h) in self.halves.iter().enumerate() {
            if i == self.at.get() {
                h.book.add_css_class("active");
            } else {
                h.book.remove_css_class("active");
            }
        }
        self.halves[1].book.set_visible(dual);
        if dual {
            self.dual.add_css_class("on");
        } else {
            self.dual.remove_css_class("on");
        }
        let path = p.path();
        let possible = !p.is_offline();
        for a in keys::ACTIONS.iter().filter(|a| a.changes_files()) {
            let action = self.win.lookup_action(a.id);
            if let Some(a) = action.and_downcast::<gio::SimpleAction>() {
                a.set_enabled(possible);
            }
        }
        self.side.select(&path);
        self.show_star(&p);
        self.show_preview();
        self.terminals.follow(&p);
        // Only a new one: setting it again would cut off a message being read out.
        let mut title = p.0.tab.text().to_string();
        if let Some(name) = self.spaces.name() {
            title += &format!(" – {name}");
        }
        if self.win.title().as_deref() != Some(&*title) {
            self.win.set_title(Some(&title));
        }
    }

    fn show_star(&self, p: &Pane) {
        let (star, on) = (&p.0.star, self.side.is_bookmark(&p.path()));
        if on {
            star.add_css_class("on");
        } else {
            star.remove_css_class("on");
        }
        let what = if on {
            "Remove this bookmark"
        } else {
            "Bookmark this folder"
        };
        look::name(star, what);
    }

    fn toggle_bookmark(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        match self.side.toggle_bookmark(&p.path()) {
            Ok(true) => self.say("Bookmarked"),
            Ok(false) => self.say("Bookmark removed"),
            Err(e) => self.say(&format!("Couldn't save the bookmarks: {e}")),
        }
        self.side.fill(self);
        self.sync();
    }

    /// F6: from pane to pane, then into the terminal if there is one, and round again.
    fn other_pane(self: &Rc<Self>) {
        if self.terminals.typing.get() {
            if self.is_dual() && self.at.replace(0) != 0 {
                self.sync();
            }
            return self.with_pane(|p| p.focus_list());
        }
        let last = !self.is_dual() || self.at.get() == 1;
        if last && terminal::focus(self) {
            return;
        }
        if !self.is_dual() {
            return self.say("Press F3 to open a second pane first");
        }
        self.at.set(1 - self.at.get());
        self.sync();
        self.with_pane(|p| p.focus_list());
    }

    fn next_tab(&self) {
        let book = &self.half().book;
        if let (Some(i), n @ 1..) = (book.current_page(), book.n_pages()) {
            book.set_current_page(Some((i + 1) % n));
            self.with_pane(|p| p.focus_list());
        }
    }

    fn reopen_tab(self: &Rc<Self>) {
        let last = self.closed.borrow_mut().pop();
        match last {
            Some(p) => drop(self.add_tab(self.at.get(), &p, true)),
            None => self.say("No closed tab to reopen"),
        }
    }

    fn open_in_tabs(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        let items = p.aimed();
        if items.is_empty() {
            return self.say("Nothing is selected");
        }
        let app = self.clone();
        glib::spawn_future_local(async move {
            let dirs = gio::spawn_blocking(move || {
                items
                    .into_iter()
                    .filter(|i| i.is_dir() || remote::is_dir(i).unwrap_or(false))
                    .take(10)
                    .collect::<Vec<_>>()
            });
            let dirs = dirs.await.unwrap_or_default();
            if dirs.is_empty() {
                app.say("Select a folder to open it in a new tab");
            }
            for d in dirs {
                app.add_tab(app.at.get(), &d, true);
            }
        });
    }

    fn copy_path(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        let mut items = p.aimed();
        if items.is_empty() {
            items.push(p.path());
        }
        if items.iter().any(|i| i.to_str().is_none()) {
            return self.say("A name here is not valid text, so its path cannot be copied");
        }
        let all: Vec<_> = items.iter().map(|i| remote::shown(i)).collect();
        self.win.clipboard().set_text(&all.join("\n"));
        self.say(&format!("Copied {} path(s)", all.len()));
    }

    /// The right-click menu, at the pointer or at the top of the list.
    fn popup_menu(&self, pane: &Pane, at: Option<(f64, f64)>) {
        let any = !pane.selected().is_empty();
        // A folder that only holds what a search found: nothing that changes files.
        let holder = !any && !pane.aimed().is_empty();
        let menu = gio::Menu::new();
        let here = any && !pane.is_remote();
        let packed = here && pane.selected().iter().all(|p| archives::is_archive(p));
        let groups = menu_groups(any, holder, pane.has_results(), here, packed);
        for ids in groups {
            let part = gio::Menu::new();
            for id in ids {
                let Some(i) = keys::ACTIONS.iter().position(|a| a.id == *id) else {
                    continue; // never: a test looks at every name
                };
                let what = keys::ACTIONS[i].what;
                let item = gio::MenuItem::new(Some(what), Some(&format!("win.{id}")));
                let key = self.keys.borrow().shown(i).to_owned();
                if !key.is_empty() {
                    item.set_attribute_value("accel", Some(&key.to_variant()));
                }
                part.append_item(&item);
            }
            menu.append_section(None, &part);
        }
        let pop = gtk::PopoverMenu::from_model(Some(&menu));
        // Not the scroll frame: it would never tell the menu its full size.
        pop.set_parent(&pane.0.root);
        pop.set_has_arrow(false);
        look::spoken(&pop, "Actions");
        pop.set_halign(gtk::Align::Start);
        let (x, y) = at.unwrap_or((24.0, 48.0));
        let moved = pane.0.scroll.translate_coordinates(&pane.0.root, x, y);
        let (x, y) = moved.unwrap_or((x, y));
        pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        // Later, because the chosen action runs after the menu has closed.
        let pane = pane.clone();
        pop.connect_closed(move |p| {
            let (p, pane) = (p.clone(), pane.clone());
            glib::idle_add_local_once(move || {
                p.unparent();
                // GTK would leave the keys with the tab.
                pane.focus_list();
            });
        });
        pop.popup();
    }

    /// Asks for the password of a locked drive, and shows which programs keep one busy.
    fn mount_questions(&self) -> gtk::MountOperation {
        gtk::MountOperation::new(Some(&self.win))
    }

    fn eject(self: &Rc<Self>, m: &gio::Mount) {
        let (app, name) = (self.clone(), m.name());
        self.say(&format!("Ejecting {name}…"));
        let done = move |r: Result<(), glib::Error>| match r {
            Ok(()) => app.say(&format!("{name} can be unplugged now")),
            Err(e) => app.say(&format!("{name} was not ejected: {e}")),
        };
        let (flags, op) = (gio::MountUnmountFlags::NONE, self.mount_questions());
        let none = None::<&gio::Cancellable>;
        if m.can_eject() {
            m.eject_with_operation(flags, Some(&op), none, done);
        } else {
            m.unmount_with_operation(flags, Some(&op), none, done);
        }
    }

    fn mount(self: &Rc<Self>, name: &str, v: &gio::Volume) {
        self.say(&format!("Mounting {name}…"));
        let (app, vol) = (self.clone(), v.clone());
        v.mount(
            gio::MountMountFlags::NONE,
            Some(&self.mount_questions()),
            None::<&gio::Cancellable>,
            move |r| match r {
                // Another program can have been faster.
                Err(e) if !e.matches(gio::IOErrorEnum::AlreadyMounted) => {
                    app.say(&format!("Could not mount: {e}"))
                }
                _ => {
                    app.say("");
                    if let Some(p) = vol.get_mount().and_then(|m| m.root().path()) {
                        app.with_pane(|pane| pane.navigate(p));
                    }
                }
            },
        );
    }

    /// F3: show or hide the second pane. Its tabs can be reopened with Ctrl+Shift+T.
    fn toggle_dual(self: &Rc<Self>) {
        if self.is_dual() {
            let all = self.halves[1].panes.borrow().clone();
            return self.close_tabs(1, all);
        }
        let start = self.current().map_or_else(glib::home_dir, |p| p.path());
        self.add_tab(1, &start, true);
        self.at.set(0);
        self.sync();
    }

    fn make_active(&self, half: usize) {
        if self.at.replace(half) != half {
            self.sync();
        }
    }

    /// Remembers which half was used last: keys and paste act on it.
    fn watch_focus(self: &Rc<Self>, half: usize) {
        let book = &self.halves[half].book;
        let fc = gtk::EventControllerFocus::new();
        let app = Rc::downgrade(self);
        fc.connect_enter(move |_| {
            if let Some(a) = app.upgrade() {
                a.make_active(half);
            }
        });
        book.add_controller(fc);
        // A click on an empty part gives no focus event, so watch clicks too.
        let click = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let app = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(a) = app.upgrade() {
                a.make_active(half);
            }
        });
        book.add_controller(click);
    }

    /// F7 / F8: copy or move the selection into the folder of the other pane.
    fn send_to_other(self: &Rc<Self>, cut: bool) {
        let at = self.at.get();
        let (Some(from), Some(to)) = (self.halves[at].shown(), self.halves[1 - at].shown()) else {
            return self.say("Press F3 to open a second pane first");
        };
        let items = from.selected();
        if items.is_empty() {
            return self.say("Nothing is selected");
        }
        self.paste_into(items, cut, to.path());
    }

    fn make_pane(self: &Rc<Self>, path: &Path) -> Pane {
        let pane = Pane::new(path, self.orders.clone());
        let p = self.prefs.borrow().clone();
        pane.show_hidden(p.show_hidden());
        pane.folders_first(p.folders_first());
        pane.show_tree(p.results_as_tree());
        let app = Rc::downgrade(self);
        *pane.0.on_message.borrow_mut() = Some(Box::new({
            let app = app.clone();
            move |m| {
                if let Some(a) = app.upgrade() {
                    a.say(m)
                }
            }
        }));
        *pane.0.on_far.borrow_mut() = Some(Box::new({
            let (app, pane) = (app.clone(), Rc::downgrade(&pane.0));
            move |items| {
                if let Some((a, p)) = app.upgrade().zip(pane.upgrade()) {
                    edits::open(&a, Pane(p), items, false);
                }
            }
        }));
        *pane.0.on_select.borrow_mut() = Some(Box::new({
            let app = app.clone();
            move |p| {
                let app = app.upgrade();
                let front = |a: &Rc<App>| a.current().is_some_and(|c| Rc::ptr_eq(&c.0, &p.0));
                if let Some(a) = app.filter(front) {
                    a.show_preview();
                }
            }
        }));
        *pane.0.on_offline.borrow_mut() = Some(Box::new({
            let app = app.clone();
            move |p| {
                if let Some((a, (server, _))) = app.upgrade().zip(remote::split(p)) {
                    servers::connect(&a, &server, Some(p.to_owned()));
                }
            }
        }));
        *pane.0.on_change.borrow_mut() = Some(Box::new({
            let app = app.clone();
            move |p| {
                if let Some(a) = app.upgrade() {
                    let path = p.path();
                    let near = remote::split(&path).is_none();
                    if near && a.jump.borrow_mut().visit(&path, unix_now()) {
                        a.jump.borrow().save(&data_dir().join("jump"));
                    }
                    let name = path
                        .file_name()
                        .map_or("File System".into(), |_| remote::name(&path));
                    p.0.tab.set_text(&name);
                    p.0.tab.set_tooltip_text(Some(&remote::shown(&path)));
                    p.speak_as(&format!("Files in {name}"));
                    if let Some(tab) = p.0.tab.parent().and_then(|b| b.parent()) {
                        look::spoken(&tab, &name);
                    }
                    a.sync();
                }
            }
        }));
        // Dragging files out and dropping them in. The press is seen before GTK's own handling.
        let press = gtk::GestureClick::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let p = Rc::downgrade(&pane.0);
        press.connect_pressed(move |g, _, x, y| {
            let ctrl = gtk::gdk::ModifierType::CONTROL_MASK;
            if let Some(p) = p.upgrade() {
                Pane(p).press(x, y, g.current_event_state().contains(ctrl));
            }
        });
        pane.0.scroll.add_controller(press);
        let p = Rc::downgrade(&pane.0);
        let pick = move |x, y| p.upgrade().map_or(vec![], |p| Pane(p).drag_files(x, y));
        share::drag_from(&pane.0.scroll, pick, |_| {});
        let p = Rc::downgrade(&pane.0);
        share::drop_into(self, &pane.0.scroll, move |at| {
            Pane(p.upgrade()?).drop_place(at)
        });
        // By itself GTK goes from row to row with Tab, so it would take forever to get out.
        let tab = gtk::EventControllerKey::new();
        tab.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = app.clone();
        tab.connect_key_pressed(move |c, key, _, mods| {
            use gtk::gdk::{Key, ModifierType as Mods};
            let other = mods.intersects(Mods::CONTROL_MASK | Mods::ALT_MASK);
            let (Some(a), Some(w)) = (a.upgrade(), c.widget()) else {
                return glib::Propagation::Proceed;
            };
            match key {
                Key::Tab | Key::KP_Tab if !other => a.leave_list(),
                Key::ISO_Left_Tab if !other => {
                    w.grab_focus();
                    w.root()
                        .map(|r| r.child_focus(gtk::DirectionType::TabBackward));
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        pane.0.scroll.add_controller(tab);
        let click = gtk::GestureClick::builder().button(3).build();
        let p = pane.clone();
        click.connect_pressed(move |_, _, x, y| {
            if let Some(a) = app.upgrade() {
                p.select_at(x, y);
                a.popup_menu(&p, Some((x, y)));
            }
        });
        pane.0.scroll.add_controller(click);
        self.attach_shortcuts(&pane);
        pane
    }

    fn add_tab(self: &Rc<Self>, half: usize, path: &Path, load: bool) -> Pane {
        let pane = self.make_pane(path);
        let h = &self.halves[half];
        h.panes.borrow_mut().push(pane.clone());
        let n = h
            .book
            .append_page(&pane.0.root, Some(&self.tab_label(half, &pane)));
        h.book.set_current_page(Some(n));
        if load {
            pane.navigate(path.to_owned());
        }
        pane
    }

    /// Folder icon, name, and a close button. A middle click closes too.
    fn tab_label(self: &Rc<Self>, half: usize, pane: &Pane) -> gtk::Box {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        b.add_css_class("tab-label");
        let x = look::button("fm-x-symbolic", "Close tab", "");
        x.set_valign(gtk::Align::Center);
        b.append(&look::icon("fm-folder-full-symbolic"));
        b.append(&pane.0.tab);
        b.append(&x);
        let close = {
            let (app, root) = (Rc::downgrade(self), pane.0.root.downgrade());
            move || {
                if let (Some(a), Some(root)) = (app.upgrade(), root.upgrade()) {
                    a.close_page(half, a.halves[half].book.page_num(&root));
                }
            }
        };
        let c = close.clone();
        x.connect_clicked(move |_| c());
        let middle = gtk::GestureClick::builder().button(2).build();
        middle.connect_released(move |_, _, _, _| close());
        b.add_controller(middle);
        b
    }

    /// Tab in a file list: on to the right side, or from there back to the top.
    fn leave_list(&self) {
        let forward = gtk::DirectionType::TabForward;
        if self.at.get() == 0 && self.is_dual() {
            self.halves[1].book.child_focus(forward);
        } else {
            self.header.child_focus(forward);
        }
    }

    /// Asks first if a program runs in a terminal of the tab.
    fn close_page(self: &Rc<Self>, half: usize, page: Option<u32>) {
        let pane = page.and_then(|i| self.halves[half].panes.borrow().get(i as usize).cloned());
        self.close_tabs(half, pane.into_iter().collect());
    }

    fn close_tabs(self: &Rc<Self>, half: usize, panes: Vec<Pane>) {
        if !panes.iter().any(|p| self.terminals.has(p)) {
            return panes.iter().for_each(|p| self.drop_page(half, p));
        }
        let app = self.clone();
        glib::spawn_future_local(async move {
            if terminal::may_close_tabs(&app, &panes).await {
                panes.iter().for_each(|p| app.drop_page(half, p));
            }
        });
    }

    /// The last tab on the left stays; closing the last on the right closes that pane.
    fn drop_page(&self, half: usize, pane: &Pane) {
        let h = &self.halves[half];
        let page = h.book.page_num(&pane.0.root);
        let Some(i) = page.filter(|_| half == 1 || h.panes.borrow().len() > 1) else {
            return;
        };
        let pane = h.panes.borrow_mut().remove(i as usize);
        self.terminals.forget(&pane);
        self.closed.borrow_mut().push(pane.path());
        h.book.remove_page(Some(i));
        pane.close();
        if !self.is_dual() {
            self.at.set(0);
        }
        self.sync();
    }

    /// Why an action cannot do anything now, if that is known without looking at files.
    fn why_not(&self, act: &keys::Action) -> Option<&'static str> {
        // ponytail: until the tasks after P3-07 are done. Without this list the actions would
        // fail as well: the path of a folder on a server cannot be used here, see `remote::at`.
        let pane = self.current();
        if act.needs_files() && pane.as_ref().is_some_and(|p| p.is_remote()) {
            return Some("not built yet for servers");
        }
        if act.changes_files() && pane.is_some_and(|p| p.is_offline()) {
            return Some("not connected");
        }
        let (button, why) = match act.id {
            "next-tab" if self.half().book.n_pages() < 2 => return Some("there is only one tab"),
            "job-hold" => (&self.hold, "nothing is running"),
            "job-stop" => (&self.stop, "nothing is running"),
            "job-retry" => (&self.retry, "nothing failed"),
            _ => return None,
        };
        (!button.get_visible()).then_some(why)
    }

    /// Runs an action, or says why it cannot.
    fn run(self: &Rc<Self>, act: &keys::Action) {
        match self.why_not(act) {
            Some(why) => self.say(&format!("“{}” can't be used now: {why}", act.what)),
            None => (act.run)(self),
        }
    }

    fn with_pane(&self, f: impl FnOnce(&Pane)) {
        if let Some(p) = self.current() {
            f(&p);
        }
    }

    fn new_tab(self: &Rc<Self>) {
        let p = self.current().map_or_else(glib::home_dir, |p| p.path());
        self.add_tab(self.at.get(), &p, true);
    }

    /// Puts the file keys on one list.
    fn attach_shortcuts(self: &Rc<Self>, pane: &Pane) {
        let sc = gtk::ShortcutController::new();
        // Before the list, that would take Space for itself.
        sc.set_propagation_phase(gtk::PropagationPhase::Capture);
        let mut attached = self.file_keys.borrow_mut();
        attached.retain(|(_, s)| s.upgrade().is_some());
        for (i, act) in keys::ACTIONS.iter().enumerate().filter(|(_, a)| a.on_files) {
            let app = Rc::downgrade(self);
            let s = gtk::Shortcut::new(
                Some(keys::trigger(self.keys.borrow().get(i))),
                Some(gtk::CallbackAction::new(move |_, _| {
                    if let Some(a) = app.upgrade() {
                        a.run(act);
                    }
                    glib::Propagation::Stop
                })),
            );
            attached.push((i, s.downgrade()));
            sc.add_shortcut(s);
        }
        let app = Rc::downgrade(self);
        sc.add_shortcut(gtk::Shortcut::new(
            Some(keys::trigger("BackSpace")),
            Some(gtk::CallbackAction::new(move |_, _| {
                if let Some(a) = app.upgrade() {
                    a.with_pane(|p| p.up());
                }
                glib::Propagation::Stop
            })),
        ));
        pane.0.scroll.add_controller(sc);
    }

    /// Makes the keys in `self.keys` the ones in force.
    fn apply_keys(&self) {
        let keys = self.keys.borrow();
        for (i, s) in self.file_keys.borrow().iter() {
            if let Some(s) = s.upgrade() {
                s.set_trigger(Some(keys::trigger(keys.get(*i))));
            }
        }
        let Some(app) = self.win.application() else {
            return;
        };
        for (i, act) in keys::ACTIONS
            .iter()
            .enumerate()
            .filter(|(_, a)| !a.on_files)
        {
            let key = Some(keys.get(i)).filter(|k| !k.is_empty());
            // In a terminal the program gets all others, or Ctrl+W would close the tab instead
            // of deleting a word.
            let key = key.filter(|k| !self.terminals.typing.get() || keys::above_terminal(k));
            app.set_accels_for_action(&format!("win.{}", act.id), key.as_slice());
        }
        for i in 0..9 {
            let key = format!("<Alt>{}", i + 1);
            let key = (!self.terminals.typing.get()).then_some(key.as_str());
            app.set_accels_for_action(&format!("win.tab({i})"), key.as_slice());
        }
    }

    fn copy_sel(self: &Rc<Self>, cut: bool) {
        let items = self.current().map_or(vec![], |p| p.selected());
        if items.is_empty() {
            // Said aloud, because an earlier copy is still there and would be pasted.
            return self.say("Nothing is selected");
        }
        let app = self.clone();
        glib::spawn_future_local(async move {
            let n = items.len();
            let forms = gio::spawn_blocking(move || share::encode(&items, cut)).await;
            let Ok(forms) = forms else { return };
            let set = app
                .win
                .clipboard()
                .set_content(Some(&share::provider(forms)));
            app.say(&match (set, cut) {
                (Err(e), _) => format!("Couldn't use the clipboard: {e}"),
                (_, true) => format!("{n} item(s) cut"),
                (_, false) => format!("{n} item(s) copied"),
            });
        });
    }

    /// Pastes files copied or cut here or in another program.
    fn paste(self: &Rc<Self>) {
        let Some(dst) = self.current().map(|p| p.path()) else {
            return;
        };
        let app = self.clone();
        glib::spawn_future_local(async move {
            let clip = app.win.clipboard();
            let offer = match share::read(&clip).await {
                Ok(Some(o)) if !o.files.is_empty() => o,
                Ok(_) => return app.say("There are no files to paste"),
                Err(e) => return app.say(&format!("Couldn't read the clipboard: {e}")),
            };
            if offer.other > 0 {
                app.say(&format!(
                    "{} item(s) are not on this computer and were left out",
                    offer.other
                ));
            }
            // Cut files can be pasted once: afterwards they are no longer there.
            if app.send(offer.files, offer.cut, dst).await && offer.cut {
                let _ = clip.set_content(None::<&gtk::gdk::ContentProvider>);
            }
        });
    }

    fn paste_into(self: &Rc<Self>, items: Vec<PathBuf>, cut: bool, dst: PathBuf) {
        let app = self.clone();
        glib::spawn_future_local(async move { app.send(items, cut, dst).await });
    }

    /// Asks about names already taken, then queues the job. False if nothing was queued.
    async fn send(self: &Rc<Self>, mut items: Vec<PathBuf>, cut: bool, dst: PathBuf) -> bool {
        let kind = if cut { Kind::Move } else { Kind::Copy };
        if cut {
            items.retain(|i| i.parent() != Some(&dst)); // already there
        }
        if items.is_empty() {
            return false;
        }
        if items
            .iter()
            .chain([&dst])
            .any(|p| remote::split(p).is_some())
        {
            return self.send_far(kind, items, dst).await;
        }
        // What is in the way: nothing, a file, or a folder a folder could merge with.
        let to = dst.clone();
        let look = gio::spawn_blocking(move || {
            let real_dir = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_dir());
            let clash = |i: &PathBuf| {
                let there = to.join(i.file_name()?);
                there.symlink_metadata().ok()?;
                Some(real_dir(i) && real_dir(&there))
            };
            items
                .into_iter()
                .map(|i| (clash(&i), i))
                .collect::<Vec<_>>()
        });
        let Ok(found) = look.await else { return false };
        // A copy beside its original is a duplicate: no question to ask.
        let beside = |i: &Path| i.parent() == Some(&dst);
        let mut choice = [ops::Policy::Skip; 2]; // for files, for folders
        for folders in [false, true] {
            let n = found
                .iter()
                .filter(|f| f.0 == Some(folders) && !beside(&f.1))
                .count();
            if n > 0 {
                match self.ask_conflict(n, folders, false).await {
                    Some(p) => choice[usize::from(folders)] = p,
                    None => return false,
                }
            }
        }
        let items = found
            .into_iter()
            .map(|(c, i)| {
                let policy = match c {
                    _ if beside(&i) => ops::Policy::KeepBoth,
                    Some(folder) => choice[usize::from(folder)],
                    None => ops::Policy::Skip,
                };
                (i, policy)
            })
            .collect();
        self.enqueue(kind, items, dst);
        true
    }

    /// As `send`, when one side is on a server.
    async fn send_far(self: &Rc<Self>, kind: Kind, items: Vec<PathBuf>, dst: PathBuf) -> bool {
        let far = |p: &Path| remote::split(p).is_some();
        let to_server = far(&dst);
        let done = match kind {
            Kind::Move => "moved",
            _ => "copied",
        };
        let to = dst.clone();
        let look = gio::spawn_blocking(move || -> io::Result<Vec<_>> {
            // What each is: nothing, something, or a folder.
            let sort = |all: &[PathBuf]| -> io::Result<Vec<Option<bool>>> {
                if all.first().is_some_and(|p| far(p)) {
                    return remote::there(all);
                }
                let near = |p: &PathBuf| p.symlink_metadata().ok().map(|m| m.is_dir());
                Ok(all.iter().map(near).collect())
            };
            // Both can come together, from the drop stack.
            let (a, mut b): (Vec<_>, Vec<_>) = items.into_iter().partition(|i| far(i));
            let mut found = [sort(&a)?, sort(&b)?].concat();
            let mut all = a;
            all.append(&mut b);
            let name = |i: &PathBuf| to.join(i.file_name().unwrap_or_default());
            let old = sort(&all.iter().map(name).collect::<Vec<_>>())?;
            for (new, old) in found.iter_mut().zip(old) {
                *new = old.map(|old| old && *new == Some(true));
            }
            Ok(found.into_iter().zip(all).collect())
        });
        let found = match look.await {
            Ok(Ok(f)) => f,
            Ok(Err(e)) => {
                self.say(&format!("Nothing was {done}: {}", ops::why(&e)));
                return false;
            }
            Err(_) => return false,
        };
        // A copy beside its original is a duplicate: no question to ask.
        let beside = |i: &Path| i.parent() == Some(&dst);
        let mut choice = [ops::Policy::Skip; 2]; // for files, for folders
        for folders in [false, true] {
            let asked = |f: &&(Option<bool>, PathBuf)| f.0 == Some(folders) && !beside(&f.1);
            let n = found.iter().filter(asked).count();
            if n > 0 {
                match self.ask_conflict(n, folders, to_server).await {
                    Some(p) => choice[usize::from(folders)] = p,
                    None => return false,
                }
            }
        }
        let policy = |c: Option<bool>, i: &Path| match c {
            _ if beside(i) => ops::Policy::KeepBoth,
            Some(folder) => choice[usize::from(folder)],
            None => ops::Policy::Skip,
        };
        let items = found.into_iter().map(|(c, i)| {
            let policy = policy(c, &i);
            (i, policy)
        });
        let items = items.collect();
        self.enqueue(kind, items, dst);
        true
    }

    /// One answer per kind of conflict. `None` means the whole paste is cancelled.
    async fn ask_conflict(&self, n: usize, folders: bool, far: bool) -> Option<ops::Policy> {
        let what = if folders { "folder" } else { "file" };
        let d = gtk::MessageDialog::builder()
            .transient_for(&self.win)
            .modal(true)
            .message_type(gtk::MessageType::Question)
            .text(format!("{n} {what}(s) already exist here"))
            .secondary_text(format!(
                "The choice applies to every {what} in this paste. {}",
                match (far, folders) {
                    (false, _) => "A replaced item goes to the trash.",
                    (true, false) => "A server has no trash: a replaced file is gone for good.",
                    (true, true) => "Merging keeps what is there.",
                }
            ))
            .build();
        let choices = [
            ("Skip", ops::Policy::Skip),
            ("Keep both", ops::Policy::KeepBoth),
            ("Replace", ops::Policy::Replace),
            ("Merge", ops::Policy::Merge),
        ];
        d.add_button("Cancel", gtk::ResponseType::Cancel);
        for (i, (t, p)) in choices.iter().enumerate() {
            // A folder on a server could not be brought back.
            let fits = match p {
                ops::Policy::Merge => folders,
                ops::Policy::Replace => !(far && folders),
                _ => true,
            };
            if fits {
                d.add_button(t, gtk::ResponseType::Other(i as u16));
            }
        }
        let r = d.run_future().await;
        d.close();
        match r {
            gtk::ResponseType::Other(i) => choices.get(usize::from(i)).map(|c| c.1),
            _ => None,
        }
    }

    fn trash_sel(self: &Rc<Self>) {
        if let Some(p) = self.current() {
            let items = p.selected();
            if items.is_empty() {
                return self.say("Nothing is selected");
            }
            if p.is_remote() {
                return self.ask_delete_far(items); // there is no trash
            }
            if !self.prefs.borrow().confirm_trash() {
                return self.enqueue(Kind::Trash, plain(items), p.path());
            }
            let d = gtk::MessageDialog::builder()
                .transient_for(&self.win)
                .modal(true)
                .message_type(gtk::MessageType::Question)
                .text(format!("Move {} item(s) to the trash?", items.len()))
                .build();
            d.add_button("Cancel", gtk::ResponseType::Cancel);
            d.add_button("Move to trash", gtk::ResponseType::Accept);
            d.set_default_response(gtk::ResponseType::Accept);
            let app = self.clone();
            d.connect_response(move |d, r| {
                d.close();
                if r == gtk::ResponseType::Accept {
                    app.enqueue(Kind::Trash, plain(items.clone()), p.path());
                }
            });
            d.present();
        }
    }

    fn delete_sel(self: &Rc<Self>) {
        let items = self.current().map_or(vec![], |p| p.selected());
        if items.is_empty() {
            self.say("Nothing is selected");
        } else if self.current().is_some_and(|p| p.is_remote()) {
            self.ask_delete_far(items);
        } else {
            self.ask_delete(
                &self.win,
                &format!("Permanently delete {} item(s)?", items.len()),
                "They will not go to the trash and cannot be brought back.",
                Kind::Delete,
                items,
            );
        }
    }

    /// The question before anything is deleted for good.
    fn ask_delete(
        self: &Rc<Self>,
        over: &impl IsA<gtk::Window>,
        title: &str,
        more: &str,
        kind: Kind,
        items: Vec<PathBuf>,
    ) {
        let d = gtk::MessageDialog::builder()
            .transient_for(over)
            .modal(true)
            .message_type(gtk::MessageType::Warning)
            .text(title)
            .secondary_text(more)
            .build();
        d.add_button("Cancel", gtk::ResponseType::Cancel);
        d.add_button("Delete permanently", gtk::ResponseType::Accept);
        d.set_default_response(gtk::ResponseType::Cancel);
        let app = self.clone();
        let items = Cell::new(items);
        d.connect_response(move |d, r| {
            d.close();
            if r == gtk::ResponseType::Accept {
                app.enqueue(kind, plain(items.take()), PathBuf::new());
            }
        });
        d.present();
    }

    /// Counts what would go, and asks before it is deleted from a server for good.
    fn ask_delete_far(self: &Rc<Self>, items: Vec<PathBuf>) {
        let Some((server, _)) = items.first().and_then(|p| remote::split(p)) else {
            return;
        };
        let web = server.is_web();
        let d = gtk::MessageDialog::builder()
            .transient_for(&self.win)
            .modal(true)
            .message_type(gtk::MessageType::Warning)
            .text(match items.as_slice() {
                [one] => {
                    let name = listing::visible(one.file_name().unwrap_or_default());
                    format!("Delete “{name}” from {server}?")
                }
                all => format!("Delete {} items from {server}?", all.len()),
            })
            .build();
        d.add_button("Cancel", gtk::ResponseType::Cancel);
        d.add_button("Delete permanently", gtk::ResponseType::Accept);
        d.set_default_response(gtk::ResponseType::Cancel);
        d.set_response_sensitive(gtk::ResponseType::Accept, false);
        let show = {
            let d = d.downgrade();
            move |n: &remote::Inside, counting: bool, ready: bool| {
                let Some(d) = d.upgrade() else { return };
                let mut text = format!(
                    "{}{} file(s) and {} folder(s), {}.",
                    if counting { "Counting: " } else { "" },
                    n.files,
                    n.folders,
                    glib::format_size(n.bytes)
                );
                if n.unread > 0 {
                    text += &format!(" {} folder(s) can't be read.", n.unread);
                }
                text += match web {
                    true => {
                        "\n\nThey can't be brought back from here. Some servers keep deleted files \
                         for a while, on their own web page."
                    }
                    false => "\n\nThis server has no trash. They can't be brought back.",
                };
                d.set_secondary_text(Some(&text));
                d.set_response_sensitive(gtk::ResponseType::Accept, ready);
            }
        };
        show(&remote::Inside::default(), true, false);
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        let (all, s) = (items.clone(), stop.clone());
        let counted =
            gio::spawn_blocking(move || remote::count(&all, &s, |n| drop(tx.unbounded_send(n))));
        let (app, weak, s) = (self.clone(), d.downgrade(), stop.clone());
        glib::spawn_future_local(async move {
            let began = std::time::Instant::now();
            let mut shown = began;
            while let Some(n) = rx.next().await {
                if shown.elapsed().as_millis() > 100 {
                    // A huge folder far away: after a while the user knows enough.
                    show(&n, true, began.elapsed().as_secs() >= 10);
                    shown = std::time::Instant::now();
                }
            }
            let failed = match counted.await {
                Ok(Ok(n)) => return show(&n, false, true),
                _ if s.load(Ordering::Relaxed) => return, // answered meanwhile
                Ok(Err(e)) => ops::why(&e),
                Err(_) => "the counting crashed".into(),
            };
            app.say(&format!("Nothing was deleted: {failed}"));
            weak.upgrade().iter().for_each(|d| d.close());
        });
        let app = self.clone();
        let items = Cell::new(items);
        d.connect_response(move |d, r| {
            stop.store(true, Ordering::Relaxed);
            d.close();
            if r == gtk::ResponseType::Accept {
                app.enqueue(Kind::Delete, plain(items.take()), PathBuf::new());
            }
        });
        d.present();
    }

    /// Asks for the name of a file and does `f` with it.
    fn ask_name(
        self: &Rc<Self>,
        title: &str,
        button: &str,
        initial: &str,
        f: impl Fn(&mut ops::Ops, &OsStr) -> io::Result<PathBuf> + Send + Sync + 'static,
    ) {
        let Some(pane) = self.current() else { return };
        let (app, ops) = (self.clone(), self.quick.clone());
        let e = self.ask(
            title,
            button,
            initial,
            name_problem,
            move |name| {
                let mut o = ops.lock().unwrap_or_else(|e| e.into_inner());
                f(&mut o, OsStr::new(name))
            },
            move |p| {
                app.reload_all();
                pane.show_new(&p);
            },
        );
        // For a new name, everything before the ending is what people want to replace.
        let stem = initial
            .rfind('.')
            .filter(|&i| i > 0)
            .map_or(-1, |i| initial[..i].chars().count() as i32);
        e.select_region(0, stem);
    }

    /// Asks for a name, does `f` with it off the UI thread, and then `done`. The window stays
    /// open, with what was typed, until it worked. `problem` is empty for a possible name.
    fn ask<T: Send + 'static>(
        self: &Rc<Self>,
        title: &str,
        button: &str,
        initial: &str,
        problem: fn(&str) -> &'static str,
        f: impl Fn(&str) -> io::Result<T> + Send + Sync + 'static,
        done: impl Fn(T) + 'static,
    ) -> gtk::Entry {
        let d = gtk::Dialog::with_buttons(
            Some(title),
            Some(&self.win),
            gtk::DialogFlags::MODAL,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                (button, gtk::ResponseType::Accept),
            ],
        );
        d.set_default_response(gtk::ResponseType::Accept);
        d.set_default_width(420);
        let e = gtk::Entry::builder()
            .text(initial)
            .activates_default(true)
            .build();
        look::name(&e, title);
        let note = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["small"])
            .build();
        let page = d.content_area();
        page.add_css_class("props");
        page.set_spacing(6);
        page.append(&e);
        page.append(&note);
        let show = {
            let (d, e, note) = (d.downgrade(), e.clone(), note.clone());
            move |problem: &str| {
                note.set_text(problem);
                look::spoken(&note, problem);
                if problem.is_empty() {
                    e.remove_css_class("error");
                } else {
                    e.add_css_class("error");
                }
                if let Some(d) = d.upgrade() {
                    let ok = problem.is_empty() && !e.text().is_empty();
                    d.set_response_sensitive(gtk::ResponseType::Accept, ok);
                }
            }
        };
        let s = show.clone();
        e.connect_changed(move |e| s(problem(&e.text())));
        let (f, done) = (Arc::new(f), Rc::new(done));
        let entry = e.clone();
        d.connect_response(move |d, r| {
            if r != gtk::ResponseType::Accept {
                return d.close();
            }
            // Not twice while the first is under way.
            d.set_response_sensitive(gtk::ResponseType::Accept, false);
            let (f, name) = (f.clone(), entry.text());
            let (d, show, done) = (d.clone(), show.clone(), done.clone());
            glib::spawn_future_local(async move {
                match gio::spawn_blocking(move || f(&name)).await {
                    Ok(Ok(made)) => {
                        d.close();
                        done(made);
                    }
                    Ok(Err(e)) => show(&match e.kind() {
                        io::ErrorKind::AlreadyExists => "That name is already used here".into(),
                        io::ErrorKind::PermissionDenied => {
                            "You don't have permission to change this folder".into()
                        }
                        _ => format!("That didn't work: {}", ops::why(&e)),
                    }),
                    Err(_) => show("That didn't work"),
                }
            });
        });
        d.present();
        e
    }

    fn rename_sel(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        let sel = p.selected();
        let [from] = sel.as_slice() else {
            return match sel.is_empty() {
                true => self.say("Nothing is selected"),
                false => batch::open(self, p.folder_of(&sel), sel),
            };
        };
        let Some(name) = from.file_name().and_then(|n| n.to_str()) else {
            return self.say("That name is not valid UTF-8, so it cannot be edited here");
        };
        let from = from.clone();
        let old = name.to_owned();
        self.ask_name("Rename", "Rename", name, move |o, new| {
            if new == OsStr::new(&old) {
                return Ok(from.clone());
            }
            o.rename(&from, new)
        });
    }

    fn new_folder(self: &Rc<Self>) {
        let Some(dir) = self.current().map(|p| p.path()) else {
            return;
        };
        self.ask_name("New folder", "Create", "New folder", move |o, name| {
            o.mkdir(&dir, name)
        });
    }

    fn new_file(self: &Rc<Self>) {
        let Some(dir) = self.current().map(|p| p.path()) else {
            return;
        };
        self.ask_name("New file", "Create", "New file.txt", move |o, name| {
            o.mkfile(&dir, name)
        });
    }

    /// A copy of each selected item beside it.
    fn duplicate(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        match p.selected() {
            none if none.is_empty() => self.say("Nothing is selected"),
            items => match p.folder_of(&items) {
                Some(dir) => self.paste_into(items, false, dir),
                None => self.say("Select items of one folder only"),
            },
        }
    }

    /// A link to each selected item beside it.
    fn make_link(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        match p.selected() {
            none if none.is_empty() => self.say("Nothing is selected"),
            items => match p.folder_of(&items) {
                Some(dir) => self.enqueue(Kind::Link, plain(items), dir),
                None => self.say("Select items of one folder only"),
            },
        }
    }

    /// One short operation on a worker thread, then refresh and report.
    fn with_ops(
        self: &Rc<Self>,
        what: &'static str,
        f: impl FnOnce(&mut ops::Ops) -> io::Result<String> + Send + 'static,
    ) {
        let ops = self.quick.clone();
        let app = self.clone();
        // With many items it takes a while. This stays until the result takes its place.
        let slow = glib::spawn_future_local(glib::clone!(
            #[strong]
            app,
            async move {
                glib::timeout_future_seconds(1).await;
                app.say(&format!("{what} is under way…"));
                app.said.set(app.said.get().wrapping_add(1));
            }
        ));
        glib::spawn_future_local(async move {
            let r =
                gio::spawn_blocking(move || f(&mut ops.lock().unwrap_or_else(|e| e.into_inner())))
                    .await;
            slow.abort();
            match r {
                Ok(Ok(m)) => app.say(&m),
                Ok(Err(e)) => app.say(&format!("{what} failed: {}", ops::why(&e))),
                Err(_) => app.say(&format!("{what} crashed")),
            }
            app.reload_all();
        });
    }

    /// Changes the queue off the UI thread, then lets the worker look at it.
    fn with_queue(
        self: &Rc<Self>,
        f: impl FnOnce(&mut ops::Queue) -> io::Result<()> + Send + 'static,
    ) {
        let (app, queue) = (self.clone(), self.queue.clone());
        glib::spawn_future_local(async move {
            let r = gio::spawn_blocking(move || {
                f(&mut queue.lock().unwrap_or_else(|e| e.into_inner()))
            })
            .await;
            match r {
                Ok(Ok(())) => app.start_worker(),
                Ok(Err(e)) => app.say(&format!("The queue could not be changed: {}", ops::why(&e))),
                Err(_) => app.say("The queue could not be changed"),
            }
        });
    }

    fn enqueue(self: &Rc<Self>, kind: Kind, items: Vec<(PathBuf, ops::Policy)>, dst: PathBuf) {
        let far = |p: &PathBuf| remote::split(p).is_some();
        if !matches!(kind, Kind::Copy | Kind::Move | Kind::Delete)
            && items.iter().map(|i| &i.0).chain([&dst]).any(far)
        {
            return self.say("Changing files of a server isn't built yet");
        }
        self.tell_added(items.len());
        self.with_queue(move |q| q.add(kind, &dst, &items));
    }

    /// Only if it has to wait.
    fn tell_added(self: &Rc<Self>, n: usize) {
        if self.running.get() {
            let how = if self.pause.load(Ordering::Relaxed) {
                "the queue is paused"
            } else {
                "it runs after the current job"
            };
            self.say(&format!("Added {n} item(s); {how}"));
        }
    }

    /// Shows the queue buttons that make sense now. Returns what is left over.
    async fn refresh_queue_bar(&self) -> ops::Status {
        let queue = self.queue.clone();
        let st = gio::spawn_blocking(move || {
            let q = queue.lock().unwrap_or_else(|e| e.into_inner());
            q.status().unwrap_or_default()
        })
        .await
        .unwrap_or_default();
        let (busy, left) = (self.running.get(), st.unfinished > 0);
        self.cut.set(st.waiting > 0);
        let held = self.pause.load(Ordering::Relaxed);
        self.hold.set_visible(busy || left);
        self.show_hold(busy && !held);
        if !busy && left {
            self.card.title.set_text("Not finished last time");
            self.card.state.set_text("Paused");
            self.card
                .detail
                .set_text(&format!("{} item(s) left", st.unfinished));
        } else if !busy && st.waiting > 0 {
            self.card.title.set_text("The connection was lost");
            self.card.state.set_text("Waiting");
            let mut text = format!("{} item(s) go on when connected again", st.waiting);
            let failed = st.failed - st.waiting as i64;
            if failed > 0 {
                text += &format!(", {failed} failed");
            }
            self.card.detail.set_text(&text);
        } else if !busy && st.failed > 0 {
            self.card.title.set_text("Some items failed");
            self.card.state.set_text("Stopped");
            self.card
                .detail
                .set_text(&format!("{} item(s) failed", st.failed));
        }
        // A running job shows the card itself, once it has lasted a moment.
        let shown = left || st.failed > 0 || (busy && self.card.root.is_visible());
        self.card.root.set_visible(shown);
        self.stop.set_visible(busy || left || st.failed > 0);
        look::name(&self.stop, if busy || left { "Cancel" } else { "Dismiss" });
        self.retry.set_visible(!busy && st.failed > 0);
        st
    }

    /// The first button of the card pauses a running job, or lets a paused one go on.
    fn show_hold(&self, running: bool) {
        let (icon, tip) = if running {
            ("fm-pause-symbolic", "Pause")
        } else {
            ("fm-play-symbolic", "Resume")
        };
        self.hold.set_icon_name(icon);
        look::name(&self.hold, tip);
    }

    fn hold_or_resume(self: &Rc<Self>) {
        if !self.running.get() {
            self.with_queue(|q| q.resume());
            return;
        }
        let held = !self.pause.fetch_xor(true, Ordering::Relaxed);
        self.show_hold(!held);
        self.card
            .state
            .set_text(if held { "Paused" } else { "Running" });
    }

    fn cancel_or_dismiss(self: &Rc<Self>) {
        if self.running.get() {
            self.cancel.store(true, Ordering::Relaxed);
        } else {
            self.say("Queue cleared");
            self.with_queue(|q| q.discard());
        }
    }

    fn start_worker(self: &Rc<Self>) {
        if self.running.replace(true) {
            self.again.set(true);
            return;
        }
        let (tx, mut rx) = futures_channel::mpsc::unbounded::<ops::Event>();
        let (worker, queue) = (self.worker.clone(), self.queue.clone());
        let cancel = self.cancel.clone();
        let job = gio::spawn_blocking(move || {
            let mut o = worker.lock().unwrap_or_else(|e| e.into_inner());
            ops::run(&queue, &mut o, &cancel, |e| {
                let _ = tx.unbounded_send(e);
            })
        });
        // Short jobs should not make a box flash up.
        let app = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
            if let Some(a) = app.upgrade().filter(|a| a.running.get()) {
                a.card.root.set_visible(true);
            }
        });
        let app = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            let Some(a) = app.upgrade().filter(|a| a.running.get()) else {
                return glib::ControlFlow::Break;
            };
            if a.bytes.size.load(Ordering::Relaxed) > 0 {
                a.show_progress();
            }
            glib::ControlFlow::Continue
        });
        let app = self.clone();
        glib::spawn_future_local(async move {
            let mut shown = false;
            while let Some(e) = rx.next().await {
                if !shown {
                    app.refresh_queue_bar().await;
                    shown = true;
                }
                app.show_event(e);
            }
            match job.await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => app.say(&format!("The queue stopped: {}", ops::why(&e))),
                Err(_) => {
                    app.say("The operation crashed; nothing was removed before a verified copy")
                }
            }
            app.pause.store(false, Ordering::Relaxed);
            app.running.set(false);
            drop(app.sweep()); // what was cancelled or dismissed cannot go on any more
            if app.again.take() {
                app.start_worker();
            } else {
                app.refresh_queue_bar().await;
            }
            if app.owed.take() {
                app.go_on();
            }
        });
    }

    /// A server is connected again: tidies up there, then goes on with what was cut off.
    fn back_online(self: &Rc<Self>) {
        let (app, tidy) = (self.clone(), self.sweep());
        glib::spawn_future_local(async move {
            let _ = tidy.await;
            app.go_on();
        });
    }

    fn go_on(self: &Rc<Self>) {
        // An item of the running job may still be about to notice that the connection is gone.
        if self.running.get() {
            return self.owed.set(true);
        }
        self.with_queue(|q| q.go_on());
    }

    /// Half a copy may be on a drive or a server from when it was last cut off.
    fn sweep(&self) -> gio::JoinHandle<()> {
        let quick = self.quick.clone();
        gio::spawn_blocking(move || {
            let mut ops = quick.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = ops.sweep() {
                eprintln!("cannot look for half copies: {e}");
            }
        })
    }

    fn show_progress(&self) {
        let (n, total) = self.step.get();
        let mut text = format!("{n} of {total} done");
        // Only known while a file is on its way to or from a server, or compared.
        let size = self.bytes.size.load(Ordering::Relaxed);
        if size > 0 {
            let moved = self.bytes.moved.load(Ordering::Relaxed).min(size);
            let (moved, size) = (glib::format_size(moved), glib::format_size(size));
            text += &format!(", this file: {moved} of {size}");
            if self.through_here.get() {
                text += ", through this computer";
            }
        }
        self.card.bar.set_fraction(n as f64 / total.max(1) as f64);
        self.card.detail.set_text(&text);
    }

    fn show_event(self: &Rc<Self>, e: ops::Event) {
        match e {
            ops::Event::Step {
                kind,
                n,
                total,
                src,
                dst,
            } => {
                let verb = match kind {
                    Kind::Copy => "Copying",
                    Kind::Move => "Moving",
                    Kind::Trash => "Trashing",
                    Kind::TrashCopy => "Comparing, then trashing",
                    // Only what goes is in the folder that is changed.
                    Kind::Sync if src.starts_with(&dst) => "Trashing",
                    Kind::Sync => "Copying",
                    Kind::Delete | Kind::Purge => "Deleting",
                    Kind::Link => "Linking",
                    Kind::Restore => "Restoring",
                    Kind::Extract => "Extracting",
                    Kind::Compress => "Compressing into",
                };
                let name = listing::visible(src.file_name().unwrap_or_default());
                let c = &self.card;
                c.title.set_text(&format!("{verb} “{name}”"));
                let from = src.parent().unwrap_or(Path::new("/"));
                let far = remote::split(&src).is_some() && remote::split(&dst).is_some();
                self.through_here.set(far);
                let mut way = format!("From: {}", remote::shown(from));
                if far {
                    way += &format!("\nTo: {}", remote::shown(&dst));
                }
                c.from.set_text(&way);
                let held = self.pause.load(Ordering::Relaxed);
                c.state.set_text(if held { "Paused" } else { "Running" });
                self.step.set(((n - 1).max(0), total));
                self.show_progress();
            }
            ops::Event::JobEnd {
                kind,
                done,
                skipped,
                failed,
                cancelled,
                notes,
                no_trash,
            } => {
                let what = match kind {
                    Kind::Copy => "copied",
                    Kind::Move => "moved",
                    Kind::Trash | Kind::TrashCopy => "moved to the trash",
                    Kind::Sync => "synced",
                    Kind::Delete | Kind::Purge => "deleted permanently",
                    Kind::Link => "linked",
                    Kind::Restore => "restored",
                    Kind::Extract => "extracted",
                    Kind::Compress => "made",
                };
                let noun = match kind {
                    Kind::Extract | Kind::Compress => "archive(s)",
                    _ => "item(s)",
                };
                let mut m = format!(
                    "{}{done} {noun} {what}",
                    if cancelled { "Cancelled: " } else { "" }
                );
                for (n, what) in [(skipped, "skipped"), (failed, "failed")] {
                    if n > 0 {
                        m += &format!(", {n} {what}");
                    }
                }
                if let Some(first) = notes.first() {
                    eprintln!("{}", notes.join("\n"));
                    m += &format!(". {first}");
                }
                self.say(&m);
                self.reload_all();
                if kind == Kind::Extract && done > 0 && !notes.is_empty() {
                    archives::tell_left(self, &notes);
                }
                if !no_trash.is_empty() {
                    self.ask_delete(
                        &self.win,
                        &format!("{} item(s) can't go to the trash", no_trash.len()),
                        &format!(
                            "{}\n\nNothing has happened to them. You can delete them permanently \
                             instead; they can't be brought back then.",
                            notes.first().map_or("", |n| n.as_str())
                        ),
                        Kind::Delete,
                        no_trash,
                    );
                }
            }
        }
    }

    fn session(&self) -> session::Session {
        let mut tabs = vec![];
        for (half, h) in self.halves.iter().enumerate() {
            let front = h.book.current_page();
            for (i, p) in h.panes.borrow().iter().enumerate() {
                tabs.push(session::Tab {
                    half,
                    front: front == Some(i as u32),
                    place: p.place_to_keep(),
                });
            }
        }
        session::Session {
            right: self.at.get() == 1,
            tabs,
        }
    }

    /// Now and then too, because nothing tells the program that the computer shuts down.
    fn save_session_often(self: &Rc<Self>) {
        let app = Rc::downgrade(self);
        let mut saved = None;
        glib::timeout_add_seconds_local(20, move || {
            let Some(a) = app.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let now = spaces::state(&a);
            if now != saved {
                saved.clone_from(&now);
                if let Some((id, all)) = now {
                    gio::spawn_blocking(move || spaces::keep(&id, &all));
                }
            }
            glib::ControlFlow::Continue
        });
    }

    /// Opens the tabs of the last time. All that could not be found is said at once.
    fn restore(self: &Rc<Self>, s: session::Session, note: String) {
        let notes = Rc::new(RefCell::new(vec![note]));
        let mut front = [0, 0];
        for t in s.tabs {
            let pane = self.add_tab(t.half, &t.place.dir, false);
            if t.front {
                front[t.half] = self.halves[t.half].book.n_pages() - 1;
            }
            let (app, notes) = (Rc::downgrade(self), notes.clone());
            glib::spawn_future_local(async move {
                let Some(gone) = pane.restore(t.place).await else {
                    return;
                };
                notes.borrow_mut().push(gone);
                if let Some(a) = app.upgrade() {
                    a.say(notes.borrow().join("\n").trim());
                }
            });
        }
        for (h, i) in self.halves.iter().zip(front) {
            h.book.set_current_page(Some(i));
        }
        self.at.set(usize::from(s.right && self.is_dual()));
    }
}

fn activate(app: &gtk::Application, asked: Option<&folders::Asked>) {
    // In a window of its own, so that the tabs of a workspace stay as they are.
    let arg = asked.map(|a| match a {
        folders::Asked::Folder(p) => p.clone(),
        _ => glib::home_dir(),
    });
    let t0 = Instant::now();
    let bench = std::env::var_os("BENCH").is_some();
    let cfg = ops::TrashCfg::for_user();
    let (journal, notes) = match ops::Ops::open(&data_dir().join("journal.db"), cfg) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("cannot open the operation journal: {e}");
            std::process::exit(1);
        }
    };
    let journal_problem = journal.problem().unwrap_or_default().to_owned();
    if !journal_problem.is_empty() {
        eprintln!("{journal_problem}");
    }
    let handles = || {
        let queue = ops::Queue::open(&journal)?;
        let folders = ops::Folders::open(&journal)?;
        io::Result::Ok((journal.sibling()?, journal.sibling()?, queue, folders))
    };
    let (quick, sender, queue, folders) = match handles() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("cannot open the queue: {e}");
            std::process::exit(1);
        }
    };
    look::set_up();
    let new_half = || {
        let book = gtk::Notebook::builder()
            .scrollable(true)
            .show_border(false)
            .vexpand(true)
            .hexpand(true)
            .build();
        let new_tab = look::button("fm-plus-symbolic", "New tab", "win.new-tab");
        book.set_action_widget(&new_tab, gtk::PackType::End);
        Half {
            book,
            panes: RefCell::default(),
        }
    };
    let halves = [new_half(), new_half()];
    halves[1].book.set_visible(false);
    let work = gtk::Paned::builder()
        .start_child(&halves[0].book)
        .end_child(&halves[1].book)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .build();
    let status = gtk::Label::builder()
        .css_classes(["toast"])
        .accessible_role(gtk::AccessibleRole::Alert)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .wrap(true)
        .max_width_chars(70)
        .visible(false)
        .can_target(false)
        .build();
    let stop = look::button("fm-x-symbolic", "Cancel", "");
    let hold = look::button("fm-pause-symbolic", "Pause", "");
    let retry = look::button("fm-rotate-ccw-symbolic", "Retry failed", "");
    let card = transfer_card(&[&retry, &hold, &stop]);
    let over = gtk::Overlay::new();
    over.set_child(Some(&work));
    over.add_overlay(&status);
    over.add_overlay(&card.root);

    let side = sidebar::Sidebar::new();
    let side_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    side_box.append(
        &gtk::ScrolledWindow::builder()
            .child(&side.list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_width(190)
            .vexpand(true)
            .build(),
    );
    side_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    side_box.append(&sidebar::shelf());
    let (header, dual, preview_button) = header_bar();
    let panel = preview::Preview::new(Some("win.preview"), 800);
    panel.root.set_visible(false);
    panel.root.set_width_request(260);
    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Files")
        .default_width(1280)
        .default_height(800)
        .width_request(800)
        .height_request(500)
        .build();
    win.set_titlebar(Some(&header));
    let state = Rc::new(App {
        win: win.clone(),
        halves,
        at: Cell::new(0),
        jump: RefCell::new(listing::Jump::load(&data_dir().join("jump"))),
        header,
        side,
        side_box: side_box.clone(),
        dual,
        preview: panel.clone(),
        preview_button,
        quick_view: RefCell::default(),
        closed: RefCell::default(),
        spaces: Default::default(),
        backing: Default::default(),
        status,
        said: Cell::new(0),
        card,
        stop: stop.clone(),
        hold: hold.clone(),
        retry: retry.clone(),
        pause: journal.pause_flag(),
        bytes: journal.bytes(),
        through_here: Cell::default(),
        step: Cell::default(),
        worker: Arc::new(Mutex::new(journal)),
        quick: Arc::new(Mutex::new(quick)),
        orders: pane::Orders::new(folders),
        prefs: RefCell::default(),
        prefs_note: RefCell::default(),
        prefs_saving: Cell::new(false),
        prefs_dirty: Cell::new(false),
        queue: Arc::new(Mutex::new(queue)),
        running: Cell::new(false),
        again: Cell::new(false),
        cancel: Arc::default(),
        keys: RefCell::new(keys::Keys::load()),
        trash: Default::default(),
        drafts: Default::default(),
        history: Default::default(),
        cut: Cell::default(),
        owed: Cell::default(),
        links: Default::default(),
        edits: edits::Edits::new(sender),
        editors: Default::default(),
        terminals: terminal::Terminals::new(),
        file_keys: RefCell::default(),
    });
    search::keep_lists(home::cache().join("names"));
    let (p, note) = prefs::load(&prefs::file()).unwrap_or_else(|e| (Default::default(), e));
    state.use_prefs(p);
    let a = Rc::downgrade(&state);
    win.connect_is_active_notify(move |w| {
        if !w.is_active() {
            // On the way back it should be called by its title, not by the last message.
            look::spoken(w, &w.title().unwrap_or_default());
        } else if let Some(a) = a.upgrade() {
            a.check_prefs();
            servers::load(&a);
        }
    });
    let a = state.clone();
    stop.connect_clicked(move |_| a.cancel_or_dismiss());
    let a = state.clone();
    hold.connect_clicked(move |_| a.hold_or_resume());
    let a = state.clone();
    retry.connect_clicked(move |_| a.with_queue(|q| q.retry()));
    let a = state.clone();
    glib::spawn_future_local(async move {
        let st = a.refresh_queue_bar().await;
        if st.unfinished > 0 {
            a.say(&format!(
                "{} item(s) were not finished last time. Resume or cancel?",
                st.unfinished
            ));
        }
    });

    state.side.fill(&state);
    let a = state.clone();
    state
        .side
        .list
        .connect_row_activated(move |_, row| a.side.activated(row, &a));
    let a = Rc::downgrade(&state);
    share::drop_into(&state, &state.side.list, move |at| {
        a.upgrade()?.side.folder_at(at?.1)
    });
    for i in 0..2 {
        state.watch_focus(i);
        let a = Rc::downgrade(&state);
        // Not switch-page: during that signal the old page is still the current one.
        state.halves[i].book.connect_page_notify(move |_| {
            if let Some(a) = a.upgrade() {
                a.at.set(i);
                a.sync();
                servers::look_again(&a);
            }
        });
    }
    // A narrow window needs the room for files. Only crossing the line acts, so F9 still works.
    let (a, was_wide) = (Rc::downgrade(&state), Cell::new(true));
    win.connect_default_width_notify(move |w| {
        let wide = w.default_width() >= 900;
        if let (Some(a), true) = (a.upgrade(), was_wide.replace(wide) != wide) {
            a.side_box.set_visible(wide);
        }
    });
    watch_drives(&state);
    let lower = gtk::Paned::builder()
        .orientation(gtk::Orientation::Vertical)
        .start_child(&over)
        .end_child(&state.terminals.root)
        .resize_end_child(false)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .build();
    // The first time it gets a third, later what the user gave it.
    let third = Cell::new(false);
    state.terminals.root.connect_visible_notify({
        let lower = lower.downgrade();
        move |t| {
            if let (true, false, Some(l)) = (t.is_visible(), third.replace(true), lower.upgrade()) {
                l.set_position(l.height() * 2 / 3);
            }
        }
    });
    let files = gtk::Paned::builder()
        .start_child(&lower)
        .end_child(&panel.root)
        .resize_end_child(false)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .build();
    let split = gtk::Paned::builder()
        .start_child(&side_box)
        .end_child(&files)
        .position((210.0 * look::text_scale(&side_box)) as i32)
        .resize_start_child(false)
        .shrink_start_child(false)
        .build();
    win.set_child(Some(&split));

    add_actions(&state);
    state.apply_keys();

    let only = arg.clone().or_else(|| bench.then(glib::home_dir));
    let before = state.spaces.start(only.as_deref());
    let p = state.prefs.borrow().clone();
    state.use_prefs(p);
    state.side.fill(&state);
    let first = before.tabs[0].place.dir.clone();
    let mut start_note = [journal_problem.as_str(), note.as_str()].join("\n");
    if !notes.is_empty() {
        eprintln!("{}", notes.join("\n"));
        start_note = format!(
            "{journal_problem}\nRecovered after an interrupted run: {}\n{note}",
            notes[0]
        );
    }
    let bench_pane = bench.then(|| state.add_tab(0, &first, false));
    if !bench {
        state.restore(before, start_note.clone());
    }
    state.sync();
    // Only now: opening a folder clears the message before it.
    state.tell_prefs(note);
    if !notes.is_empty() || !journal_problem.is_empty() {
        state.say(start_note.trim());
    }
    if !bench {
        state.save_session_often();
        edits::load(&state);
        let a = state.clone();
        win.connect_close_request(move |_| {
            if let Some((id, all)) = spaces::state(&a) {
                let _ = spaces::keep(&id, &all);
            }
            [
                terminal::may_close,
                editor::may_close,
                edits::may_close,
                backups::may_close,
            ]
            .iter()
            .find_map(|ask| Some(ask(&a)).filter(|p| p.is_stop()))
            .unwrap_or(glib::Propagation::Proceed)
        });
    }
    let a = state.clone();
    app.connect_shutdown(move |_| a.links.finish());
    win.present();
    match asked {
        Some(folders::Asked::Trash) => trash::open(&state),
        Some(folders::Asked::Unknown(kind)) => {
            state.say(&format!("Kosh can't open “{kind}” addresses"));
        }
        _ => {}
    }
    // So that the file keys work without a click first.
    state.with_pane(|p| p.focus_list());

    if let Some(pane) = bench_pane {
        glib::spawn_future_local(benchmark(win, pane, first, t0));
    }
}

/// Work on folders inside folders holds each of them open. So this also limits how deep it goes: a
/// drive or an archive of a stranger with 5,000 of them would use up the memory for calls and end
/// the program. It is what a desktop allows anyway; started from an editor it can be far more.
fn limit_open_files() -> io::Result<()> {
    use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
    let now = getrlimit(Resource::Nofile);
    let current = Some(now.current.unwrap_or(1024).min(1024));
    Ok(setrlimit(Resource::Nofile, Rlimit { current, ..now })?)
}

/// As root every slip could change the system.
fn refuse_root() -> glib::ExitCode {
    let title = "Kosh does not run as administrator";
    let more = "Every mistake could then damage the system. Start it as an ordinary user, \
                without “sudo”.";
    eprintln!("{title}. {more}");
    if gtk::init().is_ok() {
        let d = gtk::MessageDialog::builder()
            .text(title)
            .secondary_text(more)
            .buttons(gtk::ButtonsType::Close)
            .build();
        let end = glib::MainLoop::new(None, false);
        let e = end.clone();
        d.connect_response(move |_, _| e.quit());
        d.present();
        end.run();
    }
    glib::ExitCode::FAILURE
}

fn main() -> glib::ExitCode {
    if rustix::process::geteuid().is_root() {
        return refuse_root();
    }
    if let Err(e) = limit_open_files() {
        eprintln!("the number of open files was not limited: {e}");
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "--label-report")
    {
        return label::report();
    }
    let mut args = std::env::args_os().skip(1);
    let asked = args.find(|a| a != label::ASK).map(folders::asked);
    // The window class: how the desktop finds the launcher that belongs to a window.
    glib::set_prgname(Some(ID));
    let app = gtk::Application::builder()
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| activate(app, asked.as_ref()));
    app.run_with_args::<&str>(&[])
}

#[test]
fn bad_names_are_noticed() {
    for bad in ["", ".", "..", "a/b", "/", &"é".repeat(128)] {
        assert_ne!(name_problem(bad), "", "{bad}");
    }
    for good in ["a", "...", ".hidden", "a b", &"é".repeat(127)] {
        assert_eq!(name_problem(good), "", "{good}");
    }
}

/// The menu of the window.
const MENU: &[&[&str]] = &[
    &["new-folder", "new-file"],
    &["undo", "redo", "history", "reopen-tab"],
    &[
        "hidden",
        "refresh",
        "goto",
        "jump",
        "workspaces",
        "trash-open",
    ],
    &[
        "sort-review",
        "sort-folders",
        "sort-rules",
        "sort-learned",
        "sort-model",
    ],
    &["usage", "copies", "compare", "backup"],
    &["palette", "keys", "settings"],
];

/// What the right-click menu offers. `any`: something is selected; `holder`: the folder only
/// holds what a search found; `found`: the list shows results; `here`: selected on this
/// computer; `packed`: only archives.
fn menu_groups(
    any: bool,
    holder: bool,
    found: bool,
    here: bool,
    packed: bool,
) -> [&'static [&'static str]; 6] {
    [
        if holder {
            &["open", "open-tab", "reveal"]
        } else if any && found {
            &["open", "open-with", "open-tab", "reveal"]
        } else if any {
            &["open", "open-with", "open-tab"]
        } else {
            &[]
        },
        if holder {
            &["copy-path", "terminal"]
        } else if any {
            &["cut", "copy", "paste", "copy-path"]
        } else {
            &["paste", "copy-path"]
        },
        if holder {
            &[]
        } else if any {
            &["rename", "duplicate", "link", "new-folder", "new-file"]
        } else {
            &[
                "new-folder",
                "new-file",
                "terminal",
                "terminal-go",
                "undo",
                "redo",
                "refresh",
                "hidden",
            ]
        },
        if packed {
            &["extract", "extract-some"]
        } else if here {
            &["compress"]
        } else {
            &[]
        },
        if any { &["trash", "delete"] } else { &[] },
        &["properties"],
    ]
}

fn header_bar() -> (gtk::HeaderBar, gtk::Button, gtk::Button) {
    let menu = gio::Menu::new();
    for ids in MENU {
        let part = gio::Menu::new();
        for a in ids
            .iter()
            .filter_map(|id| keys::ACTIONS.iter().find(|a| a.id == *id))
        {
            part.append(Some(a.what), Some(&format!("win.{}", a.id)));
        }
        menu.append_section(None, &part);
    }
    let header = gtk::HeaderBar::new();
    header.pack_start(&look::button(
        "fm-panel-left-symbolic",
        "Show or hide the sidebar",
        "win.sidebar",
    ));
    let dual = look::button(
        "fm-columns-2-symbolic",
        "Show or hide the second pane",
        "win.dual",
    );
    let preview = look::button(
        "fm-panel-right-symbolic",
        "Show or hide the preview",
        "win.preview",
    );
    header.pack_end(&preview);
    header.pack_end(&look::button(
        "fm-terminal-symbolic",
        "Show or hide the terminal of this tab",
        "win.terminal-panel",
    ));
    header.pack_end(&look::menu_button("fm-menu-symbolic", "Menu", &menu));
    header.pack_end(&look::button(
        "fm-command-symbolic",
        "Find a command",
        "win.palette",
    ));
    header.pack_end(&dual);
    header.pack_end(&look::button(
        "fm-search-symbolic",
        "Search names or inside files, here and below",
        "win.search",
    ));
    (header, dual, preview)
}

/// The card that tells how far a copy or another long job is.
fn transfer_card(buttons: &[&gtk::Button]) -> Card {
    let line = |class: &str| {
        gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes([class])
            .build()
    };
    let card = Card {
        root: gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .css_classes(["card"])
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .width_request(340)
            .visible(false)
            .build(),
        title: line("card-title"),
        from: line("small"),
        state: line("state"),
        bar: gtk::ProgressBar::new(),
        detail: line("small"),
    };
    look::spoken(&card.bar, "Progress");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    row.append(&card.state);
    for b in buttons {
        row.append(*b);
    }
    card.root.append(&card.title);
    card.root.append(&card.from);
    card.root.append(&row);
    card.root.append(&card.bar);
    card.root.append(&card.detail);
    card
}

/// Keeps the sidebar right when drives come and go.
fn watch_drives(state: &Rc<App>) {
    let mon = &state.side.drives;
    {
        let a = Rc::downgrade(state);
        let go = move || {
            if let Some(a) = a.upgrade() {
                a.side.fill(&a);
                a.sync();
            }
        };
        let g = go.clone();
        let a = Rc::downgrade(state);
        mon.connect_mount_added(move |_, _| {
            g();
            a.upgrade().iter().for_each(|a| drop(a.sweep()));
        });
        let g = go.clone();
        mon.connect_mount_removed(move |_, _| g());
        let g = go.clone();
        mon.connect_mount_changed(move |_, _| g());
        let g = go.clone();
        mon.connect_volume_added(move |_, _| g());
        let g = go.clone();
        mon.connect_volume_changed(move |_, _| g());
        mon.connect_volume_removed(move |_, _| go());
    }
}

fn add_actions(state: &Rc<App>) {
    // Window-wide keys. File keys live on each list (see attach_shortcuts).
    // Every action exists here, so that menus can use it too.
    for act in keys::ACTIONS {
        let action = gio::SimpleAction::new(act.id, None);
        let s = Rc::downgrade(state);
        action.connect_activate(move |_, _| {
            if let Some(a) = s.upgrade() {
                a.run(act)
            }
        });
        state.win.add_action(&action);
    }
    let action = gio::SimpleAction::new("tab", Some(glib::VariantTy::INT32));
    let s = Rc::downgrade(state);
    action.connect_activate(move |_, i| {
        let (Some(a), Some(i)) = (s.upgrade(), i.and_then(|i| i.get::<i32>())) else {
            return;
        };
        let book = &a.half().book;
        if i < book.n_pages() as i32 {
            book.set_current_page(Some(i as u32));
            a.with_pane(|p| p.focus_list()); // or a toolbar button would get the keys
        }
    });
    state.win.add_action(&action);
}

/// Measures speed and memory, prints them and closes the window.
async fn benchmark(win: gtk::ApplicationWindow, pane: Pane, first: PathBuf, t0: Instant) {
    glib::timeout_future(std::time::Duration::from_millis(300)).await;
    let empty = rss_mb();
    let t = Instant::now();
    pane.load(first, pane::Go::Here).await;
    let n = pane.0.model.list().len();
    let loaded = t.elapsed();
    next_frame(&pane.0.scroll).await;
    let shown = t.elapsed();
    let adj = pane.0.scroll.vadjustment();
    let mut ms: Vec<f64> = Vec::new();
    for i in 0..200 {
        let f = Instant::now();
        adj.set_value((adj.upper() - adj.page_size()) * f64::from(i * 37 % 200) / 200.0);
        next_frame(&pane.0.scroll).await;
        ms.push(f.elapsed().as_secs_f64() * 1e3);
    }
    ms.sort_by(f64::total_cmp);
    let ms_of = |d: Option<std::time::Duration>| d.map_or(-1.0, |d| d.as_secs_f64() * 1e3);
    let (first_rows, first_painted) = (
        ms_of(pane.0.first_rows.get()),
        ms_of(pane.0.first_painted.get()),
    );
    println!("files={n} first_rows={first_rows:.1}ms first_painted={first_painted:.1}ms read+sort={}ms shown={}ms jump_p50={:.1}ms jump_p95={:.1}ms rss_empty={empty}MB rss_loaded={}MB since_start={}ms",
        loaded.as_millis(), shown.as_millis(), ms[100], ms[190], rss_mb(), t0.elapsed().as_millis());
    if std::env::var_os("HOLD").is_none() {
        win.close();
    }
}
