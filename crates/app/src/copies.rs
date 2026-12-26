//! The window with files that have the same contents. Nothing is ticked at first, and of every
//! group one file always stays. Before a file goes to the trash the job compares it once more.
use crate::{batch::items, find::number, look, model::Rows, App};
use gtk::{gdk, gio, glib, prelude::*};
use organizer::visible;
use search::{Ask, Copies, Going, Group};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

const LEAST: [(&str, u64); 6] = [
    ("Any size", 1),
    ("100 KB", 100_000),
    ("1 MB", 1_000_000),
    ("10 MB", 10_000_000),
    ("100 MB", 100_000_000),
    ("1 GB", 1_000_000_000),
];
const TICK: [&str; 3] = [
    "All but the oldest of each",
    "All but the newest of each",
    "All but the shortest path of each",
];
/// The place in a group of the line above its files.
const HEAD: u32 = u32::MAX;

struct View {
    win: gtk::Window,
    folder: PathBuf,
    found: RefCell<Copies>,
    /// For each file of each group whether it is to go.
    ticks: RefCell<Vec<Vec<bool>>>,
    /// Which group and which of its files each row is about.
    lines: RefCell<Vec<(u32, u32)>>,
    rows: Rows,
    sel: gtk::SingleSelection,
    bound: RefCell<Vec<gtk::ListItem>>,
    /// The rows are being written, nobody has ticked anything.
    filling: Cell<bool>,
    big: gtk::Label,
    about: gtk::Label,
    least: gtk::DropDown,
    hidden: gtk::CheckButton,
    again: gtk::Button,
    bar: gtk::ProgressBar,
    foot: gtk::Label,
    tick: gtk::MenuButton,
    clear: gtk::Button,
    go: gtk::Button,
    /// Ends the search that is under way.
    stop: RefCell<Arc<AtomicBool>>,
    looking: Cell<bool>,
    round: Cell<u32>,
}

/// Which file of a group stays. The others may go, except those that would free nothing.
fn ticked(g: &Group, how: usize) -> Vec<bool> {
    let all = || g.files.iter().enumerate();
    let stays = match how {
        0 => all().min_by_key(|(_, f)| f.mtime),
        // The first of several, like above.
        1 => all().rev().max_by_key(|(_, f)| f.mtime),
        _ => all().min_by_key(|(_, f)| f.path.as_os_str().len()),
    };
    let stays = stays.map(|s| s.0);
    all().map(|(i, f)| Some(i) != stays && !f.linked).collect()
}

/// Every ticked file with one that stays. None of a group in which nothing would stay.
fn pairs(folder: &Path, groups: &[Group], ticks: &[Vec<bool>]) -> Vec<(PathBuf, PathBuf)> {
    let mut out = vec![];
    for (g, t) in groups.iter().zip(ticks) {
        let Some(stays) = t.iter().position(|t| !t) else {
            continue;
        };
        let stays = folder.join(&g.files[stays].path);
        let go = g.files.iter().zip(t).filter(|f| *f.1);
        out.extend(go.map(|(f, _)| (folder.join(&f.path), stays.clone())));
    }
    out
}

/// The parts of a row, in the order they are made in.
struct Parts {
    head: gtk::Label,
    line: gtk::Box,
    tick: gtk::CheckButton,
    icon: gtk::Image,
    name: gtk::Label,
    folder: gtk::Label,
    note: gtk::Label,
    date: gtk::Label,
}

fn parts(item: &gtk::ListItem) -> Option<Parts> {
    let all = item.child()?;
    let head = all.first_child().and_downcast()?;
    let line: gtk::Box = all.last_child().and_downcast()?;
    let tick: gtk::CheckButton = line.first_child().and_downcast()?;
    let icon: gtk::Image = tick.next_sibling().and_downcast()?;
    let words = icon.next_sibling()?;
    let note: gtk::Label = words.next_sibling().and_downcast()?;
    Some(Parts {
        head,
        name: words.first_child().and_downcast()?,
        folder: words.last_child().and_downcast()?,
        date: note.next_sibling().and_downcast()?,
        note,
        icon,
        tick,
        line,
    })
}

fn row() -> gtk::Box {
    let label = |class: &str| {
        let l = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        l.add_css_class(class);
        l
    };
    let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
    words.set_hexpand(true);
    words.append(&label("name"));
    words.append(&label("small"));
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let icon = look::icon("");
    icon.set_valign(gtk::Align::Center);
    line.append(&gtk::CheckButton::new());
    line.append(&icon);
    line.append(&words);
    line.append(&label("small"));
    line.append(&label("number"));
    let all = gtk::Box::new(gtk::Orientation::Vertical, 0);
    all.append(&label("card-title"));
    all.append(&line);
    all
}

pub fn size(n: u64) -> glib::GString {
    glib::format_size(n)
}

impl View {
    /// The group and the file of a row, if it is about a file.
    fn at(&self, position: u32) -> Option<(usize, usize)> {
        let (g, f) = *self.lines.borrow().get(position as usize)?;
        (f != HEAD).then_some((g as usize, f as usize))
    }

    /// One of the group has to stay, so the last one can't be ticked.
    fn may(&self, g: usize, f: usize) -> bool {
        let ticks = self.ticks.borrow();
        ticks[g][f] || ticks[g].iter().filter(|t| !**t).count() > 1
    }

    fn set(&self, position: u32, on: bool) {
        if let Some((g, f)) = self.at(position).filter(|(g, f)| self.may(*g, *f)) {
            self.ticks.borrow_mut()[g][f] = on;
        }
        self.show();
    }

    fn fill(&self, item: &gtk::ListItem) {
        let (Some(p), Some(all)) = (parts(item), item.child()) else {
            return;
        };
        let line = self.lines.borrow().get(item.position() as usize).copied();
        let found = self.found.borrow();
        let Some((g, f)) = line else { return };
        let Some(group) = found.groups.get(g as usize) else {
            return;
        };
        p.head.set_visible(f == HEAD);
        p.line.set_visible(f != HEAD);
        if f == HEAD {
            let n = number(group.files.len() as u64);
            let (one, free) = (size(group.size), size(group.spare()));
            let text = format!("{n} copies of {one} each, {free} could be free");
            p.head.set_text(&text);
            return look::spoken(&all, &text);
        }
        let Some(file) = group.files.get(f as usize) else {
            return;
        };
        let (g, f) = (g as usize, f as usize);
        let name = file.path.file_name().unwrap_or_default();
        let folder = file.path.parent().filter(|p| !p.as_os_str().is_empty());
        let folder = folder.map_or("In this folder".into(), |p| visible(p.as_os_str()));
        let name = visible(name);
        let icon = listing::kind(file.path.as_os_str().as_encoded_bytes(), false).1;
        p.icon.set_icon_name(Some(icon));
        p.icon.set_css_classes(&["kind", icon]);
        p.name.set_text(&name);
        p.folder.set_text(&folder);
        let whole = visible(self.folder.join(&file.path).as_os_str());
        // Not on the whole row: it would lie over the box to tick in the next one.
        p.name.set_tooltip_text(Some(&whole));
        p.folder.set_tooltip_text(Some(&whole));
        let date = glib::DateTime::from_unix_local(file.mtime);
        let date = date.and_then(|d| d.format("%Y-%m-%d %H:%M"));
        p.date.set_text(&date.unwrap_or_default());
        let (on, may) = (self.ticks.borrow()[g][f], self.may(g, f));
        let note = match (may, file.linked) {
            (false, _) => "This one stays",
            (_, true) => "Has a hard link, frees nothing",
            _ => "",
        };
        p.note.set_text(note);
        self.filling.set(true);
        p.tick.set_active(on);
        self.filling.set(false);
        p.tick.set_sensitive(may);
        look::spoken(&p.tick, &format!("Move {name} in {folder} to the trash"));
        look::spoken(&all, &format!("{name}, {folder}, {note}"));
    }

    /// Writes the rows on the screen again, and what is ticked.
    fn show(&self) {
        for item in &*self.bound.borrow() {
            self.fill(item);
        }
        let (found, ticks) = (self.found.borrow(), self.ticks.borrow());
        let (mut n, mut free) = (0, 0);
        for (g, t) in found.groups.iter().zip(&*ticks) {
            for (f, _) in g.files.iter().zip(t).filter(|f| *f.1) {
                n += 1;
                free += if f.linked { 0 } else { g.size };
            }
        }
        let ready = !self.looking.get();
        self.go.set_sensitive(ready && n > 0);
        self.clear.set_sensitive(ready && n > 0);
        self.tick.set_sensitive(ready && !found.groups.is_empty());
        self.foot.set_text(&match n {
            0 => "Nothing is ticked".into(),
            n => format!("{} in {}", size(free), files(n)),
        });
    }

    /// Puts what was found into the window.
    fn take(&self, found: Copies) {
        let spare: u64 = found.groups.iter().map(Group::spare).sum();
        let count: usize = found.groups.iter().map(|g| g.files.len()).sum();
        self.big.set_text(&match found.groups.len() {
            0 if found.stopped => "Stopped".into(),
            0 => "No duplicates".into(),
            _ => format!("{} could be free", size(spare)),
        });
        let mut text = match found.groups.len() {
            0 => format!("{} looked at", files(found.looked as usize)),
            n => {
                let s = if n == 1 { "" } else { "s" };
                let n = number(n as u64);
                let looked = files(found.looked as usize);
                format!("{} in {n} group{s}, {looked} looked at", files(count))
            }
        };
        if found.stopped {
            text += ". Stopped early, there may be more";
        }
        if found.limited {
            text += ". This folder has too many files, only a part was compared";
        }
        if found.skipped > 0 {
            let places = items(found.skipped);
            text += &format!(". {places} left out, hold the pointer here to see them");
        }
        self.about.set_text(&text);
        let list = found.list.iter().take(20);
        let list = list.map(|(p, why)| format!("{} {why}", visible(p.as_os_str())));
        let list = list.collect::<Vec<_>>().join("\n");
        self.about
            .set_tooltip_text(Some(&list[..]).filter(|l| !l.is_empty()));
        let mut lines = vec![];
        for (g, group) in found.groups.iter().enumerate() {
            lines.push((g as u32, HEAD));
            lines.extend((0..group.files.len() as u32).map(|f| (g as u32, f)));
        }
        let none = |g: &Group| vec![false; g.files.len()];
        self.ticks.replace(found.groups.iter().map(none).collect());
        let n = lines.len() as u32;
        self.lines.replace(lines);
        self.found.replace(found);
        self.rows.set(n);
        self.show();
    }

    fn halt(&self) {
        self.stop.borrow().store(true, Relaxed);
    }

    /// While it looks, the button beside the options stops it.
    fn busy(&self, on: bool) {
        self.looking.set(on);
        self.bar.set_visible(on);
        self.again.set_label(if on { "Stop" } else { "Look again" });
    }

    fn look(self: &Rc<Self>) {
        self.halt();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(stop.clone());
        let round = self.round.get().wrapping_add(1);
        self.round.set(round);
        self.busy(true);
        self.take(Copies::default());
        self.big.set_text("Looking…");
        self.about.set_text("");
        let going = Arc::new(Going::default());
        let (w, now) = (Rc::downgrade(self), going.clone());
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let w = w.upgrade().filter(|w| w.looking.get());
            let Some(w) = w.filter(|w| w.round.get() == round) else {
                return glib::ControlFlow::Break;
            };
            let (all, read) = (now.all.load(Relaxed), now.read.load(Relaxed));
            let mut text = format!("{} looked at", files(now.looked.load(Relaxed) as usize));
            match all {
                0 => w.bar.pulse(),
                _ => {
                    text += &format!(", compared {} of {}", size(read.min(all)), size(all));
                    w.bar.set_fraction((read as f64 / all as f64).min(1.0));
                }
            }
            w.about.set_text(&text);
            glib::ControlFlow::Continue
        });
        let ask = Ask {
            root: self.folder.clone(),
            hidden: self.hidden.is_active(),
            least: LEAST[self.least.selected() as usize % LEAST.len()].1,
            trash: ops::TrashCfg::for_user().home,
        };
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let done = gio::spawn_blocking(move || search::copies(&ask, &stop, &going)).await;
            let Some(w) = w.upgrade().filter(|w| w.round.get() == round) else {
                return;
            };
            w.busy(false);
            let why = match done {
                Ok(Ok(found)) => return w.take(found),
                Ok(Err(why)) => why,
                Err(_) => "Something went wrong".into(),
            };
            w.show();
            w.big.set_text("Not looked at");
            w.about.set_text(&why);
        });
    }

    fn tick(&self, how: usize) {
        let found = self.found.borrow();
        let new = found.groups.iter().map(|g| ticked(g, how)).collect();
        drop(found);
        self.ticks.replace(new);
        self.show();
    }

    fn trash(&self, app: &Rc<App>) {
        let pairs = pairs(
            &self.folder,
            &self.found.borrow().groups,
            &self.ticks.borrow(),
        );
        if pairs.is_empty() || self.looking.get() {
            return;
        }
        app.tell_added(pairs.len());
        let folder = self.folder.clone();
        app.with_queue(move |q| q.add_copies(&folder, &pairs));
        self.win.close();
    }

    /// Goes to a file in the window behind this one.
    fn go_to(&self, app: &Rc<App>, position: u32) {
        let Some((g, f)) = self.at(position) else {
            return;
        };
        let path = self
            .folder
            .join(&self.found.borrow().groups[g].files[f].path);
        app.with_pane(|p| p.go_to_item(&path));
    }
}

fn files(n: usize) -> String {
    crate::rules::files(n)
}

/// For the folder being shown.
pub fn open(app: &Rc<App>) {
    let Some(folder) = app.current().map(|p| p.path()) else {
        return;
    };
    if remote::split(&folder).is_some() {
        return app.say("On a server duplicates can't be looked for");
    }
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Duplicate files")
        .default_width(820)
        .default_height(620)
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
    let (big, about) = (label("big"), label("dim-label"));
    let place = label("dim-label");
    place.set_text(&format!("In {} and below", visible(folder.as_os_str())));
    page.append(&big);
    page.append(&place);
    page.append(&about);

    let texts = LEAST.map(|l| l.0);
    let least = gtk::DropDown::from_strings(&texts);
    look::name(&least, "Only files of at least this size");
    let hidden = gtk::CheckButton::with_label("Hidden files too");
    let again = gtk::Button::with_label("Look again");
    let options = line();
    options.append(&gtk::Label::new(Some("At least")));
    options.append(&least);
    options.append(&hidden);
    options.append(&again);
    let left_out = label("small");
    left_out.set_hexpand(true);
    left_out.set_xalign(1.0);
    left_out.set_text(&format!("Not in {}", search::LEFT_OUT.join(", ")));
    options.append(&left_out);
    page.append(&options);
    let bar = gtk::ProgressBar::new();
    page.append(&bar);

    let rows = Rows::new();
    let sel = gtk::SingleSelection::new(Some(rows.clone()));
    let factory = gtk::SignalListItemFactory::new();
    let list = gtk::ListView::new(Some(sel.clone()), Some(factory.clone()));
    look::spoken(&list, "Files with the same contents");
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    for c in ["review", "copies"] {
        scroll.add_css_class(c);
    }
    page.append(&scroll);

    let menu = gio::Menu::new();
    for (i, t) in TICK.iter().enumerate() {
        menu.append(Some(t), Some(&format!("copies.tick({i})")));
    }
    let tick = gtk::MenuButton::builder()
        .label("Tick")
        .menu_model(&menu)
        .direction(gtk::ArrowType::Up)
        .build();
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
    for w in [
        tick.upcast_ref::<gtk::Widget>(),
        clear.upcast_ref(),
        go.upcast_ref(),
    ] {
        last.append(w);
    }
    page.append(&last);
    win.set_child(Some(&page));

    let v = Rc::new(View {
        win,
        folder,
        found: RefCell::default(),
        ticks: RefCell::default(),
        lines: RefCell::default(),
        rows,
        sel,
        bound: RefCell::default(),
        filling: Cell::default(),
        big,
        about,
        least,
        hidden,
        again,
        bar,
        foot,
        tick,
        clear,
        go,
        stop: RefCell::default(),
        looking: Cell::default(),
        round: Cell::default(),
    });

    let own = Rc::downgrade(&v);
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_child(Some(&row()));
        let Some(p) = parts(item) else { return };
        let (own, item) = (own.clone(), item.downgrade());
        p.tick.connect_toggled(move |t| {
            if let (Some(v), Some(i)) = (own.upgrade(), item.upgrade()) {
                if !v.filling.get() {
                    v.set(i.position(), t.is_active());
                }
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
    let f = on(View::look);
    v.least.connect_selected_notify(move |_| f());
    let f = on(View::look);
    v.hidden.connect_toggled(move |_| f());
    let f = on(|v| match v.looking.get() {
        true => v.halt(),
        false => v.look(),
    });
    v.again.connect_clicked(move |_| f());
    let f = on(|v| {
        for t in v.ticks.borrow_mut().iter_mut() {
            t.fill(false);
        }
        v.show();
    });
    v.clear.connect_clicked(move |_| f());
    let act = gio::SimpleAction::new("tick", Some(glib::VariantTy::INT32));
    let own = Rc::downgrade(&v);
    act.connect_activate(move |_, how| {
        if let (Some(v), Some(how)) = (own.upgrade(), how.and_then(|h| h.get::<i32>())) {
            v.tick(how as usize);
        }
    });
    let group = gio::SimpleActionGroup::new();
    group.add_action(&act);
    v.win.insert_action_group("copies", Some(&group));
    let both = |f: fn(&Rc<View>, &Rc<App>, u32)| {
        let (v, a) = (Rc::downgrade(&v), Rc::downgrade(app));
        move |i: u32| {
            if let (Some(v), Some(a)) = (v.upgrade(), a.upgrade()) {
                f(&v, &a, i);
            }
        }
    };
    let f = both(|v, a, _| v.trash(a));
    v.go.connect_clicked(move |_| f(0));
    let f = both(|v, a, i| v.go_to(a, i));
    list.connect_activate(move |_, i| f(i));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let own = Rc::downgrade(&v);
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(v) = own.upgrade().filter(|_| key == gdk::Key::space) else {
            return glib::Propagation::Proceed;
        };
        let i = v.sel.selected();
        if let Some((g, f)) = v.at(i) {
            let on = v.ticks.borrow()[g][f];
            v.set(i, !on);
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
fn one_always_stays() {
    let file = |path: &str, mtime, linked| search::Copy {
        path: path.into(),
        mtime,
        linked,
    };
    let g = Group {
        size: 5,
        files: vec![
            file("long/a", 2, false),
            file("b", 3, false),
            file("c", 1, true),
            file("d", 3, false),
        ],
    };
    assert_eq!(ticked(&g, 0), [true, true, false, true]);
    // The linked one is never ticked by itself.
    assert_eq!(ticked(&g, 1), [true, false, false, true]);
    assert_eq!(ticked(&g, 2), [true, false, false, true]);
    let groups = [g.clone(), g];
    let all = pairs(
        Path::new("/x"),
        &groups,
        &[vec![true; 4], ticked(&groups[1], 0)],
    );
    let all: Vec<_> = all.iter().map(|p| (p.0.to_str(), p.1.to_str())).collect();
    let stays = Some("/x/c");
    assert_eq!(
        all,
        [
            (Some("/x/long/a"), stays),
            (Some("/x/b"), stays),
            (Some("/x/d"), stays)
        ]
    );
}
