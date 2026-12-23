//! GTK4 front end. All file logic lives in the `listing` and `ops` crates.
//! Set BENCH=1 to load a folder, scroll, print timings and exit.
mod keys;
mod model;
mod pane;
mod picker;
mod sidebar;

use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use ops::Kind;
use pane::{next_frame, Pane};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{atomic::AtomicBool, atomic::Ordering, Arc, Mutex},
    time::Instant,
};

struct App {
    win: gtk::ApplicationWindow,
    tabs: gtk::Notebook,
    panes: RefCell<Vec<Pane>>,
    work: gtk::Paned,
    second: RefCell<Option<Pane>>,
    jump: RefCell<listing::Jump>,
    in_second: Cell<bool>,
    header: gtk::HeaderBar,
    side: sidebar::Sidebar,
    side_box: gtk::ScrolledWindow,
    star: gtk::Button,
    count: gtk::Label,
    closed: RefCell<Vec<PathBuf>>,
    status: gtk::Label,
    stop: gtk::Button,
    hold: gtk::Button,
    retry: gtk::Button,
    /// Runs the queue, one item at a time.
    worker: Arc<Mutex<ops::Ops>>,
    /// Rename, new folder and undo, so they do not wait for a long copy.
    quick: Arc<Mutex<ops::Ops>>,
    orders: Rc<pane::Orders>,
    queue: Arc<Mutex<ops::Queue>>,
    pause: Arc<AtomicBool>,
    running: Cell<bool>,
    /// A job was added while the worker was busy: look once more before resting.
    again: Cell<bool>,
    clip: RefCell<Option<(Vec<PathBuf>, bool)>>,
    cancel: Arc<AtomicBool>,
    keys: RefCell<keys::Keys>,
    /// The file keys attached to each open list, so a changed key reaches all of them.
    file_keys: RefCell<Vec<(usize, glib::WeakRef<gtk::Shortcut>)>>,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn data_dir() -> PathBuf {
    let d = glib::user_data_dir().join("filemanager-dev");
    let _ = std::fs::create_dir_all(&d);
    d
}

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

/// Trash and delete meet no conflicts, so the policy does not matter.
fn plain(items: Vec<PathBuf>) -> Vec<(PathBuf, ops::Policy)> {
    items.into_iter().map(|i| (i, ops::Policy::Skip)).collect()
}

impl App {
    fn current(&self) -> Option<Pane> {
        if self.in_second.get() {
            if let Some(p) = self.second.borrow().clone() {
                return Some(p);
            }
        }
        let i = self.tabs.current_page()? as usize;
        self.panes.borrow().get(i).cloned()
    }

    fn say(&self, m: &str) {
        self.status.set_text(m);
    }

    fn reload_all(&self) {
        for p in self
            .panes
            .borrow()
            .iter()
            .chain(self.second.borrow().iter())
        {
            p.refresh();
        }
    }

    /// Ctrl+K: type a few letters of a folder you use, Enter goes there.
    fn open_jump(self: &Rc<Self>) {
        let found: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
        let (app, keep) = (self.clone(), found.clone());
        let find = move |q: &str| {
            // No disk access here: a dead network drive must not freeze typing.
            let hits = app.jump.borrow().find(q, unix_now(), 12);
            let rows = hits
                .iter()
                .map(|p| (p.to_string_lossy().into_owned(), String::new()))
                .collect();
            *keep.borrow_mut() = hits;
            rows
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
        let second = self.second.borrow().clone();
        let both = second.is_some();
        for x in self.panes.borrow().iter().chain(second.iter()) {
            if both && Rc::ptr_eq(&x.0, &p.0) {
                x.0.root.add_css_class("active");
            } else {
                x.0.root.remove_css_class("active");
            }
        }
        let path = p.path();
        self.side.select(&path);
        self.show_star(&path);
        self.win.set_title(Some(&p.0.tab.text()));
        self.count.set_text(&p.summary());
    }

    fn show_star(&self, path: &Path) {
        let (icon, tip) = if self.side.is_bookmark(path) {
            ("starred-symbolic", "Remove this bookmark")
        } else {
            ("non-starred-symbolic", "Bookmark this folder")
        };
        self.star.set_icon_name(icon);
        self.star.set_tooltip_text(Some(tip));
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

    /// F6: the keys act on the other pane from now on.
    fn other_pane(&self) {
        if self.second.borrow().is_none() {
            return self.say("Press F3 to open a second pane first");
        }
        self.in_second.set(!self.in_second.get());
        self.sync();
        self.with_pane(|p| p.focus_list());
    }

    fn next_tab(&self) {
        let n = self.panes.borrow().len() as u32;
        if let (Some(i), true) = (self.tabs.current_page(), n > 0) {
            self.tabs.set_current_page(Some((i + 1) % n));
            self.with_pane(|p| p.focus_list());
        }
    }

    fn reopen_tab(self: &Rc<Self>) {
        let last = self.closed.borrow_mut().pop();
        match last {
            Some(p) => drop(self.add_tab(&p, true)),
            None => self.say("No closed tab to reopen"),
        }
    }

    fn open_in_tabs(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        let items = p.selected();
        let app = self.clone();
        glib::spawn_future_local(async move {
            let dirs = gio::spawn_blocking(move || {
                items
                    .into_iter()
                    .filter(|i| i.is_dir())
                    .take(10)
                    .collect::<Vec<_>>()
            });
            let dirs = dirs.await.unwrap_or_default();
            if dirs.is_empty() {
                app.say("Select a folder to open it in a new tab");
            }
            for d in dirs {
                app.add_tab(&d, true);
            }
        });
    }

    fn copy_path(&self) {
        let Some(p) = self.current() else { return };
        let mut items = p.selected();
        if items.is_empty() {
            items.push(p.path());
        }
        if items.iter().any(|i| i.to_str().is_none()) {
            return self.say("A name here is not valid text, so its path cannot be copied");
        }
        let all: Vec<_> = items.iter().filter_map(|i| i.to_str()).collect();
        self.win.clipboard().set_text(&all.join("\n"));
        self.say(&format!("Copied {} path(s)", all.len()));
    }

    /// The right-click menu, at the pointer or at the top of the list.
    fn popup_menu(&self, pane: &Pane, at: Option<(f64, f64)>) {
        let any = !pane.selected().is_empty();
        let menu = gio::Menu::new();
        let groups: [&[&str]; 4] = [
            if any { &["open", "open-tab"] } else { &[] },
            if any {
                &["cut", "copy", "paste", "copy-path"]
            } else {
                &["paste", "copy-path"]
            },
            if any {
                &["rename", "new-folder"]
            } else {
                &["new-folder", "undo", "refresh", "hidden"]
            },
            if any { &["trash", "delete"] } else { &[] },
        ];
        for ids in groups {
            let part = gio::Menu::new();
            for id in ids {
                let known = keys::ACTIONS.iter().position(|a| a.id == *id);
                let what = known.map_or("Open", |i| keys::ACTIONS[i].what);
                let item = gio::MenuItem::new(Some(what), Some(&format!("win.{id}")));
                let key = known.map_or("Return".into(), |i| self.keys.borrow().get(i).to_owned());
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
        pop.set_halign(gtk::Align::Start);
        let (x, y) = at.unwrap_or((24.0, 48.0));
        let moved = pane.0.scroll.translate_coordinates(&pane.0.root, x, y);
        let (x, y) = moved.unwrap_or((x, y));
        pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        // Later, because the chosen action runs after the menu has closed.
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
    }

    fn eject(self: &Rc<Self>, m: &gio::Mount) {
        let (app, name) = (self.clone(), m.name());
        self.say(&format!("Ejecting {name}…"));
        let done = move |r: Result<(), glib::Error>| match r {
            Ok(()) => app.say(&format!("{name} can be unplugged now")),
            Err(e) => app.say(&format!("{name} was not ejected: {e}")),
        };
        let (flags, op) = (gio::MountUnmountFlags::NONE, gio::MountOperation::new());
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
            Some(&gio::MountOperation::new()),
            None::<&gio::Cancellable>,
            move |r| match r {
                Ok(()) => {
                    app.say("");
                    if let Some(p) = vol.get_mount().and_then(|m| m.root().path()) {
                        app.with_pane(|pane| pane.navigate(p));
                    }
                }
                Err(e) => app.say(&format!("Could not mount: {e}")),
            },
        );
    }

    /// F3: show or hide a second folder pane beside the tabs.
    fn toggle_dual(self: &Rc<Self>) {
        let open = self.second.borrow_mut().take();
        if let Some(pane) = open {
            pane.close();
            self.work.set_end_child(gtk::Widget::NONE);
            self.in_second.set(false);
            return self.sync();
        }
        let start = self.current().map_or_else(glib::home_dir, |p| p.path());
        let pane = self.make_pane(&start);
        self.watch_focus(&pane, true);
        self.work.set_end_child(Some(&pane.0.root));
        self.work.set_position(self.work.width() / 2);
        pane.navigate(start);
        *self.second.borrow_mut() = Some(pane);
        self.sync();
    }

    /// Remembers which pane was used last: keys and paste act on it.
    fn watch_focus(self: &Rc<Self>, pane: &Pane, second: bool) {
        let fc = gtk::EventControllerFocus::new();
        let app = Rc::downgrade(self);
        fc.connect_enter(move |_| {
            if let Some(a) = app.upgrade() {
                if a.in_second.replace(second) != second {
                    a.sync();
                }
            }
        });
        pane.0.root.add_controller(fc);
        // A click on an empty part of the pane gives no focus event, so watch clicks too.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let app = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(a) = app.upgrade() {
                if a.in_second.replace(second) != second {
                    a.sync();
                }
            }
        });
        pane.0.root.add_controller(click);
    }

    /// F6 / Shift+F6: copy or move the selection into the folder of the other pane.
    fn send_to_other(self: &Rc<Self>, cut: bool) {
        let Some(second) = self.second.borrow().clone() else {
            return self.say("Press F3 to open a second pane first");
        };
        let tab = self
            .tabs
            .current_page()
            .and_then(|i| self.panes.borrow().get(i as usize).cloned());
        let (from, to) = if self.in_second.get() {
            (Some(second), tab)
        } else {
            (tab, Some(second))
        };
        let (Some(from), Some(to)) = (from, to) else {
            return;
        };
        let items = from.selected();
        if !items.is_empty() {
            self.paste_into(items, cut, to.path());
        }
    }

    fn make_pane(self: &Rc<Self>, path: &Path) -> Pane {
        let pane = Pane::new(path, self.orders.clone());
        let app = Rc::downgrade(self);
        *pane.0.on_message.borrow_mut() = Some(Box::new({
            let app = app.clone();
            move |m| {
                if let Some(a) = app.upgrade() {
                    a.say(m)
                }
            }
        }));
        *pane.0.on_change.borrow_mut() = Some(Box::new({
            let app = app.clone();
            move |p| {
                if let Some(a) = app.upgrade() {
                    let path = p.path();
                    if a.jump.borrow_mut().visit(&path, unix_now()) {
                        a.jump.borrow().save(&data_dir().join("jump"));
                    }
                    let name = path
                        .file_name()
                        .map_or("System".into(), |n| n.to_string_lossy());
                    p.0.tab.set_text(&name);
                    p.0.tab.set_tooltip_text(Some(&path.to_string_lossy()));
                    a.sync();
                }
            }
        }));
        *pane.0.on_count.borrow_mut() = Some(Box::new({
            let app = app.clone();
            move |p| {
                let Some(a) = app.upgrade() else { return };
                if a.current().is_some_and(|c| Rc::ptr_eq(&c.0, &p.0)) {
                    a.count.set_text(&p.summary());
                }
            }
        }));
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

    fn add_tab(self: &Rc<Self>, path: &Path, load: bool) -> Pane {
        let pane = self.make_pane(path);
        self.watch_focus(&pane, false);
        self.panes.borrow_mut().push(pane.clone());
        let n = self
            .tabs
            .append_page(&pane.0.root, Some(&self.tab_label(&pane)));
        self.tabs.set_current_page(Some(n));
        if load {
            pane.navigate(path.to_owned());
        }
        pane
    }

    /// Folder icon, name, and a close button. A middle click closes too.
    fn tab_label(self: &Rc<Self>, pane: &Pane) -> gtk::Box {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        b.add_css_class("tab-label");
        let x = gtk::Button::from_icon_name("window-close-symbolic");
        x.add_css_class("flat");
        x.set_valign(gtk::Align::Center);
        x.set_tooltip_text(Some("Close tab"));
        b.append(&gtk::Image::from_icon_name("folder-symbolic"));
        b.append(&pane.0.tab);
        b.append(&x);
        let close = {
            let (app, root) = (Rc::downgrade(self), pane.0.root.downgrade());
            move || {
                if let (Some(a), Some(root)) = (app.upgrade(), root.upgrade()) {
                    a.close_page(a.tabs.page_num(&root));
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

    fn close_page(&self, page: Option<u32>) {
        let (Some(i), true) = (page, self.panes.borrow().len() > 1) else {
            return;
        };
        let pane = self.panes.borrow_mut().remove(i as usize);
        self.closed.borrow_mut().push(pane.path());
        self.tabs.remove_page(Some(i));
        pane.close();
        self.sync();
    }

    fn with_pane(&self, f: impl FnOnce(&Pane)) {
        if let Some(p) = self.current() {
            f(&p);
        }
    }

    fn new_tab(self: &Rc<Self>) {
        let p = self.current().map_or_else(glib::home_dir, |p| p.path());
        self.add_tab(&p, true);
    }

    /// Puts the file keys on one list.
    fn attach_shortcuts(self: &Rc<Self>, pane: &Pane) {
        let sc = gtk::ShortcutController::new();
        let mut attached = self.file_keys.borrow_mut();
        attached.retain(|(_, s)| s.upgrade().is_some());
        for (i, act) in keys::ACTIONS.iter().enumerate().filter(|(_, a)| a.on_files) {
            let app = Rc::downgrade(self);
            let s = gtk::Shortcut::new(
                Some(keys::trigger(self.keys.borrow().get(i))),
                Some(gtk::CallbackAction::new(move |_, _| {
                    if let Some(a) = app.upgrade() {
                        (act.run)(&a);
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
            app.set_accels_for_action(&format!("win.{}", act.id), key.as_slice());
        }
    }

    fn copy_sel(&self, cut: bool) {
        if let Some(p) = self.current() {
            let items = p.selected();
            if !items.is_empty() {
                self.say(&format!(
                    "{} item(s) {}",
                    items.len(),
                    if cut { "cut" } else { "copied" }
                ));
                *self.clip.borrow_mut() = Some((items, cut));
            }
        }
    }

    fn paste(self: &Rc<Self>) {
        let (Some(p), Some((items, cut))) = (self.current(), self.clip.borrow().clone()) else {
            return;
        };
        self.paste_into(items, cut, p.path());
    }

    fn paste_into(self: &Rc<Self>, items: Vec<PathBuf>, cut: bool, dst: PathBuf) {
        let kind = if cut { Kind::Move } else { Kind::Copy };
        let app = self.clone();
        glib::spawn_future_local(async move {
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
            let Ok(found) = look.await else { return };
            let mut choice = [ops::Policy::Skip; 2]; // for files, for folders
            for folders in [false, true] {
                let n = found.iter().filter(|f| f.0 == Some(folders)).count();
                if n > 0 {
                    match app.ask_conflict(n, folders).await {
                        Some(p) => choice[usize::from(folders)] = p,
                        None => return,
                    }
                }
            }
            let items = found
                .into_iter()
                .map(|(c, i)| (i, c.map_or(ops::Policy::Skip, |f| choice[usize::from(f)])))
                .collect();
            app.enqueue(kind, items, dst);
        });
    }

    /// One answer per kind of conflict. `None` means the whole paste is cancelled.
    async fn ask_conflict(&self, n: usize, folders: bool) -> Option<ops::Policy> {
        let what = if folders { "folder" } else { "file" };
        let d = gtk::MessageDialog::builder()
            .transient_for(&self.win)
            .modal(true)
            .message_type(gtk::MessageType::Question)
            .text(format!("{n} {what}(s) already exist here"))
            .secondary_text(format!(
                "The choice applies to every {what} in this paste. A replaced item goes to the trash."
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
            if folders || *p != ops::Policy::Merge {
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
            if !items.is_empty() {
                self.enqueue(Kind::Trash, plain(items), p.path());
            }
        }
    }

    fn delete_sel(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        let items = p.selected();
        if items.is_empty() {
            return;
        }
        let d = gtk::MessageDialog::builder()
            .transient_for(&self.win)
            .modal(true)
            .message_type(gtk::MessageType::Warning)
            .text(format!("Permanently delete {} item(s)?", items.len()))
            .secondary_text("They will not go to the trash and cannot be brought back.")
            .build();
        d.add_button("Cancel", gtk::ResponseType::Cancel);
        d.add_button("Delete permanently", gtk::ResponseType::Accept);
        d.set_default_response(gtk::ResponseType::Cancel);
        let app = self.clone();
        d.connect_response(move |d, r| {
            d.close();
            if r == gtk::ResponseType::Accept {
                app.enqueue(Kind::Delete, plain(items.clone()), p.path());
            }
        });
        d.present();
    }

    /// Asks for one line of text, then calls `then` with it.
    fn ask(self: &Rc<Self>, title: &str, initial: &str, then: impl Fn(&Rc<App>, String) + 'static) {
        let d = gtk::Dialog::with_buttons(
            Some(title),
            Some(&self.win),
            gtk::DialogFlags::MODAL,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                (title, gtk::ResponseType::Accept),
            ],
        );
        d.set_default_response(gtk::ResponseType::Accept);
        let e = gtk::Entry::builder()
            .text(initial)
            .activates_default(true)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(8)
            .margin_end(8)
            .build();
        e.set_tooltip_text(Some(title));
        d.content_area().append(&e);
        let app = self.clone();
        d.connect_response(move |d, r| {
            let t = e.text().to_string();
            d.close();
            if r == gtk::ResponseType::Accept {
                then(&app, t);
            }
        });
        d.present();
    }

    fn rename_sel(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        let sel = p.selected();
        let [from] = sel.as_slice() else {
            return self.say("Select exactly one item to rename");
        };
        let Some(name) = from.file_name().and_then(|n| n.to_str()) else {
            return self.say("That name is not valid UTF-8, so it cannot be edited here");
        };
        let from = from.clone();
        self.ask("Rename", name, move |a, new| {
            let from = from.clone();
            a.with_ops("Rename", move |o| {
                o.rename(&from, OsStr::new(&new))
                    .map(|p| format!("Renamed to {}", p.display()))
            });
        });
    }

    fn new_folder(self: &Rc<Self>) {
        let Some(p) = self.current() else { return };
        let dir = p.path();
        self.ask("New folder", "New folder", move |a, name| {
            let dir = dir.clone();
            a.with_ops("New folder", move |o| {
                o.mkdir(&dir, OsStr::new(&name))
                    .map(|p| format!("Created {}", p.display()))
            });
        });
    }

    /// One short operation on a worker thread, then refresh and report.
    fn with_ops(
        self: &Rc<Self>,
        what: &'static str,
        f: impl FnOnce(&mut ops::Ops) -> io::Result<String> + Send + 'static,
    ) {
        let ops = self.quick.clone();
        let app = self.clone();
        glib::spawn_future_local(async move {
            let r =
                gio::spawn_blocking(move || f(&mut ops.lock().unwrap_or_else(|e| e.into_inner())))
                    .await;
            match r {
                Ok(Ok(m)) => app.say(&m),
                Ok(Err(e)) => app.say(&format!("{what} failed: {e}")),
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
                Ok(Err(e)) => app.say(&format!("The queue could not be changed: {e}")),
                Err(_) => app.say("The queue could not be changed"),
            }
        });
    }

    fn enqueue(self: &Rc<Self>, kind: Kind, items: Vec<(PathBuf, ops::Policy)>, dst: PathBuf) {
        if self.running.get() {
            let how = if self.pause.load(Ordering::Relaxed) {
                "the queue is paused"
            } else {
                "it runs after the current job"
            };
            self.say(&format!("Added {} item(s); {how}", items.len()));
        }
        self.with_queue(move |q| q.add(kind, &dst, &items));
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
        let held = self.pause.load(Ordering::Relaxed);
        self.hold.set_visible(busy || left);
        self.hold.set_label(&match (busy, held) {
            (true, false) => "Pause".into(),
            (true, true) => "Resume".into(),
            _ => format!("Resume {} unfinished", st.unfinished),
        });
        self.stop.set_visible(busy || left || st.failed > 0);
        self.stop
            .set_label(if busy || left { "Cancel" } else { "Dismiss" });
        self.retry.set_visible(!busy && st.failed > 0);
        st
    }

    fn hold_or_resume(self: &Rc<Self>) {
        if !self.running.get() {
            self.with_queue(|q| q.resume());
            return;
        }
        let held = !self.pause.fetch_xor(true, Ordering::Relaxed);
        self.hold.set_label(if held { "Resume" } else { "Pause" });
        self.say(if held { "Paused" } else { "Resumed" });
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
                Ok(Err(e)) => app.say(&format!("The queue stopped: {e}")),
                Err(_) => {
                    app.say("The operation crashed; nothing was removed before a verified copy")
                }
            }
            app.pause.store(false, Ordering::Relaxed);
            app.running.set(false);
            if app.again.take() {
                app.start_worker();
            } else {
                app.refresh_queue_bar().await;
            }
        });
    }

    fn show_event(&self, e: ops::Event) {
        match e {
            ops::Event::Step {
                kind,
                n,
                total,
                src,
            } => {
                let verb = match kind {
                    Kind::Copy => "Copying",
                    Kind::Move => "Moving",
                    Kind::Trash => "Trashing",
                    Kind::Delete => "Deleting",
                };
                let name = src.file_name().unwrap_or_default().to_string_lossy();
                self.say(&format!("{verb} {n} of {total}: {name}"));
            }
            ops::Event::JobEnd {
                done,
                skipped,
                failed,
                cancelled,
                notes,
                ..
            } => {
                let mut m = format!(
                    "{}: {done} done",
                    if cancelled { "Cancelled" } else { "Finished" }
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
            }
        }
    }

    fn save_session(&self) {
        let mut out = Vec::new();
        for p in self.panes.borrow().iter() {
            out.extend_from_slice(p.path().as_os_str().as_bytes());
            out.push(0);
        }
        let _ = std::fs::write(data_dir().join("session"), out);
    }
}

fn load_session() -> Vec<PathBuf> {
    std::fs::read(data_dir().join("session"))
        .unwrap_or_default()
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(std::ffi::OsString::from_vec(s.to_vec())))
        .filter(|p| p.is_dir())
        .collect()
}

fn activate(app: &gtk::Application, arg: Option<PathBuf>) {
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
    let handles = || {
        let queue = ops::Queue::open(&journal)?;
        io::Result::Ok((journal.sibling()?, queue, ops::Folders::open(&journal)?))
    };
    let (quick, queue, folders) = match handles() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("cannot open the queue: {e}");
            std::process::exit(1);
        }
    };
    let tabs = gtk::Notebook::builder()
        .scrollable(true)
        .vexpand(true)
        .hexpand(true)
        .build();
    let status = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .margin_start(8)
        .build();
    let stop = gtk::Button::with_label("Cancel");
    stop.set_visible(false);
    let hold = gtk::Button::with_label("Pause");
    hold.set_visible(false);
    let retry = gtk::Button::with_label("Retry failed");
    retry.set_visible(false);
    let css = gtk::CssProvider::new();
    css.load_from_data(include_str!("style.css"));
    if let Some(d) = gtk::gdk::Display::default() {
        let level = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION;
        gtk::style_context_add_provider_for_display(&d, &css, level);
    }
    let button = |icon: &str, tip: &str, action: &str| {
        let b = gtk::Button::from_icon_name(icon);
        b.set_tooltip_text(Some(tip));
        b.set_action_name(Some(action));
        b
    };
    let new_tab = button("tab-new-symbolic", "New tab", "win.new-tab");
    new_tab.add_css_class("flat");
    tabs.set_action_widget(&new_tab, gtk::PackType::End);
    let side = sidebar::Sidebar::new();
    let side_box = gtk::ScrolledWindow::builder()
        .child(&side.list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_width(180)
        .build();
    let menu = gio::Menu::new();
    for ids in [
        ["new-folder", "undo", "reopen-tab"],
        ["hidden", "refresh", "jump"],
        ["palette", "keys", "sidebar"],
    ] {
        let part = gio::Menu::new();
        for a in ids
            .iter()
            .filter_map(|id| keys::ACTIONS.iter().find(|a| a.id == *id))
        {
            part.append(Some(a.what), Some(&format!("win.{}", a.id)));
        }
        menu.append_section(None, &part);
    }
    let main_menu = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text("Menu")
        .build();
    let star = button(
        "non-starred-symbolic",
        "Bookmark this folder",
        "win.bookmark",
    );
    let header = gtk::HeaderBar::new();
    header.pack_start(&button(
        "sidebar-show-symbolic",
        "Show or hide the sidebar",
        "win.sidebar",
    ));
    header.pack_end(&main_menu);
    header.pack_end(&button(
        "view-dual-symbolic",
        "Show or hide the second pane",
        "win.dual",
    ));
    header.pack_end(&button(
        "system-search-symbolic",
        "Filter this folder",
        "win.filter",
    ));
    header.pack_end(&star);
    let count = gtk::Label::new(None);
    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Files")
        .default_width(1100)
        .default_height(720)
        .width_request(800)
        .height_request(500)
        .build();
    win.set_titlebar(Some(&header));
    let state = Rc::new(App {
        win: win.clone(),
        tabs: tabs.clone(),
        panes: RefCell::new(vec![]),
        work: gtk::Paned::builder()
            .start_child(&tabs)
            .shrink_end_child(false)
            .resize_start_child(true)
            .resize_end_child(true)
            .build(),
        second: RefCell::new(None),
        jump: RefCell::new(listing::Jump::load(&data_dir().join("jump"))),
        in_second: Cell::new(false),
        header,
        side,
        side_box: side_box.clone(),
        star,
        count: count.clone(),
        closed: RefCell::default(),
        status: status.clone(),
        stop: stop.clone(),
        hold: hold.clone(),
        retry: retry.clone(),
        pause: journal.pause_flag(),
        worker: Arc::new(Mutex::new(journal)),
        quick: Arc::new(Mutex::new(quick)),
        orders: pane::Orders::new(folders),
        queue: Arc::new(Mutex::new(queue)),
        running: Cell::new(false),
        again: Cell::new(false),
        clip: RefCell::new(None),
        cancel: Arc::default(),
        keys: RefCell::new(keys::Keys::load()),
        file_keys: RefCell::default(),
    });
    if !notes.is_empty() {
        eprintln!("{}", notes.join("\n"));
        state.say(&format!("Recovered after an interrupted run: {}", notes[0]));
    }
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
    // Not switch-page: during that signal the old page is still the current one.
    tabs.connect_page_notify(move |_| {
        if let Some(a) = a.upgrade() {
            a.in_second.set(false);
            a.sync();
        }
    });
    // A narrow window needs the room for files. Only crossing the line acts, so F9 still works.
    let (a, was_wide) = (Rc::downgrade(&state), Cell::new(true));
    win.connect_default_width_notify(move |w| {
        let wide = w.default_width() >= 900;
        if let (Some(a), true) = (a.upgrade(), was_wide.replace(wide) != wide) {
            a.side_box.set_visible(wide);
        }
    });
    let mon = gio::VolumeMonitor::get();
    {
        let a = Rc::downgrade(&state);
        let go = move || {
            if let Some(a) = a.upgrade() {
                a.side.fill(&a);
                a.sync();
            }
        };
        let g = go.clone();
        mon.connect_mount_added(move |_, _| g());
        let g = go.clone();
        mon.connect_mount_removed(move |_, _| g());
        let g = go.clone();
        mon.connect_volume_added(move |_, _| g());
        mon.connect_volume_removed(move |_, _| go());
    }

    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bottom.add_css_class("status");
    status.set_xalign(1.0);
    bottom.append(&count);
    bottom.append(&status);
    for b in [&retry, &hold, &stop] {
        bottom.append(b);
    }
    let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main.append(&state.work);
    main.append(&bottom);
    let split = gtk::Paned::builder()
        .start_child(&side_box)
        .end_child(&main)
        .position(200)
        .resize_start_child(false)
        .shrink_start_child(false)
        .build();
    win.set_child(Some(&split));

    // Window-wide keys. File keys live on each list (see attach_shortcuts).
    // Every action exists here, so that menus can use it too.
    for act in keys::ACTIONS {
        let action = gio::SimpleAction::new(act.id, None);
        let s = Rc::downgrade(&state);
        action.connect_activate(move |_, _| {
            if let Some(a) = s.upgrade() {
                (act.run)(&a)
            }
        });
        win.add_action(&action);
    }
    let action = gio::SimpleAction::new("open", None);
    let s = Rc::downgrade(&state);
    action.connect_activate(move |_, _| {
        if let Some(a) = s.upgrade() {
            a.with_pane(|p| p.open_selected());
        }
    });
    win.add_action(&action);
    let action = gio::SimpleAction::new("tab", Some(glib::VariantTy::INT32));
    let t = tabs.clone();
    action.connect_activate(move |_, i| {
        if let Some(i) = i
            .and_then(|i| i.get::<i32>())
            .filter(|i| *i < t.n_pages() as i32)
        {
            t.set_current_page(Some(i as u32));
        }
    });
    win.add_action(&action);
    for i in 0..9 {
        app.set_accels_for_action(&format!("win.tab({i})"), &[&format!("<Alt>{}", i + 1)]);
    }
    state.apply_keys();

    let paths = match (&arg, bench) {
        (Some(p), _) => vec![p.clone()],
        (None, false) => load_session(),
        _ => vec![],
    };
    let paths = if paths.is_empty() {
        vec![glib::home_dir()]
    } else {
        paths
    };
    let first = paths[0].clone();
    let mut panes = Vec::new();
    for p in &paths {
        panes.push(state.add_tab(p, !bench));
    }
    tabs.set_current_page(Some(0));
    if !bench {
        let a = state.clone();
        win.connect_close_request(move |_| {
            a.save_session();
            glib::Propagation::Proceed
        });
    }
    win.present();

    if bench {
        let pane = panes.remove(0);
        let win = win.clone();
        glib::spawn_future_local(async move {
            glib::timeout_future(std::time::Duration::from_millis(300)).await;
            let empty = rss_mb();
            let t = Instant::now();
            pane.load(first, false).await;
            let n = pane.0.model.list().len();
            let loaded = t.elapsed();
            next_frame(&pane.0.view).await;
            let shown = t.elapsed();
            let adj = pane.0.scroll.vadjustment();
            let mut ms: Vec<f64> = Vec::new();
            for i in 0..200 {
                let f = Instant::now();
                adj.set_value((adj.upper() - adj.page_size()) * f64::from(i * 37 % 200) / 200.0);
                next_frame(&pane.0.view).await;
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
        });
    }
}

fn main() -> glib::ExitCode {
    let arg = std::env::args_os().nth(1).map(PathBuf::from);
    let app = gtk::Application::builder()
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| activate(app, arg.clone()));
    app.run_with_args::<&str>(&[])
}
