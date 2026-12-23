//! One folder view: toolbar, address bar, type-to-filter, history and the file list.
use crate::model::{FileModel, RowObject};
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use listing::SortBy;
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{atomic::AtomicBool, atomic::Ordering, Arc},
    time::Instant,
};

type OnChange = RefCell<Option<Box<dyn Fn(&Pane)>>>;
type OnMessage = RefCell<Option<Box<dyn Fn(&str)>>>;
type Text = fn(&listing::Listing, usize) -> String;

fn text_column(title: &str, model: &FileModel, text: Text) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, it| {
        let l = gtk::Label::builder().xalign(0.0).build();
        it.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&l));
    });
    let model = model.downgrade();
    f.connect_bind(move |_, it| {
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(m), Some(row), Some(label)) = (
            model.upgrade(),
            it.item().and_downcast::<RowObject>(),
            it.child().and_downcast::<gtk::Label>(),
        ) else {
            return;
        };
        label.set_text(&text(&m.list(), row.index()));
    });
    gtk::ColumnViewColumn::new(Some(title), Some(f))
}

fn name_column(model: &FileModel) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, it| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        b.append(&gtk::Image::new());
        b.append(
            &gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build(),
        );
        it.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&b));
    });
    let model = model.downgrade();
    f.connect_bind(move |_, it| {
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(m), Some(row), Some(b)) = (
            model.upgrade(),
            it.item().and_downcast::<RowObject>(),
            it.child().and_downcast::<gtk::Box>(),
        ) else {
            return;
        };
        let (Some(img), Some(label)) = (
            b.first_child().and_downcast::<gtk::Image>(),
            b.last_child().and_downcast::<gtk::Label>(),
        ) else {
            return;
        };
        let l = m.list();
        img.set_icon_name(Some(if l.row(row.index()).is_dir {
            "folder"
        } else {
            "text-x-generic"
        }));
        // set_text, never set_markup: file names are untrusted.
        label.set_text(&String::from_utf8_lossy(l.name(row.index())));
    });
    let c = gtk::ColumnViewColumn::new(Some("Name"), Some(f));
    c.set_expand(true);
    c
}

struct State {
    path: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    hidden: bool,
    query: String,
    order: listing::Order,
    cancel: Arc<AtomicBool>,
    generation: u64,
    shown_addr: String,
}

pub struct Inner {
    pub root: gtk::Box,
    pub view: gtk::ColumnView,
    pub scroll: gtk::ScrolledWindow,
    pub model: FileModel,
    sel: gtk::MultiSelection,
    addr: gtk::Entry,
    search_bar: gtk::SearchBar,
    back_btn: gtk::Button,
    fwd_btn: gtk::Button,
    state: RefCell<State>,
    pub on_change: OnChange,
    pub on_message: OnMessage,
    busy: Cell<bool>,
    /// Time from the start of a load to the first rows being installed / painted.
    pub first_rows: Cell<Option<std::time::Duration>>,
    pub first_painted: Cell<Option<std::time::Duration>>,
    watch: RefCell<Option<listing::Watch>>,
    live: Cell<bool>,
}

#[derive(Clone)]
pub struct Pane(pub Rc<Inner>);

/// GTK 4.6 has no Rust accessible-label API (it needs the 4.10 feature, which
/// Ubuntu 22.04 lacks), so the tooltip is what a screen reader gets for now.
fn label(w: &impl IsA<gtk::Widget>, text: &str) {
    w.set_tooltip_text(Some(text));
}

impl Pane {
    pub fn new(start: &Path) -> Pane {
        let model = FileModel::new();
        let sel = gtk::MultiSelection::new(Some(model.clone()));
        let view = gtk::ColumnView::new(Some(sel.clone()));
        view.append_column(&name_column(&model));
        view.append_column(&text_column("Size", &model, |l, i| {
            if l.row(i).is_dir {
                String::new()
            } else {
                glib::format_size(l.row(i).size).into()
            }
        }));
        view.append_column(&text_column("Modified", &model, |l, i| {
            glib::DateTime::from_unix_local(l.row(i).mtime)
                .and_then(|d| d.format("%Y-%m-%d %H:%M"))
                .map(Into::into)
                .unwrap_or_default()
        }));
        // GTK sorts nothing here: the listing does. The sorters only make the
        // headers clickable and tell which column was clicked.
        let clicked = Rc::new(Cell::new(SortBy::Name));
        let columns = view.columns();
        for (i, by) in [SortBy::Name, SortBy::Size, SortBy::Modified]
            .into_iter()
            .enumerate()
        {
            let clicked = clicked.clone();
            let probe = gtk::CustomSorter::new(move |_, _| {
                clicked.set(by);
                gtk::Ordering::Smaller
            });
            if let Some(c) = columns
                .item(i as u32)
                .and_downcast::<gtk::ColumnViewColumn>()
            {
                c.set_sorter(Some(&probe));
                if by == SortBy::Name {
                    view.sort_by_column(Some(&c), gtk::SortType::Ascending);
                }
            }
        }
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .focusable(true)
            .build();

        let back_btn = gtk::Button::from_icon_name("go-previous-symbolic");
        let fwd_btn = gtk::Button::from_icon_name("go-next-symbolic");
        let up_btn = gtk::Button::from_icon_name("go-up-symbolic");
        let hidden_btn = gtk::ToggleButton::new();
        hidden_btn.set_icon_name("view-reveal-symbolic");
        for (b, t) in [
            (&back_btn, "Back"),
            (&fwd_btn, "Forward"),
            (&up_btn, "Up one folder"),
        ] {
            b.set_tooltip_text(Some(t));
            label(b, t);
        }
        hidden_btn.set_tooltip_text(Some("Show hidden files"));
        label(&hidden_btn, "Show hidden files");
        let addr = gtk::Entry::builder().hexpand(true).build();
        label(&addr, "Address");
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        for w in [
            back_btn.upcast_ref::<gtk::Widget>(),
            fwd_btn.upcast_ref(),
            up_btn.upcast_ref(),
            addr.upcast_ref(),
            hidden_btn.upcast_ref(),
        ] {
            bar.append(w);
        }
        let search = gtk::SearchEntry::new();
        label(&search, "Filter this folder");
        let search_bar = gtk::SearchBar::new();
        search_bar.set_child(Some(&search));
        search_bar.connect_entry(&search);
        search_bar.set_key_capture_widget(Some(&view));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.append(&bar);
        root.append(&search_bar);
        root.append(&scroll);

        let pane = Pane(Rc::new(Inner {
            root,
            view: view.clone(),
            scroll,
            model,
            sel,
            addr: addr.clone(),
            search_bar,
            back_btn: back_btn.clone(),
            fwd_btn: fwd_btn.clone(),
            state: RefCell::new(State {
                path: start.to_owned(),
                back: vec![],
                forward: vec![],
                hidden: false,
                query: String::new(),
                order: listing::Order::default(),
                cancel: Arc::new(AtomicBool::new(false)),
                generation: 0,
                shown_addr: String::new(),
            }),
            on_change: RefCell::new(None),
            on_message: RefCell::new(None),
            busy: Cell::new(false),
            first_rows: Cell::new(None),
            first_painted: Cell::new(None),
            watch: RefCell::new(None),
            live: Cell::new(false),
        }));

        if let Some(sorter) = view.sorter() {
            let p = pane.clone();
            sorter.connect_changed(move |s, _| {
                // The main column's probe is asked first, and GTK turns its
                // answer around when the arrow points down.
                let (a, b) = (RowObject::new(), RowObject::new());
                let answer = s.compare(&a, &b);
                if answer != gtk::Ordering::Equal {
                    p.set_order(listing::Order {
                        by: clicked.get(),
                        descending: answer == gtk::Ordering::Larger,
                    });
                }
            });
        }
        let p = pane.clone();
        back_btn.connect_clicked(move |_| p.back());
        let p = pane.clone();
        fwd_btn.connect_clicked(move |_| p.forward());
        let p = pane.clone();
        up_btn.connect_clicked(move |_| p.up());
        let p = pane.clone();
        hidden_btn.connect_toggled(move |b| p.set_hidden(b.is_active()));
        let p = pane.clone();
        search.connect_search_changed(move |s| p.set_query(&s.text()));
        let p = pane.clone();
        search.connect_stop_search(move |_| {
            p.0.search_bar.set_search_mode(false);
            p.focus_list();
        });
        // A click below the rows must reach the list too, so paste works there.
        let click = gtk::GestureClick::new();
        let p = pane.clone();
        click.connect_released(move |_, _, _, _| {
            if !has_focus_inside(&p.0.scroll) {
                p.focus_list();
            }
        });
        pane.0.scroll.add_controller(click);
        let p = pane.clone();
        addr.connect_activate(move |e| {
            let t = e.text().to_string();
            if t == p.0.state.borrow().shown_addr {
                return; // untouched; the shown text may be a lossy form of the real path
            }
            let t = match t.strip_prefix('~') {
                Some(rest) => format!("{}{rest}", glib::home_dir().display()),
                None => t,
            };
            p.navigate(PathBuf::from(t));
        });
        let p = pane.clone();
        view.connect_activate(move |_, pos| {
            let target = p.path_at(pos as usize);
            if std::fs::metadata(&target).is_ok_and(|m| m.is_dir()) {
                p.navigate(target);
            } else if let Err(e) = gio::AppInfo::launch_default_for_uri(
                &gio::File::for_path(&target).uri(),
                None::<&gio::AppLaunchContext>,
            ) {
                p.message(&format!("Cannot open: {e}"));
            }
        });
        pane.update_buttons();
        pane
    }

    pub fn path(&self) -> PathBuf {
        self.0.state.borrow().path.clone()
    }
    /// An empty list cannot take focus, so its frame does; file keys work in both.
    fn focus_list(&self) {
        // The rows live in an inner list (the last child); focus on the outer view
        // would leave Ctrl+A and the arrow keys dead.
        let rows = self.0.view.last_child();
        if self.0.model.n_items() == 0 || !rows.is_some_and(|r| r.grab_focus()) {
            self.0.scroll.grab_focus();
        }
    }
    pub fn focus_address(&self) {
        self.0.addr.grab_focus();
        self.0.addr.select_region(0, -1);
    }
    pub fn focus_filter(&self) {
        self.0.search_bar.set_search_mode(true);
    }
    pub fn message(&self, m: &str) {
        if let Some(f) = &*self.0.on_message.borrow() {
            f(m);
        }
    }

    fn update_buttons(&self) {
        let st = self.0.state.borrow();
        self.0.back_btn.set_sensitive(!st.back.is_empty());
        self.0.fwd_btn.set_sensitive(!st.forward.is_empty());
    }

    pub fn path_at(&self, i: usize) -> PathBuf {
        let l = self.0.model.list();
        self.0
            .state
            .borrow()
            .path
            .join(OsStr::from_bytes(l.name(i)))
    }

    pub fn selected(&self) -> Vec<PathBuf> {
        let b = self.0.sel.selection();
        (0..b.size())
            .map(|k| self.path_at(b.nth(k as u32) as usize))
            .collect()
    }

    pub fn navigate(&self, to: PathBuf) {
        self.message("");
        let p = self.clone();
        glib::spawn_future_local(async move { p.load(to, true).await });
    }
    pub fn reload(&self) {
        let (p, to) = (self.clone(), self.path());
        glib::spawn_future_local(async move { p.load(to, false).await });
    }
    pub fn back(&self) {
        let prev = self.0.state.borrow_mut().back.pop();
        if let Some(prev) = prev {
            let cur = self.path();
            self.0.state.borrow_mut().forward.push(cur);
            let p = self.clone();
            glib::spawn_future_local(async move { p.load(prev, false).await });
        }
    }
    pub fn forward(&self) {
        let next = self.0.state.borrow_mut().forward.pop();
        if let Some(next) = next {
            let cur = self.path();
            self.0.state.borrow_mut().back.push(cur);
            let p = self.clone();
            glib::spawn_future_local(async move { p.load(next, false).await });
        }
    }
    pub fn up(&self) {
        if let Some(parent) = self.path().parent() {
            self.navigate(parent.to_owned());
        }
    }

    pub fn set_hidden(&self, on: bool) {
        let q = {
            let mut st = self.0.state.borrow_mut();
            st.hidden = on;
            st.query.clone()
        };
        self.0.model.set_view(on, &q);
    }
    fn set_order(&self, order: listing::Order) {
        if std::mem::replace(&mut self.0.state.borrow_mut().order, order) == order {
            return;
        }
        self.keep_selection(|m| m.set_order(order));
        self.0.scroll.vadjustment().set_value(0.0);
    }
    fn set_query(&self, q: &str) {
        let hidden = {
            let mut st = self.0.state.borrow_mut();
            st.query = q.to_owned();
            st.hidden
        };
        self.0.model.set_view(hidden, q);
    }

    /// Applies live changes until this folder is left or the pane is closed.
    /// Holds only a weak reference, or a closed tab could never free its watch.
    fn follow(
        &self,
        mut rx: futures_channel::mpsc::UnboundedReceiver<Vec<listing::Delta>>,
        generation: u64,
    ) {
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            while let Some(batch) = rx.next().await {
                let Some(inner) = weak.upgrade() else { return };
                let pane = Pane(inner);
                if pane.0.state.borrow().generation != generation {
                    return;
                }
                if batch.contains(&listing::Delta::Reload) {
                    pane.reload();
                    return;
                }
                pane.keep_selection(|m| batch.iter().for_each(|d| m.apply(d)));
            }
        });
    }

    /// Re-reads only when live updates are not running.
    pub fn refresh(&self) {
        if !self.0.live.get() {
            self.reload();
        }
    }

    /// First batch of a folder: switch to it (history, address, title).
    fn install(&self, mut l: listing::Listing, to: &Path, record: bool) {
        let shown = {
            let mut st = self.0.state.borrow_mut();
            l.set_order(st.order);
            l.set_view(st.hidden, &st.query);
            if record && st.path != to {
                let old = std::mem::replace(&mut st.path, to.to_owned());
                st.back.push(old);
                st.forward.clear();
            } else {
                st.path = to.to_owned();
            }
            st.shown_addr = to.to_string_lossy().into_owned();
            st.shown_addr.clone()
        };
        self.0.addr.set_text(&shown);
        self.0.live.set(false);
        *self.0.watch.borrow_mut() = None;
        self.0.model.replace(l);
        if record && has_focus_inside(&self.0.root) {
            self.focus_list(); // so Ctrl+V works right after going somewhere
        }
        self.update_buttons();
        if let Some(f) = &*self.0.on_change.borrow() {
            f(self);
        }
    }

    /// Runs a change that may move rows and selects the same files again, by name.
    fn keep_selection(&self, change: impl FnOnce(&FileModel)) {
        let model = &self.0.model;
        let sel = self.0.sel.selection();
        let picked: Vec<Vec<u8>> = if sel.size() <= 5000 {
            let l = model.list();
            (0..sel.size())
                .map(|k| l.name(sel.nth(k as u32) as usize).to_vec())
                .collect()
        } else {
            vec![]
        };
        change(model);
        if picked.is_empty() {
            return;
        }
        let keep = gtk::Bitset::new_empty();
        {
            let l = model.list();
            for name in &picked {
                if let Some(p) = l.position_of(name) {
                    keep.add(p as u32);
                }
            }
        }
        let all = gtk::Bitset::new_range(0, model.list().len() as u32);
        self.0.sel.set_selection(&keep, &all);
    }

    /// Adds a later batch while the user may already be scrolling or selecting.
    /// Selection is kept by file name, and the row at the top of the view stays
    /// at the top, so rows arriving above it do not make the list jump.
    async fn merge_batch(&self, batch: listing::Listing) {
        let model = &self.0.model;
        let n = model.list().len();
        let adj = self.0.scroll.vadjustment();
        let anchor = (adj.value() > 0.0 && n > 0).then(|| {
            let row_h = adj.upper() / n as f64;
            let idx = ((adj.value() / row_h) as usize).min(n - 1);
            (
                model.list().name(idx).to_vec(),
                adj.value() - idx as f64 * row_h,
                row_h,
            )
        });
        self.keep_selection(|m| m.merge(batch));
        if let Some((name, off, row_h)) = anchor {
            let pos = model.list().position_of(&name);
            if let Some(pos) = pos {
                next_frame(&self.0.view).await; // wait for the new height
                adj.set_value(pos as f64 * row_h + off);
            }
        }
    }

    /// Reads a folder off the UI thread, in batches: the first screen appears
    /// at once and the rest is merged in. A newer navigation cancels this one.
    pub async fn load(&self, to: PathBuf, record: bool) {
        let t0 = Instant::now();
        let (cancel, generation) = {
            let mut st = self.0.state.borrow_mut();
            st.cancel.store(true, Ordering::Relaxed);
            st.cancel = Arc::new(AtomicBool::new(false));
            st.generation += 1;
            (st.cancel.clone(), st.generation)
        };
        self.0.busy.set(true);
        self.0.first_rows.set(None);
        // Watch before reading, so a change during the read is not missed.
        // Applying a change twice is harmless: each one is looked up afresh.
        let (tx, rx) = futures_channel::mpsc::unbounded::<Vec<listing::Delta>>();
        let watch = match listing::watch(&to, move |b| tx.unbounded_send(b).is_ok()) {
            Ok(w) => Some(w),
            Err(e) => {
                // Once per visit: a reload after a job must not hide the job's result.
                if record {
                    self.message(&format!(
                        "Live updates unavailable ({e}); press F5 to refresh"
                    ));
                }
                None
            }
        };
        let (btx, mut brx) = futures_channel::mpsc::unbounded::<listing::Listing>();
        let p = to.clone();
        let worker = gio::spawn_blocking(move || {
            listing::read_streaming(&p, &cancel, |b| btx.unbounded_send(b).is_ok())
        });
        let mut installed = false;
        while let Some(batch) = brx.next().await {
            if self.0.state.borrow().generation != generation {
                return; // superseded; dropping brx also stops the reader
            }
            if installed {
                // Test hook: widen the window between batches so a script can interact.
                if let Some(ms) = std::env::var("FM_TEST_BATCH_DELAY_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                {
                    glib::timeout_future(std::time::Duration::from_millis(ms)).await;
                }
                self.merge_batch(batch).await;
            } else {
                installed = true;
                self.install(batch, &to, record);
                self.0.first_rows.set(Some(t0.elapsed()));
                let pane = self.clone();
                glib::spawn_future_local(async move {
                    next_frame(&pane.0.view).await;
                    pane.0.first_painted.set(Some(t0.elapsed()));
                });
            }
        }
        let r = worker.await;
        if self.0.state.borrow().generation != generation {
            return;
        }
        self.0.busy.set(false);
        match r {
            Ok(Ok(true)) => {
                if !installed {
                    self.install(listing::Listing::default(), &to, record);
                }
                let live = watch.is_some();
                self.0.live.set(live);
                *self.0.watch.borrow_mut() = watch;
                if live {
                    self.follow(rx, generation);
                }
            }
            Ok(Ok(false)) => {}
            Ok(Err(e)) => {
                if !installed {
                    let shown = self.0.state.borrow().shown_addr.clone();
                    self.0.addr.set_text(&shown);
                    self.message(&format!("Cannot open {}: {e}", to.display()));
                } else {
                    self.message(&format!("Stopped reading {}: {e}; press F5", to.display()));
                }
            }
            Err(_) => self.message("Reading the folder failed unexpectedly"),
        }
    }
}

fn has_focus_inside(w: &impl IsA<gtk::Widget>) -> bool {
    w.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN)
}

/// Resolves after the next frame has been laid out and painted.
pub async fn next_frame(w: &impl IsA<gtk::Widget>) {
    let Some(clock) = w.as_ref().frame_clock() else {
        return;
    };
    let (tx, rx) = futures_channel::oneshot::channel::<()>();
    let tx = RefCell::new(Some(tx));
    let id = clock.connect_after_paint(move |_| {
        if let Some(tx) = tx.take() {
            let _ = tx.send(());
        }
    });
    clock.request_phase(gtk::gdk::FrameClockPhase::PAINT);
    w.as_ref().queue_draw();
    let _ = rx.await;
    clock.disconnect(id);
}
