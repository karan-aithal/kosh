//! The window that says how two folders differ. It changes nothing.
use crate::{
    batch::{items, Choice},
    copies::size,
    find::number,
    look,
    model::Rows,
    App,
};
use gtk::{gio, glib, prelude::*};
use organizer::visible;
use search::{Compare, Compared, Entry, Going, Kind, Side};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

/// What can be shown. The first is everything that is known to differ.
const SHOW: [(&str, Option<Compare>); 6] = [
    ("Differences", None),
    ("Changed", Some(Compare::Changed)),
    ("Only left", Some(Compare::OnlyLeft)),
    ("Only right", Some(Compare::OnlyRight)),
    ("Not compared", Some(Compare::Unreadable)),
    ("Same", Some(Compare::Same)),
];

struct View {
    win: gtk::Window,
    roots: [PathBuf; 2],
    found: RefCell<Rc<Compared>>,
    /// Which entry each row is about.
    lines: RefCell<Vec<u32>>,
    rows: Rows,
    bound: Bound,
    big: gtk::Label,
    about: gtk::Label,
    how: Choice,
    show: Choice,
    again: gtk::Button,
    bar: gtk::ProgressBar,
    empty: gtk::Label,
    sync: gtk::Button,
    /// Ends the comparison that is under way.
    stop: RefCell<Arc<AtomicBool>>,
    looking: Cell<bool>,
    round: Cell<u32>,
}

fn shown(e: &Entry, show: usize) -> bool {
    match SHOW[show % SHOW.len()].1 {
        None => !matches!(e.state, Compare::Same | Compare::Unreadable),
        Some(s) => e.state == s,
    }
}

fn state(e: &Entry) -> &'static str {
    let folder = |s: &Option<Side>| s.as_ref().is_some_and(|s| s.kind == Kind::Folder);
    match e.state {
        Compare::Same => "Same",
        Compare::Changed => "Changed",
        Compare::OnlyLeft if folder(&e.left) => "Folder only left",
        Compare::OnlyLeft => "Only left",
        Compare::OnlyRight if folder(&e.right) => "Folder only right",
        Compare::OnlyRight => "Only right",
        Compare::Unreadable => "Not compared",
    }
}

/// How large it is, and when it was changed.
fn side(s: Option<&Side>, newer: bool) -> (String, String) {
    let Some(s) = s else {
        return ("–".into(), String::new());
    };
    let what = match s.kind {
        Kind::File => size(s.size).into(),
        Kind::Folder if s.items == 0 => "Folder".into(),
        Kind::Folder => format!("{}, {}", size(s.size), items(s.items as usize)),
        Kind::Link => "Link".into(),
        Kind::Special => "Special file".into(),
    };
    let date = glib::DateTime::from_unix_local(s.mtime);
    let date = date.and_then(|d| d.format("%Y-%m-%d %H:%M:%S"));
    let newer = if newer { ", newer" } else { "" };
    (what, format!("{}{newer}", date.unwrap_or_default()))
}

/// The two lines of text in one part of a row.
fn pair(all: Option<gtk::Widget>) -> Option<[gtk::Label; 2]> {
    let all = all?;
    let first = all.first_child().and_downcast()?;
    Some([first, all.last_child().and_downcast()?])
}

fn row() -> gtk::Box {
    let words = |width: i32| {
        let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for class in ["name", "small"] {
            let l = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                // A long text must not push the columns out of line.
                .max_width_chars(1)
                .build();
            l.add_css_class(class);
            b.append(&l);
        }
        match width {
            0 => b.set_hexpand(true),
            w => b.set_size_request(w, -1),
        }
        b
    };
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let icon = look::icon("");
    icon.set_valign(gtk::Align::Center);
    line.append(&icon);
    for width in [0, STATE, SIDE, SIDE] {
        line.append(&words(width));
    }
    line
}
const STATE: i32 = 150;
const SIDE: i32 = 190;

/// Writes a row: the item, what is said about it in two lines, and both sides.
pub fn write(item: &gtk::ListItem, e: &Entry, state: &str, why: &str) {
    let Some(all) = item.child() else {
        return;
    };
    let Some(icon) = all.first_child().and_downcast::<gtk::Image>() else {
        return;
    };
    let mut parts = vec![];
    let mut next = icon.next_sibling();
    while let Some(w) = next {
        next = w.next_sibling();
        parts.extend(pair(Some(w)));
    }
    let [names, states, left, right] = &parts[..] else {
        return;
    };
    let any = e.left.as_ref().or(e.right.as_ref());
    let folder = any.is_none_or(|s| s.kind == Kind::Folder);
    let picture = listing::kind(e.path.as_os_str().as_encoded_bytes(), folder).1;
    icon.set_icon_name(Some(picture));
    icon.set_css_classes(&["kind", picture]);
    let name = visible(e.path.file_name().unwrap_or_default());
    let below = e.path.parent().filter(|p| !p.as_os_str().is_empty());
    let below = below.map_or("Directly in it".into(), |p| visible(p.as_os_str()));
    names[0].set_text(&name);
    names[1].set_text(&below);
    let whole = visible(e.path.as_os_str());
    names.iter().for_each(|l| l.set_tooltip_text(Some(&whole)));
    states[0].set_text(state);
    states[1].set_text(why);
    states[1].set_tooltip_text(Some(why).filter(|w| !w.is_empty()));
    let times = [&e.left, &e.right].map(|s| s.as_ref().map(|s| s.mtime));
    let newer = |a: usize| {
        let both = times[a].zip(times[1 - a]);
        e.state == Compare::Changed && both.is_some_and(|(a, b)| a > b)
    };
    let sides = [
        side(e.left.as_ref(), newer(0)),
        side(e.right.as_ref(), newer(1)),
    ];
    for (labels, (what, date)) in [left, right].into_iter().zip(&sides) {
        labels[0].set_text(what);
        labels[1].set_text(date);
    }
    let [l, r] = sides.map(|(what, date)| format!("{what} {date}"));
    let text = format!("{name}, {below}, {state} {why}, left {l}, right {r}");
    look::spoken(&all, &text);
}

/// The rows on the screen, to write them again when what they are about changes.
pub type Bound = Rc<RefCell<Vec<gtk::ListItem>>>;

/// A list whose rows `write` fills.
pub fn table(
    rows: &Rows,
    what: &str,
    fill: impl Fn(&gtk::ListItem) + 'static,
) -> (gtk::ListView, gtk::ScrolledWindow, Bound) {
    let bound = Bound::default();
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            item.set_child(Some(&row()));
        }
    });
    let all = bound.clone();
    factory.connect_bind(move |_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            fill(item);
            all.borrow_mut().push(item.clone());
        }
    });
    let all = bound.clone();
    factory.connect_unbind(move |_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            all.borrow_mut().retain(|b| b != item);
        }
    });
    let sel = gtk::SingleSelection::new(Some(rows.clone()));
    let list = gtk::ListView::new(Some(sel), Some(factory));
    look::spoken(&list, what);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    for c in ["review", "copies"] {
        scroll.add_css_class(c);
    }
    (list, scroll, bound)
}

impl View {
    fn fill(&self, item: &gtk::ListItem) {
        let found = self.found.borrow();
        let at = self.lines.borrow().get(item.position() as usize).copied();
        if let Some(e) = at.and_then(|i| found.entries.get(i as usize)) {
            write(item, e, state(e), &e.why);
        }
    }

    /// Makes the rows for what is chosen to be shown.
    fn list(&self) {
        let found = self.found.borrow();
        let show = self.show.get();
        let all = found.entries.iter().enumerate();
        let lines: Vec<u32> = all
            .filter(|(_, e)| shown(e, show))
            .map(|(i, _)| i as u32)
            .collect();
        let n = lines.len() as u32;
        self.lines.replace(lines);
        drop(found);
        self.rows.set(n);
        for item in &*self.bound.borrow() {
            self.fill(item);
        }
        self.empty.set_visible(n == 0 && !self.looking.get());
    }

    /// Puts what was found into the window.
    fn take(&self, found: Compared) {
        let count = |show| found.entries.iter().filter(|e| shown(e, show)).count();
        let counts: [usize; SHOW.len()] = std::array::from_fn(count);
        for ((b, (text, _)), n) in self.show.1.iter().zip(SHOW).zip(counts) {
            b.set_label(&format!("{text} {}", number(n as u64)));
        }
        let (n, open) = (counts[0], counts[4]);
        let mut big = match n {
            0 => "No differences".into(),
            1 => "1 difference".into(),
            n => format!("{} differences", number(n as u64)),
        };
        if found.stopped {
            big = format!("Stopped: {} so far", big.to_lowercase());
        } else if open > 0 {
            big += &format!(", {} not compared", items(open));
        }
        self.big.set_text(&big);
        let mut text = format!("{} looked at", items(found.looked as usize));
        if self.how.get() == 0 {
            text += ". Files of equal size and time count as the same, without being read";
        }
        if self.how.get() == 0 && found.loose {
            text += ". One side is a FAT drive, so times may be 2 seconds apart";
        }
        if found.limited {
            text += ". These folders have too much in them, only a part was compared";
        }
        self.about.set_text(&text);
        self.sync.set_sensitive(n + open > 0 && !self.looking.get());
        self.found.replace(Rc::new(found));
        self.list();
    }

    fn halt(&self) {
        self.stop.borrow().store(true, Relaxed);
    }

    /// While it compares, the button stops it.
    fn busy(&self, on: bool) {
        self.looking.set(on);
        self.bar.set_visible(on);
        self.again
            .set_label(if on { "Stop" } else { "Compare again" });
    }

    fn look(self: &Rc<Self>) {
        self.halt();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(stop.clone());
        let round = self.round.get().wrapping_add(1);
        self.round.set(round);
        self.busy(true);
        self.take(Compared::default());
        self.big.set_text("Comparing…");
        self.about.set_text("");
        let going = Arc::new(Going::default());
        let (w, now) = (Rc::downgrade(self), going.clone());
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let w = w.upgrade().filter(|w| w.looking.get());
            let Some(w) = w.filter(|w| w.round.get() == round) else {
                return glib::ControlFlow::Break;
            };
            let (all, read) = (now.all.load(Relaxed), now.read.load(Relaxed));
            let mut text = format!("{} looked at", items(now.looked.load(Relaxed) as usize));
            match read {
                0 => w.bar.pulse(),
                _ => {
                    text += &format!(", read {} of {}", size(read.min(all)), size(all));
                    w.bar.set_fraction((read as f64 / all as f64).min(1.0));
                }
            }
            w.about.set_text(&text);
            glib::ControlFlow::Continue
        });
        let ([l, r], contents) = (self.roots.clone(), self.how.get() == 1);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let work = move || search::compare(&l, &r, contents, &stop, &going);
            let done = gio::spawn_blocking(work).await;
            let Some(w) = w.upgrade().filter(|w| w.round.get() == round) else {
                return;
            };
            w.busy(false);
            let why = match done {
                Ok(Ok(found)) => return w.take(found),
                Ok(Err(why)) => why,
                Err(_) => "Something went wrong".into(),
            };
            w.big.set_text("Not compared");
            w.about.set_text(&why);
        });
    }

    /// Goes to an item in the window behind this one, on each side that has it.
    fn go_to(&self, app: &Rc<App>, position: u32) {
        let Some(at) = self.lines.borrow().get(position as usize).copied() else {
            return;
        };
        let found = self.found.borrow();
        let e = &found.entries[at as usize];
        let path = |i: usize| self.roots[i].join(&e.path);
        // Of what could not be looked at it is not known which side has it.
        let unknown = e.left.is_none() && e.right.is_none();
        let has = [e.left.is_some() || unknown, e.right.is_some() || unknown];
        if app.is_dual() {
            for i in (0..2).filter(|i| has[*i]) {
                if let Some(p) = app.halves[i].shown() {
                    p.go_to_item(&path(i));
                }
            }
        } else {
            app.with_pane(|p| p.go_to_item(&path(usize::from(!has[0]))));
        }
    }
}

/// Two selected folders, or else those of the two panes.
fn sides(app: &App) -> Option<[PathBuf; 2]> {
    if let Some(two) = app.current().and_then(|p| p.two_folders()) {
        return Some(two);
    }
    let [l, r] = [0, 1].map(|i| app.halves[i].shown().map(|p| p.path()));
    Some([l?, r?])
}

pub fn open(app: &Rc<App>) {
    let Some(roots) = sides(app) else {
        return app.say("Select two folders, or press F3 and open one in each pane");
    };
    let far = |p: &PathBuf| remote::split(p).is_some();
    if roots.iter().any(far) {
        return app.say("Folders on a server can't be compared");
    }
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Compare two folders")
        .default_width(980)
        .default_height(640)
        .build();
    look::escape_closes(&win);
    let label = |class: &str| {
        let l = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(80)
            .build();
        l.add_css_class(class);
        l
    };
    let line = |gap: i32| gtk::Box::new(gtk::Orientation::Horizontal, gap);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    // "batch" is how the buttons of a choice look.
    for c in ["props", "batch"] {
        page.add_css_class(c);
    }
    let (big, about) = (label("big"), label("dim-label"));
    page.append(&big);
    for (what, path) in ["Left", "Right"].iter().zip(&roots) {
        let l = label("dim-label");
        l.set_text(&format!("{what}: {}", visible(path.as_os_str())));
        l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        page.append(&l);
    }
    page.append(&about);

    let how = Choice::new("Compare by", &["Size and time", "Contents"], 0);
    let again = gtk::Button::with_label("Compare again");
    let options = line(8);
    options.append(&gtk::Label::new(Some("Compare by")));
    how.0.set_hexpand(false);
    options.append(&how.0);
    options.append(&again);
    page.append(&options);
    let bar = gtk::ProgressBar::new();
    page.append(&bar);
    let show = Choice::new("Show", &SHOW.map(|s| s.0), 0);
    page.append(&show.0);

    let rows = Rows::new();
    let own: Rc<RefCell<Weak<View>>> = Rc::default();
    let view = own.clone();
    let (list, scroll, bound) = table(&rows, "What was compared", move |item| {
        if let Some(v) = view.borrow().upgrade() {
            v.fill(item);
        }
    });
    let empty = label("dim-label");
    empty.set_text("Nothing to show here");
    empty.set_halign(gtk::Align::Center);
    empty.set_valign(gtk::Align::Center);
    let over = gtk::Overlay::new();
    over.set_child(Some(&scroll));
    over.add_overlay(&empty);
    page.append(&over);
    let hint = label("small");
    hint.set_text(
        "Nothing is changed here. Enter shows an item in the window behind. \
         The trash and the parts of unfinished copies are left out.",
    );
    hint.set_hexpand(true);
    let sync = gtk::Button::with_mnemonic("One-way _sync…");
    sync.set_tooltip_text(Some("Shows first what it would do"));
    let last = line(8);
    last.append(&hint);
    last.append(&sync);
    page.append(&last);
    win.set_child(Some(&page));

    let v = Rc::new(View {
        win,
        roots,
        found: RefCell::default(),
        lines: RefCell::default(),
        rows,
        bound,
        big,
        about,
        how,
        show,
        again,
        bar,
        empty,
        sync,
        stop: RefCell::default(),
        looking: Cell::default(),
        round: Cell::default(),
    });

    own.replace(Rc::downgrade(&v));
    let on = |f: fn(&Rc<View>)| {
        let v = Rc::downgrade(&v);
        move || v.upgrade().iter().for_each(f)
    };
    let f: Rc<dyn Fn()> = Rc::new(on(View::look));
    v.how.changed(&f);
    let f: Rc<dyn Fn()> = Rc::new(on(|v| v.list()));
    v.show.changed(&f);
    let f = on(|v| match v.looking.get() {
        true => v.halt(),
        false => v.look(),
    });
    v.again.connect_clicked(move |_| f());
    let (own, a) = (Rc::downgrade(&v), Rc::downgrade(app));
    v.sync.connect_clicked(move |_| {
        if let (Some(v), Some(a)) = (own.upgrade(), a.upgrade()) {
            crate::sync::open(&a, &v.win, v.found.borrow().clone());
        }
    });
    let (own, a) = (Rc::downgrade(&v), Rc::downgrade(app));
    list.connect_activate(move |_, i| {
        if let (Some(v), Some(a)) = (own.upgrade(), a.upgrade()) {
            v.go_to(&a, i);
        }
    });

    v.look();
    v.win.present();
    // Kept until the window closes.
    let own = RefCell::new(Some(v.clone()));
    v.win.connect_close_request(move |_| {
        if let Some(v) = own.take() {
            v.halt();
        }
        glib::Propagation::Proceed
    });
}

#[test]
fn every_state_is_shown_somewhere() {
    let states = [
        Compare::Same,
        Compare::Changed,
        Compare::OnlyLeft,
        Compare::OnlyRight,
        Compare::Unreadable,
    ];
    for state in states {
        let e = Entry {
            path: "a".into(),
            state,
            left: None,
            right: None,
            why: String::new(),
        };
        let own = (1..SHOW.len()).filter(|i| shown(&e, *i)).count();
        assert_eq!(own, 1);
        let known = state == Compare::Same || state == Compare::Unreadable;
        assert_eq!(shown(&e, 0), !known);
    }
}
