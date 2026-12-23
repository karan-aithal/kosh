//! One folder view: its address bar (shown in the window header while the view is active),
//! type-to-filter, history and the file list.
use crate::{
    look,
    model::{FileModel, RowObject},
};
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use listing::{Order, SortBy};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{atomic::AtomicBool, atomic::Ordering, mpsc, Arc},
    time::Instant,
};

type OnChange = RefCell<Option<Box<dyn Fn(&Pane)>>>;
type OnMessage = RefCell<Option<Box<dyn Fn(&str)>>>;
type Text = fn(&listing::Listing, usize) -> String;

/// The columns, in display order.
const COLUMNS: [SortBy; 4] = [SortBy::Name, SortBy::Size, SortBy::Kind, SortBy::Modified];

/// Why the list is empty although the folder is not known to be.
#[derive(Clone)]
enum Trouble {
    Denied,
    Gone,
    Other(String),
}

fn text_column(title: &str, width: i32, model: &FileModel, text: Text) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    let number = title == "Size";
    f.connect_setup(move |_, it| {
        let l = gtk::Label::builder()
            .xalign(if number { 1.0 } else { 0.0 })
            .css_classes(["number", "note"])
            .build();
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
    let c = gtk::ColumnViewColumn::new(Some(title), Some(f));
    c.set_fixed_width(width);
    c
}

fn name_column(model: &FileModel) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    let model = model.downgrade();
    let m = model.clone();
    f.connect_setup(move |_, it| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.append(&look::icon(""));
        let m = m.clone();
        // Every other row is tinted. The position changes when rows come and go above.
        if let Some(it) = it.downcast_ref::<gtk::ListItem>() {
            it.connect_position_notify(move |it| {
                if let (Some(cell), Some(m)) = (it.child(), m.upgrade()) {
                    mark_row(&cell, &m, it.position());
                }
                let row = it.child().and_then(|c| c.parent()?.parent());
                if let Some(row) =
                    row.filter(|r| r.has_css_class("odd") != (it.position() % 2 == 1))
                {
                    if row.has_css_class("odd") {
                        row.remove_css_class("odd");
                    } else {
                        row.add_css_class("odd");
                    }
                }
            });
        }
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
        let (_, icon) = listing::kind(l.name(row.index()), l.row(row.index()).is_dir);
        img.set_icon_name(Some(icon));
        img.set_css_classes(&["kind", icon]);
        // set_text, never set_markup: file names are untrusted.
        label.set_text(&String::from_utf8_lossy(l.name(row.index())));
        drop(l);
        mark_row(b.upcast_ref(), &m, it.position());
    });
    let c = gtk::ColumnViewColumn::new(Some("Name"), Some(f));
    c.set_expand(true);
    c
}

/// The folders that have a sort order of their own; all others sort by name.
/// Read from memory, so opening a folder never waits for the database.
pub struct Orders {
    map: RefCell<HashMap<PathBuf, Order>>,
    save: mpsc::Sender<(PathBuf, Order)>,
}

impl Orders {
    pub fn new(db: ops::Folders) -> Rc<Orders> {
        let map = db
            .sorts()
            .unwrap_or_else(|e| {
                eprintln!("cannot read the saved sort orders: {e}");
                vec![]
            })
            .into_iter()
            .filter_map(|(p, s)| Some((p, Order::parse(&s)?)))
            .collect();
        // One thread, so quick clicks are saved in the order they were made.
        let (save, rx) = mpsc::channel::<(PathBuf, Order)>();
        std::thread::spawn(move || {
            for (dir, order) in rx {
                let sort = (order != Order::default()).then(|| order.as_str());
                if let Err(e) = db.set_sort(&dir, sort) {
                    eprintln!("cannot save the sort order: {e}");
                }
            }
        });
        Rc::new(Orders {
            map: RefCell::new(map),
            save,
        })
    }

    fn get(&self, dir: &Path) -> Order {
        self.map.borrow().get(dir).copied().unwrap_or_default()
    }

    fn set(&self, dir: PathBuf, order: Order) {
        if order == Order::default() {
            self.map.borrow_mut().remove(&dir);
        } else {
            self.map.borrow_mut().insert(dir.clone(), order);
        }
        let _ = self.save.send((dir, order));
    }
}

struct State {
    path: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    hidden: bool,
    /// Folders among the files.
    mixed: bool,
    query: String,
    order: Order,
    cancel: Arc<AtomicBool>,
    generation: u64,
    shown_addr: String,
}

pub struct Inner {
    pub root: gtk::Box,
    /// Back, forward, up and the address. The window puts it in its header.
    pub bar: gtk::Box,
    /// The name on this view's tab.
    pub tab: gtk::Label,
    /// Clickable parts of the path, or the entry to type one.
    place: gtk::Stack,
    crumbs: gtk::Box,
    pub star: gtk::Button,
    /// Counts, selected size and free space.
    foot: gtk::Label,
    /// Shown when changes made elsewhere will not appear by themselves.
    not_live: gtk::Label,
    free: Cell<Option<u64>>,
    /// The selection as it was when the button went down: GTK reduces it to one row at once,
    /// but dragging several files must take them all.
    pressed: RefCell<Option<(u32, gtk::Bitset)>>,
    dropping: glib::WeakRef<gtk::Widget>,
    state_box: gtk::Box,
    state_title: gtk::Label,
    state_button: gtk::Button,
    trouble: RefCell<Option<Trouble>>,
    counting: Cell<bool>,
    /// This load has taken long enough to say so.
    slow: Cell<bool>,
    pub view: gtk::ColumnView,
    pub scroll: gtk::ScrolledWindow,
    pub model: FileModel,
    sel: gtk::MultiSelection,
    addr: gtk::Entry,
    search_bar: gtk::SearchBar,
    back_btn: gtk::Button,
    fwd_btn: gtk::Button,
    state: RefCell<State>,
    orders: Rc<Orders>,
    /// The header arrow is being set by us, not clicked.
    setting_arrow: Cell<bool>,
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

/// "notes.md, Text, 2 kB, changed yesterday 14:05, 2 of 214": a row for a screen reader.
fn row_words(l: &listing::Listing, i: usize) -> String {
    let (row, name) = (l.row(i), String::from_utf8_lossy(l.name(i)));
    let mut s = format!("{name}, {}", listing::kind(l.name(i), row.is_dir).0);
    if !row.is_dir {
        s += &format!(", {}", glib::format_size(row.size));
    }
    let at = glib::DateTime::from_unix_local(row.mtime);
    if let (Ok(at), Ok(now)) = (at, glib::DateTime::now_local()) {
        let same = |d: Result<glib::DateTime, _>| d.is_ok_and(|d| d.ymd() == at.ymd());
        let day = if same(Ok(now.clone())) {
            "today %H:%M"
        } else if same(now.add_days(-1)) {
            "yesterday %H:%M"
        } else {
            "%e %B %Y"
        };
        s += &format!(", changed {}", at.format(day).unwrap_or_default().trim());
    }
    s + &format!(", {} of {}", i + 1, l.len())
}

/// Tells the row around a name cell which file it stands for. The position is kept as the
/// name of the cell: a row widget does not know its own.
fn mark_row(cell: &gtk::Widget, model: &FileModel, i: u32) {
    cell.set_widget_name(&i.to_string());
    let l = model.list();
    if let Some(row) = cell
        .parent()
        .and_then(|c| c.parent())
        .filter(|_| (i as usize) < l.len())
    {
        look::spoken(&row, &row_words(&l, i as usize));
    }
}

/// The name cell of a row, and the position `mark_row` left there.
fn cell_of(row: &gtk::Widget) -> Option<(gtk::Widget, u32)> {
    let cell = row.first_child()?.first_child()?;
    let i = cell.widget_name().parse().ok()?;
    Some((cell, i))
}

impl Pane {
    pub fn new(start: &Path, orders: Rc<Orders>) -> Pane {
        let model = FileModel::new();
        let sel = gtk::MultiSelection::new(Some(model.clone()));
        let view = gtk::ColumnView::new(Some(sel.clone()));
        view.append_column(&name_column(&model));
        view.append_column(&text_column("Size", 100, &model, |l, i| {
            if l.row(i).is_dir {
                "—".into()
            } else {
                glib::format_size(l.row(i).size).into()
            }
        }));
        view.append_column(&text_column("Type", 120, &model, |l, i| {
            listing::kind(l.name(i), l.row(i).is_dir).0.into()
        }));
        view.append_column(&text_column("Modified", 160, &model, |l, i| {
            glib::DateTime::from_unix_local(l.row(i).mtime)
                .and_then(|d| d.format("%Y-%m-%d %H:%M"))
                .map(Into::into)
                .unwrap_or_default()
        }));
        // GTK sorts nothing here: the listing does. The sorters only make the
        // headers clickable and tell which column was clicked.
        let clicked = Rc::new(Cell::new(SortBy::Name));
        let columns = view.columns();
        view.add_css_class("files");
        for (i, by) in COLUMNS.into_iter().enumerate() {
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

        let back_btn = look::button("fm-arrow-left-symbolic", "Back", "");
        let fwd_btn = look::button("fm-arrow-right-symbolic", "Forward", "");
        let up_btn = look::button("fm-arrow-up-symbolic", "Parent folder", "");
        let star = look::button("fm-star-symbolic", "Bookmark this folder", "win.bookmark");
        star.add_css_class("star");
        let addr = gtk::Entry::builder().hexpand(true).build();
        look::name(&addr, "Address");
        let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let crumb_scroll = gtk::ScrolledWindow::builder()
            .child(&crumbs)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .build();
        crumb_scroll.set_tooltip_text(Some("Click the empty part to type an address"));
        // Names matter most: a narrow view gives up the type first, then the date.
        let columns = view.columns();
        let (a, w) = (scroll.hadjustment(), view.downgrade());
        let fit = move || {
            let (a, w, columns) = (a.clone(), w.clone(), columns.clone());
            // Later, because this runs in the middle of laying out.
            glib::idle_add_local_once(move || {
                let Some(w) = w.upgrade() else { return };
                // Larger text needs wider columns.
                let scale = look::text_scale(&w);
                for (i, least, wide) in [(1, 300.0, 100.0), (2, 600.0, 120.0), (3, 440.0, 160.0)] {
                    let c = columns.item(i).and_downcast::<gtk::ColumnViewColumn>();
                    if let Some(c) = c {
                        let show = a.page_size() >= least * scale;
                        c.set_visible(show);
                        // GTK 4.6 keeps the width of a hidden column reserved.
                        c.set_fixed_width(if show { (wide * scale) as i32 } else { 0 });
                    }
                }
            });
        };
        let f = fit.clone();
        scroll.hadjustment().connect_page_size_notify(move |_| f());
        if let Some(s) = gtk::Settings::default() {
            let f = fit.clone();
            s.connect_gtk_xft_dpi_notify(move |_| f());
            s.connect_gtk_font_name_notify(move |_| fit());
        }
        // A long path shows its end, which is where you are.
        crumb_scroll
            .hadjustment()
            .connect_changed(|a| a.set_value(a.upper()));
        let place = gtk::Stack::new();
        let path_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        path_box.add_css_class("crumbs");
        path_box.append(&crumb_scroll);
        path_box.append(&star);
        place.add_named(&path_box, Some("crumbs"));
        place.add_named(&addr, Some("entry"));
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.set_hexpand(true);
        for w in [
            back_btn.upcast_ref::<gtk::Widget>(),
            fwd_btn.upcast_ref(),
            up_btn.upcast_ref(),
            place.upcast_ref(),
        ] {
            bar.append(w);
        }
        let search = gtk::SearchEntry::new();
        look::name(&search, "Filter this folder");
        let search_bar = gtk::SearchBar::new();
        search_bar.set_child(Some(&search));
        search_bar.connect_entry(&search);
        search_bar.set_key_capture_widget(Some(&view));

        let state_title = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["state-title"])
            .build();
        let state_button = gtk::Button::builder().halign(gtk::Align::Center).build();
        let state_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        state_box.append(&state_title);
        state_box.append(&state_button);
        let over = gtk::Overlay::new();
        over.set_child(Some(&scroll));
        over.add_overlay(&state_box);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("pane");
        root.append(&toolbar());
        root.append(&search_bar);
        root.append(&over);
        let foot = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        let not_live = gtk::Label::builder()
            .label("Not updating by itself, F5 refreshes")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .visible(false)
            .build();
        let foot_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        foot_box.add_css_class("foot");
        foot_box.append(&foot);
        foot_box.append(&not_live);
        root.append(&foot_box);

        let pane = Pane(Rc::new(Inner {
            root,
            bar,
            tab: gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .width_chars(8)
                .max_width_chars(20)
                .build(),
            place,
            crumbs,
            star,
            foot,
            not_live,
            free: Cell::new(None),
            pressed: RefCell::default(),
            dropping: glib::WeakRef::new(),
            state_box,
            state_title,
            state_button: state_button.clone(),
            trouble: RefCell::default(),
            counting: Cell::new(false),
            slow: Cell::new(false),
            view: view.clone(),
            scroll,
            model,
            sel,
            addr: addr.clone(),
            search_bar,
            back_btn: back_btn.clone(),
            fwd_btn: fwd_btn.clone(),
            orders,
            setting_arrow: Cell::new(false),
            state: RefCell::new(State {
                path: start.to_owned(),
                back: vec![],
                forward: vec![],
                hidden: false,
                mixed: false,
                query: String::new(),
                order: Order::default(),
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
                if p.0.setting_arrow.get() {
                    return;
                }
                // The main column's probe is asked first, and GTK turns its
                // answer around when the arrow points down.
                let (a, b) = (RowObject::new(), RowObject::new());
                let answer = s.compare(&a, &b);
                if answer != gtk::Ordering::Equal {
                    p.set_order(Order {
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
        state_button.connect_clicked(move |_| p.state_action());
        let p = pane.clone();
        pane.0
            .model
            .connect_items_changed(move |_, _, _, _| p.count_soon());
        let p = pane.clone();
        pane.0
            .sel
            .connect_selection_changed(move |_, _, _| p.count_soon());
        let click = gtk::GestureClick::new();
        let p = pane.clone();
        click.connect_released(move |_, _, _, _| p.focus_address());
        crumb_scroll.add_controller(click);
        // Escape or going elsewhere brings the clickable path back.
        let keys = gtk::EventControllerKey::new();
        let p = pane.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gtk::gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            p.focus_list();
            glib::Propagation::Stop
        });
        addr.add_controller(keys);
        let left = gtk::EventControllerFocus::new();
        let p = pane.clone();
        left.connect_leave(move |_| {
            let shown = p.0.state.borrow().shown_addr.clone();
            p.0.addr.set_text(&shown);
            p.0.place.set_visible_child_name("crumbs");
        });
        addr.add_controller(left);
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
                // Untouched; the shown text may be a lossy form of the real path.
                return p.focus_list();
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
    pub fn focus_list(&self) {
        // The rows live in an inner list (the last child); focus on the outer view
        // would leave Ctrl+A and the arrow keys dead.
        let rows = self.0.view.last_child();
        if self.0.model.n_items() == 0 || !rows.is_some_and(|r| r.grab_focus()) {
            self.0.scroll.grab_focus();
        }
    }
    /// The name of the list for screen readers. The focus is on the inner list.
    pub fn speak_as(&self, name: &str) {
        look::spoken(&self.0.view, name);
        if let Some(rows) = self.0.view.last_child() {
            look::spoken(&rows, name);
        }
    }
    pub fn focus_address(&self) {
        self.0.place.set_visible_child_name("entry");
        self.0.addr.grab_focus();
        self.0.addr.select_region(0, -1);
    }
    pub fn focus_filter(&self) {
        self.0.search_bar.set_search_mode(true);
        if let Some(e) = self.0.search_bar.child() {
            e.grab_focus();
        }
    }

    /// Calls `on_count` and picks the empty-folder message, once however many rows changed.
    fn count_soon(&self) {
        if self.0.counting.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::idle_add_local_once(move || {
            let Some(p) = weak.upgrade().map(Pane) else {
                return;
            };
            p.0.counting.set(false);
            p.show_state();
            p.0.foot.set_text(&p.summary().replace('\n', " "));
            // "2 of 214" is out of date in rows that stayed where they were.
            let mut row = p.0.view.last_child().and_then(|r| r.first_child());
            while let Some(r) = row {
                if let Some((cell, i)) = cell_of(&r) {
                    mark_row(&cell, &p.0.model, i);
                }
                row = r.next_sibling();
            }
        });
    }

    /// Frees what a closed view holds: its running load, its watch and its rows. The widgets'
    /// handlers refer to each other, so the rest (small) stays until the window closes.
    pub fn close(&self) {
        {
            let mut st = self.0.state.borrow_mut();
            st.cancel.store(true, Ordering::Relaxed);
            st.generation += 1;
        }
        *self.0.watch.borrow_mut() = None;
        self.0.model.replace(listing::Listing::default());
    }

    /// "214 items, Free space: 33 GB", or what is selected.
    fn summary(&self) -> String {
        let l = self.0.model.list();
        let n = l.len();
        let sel = self.0.sel.selection();
        let mut out = match (n, self.0.state.borrow().query.is_empty()) {
            (1, true) => "1 item".to_owned(),
            (_, true) => format!("{n} items"),
            (_, false) => format!("{n} of {} items", l.total()),
        };
        if let Some((it, first)) = gtk::BitsetIter::init_first(&sel) {
            let (mut bytes, mut files) = (0, 0);
            for i in std::iter::once(first).chain(it) {
                let row = l.row(i as usize);
                if !row.is_dir {
                    bytes += row.size;
                    files += 1;
                }
            }
            out = match sel.size() {
                1 => format!(
                    "“{}” selected",
                    String::from_utf8_lossy(l.name(first as usize))
                ),
                k => format!("{k} of {n} items selected"),
            };
            if files > 0 {
                out += &format!(" ({})", glib::format_size(bytes));
            }
        } else if self.0.busy.get() && self.0.slow.get() {
            out = format!("Loading… {out}");
        }
        if let Some(free) = self.0.free.get() {
            out += &format!(", Free space: {}", glib::format_size(free));
        }
        out
    }

    fn ask_free_space(&self) {
        let (weak, path) = (Rc::downgrade(&self.0), self.path());
        glib::spawn_future_local(async move {
            let free = crate::sidebar::free_space(&path).await;
            if let Some(p) = weak.upgrade().map(Pane).filter(|p| p.path() == path) {
                p.0.free.set(free);
                p.count_soon();
            }
        });
    }

    /// The row at a point of the list's frame, and its widget.
    fn row_at(&self, x: f64, y: f64) -> Option<(u32, gtk::Widget)> {
        let rows = self.0.view.last_child()?;
        let (_, y) = self.0.scroll.translate_coordinates(&rows, x, y)?;
        let mut child = rows.first_child();
        if y < 0.0 {
            return None; // the column titles
        }
        while let Some(c) = child {
            let (_, top) = c.translate_coordinates(&rows, 0.0, 0.0)?;
            // Not worked out from the height: a name with a line break makes a taller row.
            if c.is_mapped() && (top..top + f64::from(c.height())).contains(&y) {
                let (_, i) = cell_of(&c)?;
                return (i < self.0.model.n_items()).then_some((i, c));
            }
            child = c.next_sibling();
        }
        None
    }

    /// Remembers the selection before GTK's own click handling changes it.
    pub fn press(&self, x: f64, y: f64) {
        let was = self.row_at(x, y).map(|(i, _)| i);
        *self.0.pressed.borrow_mut() = was
            .filter(|i| self.0.sel.is_selected(*i))
            .map(|i| (i, self.0.sel.selection().copy()));
    }

    /// The files a drag starting here should carry. Nothing on blank space.
    pub fn drag_files(&self, x: f64, y: f64) -> Vec<PathBuf> {
        let Some((i, _)) = self.row_at(x, y) else {
            return vec![];
        };
        let before = self.0.pressed.take().filter(|(at, _)| *at == i);
        if let Some((_, all)) = before {
            let mask = gtk::Bitset::new_range(0, self.0.model.n_items());
            self.0.sel.set_selection(&all, &mask);
        } else if !self.0.sel.is_selected(i) {
            self.0.sel.select_item(i, true);
        }
        self.selected()
    }

    /// Where a drop at this point goes: the folder under it, or this folder. Marks that row.
    pub fn drop_place(&self, at: Option<(f64, f64)>) -> Option<PathBuf> {
        if let Some(old) = self.0.dropping.upgrade() {
            old.remove_css_class("drop-here");
            self.0.dropping.set(None);
        }
        let (x, y) = at?;
        let row = self.row_at(x, y);
        match row.filter(|(i, _)| self.0.model.list().row(*i as usize).is_dir) {
            Some((i, w)) => {
                w.add_css_class("drop-here");
                self.0.dropping.set(Some(&w));
                Some(self.path_at(i as usize))
            }
            None => Some(self.path()),
        }
    }

    /// Sorts by a column; the one in use is turned around.
    pub fn sort_by(&self, by: SortBy) {
        let old = self.0.state.borrow().order;
        self.set_order(Order {
            by,
            descending: old.by == by && !old.descending,
        });
        self.show_arrow(self.0.state.borrow().order);
    }

    /// Says why the list is empty and offers the way out.
    fn show_state(&self) {
        let empty = self.0.model.n_items() == 0 && !self.0.busy.get();
        self.0.state_box.set_visible(empty);
        if !empty {
            return;
        }
        let st = self.0.state.borrow();
        let trouble = self.0.trouble.borrow();
        let (title, button) = match &*trouble {
            Some(Trouble::Denied) => (
                "You don't have permission to open this folder".into(),
                "Go to the parent folder",
            ),
            Some(Trouble::Gone) => (
                "This folder was moved or deleted".into(),
                "Go to nearest folder",
            ),
            Some(Trouble::Other(e)) => (format!("This folder could not be read: {e}"), "Try again"),
            None if !st.query.is_empty() => {
                (format!("No names match “{}”", st.query), "Clear filter")
            }
            None if self.0.model.list().total() > 0 => (
                "Everything in this folder is hidden".into(),
                "Show hidden files",
            ),
            None => ("This folder is empty".into(), "New folder"),
        };
        self.0.state_title.set_text(&title);
        self.0.state_button.set_label(button);
    }

    fn state_action(&self) {
        let trouble = self.0.trouble.borrow().clone();
        match trouble {
            Some(Trouble::Denied) => self.up(),
            Some(Trouble::Gone) => {
                let (p, at) = (self.clone(), self.path());
                glib::spawn_future_local(async move {
                    let near = gio::spawn_blocking(move || {
                        at.ancestors().find(|a| a.is_dir()).map(Path::to_owned)
                    });
                    if let Ok(Some(near)) = near.await {
                        p.navigate(near);
                    }
                });
            }
            Some(Trouble::Other(_)) => self.reload(),
            None if !self.0.state.borrow().query.is_empty() => {
                self.0.search_bar.set_search_mode(false);
                self.focus_list();
            }
            None if self.0.model.list().total() > 0 => self.toggle_hidden(),
            None => {
                let _ = self.0.root.activate_action("win.new-folder", None);
            }
        }
    }

    /// The path as buttons. Inside the home folder it starts at "Home".
    fn show_crumbs(&self, path: &Path) {
        while let Some(c) = self.0.crumbs.first_child() {
            self.0.crumbs.remove(&c);
        }
        let home = glib::home_dir();
        let mut parts: Vec<PathBuf> = path.ancestors().map(Path::to_owned).collect();
        parts.reverse();
        if path.starts_with(&home) {
            parts.retain(|p| p.starts_with(&home));
        }
        for (i, to) in parts.iter().enumerate() {
            let name = match to.file_name() {
                _ if *to == home => "Home".into(),
                None => "File System".into(),
                Some(n) => n.to_string_lossy(),
            };
            if i > 0 {
                let sep = look::icon("fm-chevron-right-symbolic");
                sep.add_css_class("sep");
                sep.set_pixel_size(14);
                self.0.crumbs.append(&sep);
            }
            let text = gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .max_width_chars(28)
                .build();
            text.set_text(&name);
            let inside = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let icon = match () {
                _ if *to == home => Some("fm-house-symbolic"),
                _ if to.parent().is_none() => Some("fm-hard-drive-symbolic"),
                _ if i + 1 == parts.len() => Some("fm-folder-symbolic"),
                _ => None,
            };
            if let Some(icon) = icon {
                inside.append(&look::icon(icon));
            }
            inside.append(&text);
            let b = gtk::Button::builder().child(&inside).build();
            look::spoken(&b, &format!("Go to {name}"));
            b.add_css_class("flat");
            if i + 1 == parts.len() {
                b.add_css_class("here");
            }
            let (p, to) = (Rc::downgrade(&self.0), to.clone());
            b.connect_clicked(move |_| {
                if let Some(p) = p.upgrade() {
                    Pane(p).navigate(to.clone());
                }
            });
            self.0.crumbs.append(&b);
        }
    }

    /// Selects the row under the pointer unless it is selected already, as a right click should.
    /// On blank space the selection is cleared.
    pub fn select_at(&self, x: f64, y: f64) {
        match self.row_at(x, y) {
            None => {
                self.0.sel.unselect_all();
            }
            Some((i, _)) if !self.0.sel.is_selected(i) => {
                self.0.sel.select_item(i, true);
            }
            _ => {}
        }
    }

    /// Opens the selected folder here, or the selected files with their programs.
    pub fn open_selected(&self) {
        let sel = self.0.sel.selection();
        if sel.size() == 1 {
            self.0.view.emit_by_name::<()>("activate", &[&sel.nth(0)]);
        } else {
            self.message("Select exactly one item to open");
        }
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

    /// For this tab only; the settings say how tabs start.
    pub fn toggle_hidden(&self) {
        let on = !self.0.state.borrow().hidden;
        self.show_hidden(on);
    }
    pub fn show_hidden(&self, on: bool) {
        let q = {
            let mut st = self.0.state.borrow_mut();
            if std::mem::replace(&mut st.hidden, on) == on {
                return;
            }
            st.query.clone()
        };
        self.keep_selection(|m| m.set_view(on, &q));
    }
    /// Sorting a big folder again takes long, so it is read again instead, off the UI thread.
    pub fn folders_first(&self, first: bool) {
        let old = std::mem::replace(&mut self.0.state.borrow_mut().mixed, !first);
        if old == first && (self.0.busy.get() || self.0.model.list().total() > 0) {
            self.reload();
        }
    }
    /// Points the header arrow at the order in use.
    fn show_arrow(&self, order: Order) {
        let i = COLUMNS.iter().position(|b| *b == order.by).unwrap_or(0);
        let column = self.0.view.columns().item(i as u32);
        let dir = if order.descending {
            gtk::SortType::Descending
        } else {
            gtk::SortType::Ascending
        };
        self.0.setting_arrow.set(true);
        // First none: GTK would leave the previous column's arrow in place.
        self.0.view.sort_by_column(None, gtk::SortType::Ascending);
        self.0
            .view
            .sort_by_column(column.and_downcast::<gtk::ColumnViewColumn>().as_ref(), dir);
        self.0.setting_arrow.set(false);
    }

    fn set_order(&self, order: Order) {
        if std::mem::replace(&mut self.0.state.borrow_mut().order, order) == order {
            return;
        }
        self.0.orders.set(self.path(), order);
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
        let order = self.0.orders.get(to);
        let same = to == self.path();
        let new_order;
        let shown = {
            let mut st = self.0.state.borrow_mut();
            new_order = std::mem::replace(&mut st.order, order) != order;
            l.set_order(order);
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
        self.show_crumbs(to);
        self.0.trouble.take();
        self.0.live.set(false);
        *self.0.watch.borrow_mut() = None;
        if same {
            self.keep_selection(|m| m.replace(l));
        } else {
            self.keep_focus(|| self.0.model.replace(l));
        }
        if new_order {
            self.show_arrow(order);
        }
        if record && (has_focus_inside(&self.0.root) || has_focus_inside(&self.0.bar)) {
            self.focus_list(); // so Ctrl+V works right after going somewhere
        }
        self.update_buttons();
        if let Some(f) = &*self.0.on_change.borrow() {
            f(self);
        }
    }

    /// When the focused row goes, GTK later moves the focus to the tab or the frame, where
    /// Ctrl+A or Delete do nothing. Takes it to the list at once instead. If the row is still
    /// there nothing happens, because focusing the list could scroll it.
    fn keep_focus(&self, change: impl FnOnce()) {
        let had = has_focus_inside(&self.0.scroll);
        let focus = self.0.root.root().and_then(|r| r.focus());
        change();
        if had && focus.is_none_or(|f| f.root().is_none()) {
            self.focus_list();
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
        self.keep_focus(|| change(model));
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

    /// Swaps the first rows for the whole folder while the user may already be
    /// scrolling or selecting.
    /// Selection is kept by file name, and the row at the top of the view stays
    /// at the top, so rows arriving above it do not make the list jump.
    async fn complete(&self, mut all: listing::Listing) {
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
        {
            let st = self.0.state.borrow();
            all.set_order(st.order);
            all.set_view(st.hidden, &st.query);
        }
        self.keep_selection(|m| m.replace(all));
        if let Some((name, off, row_h)) = anchor {
            let pos = model.list().position_of(&name);
            if let Some(pos) = pos {
                next_frame(&self.0.view).await; // wait for the new height
                adj.set_value(pos as f64 * row_h + off);
            }
        }
    }

    /// Reads a folder off the UI thread: the first screen appears at once, then
    /// the whole folder takes its place. A newer navigation cancels this one.
    pub async fn load(&self, to: PathBuf, record: bool) {
        let t0 = Instant::now();
        let (cancel, generation, mixed) = {
            let mut st = self.0.state.borrow_mut();
            st.cancel.store(true, Ordering::Relaxed);
            st.cancel = Arc::new(AtomicBool::new(false));
            st.generation += 1;
            (st.cancel.clone(), st.generation, st.mixed)
        };
        self.0.busy.set(true);
        self.0.slow.set(false);
        self.0.first_rows.set(None);
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            if let Some(p) = weak.upgrade().map(Pane) {
                if p.0.busy.get() && p.0.state.borrow().generation == generation {
                    p.0.slow.set(true);
                    p.count_soon();
                }
            }
        });
        let (tx, rx) = futures_channel::mpsc::unbounded::<Vec<listing::Delta>>();
        let (btx, mut brx) = futures_channel::mpsc::unbounded::<listing::Listing>();
        let p = to.clone();
        let worker = gio::spawn_blocking(move || {
            let mut watch = None;
            // Applying a change that the second read already saw is harmless.
            let start = || watch = Some(listing::watch(&p, move |b| tx.unbounded_send(b).is_ok()));
            let r = listing::read_streaming(&p, &cancel, start, |mut b| {
                if mixed {
                    b.mix_folders();
                }
                btx.unbounded_send(b).is_ok()
            });
            (r, watch)
        });
        let mut installed = false;
        // A refresh swaps the rows once, when all are read. Going through a short first screen
        // would lose the selection and the place in the list.
        let refresh = !record && to == self.path() && !self.0.model.list().is_empty();
        let mut fresh = None;
        while let Some(batch) = brx.next().await {
            if self.0.state.borrow().generation != generation {
                return; // superseded; dropping brx also stops the reader
            }
            if refresh {
                fresh = Some(batch);
            } else if installed {
                // Test hook: widen the window between batches so a script can interact.
                if let Some(ms) = std::env::var("FM_TEST_BATCH_DELAY_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                {
                    glib::timeout_future(std::time::Duration::from_millis(ms)).await;
                }
                self.complete(batch).await;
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
        let (r, watch) = match r {
            Ok((r, w)) => (Ok(r), w),
            Err(e) => (Err(e), None),
        };
        if self.0.state.borrow().generation != generation {
            return;
        }
        self.0.busy.set(false);
        self.count_soon();
        // Not after an error: part of a folder must not replace all of it.
        if let Some(all) = fresh.filter(|_| matches!(r, Ok(Ok(true)))) {
            installed = true;
            self.install(all, &to, record);
        }
        match r {
            Ok(Ok(true)) => {
                if !installed {
                    self.install(listing::Listing::default(), &to, record);
                }
                let watch = match watch {
                    Some(Ok(w)) => Some(w),
                    _ => None,
                };
                let live = watch.is_some();
                self.0.not_live.set_visible(!live);
                self.ask_free_space();
                self.0.live.set(live);
                *self.0.watch.borrow_mut() = watch;
                if live {
                    self.follow(rx, generation);
                }
            }
            Ok(Ok(false)) => {}
            Ok(Err(e)) => {
                self.0.live.set(false);
                let why = match e.kind() {
                    std::io::ErrorKind::PermissionDenied => Trouble::Denied,
                    std::io::ErrorKind::NotFound => Trouble::Gone,
                    _ => Trouble::Other(e.to_string()),
                };
                if !installed && to == self.path() {
                    // This view has nothing else to show.
                    self.install(listing::Listing::default(), &to, false);
                    *self.0.trouble.borrow_mut() = Some(why);
                } else if !installed {
                    let shown = self.0.state.borrow().shown_addr.clone();
                    self.0.addr.set_text(&shown);
                    let at = to.display();
                    self.message(&match why {
                        Trouble::Denied => format!("You don't have permission to open {at}"),
                        Trouble::Gone => format!("{at} does not exist"),
                        Trouble::Other(e) => format!("Couldn't open {at}: {e}"),
                    });
                } else {
                    self.message(&format!("Stopped reading {}: {e}; press F5", to.display()));
                }
            }
            Err(_) => self.message("Reading the folder failed unexpectedly"),
        }
    }
}

/// The buttons above a list. They act on the pane they are in, because pressing one makes it
/// the active pane.
fn toolbar() -> gtk::Box {
    let menu = |items: &[(&str, &str)]| {
        let m = gio::Menu::new();
        for (what, action) in items {
            m.append(Some(what), Some(action));
        }
        m
    };
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    b.add_css_class("tools");
    let gap = |width: i32| gtk::Box::builder().width_request(width).build();
    let new = [("New folder", "win.new-folder"), ("New tab", "win.new-tab")];
    b.append(&look::menu_button("fm-plus-symbolic", "New", &menu(&new)));
    b.append(&look::button(
        "fm-clipboard-paste-symbolic",
        "Paste",
        "win.paste",
    ));
    b.append(&gap(10));
    for (icon, tip, action) in [
        ("fm-scissors-symbolic", "Cut", "win.cut"),
        ("fm-copy-symbolic", "Copy", "win.copy"),
        ("fm-pencil-symbolic", "Rename", "win.rename"),
        ("fm-trash-2-symbolic", "Move to trash", "win.trash"),
    ] {
        b.append(&look::button(icon, tip, action));
    }
    b.append(&gap(10));
    for (icon, tip, action) in [
        ("fm-eye-symbolic", "Show or hide hidden files", "win.hidden"),
        (
            "fm-file-output-symbolic",
            "Copy to the other pane",
            "win.send-copy",
        ),
        (
            "fm-file-input-symbolic",
            "Move to the other pane",
            "win.send-move",
        ),
    ] {
        b.append(&look::button(icon, tip, action));
    }
    let more = [
        ("Open in new tab", "win.open-tab"),
        ("Copy path", "win.copy-path"),
        ("Undo", "win.undo"),
        ("Refresh", "win.refresh"),
        ("Delete permanently", "win.delete"),
        ("Properties", "win.properties"),
    ];
    b.append(&look::menu_button(
        "fm-ellipsis-symbolic",
        "More",
        &menu(&more),
    ));
    b.append(&gtk::Box::builder().hexpand(true).build());
    let sort = [
        ("Name", "win.sort('name')"),
        ("Size", "win.sort('size')"),
        ("Type", "win.sort('type')"),
        ("Modified", "win.sort('date')"),
    ];
    b.append(&look::menu_button(
        "fm-arrow-up-down-symbolic",
        "Sort by",
        &menu(&sort),
    ));
    b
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
