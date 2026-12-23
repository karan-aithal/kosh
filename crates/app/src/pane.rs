//! One folder view: its address bar (shown in the window header while the view is active),
//! type-to-filter, history and the file list.
use crate::{
    address::Address,
    find::{split, Find},
    look,
    model::{FileModel, RowObject},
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
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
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

/// Picture and name in one line, for the list and the columns.
pub fn name_cells(model: &FileModel) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let model = model.downgrade();
    let m = model.clone();
    f.connect_setup(move |_, it| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.append(&look::icon(""));
        b.append(
            &gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build(),
        );
        // Where a search found it.
        b.append(
            &gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["small"])
                .visible(false)
                .build(),
        );
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        it.set_child(Some(&b));
        let m = m.clone();
        // Every other row is tinted. The position changes when rows come and go above.
        it.connect_position_notify(move |it| {
            let (Some(cell), Some(m)) = (it.child(), m.upgrade()) else {
                return;
            };
            mark_row(&cell, &m, it.position());
            let odd = it.position() % 2 == 1;
            if let Some(row) = row_of(&cell).filter(|r| r.has_css_class("odd") != odd) {
                if odd {
                    row.add_css_class("odd");
                } else {
                    row.remove_css_class("odd");
                }
            }
        });
    });
    f.connect_bind(move |_, it| {
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        if let (Some(m), Some((b, img, label))) = (model.upgrade(), parts(it)) {
            let i = it.position() as usize;
            let l = m.list();
            let icon = listing::kind(l.name(i), l.row(i).is_dir).1;
            img.set_icon_name(Some(icon));
            img.set_css_classes(&["kind", icon]);
            // set_text, never set_markup: file names are untrusted.
            let (dir, name) = split(l.name(i));
            label.set_text(&String::from_utf8_lossy(name));
            if let Some(at) = label.next_sibling().and_downcast::<gtk::Label>() {
                at.set_text(&String::from_utf8_lossy(dir));
                at.set_visible(!dir.is_empty());
            }
            drop(l);
            mark_row(&b, &m, it.position());
        }
    });
    f
}

/// The box, picture and name of a bound cell.
fn parts(it: &gtk::ListItem) -> Option<(gtk::Widget, gtk::Image, gtk::Label)> {
    let b = it.child()?;
    let img = b.first_child()?;
    let label = img.next_sibling()?;
    Some((b, img.downcast().ok()?, label.downcast().ok()?))
}

/// The side of the square a picture has in the grid, without scaling.
const TILE: i32 = 96;
/// By name: the time of change and the picture.
type Pictures = Rc<RefCell<HashMap<Vec<u8>, (i64, gtk::gdk::Texture)>>>;

fn show_picture(img: &gtk::Image, t: &gtk::gdk::Texture) {
    use gtk::gdk::prelude::TextureExt;
    img.set_css_classes(&["picture"]);
    img.set_paintable(Some(t));
    // Small ones keep their size instead of being blown up.
    img.set_pixel_size((t.width().max(t.height()) / img.scale_factor()).min(TILE));
}

/// Picture above name, for the grid.
fn tiles(model: &FileModel, pictures: &Pictures) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let (model, pictures) = (model.downgrade(), pictures.clone());
    let m = model.clone();
    f.connect_setup(move |_, it| {
        let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let img = look::icon("");
        img.set_size_request(TILE, TILE);
        img.set_halign(gtk::Align::Center);
        b.append(&img);
        b.append(
            &gtk::Label::builder()
                .justify(gtk::Justification::Center)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .lines(2)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .width_chars(13)
                .max_width_chars(13)
                .valign(gtk::Align::Start)
                .build(),
        );
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        it.set_child(Some(&b));
        let m = m.clone();
        it.connect_position_notify(move |it| {
            if let (Some(cell), Some(m)) = (it.child(), m.upgrade()) {
                mark_row(&cell, &m, it.position());
            }
        });
    });
    f.connect_bind(move |_, it| {
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        if let (Some(m), Some((b, img, label))) = (model.upgrade(), parts(it)) {
            let i = it.position() as usize;
            let l = m.list();
            let (name, row) = (l.name(i), l.row(i));
            let known = pictures.borrow();
            match known.get(name).filter(|p| p.0 == row.mtime && !row.is_dir) {
                Some((_, t)) => show_picture(&img, t),
                None => {
                    let icon = listing::kind(name, row.is_dir).1;
                    img.set_icon_name(Some(icon));
                    img.set_css_classes(&["kind", icon]);
                    img.set_pixel_size(if row.is_dir { 72 } else { 40 });
                }
            }
            // A line break in a name would make its tile, and so its whole line, taller.
            let text = String::from_utf8_lossy(split(name).1).replace(char::is_control, " ");
            label.set_text(&text);
            drop((known, l));
            mark_row(&b, &m, it.position());
        }
    });
    f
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
    if let Some(row) = row_of(cell).filter(|_| (i as usize) < l.len()) {
        look::spoken(&row, &row_words(&l, i as usize));
    }
}

/// The row, or the tile of a grid, around a name cell.
fn row_of(cell: &gtk::Widget) -> Option<gtk::Widget> {
    let around = cell.parent()?;
    match around.css_name().as_str() {
        "cell" => around.parent(),
        _ => Some(around),
    }
}

/// The name cell of a row, and the position `mark_row` left there.
fn cell_of(row: &gtk::Widget) -> Option<(gtk::Widget, u32)> {
    let mut cell = row.first_child()?;
    loop {
        if let Ok(i) = cell.widget_name().parse() {
            return Some((cell, i));
        }
        cell = cell.first_child()?;
    }
}

/// The row at a point of the widget that holds the rows.
pub fn row_under(rows: &gtk::Widget, x: f64, y: f64) -> Option<(u32, gtk::Widget)> {
    if y < 0.0 {
        return None; // the column titles
    }
    // The space beside a row belongs to it. That beside a tile does not.
    let tiles = rows.is::<gtk::GridView>();
    let mut child = rows.first_child();
    while let Some(c) = child {
        let (left, top) = c.translate_coordinates(rows, 0.0, 0.0)?;
        // Not worked out from the height: a name with a line break makes a taller row.
        if c.is_mapped()
            && (top..top + f64::from(c.height())).contains(&y)
            && (!tiles || (left..left + f64::from(c.width())).contains(&x))
        {
            return cell_of(&c).map(|(_, i)| (i, c));
        }
        child = c.next_sibling();
    }
    None
}

impl Pane {
    pub fn new(start: &Path, orders: Rc<Orders>) -> Pane {
        let model = FileModel::new();
        let sel = gtk::MultiSelection::new(Some(model.clone()));
        let view = gtk::ColumnView::new(Some(sel.clone()));
        let names = gtk::ColumnViewColumn::new(Some("Name"), Some(name_cells(&model)));
        names.set_expand(true);
        view.append_column(&names);
        let pictures = Pictures::default();
        let grid = gtk::GridView::builder()
            .factory(&tiles(&model, &pictures))
            .css_classes(["tiles"])
            .build();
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
        over.set_hexpand(true);
        let (above, below) = (gtk::Box::default(), gtk::Box::default());
        below.add_css_class("below");
        // Now, not later: GTK does not notice a new width of something hidden.
        below.set_size_request(sides::WIDTH, -1);
        let across = gtk::Box::default();
        across.append(&above);
        across.append(&over);
        across.append(&below);
        let frame = gtk::ScrolledWindow::builder()
            .child(&across)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("pane");
        root.append(&toolbar());
        root.append(&search_bar);
        root.append(&frame);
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
            grid: grid.clone(),
            shown_as: Cell::default(),
            usual_view: Cell::default(),
            pictures,
            pictures_due: Cell::new(None),
            pictures_stop: RefCell::default(),
            frame,
            above,
            below,
            sides: RefCell::default(),
            arrival: RefCell::default(),
            scroll,
            model,
            sel,
            addr: addr.clone(),
            typing: std::cell::OnceCell::new(),
            find: std::cell::OnceCell::new(),
            search_bar,
            back_btn: back_btn.clone(),
            fwd_btn: fwd_btn.clone(),
            orders,
            setting_arrow: Cell::new(false),
            state: RefCell::new(State {
                path: start.to_owned(),
                visited: vec![Place {
                    dir: start.to_owned(),
                    ..Place::default()
                }],
                at: 0,
                going: None,
                hidden: false,
                mixed: false,
                query: String::new(),
                search: None,
                results: None,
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

        // Later, because this runs in the middle of laying out.
        let weak = Rc::downgrade(&pane.0);
        let fit = move || {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(p) = weak.upgrade() {
                    Pane(p).fit();
                }
            });
        };
        let f = fit.clone();
        let across = pane.0.scroll.hadjustment();
        across.connect_page_size_notify(move |_| f());
        let f = fit.clone();
        let across = pane.0.frame.hadjustment();
        across.connect_page_size_notify(move |_| f());
        if let Some(s) = gtk::Settings::default() {
            let f = fit.clone();
            s.connect_gtk_xft_dpi_notify(move |_| f());
            s.connect_gtk_font_name_notify(move |_| fit());
        }
        let weak = Rc::downgrade(&pane.0);
        pane.0.scroll.vadjustment().connect_changed({
            let weak = weak.clone();
            move |_| {
                if let Some(p) = weak.upgrade() {
                    Pane(p).pictures_soon();
                }
            }
        });
        pane.0.scroll.vadjustment().connect_value_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                Pane(p).pictures_soon();
            }
        });
        let weak = Rc::downgrade(&pane.0);
        pane.0.scroll.connect_map(move |_| {
            if let Some(p) = weak
                .upgrade()
                .map(Pane)
                .filter(|p| !p.0.busy.get() && p.0.model.n_items() > 0)
            {
                p.arrive(true);
            }
        });
        // In the columns view Left goes to the folder above, Right into the selected one.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&pane.0);
        keys.connect_key_pressed(move |_, key, _, mods| {
            use gtk::gdk::{Key, ModifierType as Mods};
            let held = Mods::CONTROL_MASK | Mods::ALT_MASK | Mods::SHIFT_MASK | Mods::SUPER_MASK;
            let p = weak.upgrade().map(Pane);
            let p = p.filter(|p| p.0.shown_as.get() == View::Columns && !mods.intersects(held));
            match (key, p) {
                (Key::Left | Key::KP_Left, Some(p)) => p.up(),
                (Key::Right | Key::KP_Right, Some(p)) => {
                    if let Some(dir) = p.selected_folder() {
                        p.expect(&dir, vec![]);
                        p.navigate(dir);
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        pane.0.scroll.add_controller(keys);
        let esc = gtk::EventControllerKey::new();
        esc.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&pane.0);
        esc.connect_key_pressed(move |_, key, _, _| {
            let p = weak.upgrade().map(Pane);
            // The filter closes first.
            let p = p.filter(|p| key == gtk::gdk::Key::Escape && !p.0.search_bar.is_search_mode());
            match p.filter(|p| p.0.state.borrow().search.is_some()) {
                Some(p) => {
                    p.close_search();
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        pane.0.scroll.add_controller(esc);
        pane.add_find();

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
            p.show_place();
            if let Some(t) = p.0.typing.get() {
                t.left();
            }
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
        let (p, q) = (pane.clone(), pane.clone());
        let typing = Address::new(
            &addr,
            move || {
                let st = p.0.state.borrow();
                (st.shown_addr.clone(), st.path.clone())
            },
            move |to| match to {
                Some(to) => q.navigate(to),
                None => q.focus_list(),
            },
        );
        let _ = pane.0.typing.set(typing);
        let p = pane.clone();
        let activate = move |pos: u32| {
            // GTK names one row, but Enter means all that are selected. A double click has
            // already reduced the selection to its row.
            let items = if p.0.sel.is_selected(pos) {
                p.selected()
            } else {
                vec![p.path_at(pos as usize)]
            };
            crate::open::open(&p, items);
        };
        let a = activate.clone();
        view.connect_activate(move |_, pos| a(pos));
        grid.connect_activate(move |_, pos| activate(pos));
        pane.update_buttons();
        pane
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

    fn add_find(&self) {
        let weak = Rc::downgrade(&self.0);
        let find = Find::new(move || {
            if let Some(p) = weak.upgrade() {
                Pane(p).search_changed();
            }
        });
        self.0.place.add_named(&find.entry, Some("find"));
        self.0
            .root
            .insert_child_after(&find.bar, self.0.root.first_child().as_ref());
        self.0
            .root
            .insert_child_after(&find.hidden, Some(&self.0.frame));
        let weak = Rc::downgrade(&self.0);
        find.entry.connect_stop_search(move |_| {
            if let Some(p) = weak.upgrade() {
                Pane(p).close_search();
            }
        });
        let weak = Rc::downgrade(&self.0);
        find.entry.connect_activate(move |_| {
            if let Some(p) = weak.upgrade().map(Pane) {
                // A fast Enter comes before the box has told about the last letters.
                p.search_changed();
                p.focus_list();
            }
        });
        let weak = Rc::downgrade(&self.0);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
            Some(p) if key == gtk::gdk::Key::Down => {
                Pane(p).focus_list();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        find.entry.add_controller(keys);
        let weak = Rc::downgrade(&self.0);
        find.stop.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.state.borrow().cancel.store(true, Ordering::Relaxed);
            }
        });
        let _ = self.0.find.set(find);
    }

    /// Opens the search box, or goes to it.
    pub fn open_search(&self) {
        let Some(find) = self.0.find.get() else {
            return;
        };
        let new = self.0.state.borrow().search.is_none();
        if new {
            find.show(&search::Query::default());
            find.ended(None);
            find.bar.set_visible(true);
            let mut st = self.0.state.borrow_mut();
            st.search = Some(find.query(st.hidden));
        }
        self.show_place();
        find.entry.grab_focus();
        find.entry.select_region(0, -1);
    }

    fn close_search(&self) {
        let had = {
            let mut st = self.0.state.borrow_mut();
            // Also when the first hits are still being looked for.
            let running = st.search.take().is_some_and(|q| !q.text.is_empty());
            running || st.results.is_some()
        };
        self.leave_search();
        self.focus_list();
        if had {
            self.reload();
        }
    }

    fn leave_search(&self) {
        if let Some(f) = self.0.find.get() {
            f.bar.set_visible(false);
            f.hidden.set_visible(false);
        }
        self.show_place();
    }

    fn search_changed(&self) {
        let Some(find) = self.0.find.get() else {
            return;
        };
        {
            let mut st = self.0.state.borrow_mut();
            let q = find.query(st.hidden);
            let same = |a: &search::Query| *a == q || a.text.is_empty() && q.text.is_empty();
            // Closed meanwhile: the box tells a little late.
            if st.search.is_none() || st.search.as_ref().is_some_and(same) {
                return;
            }
            st.search = Some(q);
        }
        self.reload();
    }

    /// The rows are hits, whose names are paths below the folder.
    pub fn has_results(&self) -> bool {
        self.0.state.borrow().results.is_some()
    }

    /// The folder all these are in, if it is one.
    pub fn folder_of(&self, items: &[PathBuf]) -> Option<PathBuf> {
        let first = items.first()?.parent()?;
        let same = items.iter().all(|i| i.parent() == Some(first));
        same.then(|| first.to_owned())
    }

    /// Leaves the results for the folder of the selected one.
    pub fn show_in_folder(&self) {
        match self.selected().as_slice() {
            [one] => {
                if let (Some(dir), Some(name)) = (one.parent(), one.file_name()) {
                    self.0.state.borrow_mut().search = None;
                    self.leave_search();
                    self.go_to(dir, name.as_bytes().to_vec());
                }
            }
            _ => self.message("Select exactly one item"),
        }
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
            gio::spawn_blocking(move || dir.ancestors().find(|a| a.is_dir()).map(Path::to_owned));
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
        let rows = self.rows()?;
        let (x, y) = self.0.scroll.translate_coordinates(&rows, x, y)?;
        row_under(&rows, x, y).filter(|r| r.0 < self.0.model.n_items())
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
        crate::open::open(self, self.selected());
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

    pub fn selected(&self) -> Vec<PathBuf> {
        let b = self.0.sel.selection();
        let mut all: Vec<_> = (0..b.size())
            .map(|k| self.path_at(b.nth(k as u32) as usize))
            .collect();
        if self.has_results() {
            // What is inside another selected folder goes with that folder, not twice.
            let set: std::collections::HashSet<_> = all.iter().cloned().collect();
            all.retain(|p| !p.ancestors().skip(1).any(|a| set.contains(a)));
        }
        all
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
        }
    }
    pub fn up(&self) {
        let here = self.path();
        if let (Some(parent), Some(name)) = (here.parent(), here.file_name()) {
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
        self.keep_selection(|m| m.set_view(on, &q));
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
            st.shown_addr = to.to_string_lossy().into_owned();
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
                self.keep_selection(|m| m.replace(l));
            } else {
                self.0.model.replace(l);
                self.0.scroll.vadjustment().set_value(0.0);
                // GTK lays the list out around the row clicked last, now some other file. The
                // list would start a little down, and `complete` would keep it there.
                if let Some(rows) = self.rows().filter(|_| self.0.model.n_items() > 0) {
                    let _ = rows.activate_action("list.scroll-to-item", Some(&0u32.to_variant()));
                }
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
        // ponytail: not for the grid, whose lines hold several files; it may jump once if someone
        // scrolls while a large folder is still being read.
        let lines = self.0.shown_as.get() != View::Grid;
        let anchor = (lines && adj.value() > 0.0 && n > 0).then(|| {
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
        self.arrive(false);
        if let Some((name, off, row_h)) = anchor {
            let pos = model.list().position_of(&name);
            if let Some(pos) = pos {
                next_frame(&self.0.scroll).await; // wait for the new height
                adj.set_value(pos as f64 * row_h + off);
            }
        }
    }

    /// Says five times a second how far the search is, until it ends.
    fn show_progress(&self, generation: u64, looked: Arc<AtomicU64>) {
        let weak = Rc::downgrade(&self.0);
        let tell = move || {
            let p = weak.upgrade().map(Pane)?;
            let find = p.0.find.get()?;
            let on = p.0.busy.get() && p.0.state.borrow().generation == generation;
            on.then(|| {
                // Rows of an earlier search do not count.
                let mine =
                    p.has_results() && p.0.state.borrow().results == p.0.state.borrow().search;
                let found = if mine { p.0.model.list().total() } else { 0 };
                find.searching(found, looked.load(Ordering::Relaxed));
            })
        };
        glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
            match tell() {
                Some(()) => glib::ControlFlow::Continue,
                None => glib::ControlFlow::Break,
            }
        });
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
                _ => None,
            };
            q.filter(|q| !q.text.is_empty())
        };
        let looked = Arc::new(AtomicU64::new(0));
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
            self.show_progress(generation, looked.clone());
        }
        let (p, q) = (to.clone(), wanted.clone());
        let worker = gio::spawn_blocking(move || {
            if let Some(q) = q {
                let r = search::names(&p, &q, &cancel, &looked, |mut l| {
                    if mixed {
                        l.mix_folders();
                    }
                    btx.unbounded_send(l).is_ok()
                });
                return (Ok(true), None, Some(r));
            }
            let mut watch = None;
            // Applying a change that the second read already saw is harmless.
            let start = || watch = Some(listing::watch(&p, move |b| tx.unbounded_send(b).is_ok()));
            let r = listing::read_streaming(&p, &cancel, start, |mut b| {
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
        if let Some(f) = self.0.find.get() {
            f.ended(report);
        }
        match r {
            Ok(Ok(true)) => {
                if !installed {
                    self.install(listing::Listing::default(), &to, go, &wanted);
                }
                self.arrive(true);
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
                    self.install(listing::Listing::default(), &to, Go::Here, &wanted);
                    *self.0.trouble.borrow_mut() = Some(why);
                } else if !installed {
                    self.forget(go);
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
    let new = [
        ("New folder", "win.new-folder"),
        ("New file", "win.new-file"),
        ("New tab", "win.new-tab"),
    ];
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
        ("Open with…", "win.open-with"),
        ("Open a terminal here", "win.terminal"),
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
    let views = [
        ("List", "win.view-list"),
        ("Grid", "win.view-grid"),
        ("Columns", "win.view-columns"),
    ];
    b.append(&look::menu_button(
        "fm-stretch-horizontal-symbolic",
        "Show as",
        &menu(&views),
    ));
    b
}

pub fn has_focus_inside(w: &impl IsA<gtk::Widget>) -> bool {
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
