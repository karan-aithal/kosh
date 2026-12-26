//! The window that shows what takes up room below a folder, the largest first, and can move it to
//! the trash. Sizes are those on the drive, as `du` gives them.
use crate::{batch::items, copies::size, find::number, look, model::Rows, plain, App};
use gtk::{gdk, gio, glib, prelude::*};
use ops::Kind;
use organizer::visible;
use search::{Counted, Usage};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

const LEAST: [(&str, u64); 6] = [
    ("Any size", 0),
    ("1 MB", 1_000_000),
    ("10 MB", 10_000_000),
    ("100 MB", 100_000_000),
    ("1 GB", 1_000_000_000),
    ("10 GB", 10_000_000_000),
];
/// Of the largest items, as named in the style. All after them share the last.
const COLOURS: [&str; 6] = ["accent", "teal", "violet", "orange", "pink", "dim"];
const CLASSES: [&str; 6] = ["c0", "c1", "c2", "c3", "c4", "c5"];

struct View {
    win: gtk::Window,
    folder: PathBuf,
    trash: PathBuf,
    /// Where this program keeps its own files.
    data: PathBuf,
    all: RefCell<Usage>,
    open: RefCell<HashSet<u32>>,
    ticks: RefCell<HashSet<u32>>,
    /// The item of each row, how deep it is, and its colour.
    lines: RefCell<Vec<(u32, u16, u8)>>,
    rows: Rows,
    sel: gtk::SingleSelection,
    bound: RefCell<Vec<gtk::ListItem>>,
    /// The rows are being written, nobody has ticked anything.
    filling: Cell<bool>,
    big: gtk::Label,
    about: gtk::Label,
    least: gtk::DropDown,
    again: gtk::Button,
    parts: gtk::DrawingArea,
    foot: gtk::Label,
    clear: gtk::Button,
    go: gtk::Button,
    /// Ends the counting that is under way.
    stop: RefCell<Arc<AtomicBool>>,
    looking: Cell<bool>,
    round: Cell<u32>,
}

/// The rows below a folder: what is large enough, and what is in those that are open.
fn lines(all: &Usage, open: &HashSet<u32>, least: u64) -> Vec<(u32, u16, u8)> {
    if all.nodes.is_empty() {
        return vec![];
    }
    let (mut out, mut todo) = (vec![], vec![(0, 0, 0)]);
    while let Some((id, depth, colour)) = todo.pop() {
        if id != 0 {
            out.push((id, depth, colour));
        }
        if id != 0 && !open.contains(&id) {
            continue;
        }
        let inside = all.children(id).iter().enumerate();
        let large = inside.take_while(|(_, c)| all.nodes[**c as usize].size >= least);
        let new: Vec<_> = large
            .map(|(i, c)| match id {
                0 => (*c, 1, i.min(COLOURS.len() - 1) as u8),
                _ => (*c, depth + 1, colour),
            })
            .collect();
        todo.extend(new.into_iter().rev());
    }
    out
}

fn share(part: u64, whole: u64) -> (f64, String) {
    let f = part as f64 / whole.max(1) as f64;
    let text = match f * 100.0 {
        p if p < 0.1 => "<0.1%".into(),
        p => format!("{p:.1}%"),
    };
    (f.min(1.0), text)
}

/// The parts of a row, in the order they are made in.
struct Parts {
    tick: gtk::CheckButton,
    arrow: gtk::Button,
    dot: gtk::Label,
    icon: gtk::Image,
    name: gtk::Label,
    note: gtk::Label,
    bar: gtk::ProgressBar,
    share: gtk::Label,
    size: gtk::Label,
}

fn parts(item: &gtk::ListItem) -> Option<Parts> {
    let tick: gtk::CheckButton = item.child()?.first_child().and_downcast()?;
    let arrow: gtk::Button = tick.next_sibling().and_downcast()?;
    let dot: gtk::Label = arrow.next_sibling().and_downcast()?;
    let icon: gtk::Image = dot.next_sibling().and_downcast()?;
    let name: gtk::Label = icon.next_sibling().and_downcast()?;
    let note: gtk::Label = name.next_sibling().and_downcast()?;
    let bar: gtk::ProgressBar = note.next_sibling().and_downcast()?;
    let share: gtk::Label = bar.next_sibling().and_downcast()?;
    Some(Parts {
        size: share.next_sibling().and_downcast()?,
        tick,
        arrow,
        dot,
        icon,
        name,
        note,
        bar,
        share,
    })
}

fn row() -> gtk::Box {
    let label = |class: &str, x: f32| {
        let l = gtk::Label::builder().xalign(x).build();
        l.add_css_class(class);
        l
    };
    let all = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    all.append(&gtk::CheckButton::new());
    let arrow = gtk::Button::from_icon_name("fm-chevron-right-symbolic");
    for c in ["flat", "arrow"] {
        arrow.add_css_class(c);
    }
    arrow.set_can_focus(false);
    arrow.set_valign(gtk::Align::Center);
    all.append(&arrow);
    let dot = label("dot", 0.5);
    dot.set_text("●");
    all.append(&dot);
    all.append(&look::icon(""));
    let name = label("name", 0.0);
    name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    all.append(&name);
    let note = label("small", 0.0);
    note.set_hexpand(true);
    all.append(&note);
    let bar = gtk::ProgressBar::builder()
        .valign(gtk::Align::Center)
        .width_request(130)
        .build();
    all.append(&bar);
    for (class, width) in [("number", 6), ("card-title", 9)] {
        let l = label(class, 1.0);
        l.set_width_chars(width);
        all.append(&l);
    }
    all
}

impl View {
    fn at(&self, position: u32) -> Option<u32> {
        let l = self.lines.borrow();
        l.get(position as usize).map(|l| l.0)
    }

    /// The trash can't be moved into itself, nor a folder it is in. And without its own files
    /// this program could undo nothing.
    fn has_to_stay(&self, path: &Path) -> bool {
        let of_drive = |n: &OsStr| n.as_bytes().starts_with(b".Trash-") || n == ".Trash";
        let own = [&self.trash, &self.data];
        own.iter()
            .any(|o| path.starts_with(o) || o.starts_with(path))
            || path
                .strip_prefix(&self.folder)
                .is_ok_and(|p| p.iter().any(of_drive))
    }

    /// Whether one of the folders it is in goes already.
    fn goes_with(&self, id: u32) -> bool {
        let ticks = self.ticks.borrow();
        let all = self.all.borrow();
        let mut up = all.up(id).skip(1);
        up.any(|i| ticks.contains(&i))
    }

    fn set(&self, id: u32, on: bool) {
        let path = self.folder.join(self.all.borrow().path(id));
        if on && !self.goes_with(id) && !self.has_to_stay(&path) {
            // What is in it goes with it, not twice.
            let all = self.all.borrow();
            let mut ticks = self.ticks.borrow_mut();
            ticks.retain(|t| !all.up(*t).any(|i| i == id));
            ticks.insert(id);
        } else if !on {
            self.ticks.borrow_mut().remove(&id);
        }
        self.show();
    }

    fn toggle(&self, id: u32, open: Option<bool>) {
        let has = !self.all.borrow().children(id).is_empty();
        let is = self.open.borrow().contains(&id);
        if !has || open == Some(is) {
            return;
        }
        match is {
            true => self.open.borrow_mut().remove(&id),
            false => self.open.borrow_mut().insert(id),
        };
        self.lay_out();
    }

    fn lay_out(&self) {
        let least = LEAST[self.least.selected() as usize % LEAST.len()].1;
        let new = lines(&self.all.borrow(), &self.open.borrow(), least);
        // Nothing goes to the trash that the list leaves out.
        let all = self.all.borrow();
        let large = |t: &u32| all.nodes[*t as usize].size >= least;
        self.ticks.borrow_mut().retain(large);
        drop(all);
        let n = new.len() as u32;
        self.lines.replace(new);
        self.rows.set(n);
        self.show();
    }

    fn fill(&self, item: &gtk::ListItem) {
        let line = self.lines.borrow().get(item.position() as usize).copied();
        let (Some(p), Some((id, depth, colour))) = (parts(item), line) else {
            return;
        };
        let all = self.all.borrow();
        let Some(n) = all.nodes.get(id as usize) else {
            return;
        };
        let name = visible(OsStr::from_bytes(&n.name));
        let whole = self.folder.join(all.path(id));
        p.arrow.set_margin_start((depth as i32 - 1).min(30) * 20);
        let has = !all.children(id).is_empty();
        p.arrow.set_opacity(if has { 1.0 } else { 0.0 });
        p.arrow.set_sensitive(has);
        let open = self.open.borrow().contains(&id);
        match open {
            true => p.arrow.add_css_class("open"),
            false => p.arrow.remove_css_class("open"),
        }
        look::spoken(&p.arrow, if open { "Close" } else { "Open" });
        let class = CLASSES[colour as usize];
        p.dot.set_css_classes(&["dot", class]);
        p.bar.set_css_classes(&[class]);
        let icon = listing::kind(&n.name, n.is_dir).1;
        p.icon.set_icon_name(Some(icon));
        p.icon.set_css_classes(&["kind", icon]);
        p.name.set_text(&name);
        // Not on the whole row: it would lie over the box to tick in the next one.
        p.name.set_tooltip_text(Some(&visible(whole.as_os_str())));
        let stays = self.has_to_stay(&whole);
        let with = self.goes_with(id);
        let note = match (n.is_dir, n.again) {
            _ if whole.starts_with(&self.trash) => "The trash. Empty it to free this".into(),
            (true, _) => items(n.items as usize),
            (_, true) => "Hard link, counted elsewhere".into(),
            _ => String::new(),
        };
        let ticks = self.ticks.borrow();
        let inside = ticks.iter().filter(|t| **t != id && !open);
        let note = match inside.filter(|t| all.up(**t).any(|i| i == id)).count() {
            0 => note,
            k => format!("{note}, {} ticked inside", number(k as u64)),
        };
        p.note.set_text(&note);
        let (f, text) = share(n.size, all.nodes[n.parent as usize].size);
        p.bar.set_fraction(f);
        p.share.set_text(&text);
        p.size.set_text(&size(n.size));
        self.filling.set(true);
        p.tick.set_active(with || ticks.contains(&id));
        self.filling.set(false);
        p.tick.set_sensitive(!with && !stays);
        look::spoken(&p.tick, &format!("Move {name} to the trash"));
        if let Some(row) = item.child() {
            let text = format!("{name}, {}, {text}, {note}", size(n.size));
            look::spoken(&row, &text);
        }
    }

    /// Writes the rows on the screen again, and what is ticked.
    fn show(&self) {
        for item in &*self.bound.borrow() {
            self.fill(item);
        }
        let (all, ticks) = (self.all.borrow(), self.ticks.borrow());
        let sum: u64 = ticks.iter().map(|t| all.nodes[*t as usize].size).sum();
        let ready = !self.looking.get() && !ticks.is_empty();
        self.go.set_sensitive(ready);
        self.clear.set_sensitive(ready);
        self.foot.set_text(&match ticks.len() {
            0 => "Nothing is ticked".into(),
            n => format!("{} in {}", size(sum), items(n)),
        });
        self.parts.queue_draw();
    }

    fn take(&self, all: Usage) {
        self.open.borrow_mut().clear();
        self.ticks.borrow_mut().clear();
        if let Some(top) = all.nodes.first() {
            let least = if all.partial() { "At least " } else { "" };
            self.big.set_text(&format!("{least}{}", size(top.size)));
            let mut text = items(top.items as usize);
            if all.stopped {
                text += ". Stopped early, only a part was counted";
            }
            if all.skipped > 0 {
                let n = number(all.skipped as u64);
                text += &format!(
                    ". {n} could not be read and are missing, hold the pointer here to see them"
                );
            }
            if all.other_drives > 0 {
                let s = if all.other_drives == 1 { "" } else { "s" };
                let n = number(all.other_drives as u64);
                text += &format!(". Without {n} other drive{s} in here");
            }
            if all.folded {
                text += ". There are too many to list all, but all are counted";
            }
            self.about.set_text(&text);
        }
        let list = all.list.iter().take(20);
        let list = list.map(|(p, why)| format!("{} {why}", visible(p.as_os_str())));
        let list = list.collect::<Vec<_>>().join("\n");
        self.about
            .set_tooltip_text(Some(&list[..]).filter(|l| !l.is_empty()));
        // A large tree takes a moment to forget.
        let old = self.all.replace(all);
        gio::spawn_blocking(move || drop(old));
        self.lay_out();
    }

    fn halt(&self) {
        self.stop.borrow().store(true, Relaxed);
    }

    fn look(self: &Rc<Self>) {
        self.halt();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(stop.clone());
        let round = self.round.get().wrapping_add(1);
        self.round.set(round);
        self.looking.set(true);
        self.again.set_label("Stop");
        self.take(Usage::default());
        self.big.set_text("Counting…");
        self.about.set_text("");
        let going = Arc::new(Counted::default());
        let (w, now) = (Rc::downgrade(self), going.clone());
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let w = w.upgrade().filter(|w| w.looking.get());
            let Some(w) = w.filter(|w| w.round.get() == round) else {
                return glib::ControlFlow::Break;
            };
            let (n, sum) = (now.items.load(Relaxed), now.size.load(Relaxed));
            let text = format!("{} so far, {}", items(n as usize), size(sum));
            w.about.set_text(&text);
            glib::ControlFlow::Continue
        });
        let (folder, w) = (self.folder.clone(), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            let done = gio::spawn_blocking(move || search::usage(&folder, &stop, &going)).await;
            let Some(w) = w.upgrade().filter(|w| w.round.get() == round) else {
                return;
            };
            w.looking.set(false);
            w.again.set_label("Count again");
            let why = match done {
                Ok(Ok(all)) => return w.take(all),
                Ok(Err(why)) => why,
                Err(_) => "Something went wrong".into(),
            };
            w.big.set_text("Not counted");
            w.about.set_text(&why);
        });
    }

    /// How the whole is divided among the largest.
    fn draw(&self, cr: &gtk::cairo::Context, width: i32, height: i32) {
        let all = self.all.borrow();
        let Some(top) = all.nodes.first() else { return };
        let style = self.parts.style_context();
        let mut x = 0.0;
        let scale = f64::from(width) / top.size.max(1) as f64;
        for (i, c) in all.children(0).iter().take(COLOURS.len() - 1).enumerate() {
            let w = all.nodes[*c as usize].size as f64 * scale;
            if let Some(c) = style.lookup_color(COLOURS[i]) {
                cr.set_source_color(&c);
            }
            // A gap tells them apart without colours too.
            cr.rectangle(x, 0.0, (w - 2.0).max(0.0), f64::from(height));
            let _ = cr.fill();
            x += w;
        }
        if let Some(c) = style.lookup_color("line") {
            cr.set_source_color(&c);
        }
        cr.rectangle(x, 0.0, f64::from(width) - x, f64::from(height));
        let _ = cr.fill();
    }

    fn trash(&self, app: &Rc<App>) {
        if self.looking.get() || self.ticks.borrow().is_empty() {
            return;
        }
        let all = self.all.borrow();
        let ticks = self.ticks.borrow();
        let paths = ticks.iter().map(|t| self.folder.join(all.path(*t)));
        app.enqueue(Kind::Trash, plain(paths.collect()), self.folder.clone());
        self.win.close();
    }
}

/// For the folder being shown.
pub fn open(app: &Rc<App>) {
    let Some(folder) = app.current().map(|p| p.path()) else {
        return;
    };
    if remote::split(&folder).is_some() {
        return app.say("On a server disk usage can't be counted");
    }
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Disk usage")
        .default_width(820)
        .default_height(640)
        .build();
    look::escape_closes(&win);
    let label = |class: &str| {
        let l = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(70)
            .build();
        l.add_css_class(class);
        l
    };
    let line = || gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.add_css_class("props");
    let (big, place, about) = (label("big"), label("dim-label"), label("dim-label"));
    place.set_text(&format!("In {} and below", visible(folder.as_os_str())));
    for l in [&big, &place, &about] {
        page.append(l);
    }
    let least = gtk::DropDown::from_strings(&LEAST.map(|l| l.0));
    look::name(&least, "Only items of at least this size");
    let again = gtk::Button::with_label("Count again");
    let options = line();
    options.append(&gtk::Label::new(Some("Only items of at least")));
    options.append(&least);
    options.append(&again);
    page.append(&options);
    let share = gtk::DrawingArea::builder()
        .content_height(10)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    page.append(&share);

    let rows = Rows::new();
    let sel = gtk::SingleSelection::new(Some(rows.clone()));
    let factory = gtk::SignalListItemFactory::new();
    let list = gtk::ListView::new(Some(sel.clone()), Some(factory.clone()));
    look::spoken(&list, "What takes up room, the largest first");
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    for c in ["review", "copies", "usage"] {
        scroll.add_css_class(c);
    }
    page.append(&scroll);

    let clear = gtk::Button::with_mnemonic("_Clear");
    let go = gtk::Button::with_mnemonic("_Move to trash");
    go.add_css_class("destructive-action");
    let foot = label("card-title");
    let hint = label("small");
    hint.set_text("The room is free once the trash is emptied");
    let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
    words.set_hexpand(true);
    words.append(&foot);
    words.append(&hint);
    let last = line();
    last.append(&words);
    last.append(&clear);
    last.append(&go);
    page.append(&last);
    win.set_child(Some(&page));

    let v = Rc::new(View {
        win,
        folder,
        trash: ops::TrashCfg::for_user().home,
        data: crate::data_dir(),
        all: RefCell::default(),
        open: RefCell::default(),
        ticks: RefCell::default(),
        lines: RefCell::default(),
        rows,
        sel,
        bound: RefCell::default(),
        filling: Cell::default(),
        big,
        about,
        least,
        again,
        parts: share,
        foot,
        clear,
        go,
        stop: RefCell::default(),
        looking: Cell::default(),
        round: Cell::default(),
    });

    let own = Rc::downgrade(&v);
    v.parts.set_draw_func(move |_, cr, w, h| {
        if let Some(v) = own.upgrade() {
            v.draw(cr, w, h);
        }
    });
    let own = Rc::downgrade(&v);
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_child(Some(&row()));
        let Some(p) = parts(item) else { return };
        let (v, i) = (own.clone(), item.downgrade());
        let which = move || {
            let v = v.upgrade()?;
            let id = v.at(i.upgrade()?.position())?;
            Some((v, id))
        };
        let w = which.clone();
        p.tick.connect_toggled(move |t| {
            if let Some((v, id)) = w().filter(|(v, _)| !v.filling.get()) {
                v.set(id, t.is_active());
            }
        });
        p.arrow.connect_clicked(move |_| {
            if let Some((v, id)) = which() {
                v.toggle(id, None);
            }
        });
    });
    let own = Rc::downgrade(&v);
    factory.connect_bind(move |_, item| {
        if let (Some(v), Some(item)) = (own.upgrade(), item.downcast_ref::<gtk::ListItem>()) {
            v.fill(item);
            v.bound.borrow_mut().push(item.clone());
        }
    });
    let own = Rc::downgrade(&v);
    factory.connect_unbind(move |_, item| {
        if let (Some(v), Some(item)) = (own.upgrade(), item.downcast_ref::<gtk::ListItem>()) {
            v.bound.borrow_mut().retain(|b| b != item);
        }
    });

    let on = |f: fn(&Rc<View>)| {
        let v = Rc::downgrade(&v);
        move || v.upgrade().iter().for_each(f)
    };
    let f = on(|v| v.lay_out());
    v.least.connect_selected_notify(move |_| f());
    let f = on(|v| match v.looking.get() {
        true => v.halt(),
        false => v.look(),
    });
    v.again.connect_clicked(move |_| f());
    let f = on(|v| {
        v.ticks.borrow_mut().clear();
        v.show();
    });
    v.clear.connect_clicked(move |_| f());
    let (own, a) = (Rc::downgrade(&v), Rc::downgrade(app));
    v.go.connect_clicked(move |_| {
        if let (Some(v), Some(a)) = (own.upgrade(), a.upgrade()) {
            v.trash(&a);
        }
    });
    // Shows it in the window behind this one.
    let (own, a) = (Rc::downgrade(&v), Rc::downgrade(app));
    list.connect_activate(move |_, i| {
        if let (Some(v), Some(a)) = (own.upgrade(), a.upgrade()) {
            if let Some(id) = v.at(i) {
                let path = v.folder.join(v.all.borrow().path(id));
                a.with_pane(|p| p.go_to_item(&path));
            }
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let own = Rc::downgrade(&v);
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(v) = own.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let Some(id) = v.at(v.sel.selected()) else {
            return glib::Propagation::Proceed;
        };
        match key {
            gdk::Key::space => {
                let on = v.ticks.borrow().contains(&id);
                v.set(id, !on);
            }
            gdk::Key::Right => v.toggle(id, Some(true)),
            gdk::Key::Left => v.toggle(id, Some(false)),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    list.add_controller(keys);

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
fn shares_are_readable() {
    assert_eq!(share(547, 1000), (0.547, "54.7%".into()));
    assert_eq!(share(1, 1_000_000).1, "<0.1%");
    assert_eq!(share(0, 0).0, 0.0);
}
