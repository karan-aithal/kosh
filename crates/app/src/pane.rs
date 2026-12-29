//! One folder view: its address bar (shown in the window header while the view is active),
//! type-to-filter, history and the file list.
use crate::{
    address::Address,
    find::{split, Find},
    lines::Lines,
    look,
    model::{FileModel, Fill, RowObject, ONE_BY_ONE},
    preview::Aim,
    sides::{self, Side},
    thumbs,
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
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Instant,
};

mod build;
mod results;
mod rows;
use rows::*;
pub use rows::{name_cells, row_under};

type OnChange = RefCell<Option<Box<dyn Fn(&Pane)>>>;
type OnFolder = RefCell<Option<Box<dyn Fn(&Path)>>>;
type OnFiles = RefCell<Option<Box<dyn Fn(Vec<PathBuf>)>>>;
type OnMessage = RefCell<Option<Box<dyn Fn(&str)>>>;
type Text = fn(&listing::Listing, usize) -> String;

/// The columns, in display order.
const COLUMNS: [SortBy; 4] = [SortBy::Name, SortBy::Size, SortBy::Kind, SortBy::Modified];

/// Why the list is empty although the folder is not known to be.
#[derive(Clone)]
enum Trouble {
    Denied,
    Gone,
    /// Its server is not connected.
    Offline,
    Other(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    List,
    Grid,
    /// The folders above on the left, the selected one on the right.
    Columns,
}

/// The folders with a sort order or a view of their own.
/// Read from memory, so opening a folder never waits for the database.
pub struct Orders {
    map: RefCell<HashMap<PathBuf, Own>>,
    save: mpsc::Sender<(PathBuf, Own)>,
}

/// What was chosen for one folder. `None` follows the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Own {
    order: Order,
    view: Option<View>,
}

/// The views kept per folder. Columns show several folders, so they belong to the tab.
const VIEWS: [(View, &str); 2] = [(View::List, "list"), (View::Grid, "grid")];

impl Orders {
    pub fn new(db: ops::Folders) -> Rc<Orders> {
        let map = db
            .all()
            .unwrap_or_else(|e| {
                eprintln!("cannot read how folders are shown: {e}");
                vec![]
            })
            .into_iter()
            .map(|(p, sort, view)| {
                let order = Order::parse(&sort).unwrap_or_default();
                let view = VIEWS.iter().find(|v| v.1 == view).map(|v| v.0);
                (p, Own { order, view })
            })
            .collect();
        // One thread, so quick clicks are saved in the order they were made.
        let (save, rx) = mpsc::channel::<(PathBuf, Own)>();
        std::thread::spawn(move || {
            for (dir, own) in rx {
                let usual = own.order == Order::default();
                let sort = if usual { "" } else { own.order.as_str() };
                let view = VIEWS.iter().find(|v| Some(v.0) == own.view);
                if let Err(e) = db.set(&dir, sort, view.map_or("", |v| v.1)) {
                    eprintln!("cannot save how a folder is shown: {e}");
                }
            }
        });
        Rc::new(Orders {
            map: RefCell::new(map),
            save,
        })
    }

    fn get(&self, dir: &Path) -> Own {
        self.map.borrow().get(dir).copied().unwrap_or_default()
    }

    fn set(&self, dir: PathBuf, change: impl FnOnce(&mut Own)) {
        let mut own = self.get(&dir);
        change(&mut own);
        if own == Own::default() {
            self.map.borrow_mut().remove(&dir);
        } else {
            self.map.borrow_mut().insert(dir.clone(), own);
        }
        let _ = self.save.send((dir, own));
    }
}

/// A folder that was open and how it was left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub dir: PathBuf,
    /// The row to go to there. An empty name means the first.
    pub item: Option<Vec<u8>>,
    /// Select it too.
    pub select: bool,
    pub scroll: Option<f64>,
    /// What was being searched for there.
    pub search: Option<search::Query>,
}

/// What a load means for back and forward.
#[derive(Clone, Copy, PartialEq)]
pub enum Go {
    /// Reads the open folder again.
    Here,
    New,
    /// To this one of the places visited.
    To(usize),
}

struct State {
    path: PathBuf,
    visited: Vec<Place>,
    /// Which of them is open.
    at: usize,
    /// Which of them is being read.
    going: Option<usize>,
    hidden: bool,
    /// Folders among the files.
    mixed: bool,
    query: String,
    /// The search box is open. While it is empty the folder is shown as usual.
    search: Option<search::Query>,
    /// What the rows are the result of.
    results: Option<search::Query>,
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
    /// Shown when the server of these rows is not connected.
    old_bar: gtk::Box,
    old: gtk::Label,
    /// When the rows were last read as a whole.
    read_at: RefCell<Option<glib::DateTime>>,
    free: Cell<Option<u64>>,
    /// The selection as it was when the button went down: GTK reduces it to one row at once,
    /// but dragging several files must take them all.
    pressed: RefCell<Option<(u32, gtk::Bitset)>>,
    pressed_at: Cell<Option<Instant>>,
    /// Ctrl was held at that moment.
    adding: Cell<bool>,
    dropping: glib::WeakRef<gtk::Widget>,
    state_box: gtk::Box,
    state_title: gtk::Label,
    state_button: gtk::Button,
    trouble: RefCell<Option<Trouble>>,
    counting: Cell<bool>,
    /// This load has taken long enough to say so.
    slow: Cell<bool>,
    /// The list. Without its other columns also the open folder of the columns view.
    view: gtk::ColumnView,
    grid: gtk::GridView,
    /// Which of the three is shown.
    shown_as: Cell<View>,
    usual_view: Cell<View>,
    pictures: Pictures,
    /// When to look for pictures: a moment after the last scrolling.
    pictures_due: Cell<Option<Instant>>,
    pictures_stop: RefCell<Arc<AtomicBool>>,
    /// As wide as the view, however many columns are in it.
    frame: gtk::ScrolledWindow,
    above: gtk::Box,
    below: gtk::Box,
    sides: RefCell<Vec<Rc<Side>>>,
    /// What to select, and how far to scroll, in a folder on the way to it.
    arrival: RefCell<Option<Place>>,
    pub scroll: gtk::ScrolledWindow,
    pub model: FileModel,
    sel: gtk::MultiSelection,
    addr: gtk::Entry,
    typing: std::cell::OnceCell<Rc<Address>>,
    find: std::cell::OnceCell<Rc<Find>>,
    /// What a search finds is to be a tree. Read by its thread.
    as_tree: Arc<AtomicBool>,
    lines: std::cell::OnceCell<Rc<Lines>>,
    search_bar: gtk::SearchBar,
    back_btn: gtk::Button,
    fwd_btn: gtk::Button,
    state: RefCell<State>,
    orders: Rc<Orders>,
    /// The header arrow is being set by us, not clicked.
    setting_arrow: Cell<bool>,
    pub on_change: OnChange,
    pub on_message: OnMessage,
    /// Other rows are selected, or have changed.
    pub on_select: OnChange,
    /// A folder was asked for whose server is not connected.
    pub on_offline: OnFolder,
    /// Items of a server are to be opened.
    pub on_far: OnFiles,
    busy: Cell<bool>,
    /// Time from the start of a load to the first rows being installed / painted.
    pub first_rows: Cell<Option<std::time::Duration>>,
    pub first_painted: Cell<Option<std::time::Duration>>,
    watch: RefCell<Option<listing::Watch>>,
    live: Cell<bool>,
}

#[derive(Clone)]
pub struct Pane(pub Rc<Inner>);

impl Pane {
    pub fn shows_hidden(&self) -> bool {
        self.0.state.borrow().hidden
    }
    pub fn path(&self) -> PathBuf {
        self.0.state.borrow().path.clone()
    }
    /// The widget whose children are the rows, or the tiles.
    fn rows(&self) -> Option<gtk::Widget> {
        match self.0.shown_as.get() {
            View::Grid => Some(self.0.grid.clone().upcast()),
            _ => self.0.view.last_child(),
        }
    }
    /// An empty list cannot take focus, so its frame does; file keys work in both.
    pub fn focus_list(&self) {
        // The rows live in an inner list (the last child); focus on the outer view
        // would leave Ctrl+A and the arrow keys dead.
        if self.0.model.n_items() == 0 || !self.rows().is_some_and(|r| r.grab_focus()) {
            self.0.scroll.grab_focus();
        }
    }
    /// The name of the list for screen readers. The focus is on the inner list.
    pub fn speak_as(&self, name: &str) {
        look::spoken(&self.0.view, name);
        look::spoken(&self.0.grid, name);
        if let Some(rows) = self.0.view.last_child() {
            look::spoken(&rows, name);
        }
    }
    pub fn focus_address(&self) {
        self.0.place.set_visible_child_name("entry");
        self.0.addr.grab_focus();
        self.0.addr.select_region(0, -1);
    }
    /// The path, or the search box while there is a search.
    fn show_place(&self) {
        let open = self.0.state.borrow().search.is_some();
        let name = if open { "find" } else { "crumbs" };
        self.0.place.set_visible_child_name(name);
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
            let mut row = p.rows().and_then(|r| r.first_child());
            while let Some(r) = row {
                if let Some((cell, i)) = cell_of(&r) {
                    mark_row(&cell, &p.0.model, i);
                }
                row = r.next_sibling();
            }
            p.show_sides();
            p.show_lines();
            if let Some(f) = &*p.0.on_select.borrow() {
                f(&p);
            }
            p.pictures_soon();
        });
    }

    /// Names matter most: a narrow view gives up the type first, then the date.
    fn fit(&self) {
        let (width, view) = (self.0.scroll.hadjustment().page_size(), &self.0.view);
        // Larger text needs wider columns.
        let scale = look::text_scale(view);
        let alone = self.0.shown_as.get() == View::Columns;
        for (i, least, wide) in [(1, 300.0, 100.0), (2, 600.0, 120.0), (3, 440.0, 160.0)] {
            let c = view.columns().item(i);
            if let Some(c) = c.and_downcast::<gtk::ColumnViewColumn>() {
                let show = !alone && width >= least * scale;
                c.set_visible(show);
                // GTK 4.6 keeps the width of a hidden column reserved.
                c.set_fixed_width(if show { (wide * scale) as i32 } else { 0 });
            }
        }
        // As many tiles as fit. GTK builds 30 lines of the most it is allowed, seen or not.
        let tile = (f64::from(TILE) * scale).max(f64::from(TILE)) + 32.0;
        self.0
            .grid
            .set_max_columns((width / tile).clamp(1.0, 40.0) as u32);
        self.show_sides();
    }

    /// The only selected item, if it is a folder.
    fn selected_folder(&self) -> Option<PathBuf> {
        let sel = self.0.sel.selection();
        let i = (sel.size() == 1).then(|| sel.nth(0) as usize)?;
        let dir = self.0.model.list().row(i).is_dir;
        dir.then(|| self.path_at(i))
    }

    /// If exactly two folders are selected and nothing else.
    pub fn two_folders(&self) -> Option<[PathBuf; 2]> {
        let sel = self.0.sel.selection();
        let list = self.0.model.list();
        let folder = |k: u32| {
            let i = sel.nth(k) as usize;
            list.row(i).is_dir.then(|| self.path_at(i))
        };
        (sel.size() == 2).then(|| Some([folder(0)?, folder(1)?]))?
    }

    /// The view chosen by the user: kept for this folder, or for this tab if it is columns.
    pub fn choose_view(&self, v: View) {
        let usual = self.0.usual_view.get();
        if v != View::Columns || usual == v {
            let own = (v != usual).then_some(v);
            self.0.orders.set(self.path(), |o| o.view = own);
        }
        self.show_as(v);
        self.focus_list();
    }

    /// The view of folders without one of their own, from the settings.
    pub fn default_view(&self, v: View) {
        if self.0.usual_view.replace(v) != v {
            self.show_as(self.0.orders.get(&self.path()).view.unwrap_or(v));
        }
    }

    /// Columns stay when going to another folder: that is what they are for.
    fn view_for(&self, dir: &Path) -> View {
        match (self.0.shown_as.get(), self.0.usual_view.get()) {
            (View::Columns, usual) if usual != View::Columns => View::Columns,
            (_, usual) => self.0.orders.get(dir).view.unwrap_or(usual),
        }
    }

    fn show_as(&self, v: View) {
        if self.0.shown_as.replace(v) == v {
            return;
        }
        let i = &self.0;
        let had = has_focus_inside(&i.scroll);
        // Only the one shown has the model, or rows would be built for both.
        if v == View::Grid {
            i.view.set_model(None::<&gtk::MultiSelection>);
            i.scroll.set_child(Some(&i.grid));
            i.grid.set_model(Some(&i.sel));
            i.search_bar.set_key_capture_widget(Some(&i.grid));
        } else {
            i.grid.set_model(None::<&gtk::MultiSelection>);
            i.scroll.set_child(Some(&i.view));
            i.view.set_model(Some(&i.sel));
            i.search_bar.set_key_capture_widget(Some(&i.view));
            if let Some(titles) = i.view.first_child() {
                titles.set_visible(v == View::List);
            }
        }
        self.arrange();
        self.fit();
        if had {
            self.focus_list();
        }
        let sel = i.sel.selection();
        if !sel.is_empty() {
            self.reveal(Some(sel.nth(0)), None);
        }
        self.count_soon();
    }

    /// Scrolls to a row and makes it the one the arrow keys start from. `scroll` counts more
    /// than having the row in sight.
    fn reveal(&self, at: Option<u32>, scroll: Option<f64>) {
        let p = self.clone();
        glib::spawn_future_local(async move {
            next_frame(&p.0.scroll).await; // new rows have no height yet
            let at = at.filter(|i| *i < p.0.model.n_items());
            if let Some((rows, at)) = p.rows().zip(at) {
                let _ = rows.activate_action("list.scroll-to-item", Some(&at.to_variant()));
                next_frame(&p.0.scroll).await;
                let mut row = rows.first_child();
                while let Some(r) = row {
                    if cell_of(&r).is_some_and(|c| c.1 == at) {
                        if has_focus_inside(&p.0.scroll) {
                            r.grab_focus();
                        }
                        break;
                    }
                    row = r.next_sibling();
                }
            }
            if let Some(y) = scroll {
                p.0.scroll.vadjustment().set_value(y);
            }
        });
    }

    /// As `place`, or where this tab was about to go: one that was never in front since the
    /// start has not scrolled yet.
    pub fn place_to_keep(&self) -> Place {
        if self.has_results() {
            // The next start opens the folder, where the hits are not rows.
            return Place {
                dir: self.path(),
                ..Place::default()
            };
        }
        let coming = self.0.arrival.borrow().clone();
        coming
            .filter(|c| c.dir == self.path() && c.item.as_ref().is_none_or(|i| !i.is_empty()))
            .unwrap_or_else(|| self.place())
    }

    /// Opens a folder of the last time as it was left, or else the nearest one above it. Then
    /// the answer says so.
    pub async fn restore(&self, place: Place) -> Option<String> {
        *self.0.arrival.borrow_mut() = Some(place.clone());
        let dir = place.dir.clone();
        // Not on the UI thread: a drive may be asleep or a server gone.
        let near =
            // Without its server nothing can be said about a folder there.
            gio::spawn_blocking(move || {
                let there = |a: &&Path| a.is_dir() || remote::split(a).is_some();
                dir.ancestors().find(there).map(Path::to_owned)
            });
        let near = near.await.ok().flatten().unwrap_or(place.dir.clone());
        if self.0.state.borrow().generation > 0 {
            return None; // went somewhere else meanwhile
        }
        let gone = (near != place.dir).then(|| {
            format!(
                "{} was not found, so {} is open",
                place.dir.display(),
                near.display()
            )
        });
        if gone.is_some() {
            let mut st = self.0.state.borrow_mut();
            st.path.clone_from(&near);
            st.visited[0].dir.clone_from(&near);
            self.0.arrival.take();
        }
        self.load(near, Go::New).await;
        gone
    }

    fn expect(&self, dir: &Path, name: Vec<u8>) {
        *self.0.arrival.borrow_mut() = Some(Place {
            dir: dir.to_owned(),
            item: Some(name),
            select: true,
            scroll: None,
            search: None,
        });
    }

    /// How the open folder looks now, to come back to it.
    fn place(&self) -> Place {
        let sel = self.0.sel.selection();
        let l = self.0.model.list();
        // Of several selected, the one with the focus.
        let focus = self.rows().and_then(|r| r.focus_child());
        let at = focus.and_then(|r| cell_of(&r)).map(|f| f.1);
        let at = match sel.is_empty() {
            true => at,
            false => at.filter(|i| sel.contains(*i)).or_else(|| Some(sel.nth(0))),
        };
        Place {
            dir: self.path(),
            item: at
                .filter(|i| (*i as usize) < l.len())
                .map(|i| l.name(i as usize).to_vec()),
            select: !sel.is_empty(),
            scroll: Some(self.0.scroll.vadjustment().value()),
            search: self.0.state.borrow().results.clone(),
        }
    }

    /// Goes to a folder and selects a name in it.
    fn go_to(&self, dir: &Path, name: Vec<u8>) {
        self.expect(dir, name);
        self.focus_list();
        self.navigate(dir.to_owned());
    }

    /// Takes a place that cannot be opened any more out of back and forward.
    fn forget(&self, go: Go) {
        if let Go::To(i) = go {
            let mut st = self.0.state.borrow_mut();
            st.visited.remove(i);
            if i < st.at {
                st.at -= 1;
            }
            st.going = None;
        }
        self.0.arrival.take();
        self.update_buttons();
    }

    /// Selects something just made or renamed here, if its folder is still the open one.
    pub fn show_new(&self, p: &Path) {
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
            return;
        };
        if dir == self.path() {
            self.0.sel.unselect_all();
            self.expect(dir, name.as_encoded_bytes().to_vec());
            self.reload();
        }
    }

    /// Selects the name this folder was opened for, once it is there.
    fn arrive(&self, all_read: bool) {
        let wanted = self.0.arrival.borrow().clone();
        let Some(wanted) = wanted.filter(|w| w.dir == self.path()) else {
            return;
        };
        let at = match &wanted.item {
            None => None,
            Some(name) if name.is_empty() => (all_read && self.0.model.n_items() > 0).then_some(0),
            Some(name) => self.0.model.list().position_of(name),
        };
        // The first rows are too few to scroll in, and a tab in the background has no height.
        if !self.0.scroll.is_mapped() || !all_read && (at.is_none() || wanted.scroll.is_some()) {
            return;
        }
        self.0.arrival.take();
        // A choice made while the folder was being read counts more.
        if !self.0.sel.selection().is_empty() || self.0.scroll.vadjustment().value() > 0.0 {
            return;
        }
        if let Some(at) = at.filter(|_| wanted.select) {
            self.0.sel.select_item(at as u32, true);
        }
        if at.is_some() || wanted.scroll.is_some_and(|y| y > 0.0) {
            self.reveal(at.map(|i| i as u32), wanted.scroll);
        }
    }

    /// Fills the space around the open folder in the columns view.
    fn show_sides(&self) {
        let i = &self.0;
        let width = i.frame.hadjustment().page_size() as i32;
        let on = i.shown_as.get() == View::Columns;
        let fits = if on { width / sides::WIDTH } else { 0 };
        i.above.set_visible(fits > 2);
        i.below.set_visible(fits > 1);
        let path = self.path();
        let mut wanted: Vec<(PathBuf, Option<Vec<u8>>)> = path
            .ancestors()
            .zip(path.ancestors().skip(1))
            .take_while(|(down, _)| remote::above(down).is_some())
            .take((fits - 2).clamp(0, 4) as usize)
            .map(|(down, dir)| {
                let name = down.file_name().map(|n| n.as_bytes().to_vec());
                (dir.to_owned(), name)
            })
            .collect();
        wanted.reverse();
        let above = wanted.len();
        wanted.extend(
            self.selected_folder()
                .filter(|_| fits > 1)
                .map(|d| (d, None)),
        );
        let old = i.sides.take();
        let (hidden, mixed) = {
            let st = i.state.borrow();
            (st.hidden, st.mixed)
        };
        let new: Vec<Rc<Side>> = wanted
            .into_iter()
            .map(|(dir, name)| {
                let order = i.orders.get(&dir).order;
                let shape = sides::Shape {
                    order,
                    hidden,
                    mixed,
                };
                let side = old.iter().find(|s| s.is(&dir, shape)).cloned();
                let side = side.unwrap_or_else(|| {
                    let weak = Rc::downgrade(i);
                    Side::new(&dir, shape, move |dir, name| {
                        if let Some(p) = weak.upgrade() {
                            Pane(p).go_to(dir, name);
                        }
                    })
                });
                side.mark(name);
                side
            })
            .collect();
        let place = |b: &gtk::Box, now: &[Rc<Side>]| {
            let mut child = b.first_child();
            let mut same = true;
            for s in now {
                same &= child.as_ref() == Some(s.root.upcast_ref());
                child = child.and_then(|c| c.next_sibling());
            }
            if same && child.is_none() {
                return;
            }
            while let Some(c) = b.first_child() {
                b.remove(&c);
            }
            for s in now {
                if s.root.parent().is_some() {
                    s.root.unparent();
                }
                b.append(&s.root);
            }
        };
        place(&i.above, &new[..above]);
        place(&i.below, &new[above..]);
        i.sides.replace(new);
    }

    /// Looks for pictures once nothing has scrolled or changed for a moment.
    fn pictures_soon(&self) {
        if self.0.shown_as.get() != View::Grid {
            return;
        }
        self.0.pictures_stop.borrow().store(true, Ordering::Relaxed);
        let due = Instant::now() + std::time::Duration::from_millis(100);
        if self.0.pictures_due.replace(Some(due)).is_some() {
            return; // already waiting
        }
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            loop {
                let Some(p) = weak.upgrade().map(Pane) else {
                    return;
                };
                let left = p.0.pictures_due.get().map(|d| d - Instant::now());
                match left.filter(|l| !l.is_zero()) {
                    Some(left) => {
                        drop(p);
                        glib::timeout_future(left).await;
                    }
                    None => {
                        p.0.pictures_due.set(None);
                        return p.find_pictures();
                    }
                }
            }
        });
    }

    /// Only for tiles that can be seen and have none yet.
    fn find_pictures(&self) {
        let stop = Arc::new(AtomicBool::new(false));
        *self.0.pictures_stop.borrow_mut() = stop.clone();
        let (grid, height) = (&self.0.grid, f64::from(self.0.scroll.height()));
        let mut files = Vec::new();
        let mut tiles = Vec::new();
        let mut tile = grid.first_child();
        while let Some(t) = tile {
            tile = t.next_sibling();
            let top = t.translate_coordinates(&self.0.scroll, 0.0, 0.0);
            let seen = |y: f64| y < height && y + f64::from(t.height()) > 0.0;
            if !t.is_mapped() || !top.is_some_and(|p| seen(p.1)) {
                continue;
            }
            let Some((cell, i)) = cell_of(&t).filter(|c| c.1 < self.0.model.n_items()) else {
                continue;
            };
            let Some(img) = cell.first_child().and_downcast::<gtk::Image>() else {
                continue;
            };
            let l = self.0.model.list();
            let row = l.row(i as usize);
            if !row.is_dir && !img.has_css_class("picture") {
                files.push((self.path_at(i as usize), row.mtime));
                tiles.push((cell, img, i, l.name(i as usize).to_vec(), row.mtime));
            }
        }
        if files.is_empty() {
            return;
        }
        let (p, dir, px) = (self.clone(), self.path(), TILE * grid.scale_factor());
        glib::spawn_future_local(async move {
            let got = |k: usize, t: gtk::gdk::Texture| {
                let (cell, img, i, name, mtime) = &tiles[k];
                if p.path() != dir {
                    return;
                }
                // The tile may stand for another file by now.
                let l = p.0.model.list();
                if cell.widget_name().parse() == Ok(*i)
                    && (*i as usize) < l.len()
                    && l.name(*i as usize) == name.as_slice()
                {
                    show_picture(img, &t);
                }
                let mut known = p.0.pictures.borrow_mut();
                if known.len() >= 400 {
                    known.clear(); // at most 15 MB, or 60 on a screen with double pixels
                }
                known.insert(name.clone(), (*mtime, t));
            };
            thumbs::load(files, px, stop, got).await;
        });
    }

    /// Frees what a closed view holds: its running load, its watch and its rows. The widgets'
    /// handlers refer to each other, so the rest (small) stays until the window closes.
    pub fn close(&self) {
        if let Some(t) = self.0.typing.get() {
            t.close();
        }
        {
            let mut st = self.0.state.borrow_mut();
            st.cancel.store(true, Ordering::Relaxed);
            st.generation += 1;
        }
        *self.0.watch.borrow_mut() = None;
        self.0.sides.take();
        self.0.model.replace(listing::Listing::default());
    }

    /// "214 items, Free space: 33 GB", or what is selected.
    fn summary(&self) -> String {
        let l = self.0.model.list();
        // Folders that only hold what was found do not count.
        let n = l.finds();
        let sel = self.0.sel.selection();
        let mut out = match (n, self.0.state.borrow().query.is_empty()) {
            (1, true) => "1 item".to_owned(),
            (_, true) => format!("{n} items"),
            (_, false) => format!("{n} of {} items", l.total()),
        };
        if let Some((it, first)) = gtk::BitsetIter::init_first(&sel) {
            let (mut bytes, mut files, mut picked, mut name) = (0, 0, 0, first);
            for i in std::iter::once(first).chain(it) {
                let row = l.row(i as usize);
                if row.added {
                    continue;
                }
                (picked, name) = (picked + 1, i);
                if !row.is_dir {
                    bytes += row.size;
                    files += 1;
                }
            }
            out = match picked {
                0 => out,
                1 => format!(
                    "“{}” selected",
                    listing::visible(OsStr::from_bytes(l.name(name as usize)))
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
        let rows = self.rows()?;
        let (x, y) = self.0.scroll.translate_coordinates(&rows, x, y)?;
        row_under(&rows, x, y).filter(|r| r.0 < self.0.model.n_items())
    }

    /// Remembers the selection before GTK's own click handling changes it.
    pub fn press(&self, x: f64, y: f64, ctrl: bool) {
        self.0.adding.set(ctrl);
        let was = self.row_at(x, y).map(|(i, _)| i);
        self.0.pressed_at.set(was.map(|_| Instant::now()));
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
            // A Ctrl+click with an unsteady hand is a drag too, and must not lose the others.
            self.0.sel.select_item(i, !self.0.adding.get());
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
            Some(Trouble::Offline) => ("Not connected to this server".into(), "Connect"),
            Some(Trouble::Other(e)) => (format!("This folder could not be read: {e}"), "Try again"),
            None if !st.query.is_empty() => {
                (format!("No names match “{}”", st.query), "Clear filter")
            }
            // The line above the list says what is wrong with it.
            None if self.0.find.get().is_some_and(|f| f.is_wrong()) => (
                "This search could not be started".into(),
                "Close the search",
            ),
            None if st.results.is_some() => ("Nothing was found".into(), "Close the search"),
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
            Some(Trouble::Offline) => self.offline(&self.path()),
            Some(Trouble::Gone) if self.is_remote() => self.up(),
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
            None if self.has_results() => self.close_search(),
            None if self.0.model.list().total() > 0 => self.toggle_hidden(),
            None => {
                let _ = self.0.root.activate_action("win.new-folder", None);
            }
        }
    }

    /// Shows a folder of a server.
    pub fn is_remote(&self) -> bool {
        remote::split(&self.0.state.borrow().path).is_some()
    }

    fn offline(&self, wanted: &Path) {
        if let Some(f) = &*self.0.on_offline.borrow() {
            f(wanted);
        }
    }

    pub fn open_far(&self, items: Vec<PathBuf>) {
        if let Some(f) = &*self.0.on_far.borrow() {
            f(items);
        }
    }

    /// This server can be reached now.
    pub fn online(&self, server: &remote::Address) {
        if remote::split(&self.path()).is_some_and(|p| p.0 == *server) {
            self.reload();
        }
    }

    /// Shows a folder of a server that is not connected.
    pub fn is_offline(&self) -> bool {
        remote::split(&self.0.state.borrow().path).is_some_and(|p| !remote::is_open(&p.0))
    }

    /// Marks the rows as old while their server is not connected. Better those than none.
    pub fn show_age(&self) {
        let old = self.is_offline() && self.0.model.list().total() > 0;
        self.0.old_bar.set_visible(old);
        if !old {
            return self.0.frame.remove_css_class("old-rows");
        }
        self.0.frame.add_css_class("old-rows");
        let at = self.0.read_at.borrow().as_ref().and_then(|t| {
            let today = glib::DateTime::now_local().ok()?.ymd() == t.ymd();
            t.format(if today { "%H:%M" } else { "%e %B, %H:%M" }).ok()
        });
        self.0.old.set_text(&match at {
            Some(t) => format!("Not connected. Showing files from {}", t.trim()),
            None => "Not connected. Not all files may be shown".into(),
        });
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
        let far = remote::split(path).is_some();
        if far {
            parts.retain(|p| remote::split(p).is_some());
        }
        for (i, to) in parts.iter().enumerate() {
            let name = match to.file_name() {
                _ if *to == home => "Home".into(),
                None => "File System".into(),
                Some(_) => remote::name(to),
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
                _ if far && i == 0 => Some("fm-globe-symbolic"),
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
        crate::open::open(self, self.aimed());
    }
    pub fn message(&self, m: &str) {
        if let Some(f) = &*self.0.on_message.borrow() {
            f(m);
        }
    }

    fn update_buttons(&self) {
        let st = self.0.state.borrow();
        self.0.back_btn.set_sensitive(st.at > 0);
        self.0.fwd_btn.set_sensitive(st.at + 1 < st.visited.len());
    }

    pub fn path_at(&self, i: usize) -> PathBuf {
        let l = self.0.model.list();
        self.0
            .state
            .borrow()
            .path
            .join(OsStr::from_bytes(l.name(i)))
    }

    /// The selection for looking at and going to: also a folder that only holds what was found.
    pub fn aimed(&self) -> Vec<PathBuf> {
        let (all, sel) = (self.selected(), self.0.sel.selection());
        match (all.is_empty(), sel.size()) {
            (true, 1) => vec![self.path_at(sel.nth(0) as usize)],
            _ => all,
        }
    }

    /// The selection for everything that changes files. A folder that was not found itself is
    /// left out: it can hold much that the search does not show.
    pub fn selected(&self) -> Vec<PathBuf> {
        let b = self.0.sel.selection();
        let picked = (0..b.size()).map(|k| b.nth(k as u32) as usize);
        let mut all: Vec<_> = picked
            .filter(|i| !self.0.model.list().row(*i).added)
            .map(|i| self.path_at(i))
            .collect();
        if self.has_results() {
            // What is inside another selected folder goes with that folder, not twice.
            let set: std::collections::HashSet<_> = all.iter().cloned().collect();
            all.retain(|p| !p.ancestors().skip(1).any(|a| set.contains(a)));
        }
        all
    }

    /// What a preview is to show.
    pub fn aim(&self) -> Aim {
        let sel = self.0.sel.selection();
        match sel.size() {
            0 => Aim::Nothing,
            1 => {
                let i = sel.nth(0) as usize;
                let list = self.0.model.list();
                let row = list.row(i);
                let (is_dir, size, mtime) = (row.is_dir, row.size, row.mtime);
                Aim::One(crate::preview::Item {
                    path: self.path_at(i),
                    is_dir,
                    size,
                    mtime,
                })
            }
            n => Aim::Many(n),
        }
    }

    /// Selects the next row, or the one before.
    pub fn select_next(&self, by: i32) {
        let (sel, n) = (self.0.sel.selection(), self.0.model.n_items());
        let to = match sel.size() {
            0 => Some(0),
            _ => sel.nth(0).checked_add_signed(by),
        };
        if let Some(to) = to.filter(|t| *t < n) {
            self.0.sel.select_item(to, true);
            self.reveal(Some(to), None);
        }
    }

    pub fn navigate(&self, to: PathBuf) {
        self.message("");
        let p = self.clone();
        glib::spawn_future_local(async move { p.load(to, Go::New).await });
    }
    pub fn reload(&self) {
        let (p, to) = (self.clone(), self.path());
        glib::spawn_future_local(async move { p.load(to, Go::Here).await });
    }
    pub fn back(&self) {
        self.step(|i| i.checked_sub(1));
    }
    pub fn forward(&self) {
        self.step(|i| i.checked_add(1));
    }
    /// Pressed again before the folder is there, it goes one further.
    fn step(&self, to: impl Fn(usize) -> Option<usize>) {
        let next = {
            let st = self.0.state.borrow();
            to(st.going.unwrap_or(st.at)).and_then(|i| Some((i, st.visited.get(i)?.clone())))
        };
        if let Some((i, place)) = next {
            self.message("");
            // Now, for the next press; the load itself starts a little later.
            self.0.state.borrow_mut().going = Some(i);
            let (p, dir) = (self.clone(), place.dir.clone());
            *self.0.arrival.borrow_mut() = Some(place);
            glib::spawn_future_local(async move { p.load(dir, Go::To(i)).await });
        } else {
            self.message("No folder was open there");
        }
    }
    pub fn up(&self) {
        let here = self.path();
        if let (Some(parent), Some(name)) = (remote::above(&here), here.file_name()) {
            self.expect(parent, name.as_bytes().to_vec());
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
            if let Some(q) = &mut st.search {
                q.hidden = on;
            }
            st.query.clone()
        };
        if self.has_results() {
            return self.reload();
        }
        self.keep_selection(|m| m.refill(self.just_clicked(), |l| l.set_view(on, &q)));
        self.show_sides();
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
        if !self.has_results() {
            self.0.orders.set(self.path(), |o| o.order = order);
        }
        self.to_top();
        self.keep_selection(|m| m.refill(self.just_clicked(), |l| l.set_order(order)));
        self.to_top();
    }
    fn set_query(&self, q: &str) {
        let hidden = {
            let mut st = self.0.state.borrow_mut();
            if st.query == q {
                return;
            }
            st.query = q.to_owned();
            st.hidden
        };
        // Other files stand there now.
        self.0.sel.unselect_all();
        self.to_top();
        let anew = self.just_clicked();
        self.0.model.refill(anew, |l| l.set_view(hidden, q));
        self.to_top();
    }

    /// The arrow keys and Shift start from the first row, not from where they were in another folder.
    fn start_at_first_row(&self) {
        // Off the row that has the focus: Enter would open what is in it now.
        if has_focus_inside(&self.0.scroll) && self.focused_row().is_some() {
            self.focus_list();
        }
        self.to_top();
        let Some(rows) = self.rows().filter(|_| self.0.model.n_items() > 0) else {
            return;
        };
        let _ = rows.activate_action("list.select-item", Some(&(0u32, false, false).to_variant()));
        self.0.sel.unselect_all();
        // GTK notes the row for the keys while scrolling, and takes it from here. This does not
        // move the focus itself.
        let mut row = rows.first_child();
        while let Some(r) = row {
            if cell_of(&r).is_some_and(|c| c.1 == 0) {
                let before = rows.focus_child();
                rows.set_focus_child(Some(&r));
                self.to_top();
                rows.set_focus_child(before.as_ref());
                return;
            }
            row = r.next_sibling();
        }
    }

    /// Before other files come, as only rows near the top may stay, and again after it, as the
    /// focus may have moved the list.
    fn to_top(&self) {
        self.0.scroll.vadjustment().set_value(0.0);
        // GTK lays the list out around the row clicked last, now some other file. The list would
        // start a little down.
        if let Some(rows) = self.rows().filter(|_| self.0.model.n_items() > 0) {
            let _ = rows.activate_action("list.scroll-to-item", Some(&0u32.to_variant()));
        }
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
                // Many come as one stretch of rows, in which GTK would lose its place.
                let many = batch.len() > ONE_BY_ONE && pane.0.scroll.is_mapped();
                let top = many.then(|| pane.top_row()).flatten();
                let focused = pane.focused_name();
                pane.keep_selection(|m| m.apply(&batch));
                let Some(top) = top else { continue };
                // Not waited for here: a window out of sight draws nothing.
                glib::spawn_future_local(async move {
                    pane.back_to(top).await;
                    if let Some(name) = focused {
                        pane.focus_again(name);
                    }
                });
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
    fn install(&self, mut l: listing::Listing, to: &Path, go: Go, wanted: &Option<search::Query>) {
        let order = self.0.orders.get(to).order;
        let same = to == self.path();
        // Other hits start at the top, with nothing selected.
        let again = same && self.0.state.borrow().results == *wanted;
        let view = self.view_for(to);
        let left = self.place();
        // Results are a place to come back to, also from the folder itself.
        let from_results = go == Go::New && left.search.is_some();
        let new_order;
        let shown = {
            let mut st = self.0.state.borrow_mut();
            new_order = std::mem::replace(&mut st.order, order) != order;
            if again {
                l.close_as(&self.0.model.list());
            }
            l.set_order(order);
            l.set_view(st.hidden, &st.query);
            let mut at = st.at;
            st.visited[at] = left;
            if let Go::To(i) = go {
                at = i;
            } else if !same || from_results {
                if go == Go::New {
                    at += 1;
                }
                st.visited.truncate(at);
                st.visited.push(Place {
                    dir: to.to_owned(),
                    ..Place::default()
                });
            }
            st.at = at;
            st.going = None;
            st.results.clone_from(wanted);
            if go != Go::Here {
                st.search.clone_from(wanted);
            }
            st.path = to.to_owned();
            st.shown_addr = remote::shown(to);
            st.shown_addr.clone()
        };
        self.0.addr.set_text(&shown);
        self.show_crumbs(to);
        if let (Some(f), true) = (self.0.find.get(), go != Go::Here) {
            match wanted {
                Some(q) => {
                    f.show(q);
                    f.bar.set_visible(true);
                    self.show_place();
                }
                None => self.leave_search(),
            }
        }
        self.0.trouble.take();
        self.0.live.set(false);
        if !same {
            self.0.read_at.take();
        }
        *self.0.watch.borrow_mut() = None;
        if same {
            self.0.sides.take(); // reading again means all that is shown
        } else {
            self.0.pictures.borrow_mut().clear();
        }
        self.keep_focus(|| {
            if view != self.0.shown_as.get() {
                // The new view should not first build the old rows.
                self.0.model.replace(listing::Listing::default());
                self.show_as(view);
            }
            if again {
                self.keep_selection(|m| m.refill(self.just_clicked(), |old| *old = l));
            } else {
                self.0.sel.unselect_all();
                self.to_top();
                let anew = self.just_clicked();
                self.0.model.refill(anew, |old| *old = l);
                self.start_at_first_row();
            }
        });
        if new_order {
            self.show_arrow(order);
        }
        if go != Go::Here && (has_focus_inside(&self.0.root) || has_focus_inside(&self.0.bar)) {
            self.focus_list(); // so Ctrl+V works right after going somewhere
        }
        self.arrive(false);
        self.update_buttons();
        self.show_age();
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

    /// Runs a change after which another file may stand in the row that has the focus. Then the
    /// list itself has it, or Enter would open that other file.
    fn leave_row(&self, change: impl FnOnce()) {
        let before = self.focused_name();
        change();
        if before.is_some() && self.focused_name() != before {
            self.focus_list();
        }
    }

    /// Whether a row was clicked a moment ago, or still is. If it stays, GTK takes the next click on it for the
    /// second one of a double click, and opens what is in it by then.
    fn just_clicked(&self) -> bool {
        let time = self.0.view.settings().gtk_double_click_time().max(0) as u64 + 100;
        let Some(at) = self.0.pressed_at.get() else {
            return false;
        };
        // Held down still: letting go would select what is there by then.
        let held = || {
            let mouse = self.0.view.display().default_seat()?.pointer()?;
            let (_, _, keys) = self.0.view.native()?.surface()?.device_position(&mouse)?;
            Some(keys.contains(gtk::gdk::ModifierType::BUTTON1_MASK))
        };
        at.elapsed() < std::time::Duration::from_millis(time) || held() == Some(true)
    }

    /// The row the arrow keys start from.
    fn focused_row(&self) -> Option<u32> {
        let row = self.rows()?.focus_child()?;
        cell_of(&row).map(|c| c.1)
    }

    fn focused_name(&self) -> Option<Vec<u8>> {
        let row = self.focused_row()? as usize;
        let list = self.0.model.list();
        (has_focus_inside(&self.0.scroll) && row < list.len()).then(|| list.name(row).to_vec())
    }

    /// Without a focused row, Enter and the arrow keys would do nothing after a refresh. Only
    /// if the row is in sight: focusing another one would scroll the list.
    fn focus_again(&self, name: Vec<u8>) {
        let p = self.clone();
        glib::spawn_future_local(async move {
            next_frame(&p.0.scroll).await; // new rows have no height yet
            if p.focused_row().is_some() || !has_focus_inside(&p.0.scroll) {
                return;
            }
            let Some(at) = p.0.model.list().position_of(&name) else {
                return;
            };
            let mut row = p.rows().and_then(|r| r.first_child());
            while let Some(r) = row {
                if cell_of(&r).is_some_and(|c| c.1 as usize == at) {
                    let top = r.translate_coordinates(&p.0.scroll, 0.0, 0.0);
                    let low = f64::from(p.0.scroll.height() - r.height());
                    if r.is_mapped() && top.is_some_and(|(_, y)| (0.0..=low).contains(&y)) {
                        r.grab_focus();
                    }
                    return;
                }
                row = r.next_sibling();
            }
        });
    }

    /// Runs a change that may move rows and selects the same files again, by name.
    fn keep_selection(&self, change: impl FnOnce(&FileModel)) {
        let model = &self.0.model;
        let sel = self.0.sel.selection();
        let none = sel.is_empty();
        let picked: Vec<Vec<u8>> = if sel.size() <= 5000 {
            let l = model.list();
            (0..sel.size())
                .map(|k| l.name(sel.nth(k as u32) as usize).to_vec())
                .collect()
        } else {
            vec![]
        };
        let focused = self.focused_name();
        self.keep_focus(|| self.leave_row(|| change(model)));
        if let Some(name) = focused {
            self.focus_again(name);
        }
        if none {
            return;
        }
        // Also when nothing is to be selected again: rows that stay keep their selection, and
        // other files are in them now.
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
        let top = (self.0.scroll.vadjustment().value() > 0.0).then(|| self.top_row());
        {
            let st = self.0.state.borrow();
            all.close_as(&model.list());
            all.set_order(st.order);
            all.set_view(st.hidden, &st.query);
        }
        self.keep_selection(|m| m.refill(self.just_clicked(), |old| *old = all));
        self.arrive(false);
        if let Some(top) = top.flatten() {
            self.back_to(top).await;
        }
    }

    /// The name of the row at the top of the view, and how much of it is out of sight.
    fn top_row(&self) -> Option<(Vec<u8>, f64)> {
        let list = self.0.model.list();
        let adj = self.0.scroll.vadjustment();
        // ponytail: not for the grid, whose lines hold several files; it may jump if someone
        // scrolls while a large folder is still being read, or many files come at once.
        if self.0.shown_as.get() == View::Grid || list.is_empty() {
            return None;
        }
        let row_h = adj.upper() / list.len() as f64;
        let at = ((adj.value() / row_h) as usize).min(list.len() - 1);
        Some((list.name(at).to_vec(), adj.value() - at as f64 * row_h))
    }

    async fn back_to(&self, (name, off): (Vec<u8>, f64)) {
        next_frame(&self.0.scroll).await; // wait for the new height
        let list = self.0.model.list();
        let Some(at) = list.position_of(&name) else {
            return;
        };
        let adj = self.0.scroll.vadjustment();
        let row_h = adj.upper() / list.len() as f64;
        drop(list);
        adj.set_value(at as f64 * row_h + off);
    }

    /// Reads a folder off the UI thread: the first screen appears at once, then
    /// the whole folder takes its place. A newer navigation cancels this one.
    pub async fn load(&self, to: PathBuf, go: Go) {
        let t0 = Instant::now();
        let (cancel, generation, mixed) = {
            let mut st = self.0.state.borrow_mut();
            st.cancel.store(true, Ordering::Relaxed);
            st.cancel = Arc::new(AtomicBool::new(false));
            st.generation += 1;
            st.going = match go {
                Go::To(i) => Some(i),
                _ => None,
            };
            (st.cancel.clone(), st.generation, st.mixed)
        };
        // Going elsewhere ends a search; back and forward bring it back.
        let wanted = {
            let st = self.0.state.borrow();
            let q = match go {
                Go::Here if to == st.path => st.search.clone(),
                Go::To(i) => st.visited.get(i).and_then(|v| v.search.clone()),
                // Taken out: going there once more means the folder itself.
                Go::New => {
                    let mut to_be = self.0.arrival.borrow_mut();
                    let to_be = to_be.as_mut().filter(|a| a.dir == to);
                    to_be.and_then(|a| a.search.take())
                }
                _ => None,
            };
            q.filter(search::Query::asks)
        };
        let progress = Arc::new(search::Progress::default());
        if let Some(l) = self.0.lines.get() {
            l.forget();
        }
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
        if wanted.is_some() {
            self.show_progress(generation, progress.clone());
        }
        let (p, q, seen) = (to.clone(), wanted.clone(), progress.clone());
        let as_tree = self.0.as_tree.clone();
        // GTK keeps about 200 rows. Fewer, and it would take down half of those there are, to make
        // them anew a moment later.
        let first = (self.0.model.n_items() as usize).clamp(listing::FIRST, 250);
        let hidden = self.0.state.borrow().hidden;
        let worker = gio::spawn_blocking(move || {
            if let Some(q) = q {
                // Not connected: that is said as for a folder, not as a mistake in the search.
                if let Some(e) = remote::split(&p).and_then(|_| remote::find(&p).err()) {
                    return (Err(e), None, None);
                }
                let r = search::find(&p, &q, &cancel, &seen, |mut l| {
                    if mixed {
                        l.mix_folders();
                    }
                    if as_tree.load(Ordering::Relaxed) {
                        l.set_tree(true);
                    }
                    btx.unbounded_send(l).is_ok()
                });
                return (Ok(true), None, Some(r));
            }
            if remote::split(&p).is_some() {
                let r = remote::read(&p, &cancel, |mut b| {
                    if mixed {
                        b.mix_folders();
                    }
                    btx.unbounded_send(b).is_ok()
                });
                return (r, None, None);
            }
            let mut watch = None;
            // Applying a change that the second read already saw is harmless.
            let start = || watch = Some(listing::watch(&p, move |b| tx.unbounded_send(b).is_ok()));
            let r = listing::read_streaming(&p, &cancel, first, hidden, start, |mut b| {
                if mixed {
                    b.mix_folders();
                }
                btx.unbounded_send(b).is_ok()
            });
            (r, watch, None)
        });
        let mut installed = false;
        // A refresh swaps the rows once, when all are read. Going through a short first screen
        // would lose the selection and the place in the list.
        let refresh = go == Go::Here
            && to == self.path()
            && !self.0.model.list().is_empty()
            && self.0.state.borrow().results == wanted;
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
                // Both parts in one go would be one long stall. A window out of sight draws no frame.
                let limit = std::time::Duration::from_millis(100);
                let _ = glib::future_with_timeout(limit, next_frame(&self.0.scroll)).await;
                if self.0.state.borrow().generation != generation {
                    return;
                }
                self.complete(batch).await;
            } else {
                installed = true;
                self.install(batch, &to, go, &wanted);
                self.0.first_rows.set(Some(t0.elapsed()));
                let pane = self.clone();
                glib::spawn_future_local(async move {
                    next_frame(&pane.0.scroll).await;
                    pane.0.first_painted.set(Some(t0.elapsed()));
                });
            }
            if wanted.is_some() {
                // Together with the rows: they may be from a list that is out of date.
                self.tell_progress(generation, &progress);
            }
        }
        let r = worker.await;
        let (r, watch, report) = match r {
            Ok((r, w, f)) => (Ok(r), w, f),
            Err(e) => (Err(e), None, None),
        };
        if self.0.state.borrow().generation != generation {
            return;
        }
        self.0.busy.set(false);
        self.count_soon();
        // Not after an error: part of a folder must not replace all of it.
        if let Some(all) = fresh.filter(|_| matches!(r, Ok(Ok(true)))) {
            installed = true;
            self.install(all, &to, go, &wanted);
        }
        if let Some(Ok(r)) = &report {
            crate::names::renew(to.clone(), r);
        }
        if let Some(f) = self.0.find.get() {
            f.ended(report);
        }
        self.arrange();
        match r {
            Ok(Ok(true)) => {
                if !installed {
                    self.install(listing::Listing::default(), &to, go, &wanted);
                }
                self.arrive(true);
                *self.0.read_at.borrow_mut() = glib::DateTime::now_local().ok();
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
                    std::io::ErrorKind::NotConnected => Trouble::Offline,
                    _ => Trouble::Other(e.to_string()),
                };
                if matches!(why, Trouble::Offline)
                    && to == self.path()
                    && self.0.model.list().total() > 0
                {
                    self.show_age();
                } else if !installed && to == self.path() {
                    // This view has nothing else to show.
                    self.install(listing::Listing::default(), &to, Go::Here, &wanted);
                    *self.0.trouble.borrow_mut() = Some(why);
                } else if !installed {
                    self.forget(go);
                    let shown = self.0.state.borrow().shown_addr.clone();
                    self.0.addr.set_text(&shown);
                    let at = remote::shown(&to);
                    self.message(&match why {
                        Trouble::Offline => {
                            // It searches once it is connected.
                            if wanted.is_some() {
                                *self.0.arrival.borrow_mut() = Some(Place {
                                    dir: to.clone(),
                                    search: wanted,
                                    ..Place::default()
                                });
                            }
                            return self.offline(&to);
                        }
                        Trouble::Denied => format!("You don't have permission to open {at}"),
                        Trouble::Gone => format!("{at} does not exist"),
                        Trouble::Other(e) => format!("Couldn't open {at}: {e}"),
                    });
                } else {
                    self.message(&format!(
                        "Stopped reading {}: {e}; press F5",
                        remote::shown(&to)
                    ));
                }
            }
            Err(_) => self.message("Reading the folder failed unexpectedly"),
        }
    }
}

/// Also while another window is in front, such as the question for a new name. GTK's own mark for
/// it is gone then, and the focus would be lost if its row goes away meanwhile.
pub fn has_focus_inside(w: &impl IsA<gtk::Widget>) -> bool {
    let focus = w.as_ref().root().and_then(|r| r.focus());
    focus.is_some_and(|f| f == *w.as_ref() || f.is_ancestor(w))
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
