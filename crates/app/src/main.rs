//! GTK4 front end. All file logic lives in the `listing` and `ops` crates.
//! Set BENCH=1 to load a folder, scroll, print timings and exit.
mod model;
mod pane;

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
    status: gtk::Label,
    stop: gtk::Button,
    hold: gtk::Button,
    retry: gtk::Button,
    /// Runs the queue, one item at a time.
    worker: Arc<Mutex<ops::Ops>>,
    /// Rename, new folder and undo, so they do not wait for a long copy.
    side: Arc<Mutex<ops::Ops>>,
    orders: Rc<pane::Orders>,
    queue: Arc<Mutex<ops::Queue>>,
    pause: Arc<AtomicBool>,
    running: Cell<bool>,
    /// A job was added while the worker was busy: look once more before resting.
    again: Cell<bool>,
    clip: RefCell<Option<(Vec<PathBuf>, bool)>>,
    cancel: Arc<AtomicBool>,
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
        let win = gtk::Window::builder()
            .transient_for(&self.win)
            .modal(true)
            .title("Go to folder")
            .default_width(560)
            .default_height(340)
            .build();
        let entry = gtk::SearchEntry::new();
        entry.set_tooltip_text(Some("Type part of a folder name"));
        let list = gtk::ListBox::new();
        let found: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
        let boxed = gtk::Box::new(gtk::Orientation::Vertical, 6);
        boxed.set_margin_top(8);
        boxed.set_margin_bottom(8);
        boxed.set_margin_start(8);
        boxed.set_margin_end(8);
        boxed.append(&entry);
        boxed.append(
            &gtk::ScrolledWindow::builder()
                .child(&list)
                .vexpand(true)
                .build(),
        );
        win.set_child(Some(&boxed));

        let fill = {
            let (app, list, found) = (Rc::downgrade(self), list.clone(), found.clone());
            move |q: &str| {
                let Some(app) = app.upgrade() else { return };
                while let Some(c) = list.first_child() {
                    list.remove(&c);
                }
                // No disk access here: a dead network drive must not freeze typing.
                let hits = app.jump.borrow().find(q, unix_now(), 12);
                for p in &hits {
                    let l = gtk::Label::new(None);
                    l.set_text(&p.to_string_lossy());
                    l.set_xalign(0.0);
                    l.set_ellipsize(gtk::pango::EllipsizeMode::Start);
                    list.append(&l);
                }
                list.select_row(list.row_at_index(0).as_ref());
                *found.borrow_mut() = hits;
            }
        };
        fill("");
        // Not search_changed: that one is delayed, so a fast Enter would open the old top row.
        entry.connect_changed(move |e| fill(&e.text()));

        let go = {
            let (app, win, found) = (Rc::downgrade(self), win.clone(), found.clone());
            move |i: usize| {
                let (Some(app), Some(p)) = (app.upgrade(), found.borrow().get(i).cloned()) else {
                    return;
                };
                win.close();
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
                    } else if let Some(pane) = app.current() {
                        pane.navigate(p);
                    }
                });
            }
        };
        let g = go.clone();
        let l = list.clone();
        entry.connect_activate(move |_| {
            if let Some(r) = l.selected_row() {
                g(r.index() as usize);
            }
        });
        list.connect_row_activated(move |_, r| go(r.index() as usize));
        let w = win.clone();
        entry.connect_stop_search(move |_| w.close());
        // Up and Down move through the results while the cursor stays in the entry.
        let keys = gtk::EventControllerKey::new();
        let l = list.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let step = match key {
                gtk::gdk::Key::Down => 1,
                gtk::gdk::Key::Up => -1,
                _ => return glib::Propagation::Proceed,
            };
            let i = l.selected_row().map_or(0, |r| r.index());
            if let Some(r) = l.row_at_index((i + step).max(0)) {
                l.select_row(Some(&r));
            }
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
        win.present();
        entry.grab_focus();
    }

    /// F3: show or hide a second folder pane beside the tabs.
    fn toggle_dual(self: &Rc<Self>) {
        if self.second.borrow_mut().take().is_some() {
            self.work.set_end_child(gtk::Widget::NONE);
            self.in_second.set(false);
            return;
        }
        let start = self.current().map_or_else(glib::home_dir, |p| p.path());
        let pane = self.make_pane(&start);
        self.watch_focus(&pane, true);
        self.work.set_end_child(Some(&pane.0.root));
        self.work.set_position(self.work.width() / 2);
        pane.navigate(start);
        *self.second.borrow_mut() = Some(pane);
    }

    /// Remembers which pane was used last: keys and paste act on it.
    fn watch_focus(self: &Rc<Self>, pane: &Pane, second: bool) {
        let fc = gtk::EventControllerFocus::new();
        let app = Rc::downgrade(self);
        fc.connect_enter(move |_| {
            if let Some(a) = app.upgrade() {
                a.in_second.set(second);
            }
        });
        pane.0.root.add_controller(fc);
        // A click on an empty part of the pane gives no focus event, so watch clicks too.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let app = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(a) = app.upgrade() {
                a.in_second.set(second);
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
                    let name = path.file_name().map_or("/".into(), |n| n.to_string_lossy());
                    if a.tabs.page_num(&p.0.root).is_some() {
                        a.tabs.set_tab_label_text(&p.0.root, &name);
                    }
                }
            }
        }));
        self.attach_shortcuts(&pane);
        pane
    }

    fn add_tab(self: &Rc<Self>, path: &Path, load: bool) -> Pane {
        let pane = self.make_pane(path);
        self.watch_focus(&pane, false);
        self.panes.borrow_mut().push(pane.clone());
        let n = self
            .tabs
            .append_page(&pane.0.root, Some(&gtk::Label::new(Some("…"))));
        self.tabs.set_current_page(Some(n));
        if load {
            pane.navigate(path.to_owned());
        }
        pane
    }

    fn close_tab(&self) {
        if self.panes.borrow().len() < 2 {
            return;
        }
        if let Some(i) = self.tabs.current_page() {
            self.panes.borrow_mut().remove(i as usize);
            self.tabs.remove_page(Some(i));
        }
    }

    /// File shortcuts act only while the list has focus, so Delete and Ctrl+X
    /// in the address or filter box edit text instead of touching files.
    fn attach_shortcuts(self: &Rc<Self>, pane: &Pane) {
        let sc = gtk::ShortcutController::new();
        let add = |keys: &str, f: fn(&Rc<App>)| {
            let app = Rc::downgrade(self);
            sc.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string(keys),
                Some(gtk::CallbackAction::new(move |_, _| {
                    if let Some(a) = app.upgrade() {
                        f(&a);
                    }
                    glib::Propagation::Stop
                })),
            ));
        };
        add("<Control>c", |a| a.copy_sel(false));
        add("<Control>x", |a| a.copy_sel(true));
        add("<Control>v", App::paste);
        add("Delete", |a| a.trash_sel());
        add("<Shift>Delete", |a| a.delete_sel());
        add("F2", App::rename_sel);
        add("<Control><Shift>n", App::new_folder);
        add("<Control>z", |a| a.with_ops("Undo", |o| o.undo()));
        pane.0.scroll.add_controller(sc);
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
        let ops = self.side.clone();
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

    fn fill_sidebar(self: &Rc<Self>, list: &gtk::ListBox, targets: &Rc<RefCell<Vec<Target>>>) {
        while let Some(c) = list.first_child() {
            list.remove(&c);
        }
        let mut t = targets.borrow_mut();
        t.clear();
        t.push(Target::Path("Home".into(), glib::home_dir()));
        for (name, dir) in [
            ("Documents", glib::UserDirectory::Documents),
            ("Downloads", glib::UserDirectory::Downloads),
            ("Pictures", glib::UserDirectory::Pictures),
            ("Music", glib::UserDirectory::Music),
            ("Videos", glib::UserDirectory::Videos),
        ] {
            if let Some(p) = glib::user_special_dir(dir) {
                t.push(Target::Path(name.into(), p));
            }
        }
        t.push(Target::Path("Computer".into(), "/".into()));
        let mon = gio::VolumeMonitor::get();
        for m in mon.mounts().iter().filter(|m| !m.is_shadowed()) {
            if let Some(p) = m.root().path() {
                t.push(Target::Path(m.name().to_string(), p));
            }
        }
        for v in mon.volumes() {
            if v.get_mount().is_none() && v.can_mount() {
                t.push(Target::Volume(format!("{} (not mounted)", v.name()), v));
            }
        }
        for x in t.iter() {
            let (Target::Path(n, _) | Target::Volume(n, _)) = x;
            let l = gtk::Label::builder()
                .label(n.as_str())
                .xalign(0.0)
                .margin_top(4)
                .margin_bottom(4)
                .margin_start(8)
                .margin_end(8)
                .build();
            list.append(&l);
        }
    }

    fn open_target(self: &Rc<Self>, t: &Target) {
        match t {
            Target::Path(_, p) => {
                if let Some(pane) = self.current() {
                    pane.navigate(p.clone());
                }
            }
            Target::Volume(name, v) => {
                self.say(&format!("Mounting {name}…"));
                let app = self.clone();
                v.mount(
                    gio::MountMountFlags::NONE,
                    Some(&gio::MountOperation::new()),
                    None::<&gio::Cancellable>,
                    move |r| match r {
                        Ok(()) => app.say("Mounted. Pick it in the sidebar."),
                        Err(e) => app.say(&format!("Could not mount: {e}")),
                    },
                );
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

enum Target {
    Path(String, PathBuf),
    Volume(String, gio::Volume),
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
    let (side, queue, folders) = match handles() {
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
    let sidebar = gtk::ListBox::new();
    sidebar.set_tooltip_text(Some("Places"));
    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Files")
        .default_width(1100)
        .default_height(720)
        .build();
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
        status: status.clone(),
        stop: stop.clone(),
        hold: hold.clone(),
        retry: retry.clone(),
        pause: journal.pause_flag(),
        worker: Arc::new(Mutex::new(journal)),
        side: Arc::new(Mutex::new(side)),
        orders: pane::Orders::new(folders),
        queue: Arc::new(Mutex::new(queue)),
        running: Cell::new(false),
        again: Cell::new(false),
        clip: RefCell::new(None),
        cancel: Arc::default(),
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

    let targets = Rc::new(RefCell::new(Vec::new()));
    state.fill_sidebar(&sidebar, &targets);
    let (a, t) = (state.clone(), targets.clone());
    sidebar.connect_row_activated(move |_, row| {
        if let Some(x) = t.borrow().get(row.index() as usize) {
            a.open_target(x);
        }
    });
    let mon = gio::VolumeMonitor::get();
    {
        let (a, s, t) = (Rc::downgrade(&state), sidebar.clone(), targets.clone());
        let go = move || {
            if let Some(a) = a.upgrade() {
                a.fill_sidebar(&s, &t);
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

    let side = gtk::ScrolledWindow::builder()
        .child(&sidebar)
        .min_content_width(170)
        .build();
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bottom.append(&status);
    for b in [&retry, &hold, &stop] {
        bottom.append(b);
    }
    let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main.append(&state.work);
    main.append(&bottom);
    let split = gtk::Paned::builder()
        .start_child(&side)
        .end_child(&main)
        .position(190)
        .shrink_start_child(false)
        .build();
    win.set_child(Some(&split));

    // Window-wide keys. File keys live on each list (see attach_shortcuts).
    for (name, keys, f) in [
        (
            "address",
            "<Control>l",
            (|a: &Rc<App>| {
                if let Some(p) = a.current() {
                    p.focus_address()
                }
            }) as fn(&Rc<App>),
        ),
        ("filter", "<Control>f", |a| {
            if let Some(p) = a.current() {
                p.focus_filter()
            }
        }),
        ("new-tab", "<Control>t", |a| {
            let p = a.current().map_or_else(glib::home_dir, |p| p.path());
            a.add_tab(&p, true);
        }),
        ("jump", "<Control>k", |a| a.open_jump()),
        ("dual", "F3", |a| a.toggle_dual()),
        ("send-copy", "F6", |a| a.send_to_other(false)),
        ("send-move", "<Shift>F6", |a| a.send_to_other(true)),
        ("close-tab", "<Control>w", |a| a.close_tab()),
        ("refresh", "F5", |a| {
            if let Some(p) = a.current() {
                p.reload()
            }
        }),
        ("back", "<Alt>Left", |a| {
            if let Some(p) = a.current() {
                p.back()
            }
        }),
        ("forward", "<Alt>Right", |a| {
            if let Some(p) = a.current() {
                p.forward()
            }
        }),
        ("up", "<Alt>Up", |a| {
            if let Some(p) = a.current() {
                p.up()
            }
        }),
    ] {
        let act = gio::SimpleAction::new(name, None);
        let s = Rc::downgrade(&state);
        act.connect_activate(move |_, _| {
            if let Some(a) = s.upgrade() {
                f(&a)
            }
        });
        win.add_action(&act);
        app.set_accels_for_action(&format!("win.{name}"), &[keys]);
    }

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
