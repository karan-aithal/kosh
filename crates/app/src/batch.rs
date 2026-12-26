//! The window for renaming many items of one folder. It shows every new name before anything
//! happens; `ops::Ops::rename_many` then does all of them or none.
mod steps;

use crate::{find::number, look, model::Rows, App};
use gtk::{gdk, gio, glib, pango, prelude::*};
use organizer::visible;
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use steps::{plan, Case, How, Old, Part, Place, Plan, Step};

/// After the last key, before the names are worked out again.
const PAUSE: Duration = Duration::from_millis(120);

/// What was read when the window opened.
struct Known {
    folder: PathBuf,
    olds: Vec<Old>,
    others: HashSet<OsString>,
    windows: bool,
}

fn read(folder: PathBuf, items: &[PathBuf]) -> io::Result<Known> {
    use std::os::unix::fs::MetadataExt;
    let mut olds = Vec::with_capacity(items.len());
    for p in items {
        let about = std::fs::symlink_metadata(p)
            .map_err(|e| io::Error::other(format!("“{}”: {}", p.display(), ops::why(&e))))?;
        olds.push(Old {
            name: p.file_name().unwrap_or_default().to_owned(),
            folder: about.is_dir(),
            mtime: about.mtime(),
        });
    }
    let own: HashSet<&OsStr> = olds.iter().map(|o| &*o.name).collect();
    let mut others = HashSet::new();
    for e in std::fs::read_dir(&folder)? {
        let name = e?.file_name();
        if !own.contains(&*name) {
            others.insert(name);
        }
    }
    // FAT, exFAT, NTFS, and what a program of its own reads, as NTFS often is.
    const WINDOWS: [u64; 5] = [0x4d44, 0x2011_bab0, 0x5346_544e, 0x7366_746e, 0x6573_5546];
    let kind = rustix::fs::statfs(&folder)?.f_type as u64;
    Ok(Known {
        windows: WINDOWS.contains(&kind),
        folder,
        olds,
        others,
    })
}

pub fn items(n: usize) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{} item{s}", number(n as u64))
}

/// One of a few, side by side.
#[derive(Clone)]
pub(crate) struct Choice(pub gtk::Box, pub Rc<Vec<gtk::ToggleButton>>);

impl Choice {
    pub fn new(what: &str, texts: &[&str], on: usize) -> Choice {
        let all = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        all.add_css_class("choice");
        look::spoken(&all, what);
        let mut buttons: Vec<gtk::ToggleButton> = vec![];
        for (i, t) in texts.iter().enumerate() {
            let b = gtk::ToggleButton::with_label(t);
            b.set_group(buttons.first());
            b.set_active(i == on);
            b.set_hexpand(true);
            look::spoken(&b, &format!("{what}: {t}"));
            all.append(&b);
            buttons.push(b);
        }
        Choice(all, Rc::new(buttons))
    }

    pub fn get(&self) -> usize {
        self.1.iter().position(|b| b.is_active()).unwrap_or(0)
    }

    pub fn changed(&self, f: &Rc<dyn Fn()>) {
        for b in &*self.1 {
            let f = f.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    f();
                }
            });
        }
    }
}

const KINDS: [&str; 6] = [
    "Replace text",
    "Insert text",
    "Number",
    "Date",
    "Change case",
    "Extension",
];
const DATES: [(&str, &str); 6] = [
    ("2026-12-31", "%Y-%m-%d"),
    ("20261231", "%Y%m%d"),
    ("31-12-2026", "%d-%m-%Y"),
    ("2026-12", "%Y-%m"),
    ("2026", "%Y"),
    ("2026-12-31 23-59-59", "%Y-%m-%d %H-%M-%S"),
];
const BETWEEN: [(&str, &str); 5] = [
    ("Space", " "),
    ("_", "_"),
    ("-", "-"),
    (".", "."),
    ("Nothing", ""),
];

fn field(what: &str, example: &str) -> gtk::Entry {
    let e = gtk::Entry::builder()
        .placeholder_text(example)
        .max_length(1000)
        .hexpand(true)
        .build();
    look::spoken(&e, what);
    e
}

fn list(what: &str, all: &[(&str, &str)]) -> gtk::DropDown {
    let texts: Vec<&str> = all.iter().map(|a| a.0).collect();
    let d = gtk::DropDown::from_strings(&texts);
    look::spoken(&d, what);
    d
}

fn spin(what: &str, least: f64, most: f64, at: f64) -> gtk::SpinButton {
    let s = gtk::SpinButton::with_range(least, most, 1.0);
    s.set_value(at);
    s.set_width_chars(3);
    look::spoken(&s, what);
    s
}

fn titled(what: &str, w: &impl IsA<gtk::Widget>) -> gtk::Box {
    let l = gtk::Label::builder().label(what).xalign(0.0).build();
    l.add_css_class("small");
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.append(&l);
    b.append(w);
    b
}

fn line(all: &[&gtk::Widget]) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    all.iter().for_each(|w| b.append(*w));
    b
}

/// The controls of one kind of step, and how to read them. `f` runs after every change.
fn controls(kind: usize, f: &Rc<dyn Fn()>) -> (gtk::Box, Box<dyn Fn() -> Step>) {
    let all = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let typed = |e: &gtk::Entry| {
        let f = f.clone();
        e.connect_changed(move |_| f());
    };
    let ticked = |c: &gtk::CheckButton| {
        let f = f.clone();
        c.connect_toggled(move |_| f());
    };
    let turned = |s: &gtk::SpinButton| {
        let f = f.clone();
        s.connect_value_changed(move |_| f());
    };
    let picked = |d: &gtk::DropDown| {
        let f = f.clone();
        d.connect_selected_notify(move |_| f());
    };
    let read: Box<dyn Fn() -> Step> = match kind {
        0 => {
            let (find, with) = (field("Find", ""), field("Replace with", ""));
            let part = Choice::new("Look in", &["Name", "Extension", "Both"], 0);
            let tick = gtk::CheckButton::with_label;
            let (case, first) = (tick("Match case"), tick("First match only"));
            let pattern = tick("Regular expression");
            pattern.set_tooltip_text(Some("$1, $2… in “Replace with” stand for groups"));
            let grid = gtk::Grid::builder().column_spacing(12).build();
            grid.attach(&case, 0, 0, 1, 1);
            grid.attach(&first, 1, 0, 1, 1);
            grid.attach(&pattern, 0, 1, 2, 1);
            all.append(&titled("Find", &find));
            all.append(&titled("Replace with", &with));
            all.append(&part.0);
            all.append(&grid);
            [&find, &with].into_iter().for_each(typed);
            [&case, &first, &pattern].into_iter().for_each(ticked);
            part.changed(f);
            Box::new(move || Step::Replace {
                find: find.text().into(),
                with: with.text().into(),
                pattern: pattern.is_active(),
                case: case.is_active(),
                first: first.is_active(),
                part: [Part::Name, Part::Ending, Part::Both][part.get()],
            })
        }
        1 => {
            let text = field("Text to insert", "Text");
            let place = Choice::new("Where", &["Start", "End", "After letter"], 0);
            let after = spin("After how many letters", 1.0, 255.0, 1.0);
            after.set_sensitive(false);
            if let Some(b) = place.1.last() {
                b.bind_property("active", &after, "sensitive").build();
            }
            place.0.set_hexpand(true);
            all.append(&text);
            all.append(&line(&[place.0.upcast_ref(), after.upcast_ref()]));
            typed(&text);
            turned(&after);
            place.changed(f);
            Box::new(move || Step::Insert {
                text: text.text().into(),
                place: match place.get() {
                    0 => Place::Start,
                    1 => Place::End,
                    _ => Place::After(after.value() as usize),
                },
            })
        }
        2 => {
            let place = Choice::new("Where", &["Start", "End", "Replace name"], 1);
            let start = spin("Start at", 0.0, 1e9, 1.0);
            let step = spin("Step", 1.0, 1000.0, 1.0);
            let digits = spin("Digits, 0 for as many as are needed", 0.0, 12.0, 0.0);
            digits.set_tooltip_text(Some("0: as many as are needed"));
            let between = list("Between name and number", &BETWEEN);
            all.append(&place.0);
            all.append(&line(&[
                titled("Start", &start).upcast_ref(),
                titled("Step", &step).upcast_ref(),
                titled("Digits", &digits).upcast_ref(),
            ]));
            all.append(&titled("Separator", &between));
            [&start, &step, &digits].into_iter().for_each(turned);
            picked(&between);
            place.changed(f);
            Box::new(move || Step::Number {
                place: [Some(Place::Start), Some(Place::End), None][place.get()],
                start: start.value() as i64,
                step: step.value() as i64,
                digits: digits.value() as usize,
                between: BETWEEN[between.selected() as usize % BETWEEN.len()]
                    .1
                    .into(),
            })
        }
        3 => {
            let place = Choice::new("Where", &["Start", "End"], 0);
            let format = list("How the date is written", &DATES);
            let between = list("Between name and date", &BETWEEN);
            let hint = gtk::Label::builder()
                .label("The day each item was last changed")
                .xalign(0.0)
                .build();
            hint.add_css_class("small");
            all.append(&hint);
            all.append(&place.0);
            all.append(&line(&[
                titled("Written as", &format).upcast_ref(),
                titled("Separator", &between).upcast_ref(),
            ]));
            [&format, &between].into_iter().for_each(picked);
            place.changed(f);
            Box::new(move || Step::Date {
                format: DATES[format.selected() as usize % DATES.len()].1.into(),
                place: [Place::Start, Place::End][place.get()],
                between: BETWEEN[between.selected() as usize % BETWEEN.len()]
                    .1
                    .into(),
            })
        }
        4 => {
            let case = Choice::new("Case", &["lower", "UPPER", "Title", "Sentence"], 0);
            all.append(&case.0);
            case.changed(f);
            Box::new(move || {
                Step::Case([Case::Lower, Case::Upper, Case::Title, Case::Sentence][case.get()])
            })
        }
        _ => {
            let how = Choice::new(
                "Extension",
                &["Change", "Add", "Remove", "lower", "UPPER"],
                0,
            );
            let to = field("New extension", "Such as: jpg");
            let only = field("Only files that end in", "All files, or such as: jpeg, png");
            let new = titled("New extension", &to);
            for b in &how.1[2..] {
                let flags = glib::BindingFlags::INVERT_BOOLEAN;
                b.bind_property("active", &new, "sensitive")
                    .flags(flags)
                    .build();
            }
            all.append(&how.0);
            all.append(&new);
            all.append(&titled("Only files that end in", &only));
            [&to, &only].into_iter().for_each(typed);
            how.changed(f);
            Box::new(move || Step::Ending {
                only: only.text().into(),
                how: match how.get() {
                    0 => How::Set(to.text().into()),
                    1 => How::Add(to.text().into()),
                    2 => How::Remove,
                    3 => How::Lower,
                    _ => How::Upper,
                },
            })
        }
    };
    (all, read)
}

/// One step in the window.
struct Card {
    all: gtk::Box,
    kind: usize,
    number: gtk::Label,
    on: gtk::Switch,
    up: gtk::Button,
    down: gtk::Button,
    remove: gtk::Button,
    wrong: gtk::Label,
    read: Box<dyn Fn() -> Step>,
}

struct Win {
    win: gtk::Window,
    known: Arc<Known>,
    list: gtk::Box,
    cards: RefCell<Vec<Rc<Card>>>,
    plan: RefCell<Plan>,
    /// Which items are in the list on the right.
    shown: RefCell<Vec<u32>>,
    rows: Rows,
    /// Those on the screen, which are written again after every change.
    bound: RefCell<Vec<gtk::ListItem>>,
    filter: Choice,
    line: gtk::Label,
    go: gtk::Button,
    /// Grows with every change, so that a late answer is not shown.
    round: Cell<u32>,
}

/// Where two names differ: after so many bytes, up to so many before the end.
fn differs(a: &str, b: &str) -> (usize, usize) {
    let same = a.chars().zip(b.chars()).take_while(|(x, y)| x == y);
    let start: usize = same.map(|c| c.0.len_utf8()).sum();
    let ends = a[start..].chars().rev().zip(b[start..].chars().rev());
    let same = ends.take_while(|(x, y)| x == y);
    (start, same.map(|c| c.0.len_utf8()).sum())
}

/// Marks what goes and what is new, by more than colour.
fn mark(l: &gtk::Label, text: &str, (start, end): (usize, usize), new: bool) {
    l.set_text(text);
    let attrs = pango::AttrList::new();
    let add = |mut a: pango::Attribute| {
        a.set_start_index(start as u32);
        a.set_end_index((text.len() - end) as u32);
        attrs.insert(a);
    };
    if start + end < text.len() {
        let name = if new { "accent" } else { "red" };
        if let Some(c) = l.style_context().lookup_color(name) {
            let part = |v: f32| (v * 65535.0) as u16;
            let (r, g, b) = (part(c.red()), part(c.green()), part(c.blue()));
            add(pango::AttrColor::new_background(r, g, b).into());
            add(pango::AttrInt::new_background_alpha(10_000).into());
        }
        add(match new {
            true => pango::AttrInt::new_weight(pango::Weight::Bold).into(),
            false => pango::AttrInt::new_strikethrough(true).into(),
        });
    }
    l.set_attributes(Some(&attrs));
    l.set_tooltip_text(Some(text));
}

/// Two names beside each other, and below the new one what is wrong with it.
fn row() -> gtk::Box {
    let name = || {
        gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::Middle)
            // Both get the same width.
            .width_chars(1)
            .max_width_chars(1)
            .hexpand(true)
            .build()
    };
    let right = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let problem = name();
    problem.add_css_class("problem");
    problem.add_css_class("small");
    right.append(&name());
    right.append(&problem);
    let arrow = look::icon("fm-arrow-right-symbolic");
    arrow.add_css_class("dim-label");
    line(&[name().upcast_ref(), arrow.upcast_ref(), right.upcast_ref()])
}

impl Win {
    fn changed(self: &Rc<Self>) -> Rc<dyn Fn()> {
        let w = Rc::downgrade(self);
        Rc::new(move || w.upgrade().iter().for_each(|w| w.soon()))
    }

    fn add(self: &Rc<Self>, kind: usize) {
        let f = self.changed();
        let (body, read) = controls(kind, &f);
        let number = gtk::Label::new(None);
        number.add_css_class("step-number");
        let title = gtk::Label::builder()
            .label(KINDS[kind])
            .xalign(0.0)
            .hexpand(true)
            .build();
        title.add_css_class("card-title");
        let on = gtk::Switch::builder()
            .active(true)
            .valign(gtk::Align::Center)
            .build();
        look::spoken(&on, &format!("Use this step: {}", KINDS[kind]));
        let up = look::button("fm-arrow-up-symbolic", "Earlier", "");
        let down = look::button("fm-arrow-down-symbolic", "Later", "");
        let remove = look::button("fm-trash-2-symbolic", "Remove this step", "");
        let wrong = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(30)
            .visible(false)
            .build();
        wrong.add_css_class("problem");
        let all = gtk::Box::new(gtk::Orientation::Vertical, 8);
        all.add_css_class("step");
        all.append(&line(&[
            number.upcast_ref(),
            title.upcast_ref(),
            on.upcast_ref(),
            up.upcast_ref(),
            down.upcast_ref(),
            remove.upcast_ref(),
        ]));
        all.append(&body);
        all.append(&wrong);
        on.bind_property("active", &body, "sensitive").build();
        on.connect_active_notify(move |_| f());
        let card = Rc::new(Card {
            all,
            kind,
            number,
            on,
            up,
            down,
            remove,
            wrong,
            read,
        });
        let act = |b: &gtk::Button, what: fn(&Win, usize)| {
            let (w, c) = (Rc::downgrade(self), Rc::downgrade(&card));
            b.connect_clicked(move |_| {
                let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                    return;
                };
                let at = w.cards.borrow().iter().position(|x| Rc::ptr_eq(x, &c));
                if let Some(i) = at {
                    what(&w, i);
                    w.number();
                    w.soon();
                }
            });
        };
        act(&card.up, |w, i| w.swap(i.saturating_sub(1)));
        act(&card.down, |w, i| w.swap(i));
        act(&card.remove, |w, i| {
            let gone = w.cards.borrow_mut().remove(i);
            w.list.remove(&gone.all);
        });
        self.list.append(&card.all);
        body.child_focus(gtk::DirectionType::TabForward);
        self.cards.borrow_mut().push(card);
        self.number();
        self.soon();
    }

    /// The step at `i` and the one after it change places.
    fn swap(&self, i: usize) {
        let mut cards = self.cards.borrow_mut();
        if i + 1 < cards.len() {
            cards.swap(i, i + 1);
            self.list
                .reorder_child_after(&cards[i + 1].all, Some(&cards[i].all));
        }
    }

    fn number(&self) {
        let cards = self.cards.borrow();
        for (i, c) in cards.iter().enumerate() {
            c.number.set_text(&(i + 1).to_string());
            look::spoken(&c.all, &format!("Step {}: {}", i + 1, KINDS[c.kind]));
            c.up.set_sensitive(i > 0);
            c.down.set_sensitive(i + 1 < cards.len());
        }
    }

    /// Until the new names are there the button is off: what it does is what is shown.
    fn soon(self: &Rc<Self>) {
        let round = self.round.get().wrapping_add(1);
        self.round.set(round);
        self.go.set_sensitive(false);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(PAUSE, move || {
            if let Some(w) = w.upgrade().filter(|w| w.round.get() == round) {
                w.work_out(round);
            }
        });
    }

    fn work_out(self: &Rc<Self>, round: u32) {
        let cards: Vec<_> = self.cards.borrow().clone();
        let used: Vec<_> = cards.into_iter().filter(|c| c.on.is_active()).collect();
        let steps: Vec<Step> = used.iter().map(|c| (c.read)()).collect();
        let (known, w) = (self.known.clone(), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                plan(&steps, &known.olds, &known.others, known.windows)
            });
            let done = work.await;
            let Some(w) = w.upgrade().filter(|w| w.round.get() == round) else {
                return;
            };
            let Ok(plan) = done else {
                return w.line.set_text("The new names could not be worked out");
            };
            for c in &*w.cards.borrow() {
                let at = used.iter().position(|u| Rc::ptr_eq(u, c));
                let why = plan.wrong.iter().find(|x| Some(x.0) == at);
                c.wrong.set_visible(why.is_some());
                c.wrong.set_text(why.map_or("", |x| &x.1));
            }
            w.plan.replace(plan);
            w.show();
        });
    }

    /// Fills the list on the right, and says how many change.
    fn show(&self) {
        let (count, change, bad) = {
            let plan = self.plan.borrow();
            let all = 0..plan.rows.len() as u32;
            let new = |i: &u32| plan.rows[*i as usize].new.is_some();
            let bad = |i: &u32| plan.rows[*i as usize].problem.is_some();
            let counts = [
                all.len(),
                all.clone().filter(new).count(),
                all.clone().filter(bad).count(),
            ];
            let words = ["All", "Renamed", "Problems"];
            for ((b, word), n) in self.filter.1.iter().zip(words).zip(counts) {
                let text = format!("{word} {}", number(n as u64));
                b.set_label(&text);
                look::spoken(b, &text);
            }
            let shown: Vec<u32> = match self.filter.get() {
                0 => all.collect(),
                1 => all.filter(new).collect(),
                _ => all.filter(bad).collect(),
            };
            let n = shown.len() as u32;
            self.shown.replace(shown);
            let ready = counts[1] > 0 && counts[2] == 0 && plan.wrong.is_empty();
            self.go.set_sensitive(ready);
            (n, counts[1], counts[2])
        };
        self.rows.set(count);
        for item in &*self.bound.borrow() {
            self.fill(item);
        }
        let same = self.known.olds.len() - change;
        let mut text = format!("{} unchanged", number(same as u64));
        if bad > 0 {
            text = format!("{text}. First solve the problems of {}", items(bad));
        }
        self.line.set_text(&text);
        self.go.set_label(&format!("_Rename {}", items(change)));
    }

    fn fill(&self, item: &gtk::ListItem) {
        let (shown, plan) = (self.shown.borrow(), self.plan.borrow());
        let i = shown.get(item.position() as usize).map(|i| *i as usize);
        let (Some(i), Some(all)) = (i, item.child()) else {
            return;
        };
        let (Some(row), Some(old)) = (plan.rows.get(i), self.known.olds.get(i)) else {
            return;
        };
        let label = |w: Option<gtk::Widget>| w.and_downcast::<gtk::Label>();
        let right = all.last_child();
        let (Some(a), Some(b), Some(why)) = (
            label(all.first_child()),
            label(right.as_ref().and_then(|r| r.first_child())),
            label(right.as_ref().and_then(|r| r.last_child())),
        ) else {
            return;
        };
        let was = visible(&old.name);
        let new = row.new.as_ref().map(|n| visible(OsStr::new(n)));
        let new = new.unwrap_or_else(|| was.clone());
        let (start, end) = differs(&was, &new);
        mark(&a, &was, (start, end), false);
        mark(&b, &new, (start, end), true);
        match row.new {
            Some(_) => b.remove_css_class("dim-label"),
            None => b.add_css_class("dim-label"),
        }
        why.set_visible(row.problem.is_some());
        why.set_text(row.problem.unwrap_or(""));
        why.set_tooltip_text(row.problem);
        let tail = row.problem.map_or(String::new(), |p| format!(". {p}"));
        let said = match row.new {
            Some(_) => format!("{was}, new name {new}{tail}"),
            None => format!("{was}, unchanged{tail}"),
        };
        look::spoken(&all, &said);
    }

    fn rename(self: &Rc<Self>, app: &Rc<App>) {
        if !self.go.is_sensitive() {
            return;
        }
        self.go.set_sensitive(false);
        self.line.set_text("Renaming…");
        let plan = self.plan.borrow();
        let new = plan.rows.iter().zip(&self.known.olds);
        let new: Vec<(OsString, OsString)> = new
            .filter_map(|(r, o)| Some((o.name.clone(), r.new.as_ref()?.into())))
            .collect();
        let (known, quick) = (self.known.clone(), app.quick.clone());
        let (w, app) = (self.clone(), app.clone());
        // A change after this must not turn the button on again.
        w.list.set_sensitive(false);
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                let mut ops = quick.lock().unwrap_or_else(|e| e.into_inner());
                ops.rename_many(&known.folder, &new)
            });
            let done = work.await;
            let why = match done {
                Ok(Ok(n)) => {
                    w.win.close();
                    app.say(&format!(
                        "Renamed {}. Undo brings the old names back",
                        items(n)
                    ));
                    return app.reload_all();
                }
                Ok(Err(e)) => ops::why(&e),
                Err(_) => "something went wrong, see the history".into(),
            };
            w.list.set_sensitive(true);
            w.go.set_sensitive(true);
            w.line.set_text(&format!("Not renamed: {why}"));
            app.reload_all();
            if !w.win.is_visible() {
                app.say(&format!("Not renamed: {why}"));
            }
        });
    }
}

/// For the selected items of the folder being shown.
pub fn open(app: &Rc<App>, folder: Option<PathBuf>, sel: Vec<PathBuf>) {
    let Some(folder) = folder else {
        return app.say("Select items of one folder only");
    };
    if remote::split(Path::new(&folder)).is_some() {
        return app.say("On a server only one item can be renamed at a time");
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(move || read(folder, &sel)).await {
            Ok(Ok(k)) => show(&app, k),
            Ok(Err(e)) => app.say(&format!("Can't rename: {}", ops::why(&e))),
            Err(_) => app.say("The items could not be read"),
        }
    });
}

fn show(app: &Rc<App>, known: Known) {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .modal(true)
        .title(format!("Rename {}", items(known.olds.len())))
        .default_width(1000)
        .default_height(640)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.add_css_class("props");
    page.add_css_class("batch");

    let list = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let menu = gio::Menu::new();
    for (i, k) in KINDS.iter().enumerate() {
        menu.append(Some(k), Some(&format!("batch.add({i})")));
    }
    let inside = line(&[
        look::icon("fm-plus-symbolic").upcast_ref(),
        gtk::Label::new(Some("Add a step")).upcast_ref(),
    ]);
    inside.set_halign(gtk::Align::Center);
    let add = gtk::MenuButton::builder()
        .child(&inside)
        .menu_model(&menu)
        .build();
    look::spoken(&add, "Add a step");
    let steps = gtk::Box::new(gtk::Orientation::Vertical, 10);
    // Room for the scroll bar.
    steps.set_margin_end(12);
    steps.append(&list);
    steps.append(&add);
    let left = gtk::ScrolledWindow::builder()
        .child(&steps)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .width_request(360)
        // Or what is inside makes it as wide as the names.
        .hexpand(false)
        .vexpand(true)
        .build();

    let filter = Choice::new("Show", &["All", "Renamed", "Problems"], 0);
    filter.0.set_halign(gtk::Align::Start);
    let head = |t: &str| {
        let l = gtk::Label::builder()
            .label(t)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .width_chars(1)
            .max_width_chars(1)
            .build();
        l.add_css_class("card-title");
        l
    };
    let heads = line(&[
        head("Current name").upcast_ref(),
        // As wide as the arrow below.
        gtk::Box::builder().width_request(16).build().upcast_ref(),
        head("New name").upcast_ref(),
    ]);
    heads.add_css_class("heads");
    let factory = gtk::SignalListItemFactory::new();
    let rows = Rows::new();
    let names = gtk::ListView::new(
        Some(gtk::SingleSelection::new(Some(rows.clone()))),
        Some(factory.clone()),
    );
    look::spoken(&names, "Current and new names");
    let names = gtk::ScrolledWindow::builder()
        .child(&names)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    names.add_css_class("review");
    names.add_css_class("frame");
    let right = gtk::Box::new(gtk::Orientation::Vertical, 8);
    right.set_hexpand(true);
    for w in [
        filter.0.upcast_ref::<gtk::Widget>(),
        heads.upcast_ref(),
        names.upcast_ref(),
    ] {
        right.append(w);
    }
    page.append(&line(&[left.upcast_ref(), right.upcast_ref()]));

    let status = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .max_width_chars(60)
        .build();
    let cancel = gtk::Button::with_mnemonic("_Cancel");
    let go = gtk::Button::with_mnemonic("_Rename");
    go.add_css_class("suggested-action");
    go.set_tooltip_text(Some("Ctrl+Enter"));
    go.set_sensitive(false);
    page.append(&line(&[
        status.upcast_ref(),
        cancel.upcast_ref(),
        go.upcast_ref(),
    ]));
    win.set_child(Some(&page));

    let w = Rc::new(Win {
        win,
        known: Arc::new(known),
        list,
        cards: RefCell::default(),
        plan: RefCell::default(),
        shown: RefCell::default(),
        rows,
        bound: RefCell::default(),
        filter,
        line: status,
        go,
        round: Cell::default(),
    });

    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            item.set_child(Some(&row()));
        }
    });
    let own = Rc::downgrade(&w);
    factory.connect_bind(move |_, item| {
        if let (Some(w), Some(item)) = (own.upgrade(), item.downcast_ref::<gtk::ListItem>()) {
            w.fill(item);
            w.bound.borrow_mut().push(item.clone());
        }
    });
    let own = Rc::downgrade(&w);
    factory.connect_unbind(move |_, item| {
        if let (Some(w), Some(item)) = (own.upgrade(), item.downcast_ref::<gtk::ListItem>()) {
            w.bound.borrow_mut().retain(|b| b != item);
        }
    });

    let act = gio::SimpleAction::new("add", Some(glib::VariantTy::INT32));
    let own = Rc::downgrade(&w);
    let down = left.vadjustment();
    act.connect_activate(move |_, kind| {
        let kind = kind.and_then(|k| k.get::<i32>());
        if let (Some(w), Some(k)) = (own.upgrade(), kind) {
            w.add((k as usize).min(KINDS.len() - 1));
            // To the new one, once it has its place.
            let down = down.clone();
            glib::timeout_add_local_once(Duration::from_millis(60), move || {
                down.set_value(down.upper());
            });
        }
    });
    let group = gio::SimpleActionGroup::new();
    group.add_action(&act);
    w.win.insert_action_group("batch", Some(&group));

    let own = Rc::downgrade(&w);
    let f: Rc<dyn Fn()> = Rc::new(move || own.upgrade().iter().for_each(|w| w.show_filter()));
    w.filter.changed(&f);
    let own = w.win.downgrade();
    cancel.connect_clicked(move |_| own.upgrade().iter().for_each(|w| w.close()));
    let (a, own) = (Rc::downgrade(app), Rc::downgrade(&w));
    let go = move || {
        if let (Some(a), Some(w)) = (a.upgrade(), own.upgrade()) {
            w.rename(&a);
        }
    };
    let f = go.clone();
    w.go.connect_clicked(move |_| f());
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, state| {
        let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
        if enter && state.contains(gdk::ModifierType::CONTROL_MASK) {
            go();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.win.add_controller(keys);

    w.win.present();
    w.add(0);
    // Kept until the window closes.
    let own = RefCell::new(Some(w.clone()));
    w.win.connect_close_request(move |_| {
        own.take();
        glib::Propagation::Proceed
    });
}

impl Win {
    /// Another filter. While new names are being worked out they show it themselves.
    fn show_filter(&self) {
        let ready = self.go.is_sensitive();
        self.show();
        let changing = !ready && self.go.is_sensitive();
        if changing {
            self.go.set_sensitive(false);
        }
    }
}

#[test]
fn what_differs() {
    assert_eq!(differs("IMG_1.jpg", "2026.jpg"), (0, 4));
    assert_eq!(differs("a.jpeg", "a.jpg"), (4, 1));
    assert_eq!(differs("aa", "aaa"), (2, 0));
    assert_eq!(differs("ä", "ö"), (0, 0));
    assert_eq!(differs("a", "a"), (1, 0));
}

/// What is shown is what happens: random steps on random names, then the names on the drive are
/// compared with the plan, and undo brings the old ones back.
#[test]
fn preview_equals_result() {
    let work = std::env::temp_dir().join(format!("batch-{}", std::process::id()));
    let dir = work.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = ops::TrashCfg {
        home: work.join("trash"),
        uid: 1,
    };
    let (mut ops, _) = ops::Ops::open(&work.join("j.db"), cfg).unwrap();
    let mut seed = 7u64;
    let mut any = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let see = || {
        let all = std::fs::read_dir(&dir).unwrap().map(|e| {
            let p = e.unwrap().path();
            let was = std::fs::read_to_string(&p).unwrap();
            (was, p.file_name().unwrap().to_str().unwrap().to_owned())
        });
        all.collect::<std::collections::BTreeMap<_, _>>()
    };
    let bits = ["a", "b", "A", "1", "2", ".", " ", "é", "tar", "jpg", "-"];
    let (mut done, mut refused) = (0, 0);
    for _ in 0..400 {
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::create_dir(&dir).unwrap();
        for _ in 0..1 + any(12) {
            let name: String = (0..1 + any(4)).map(|_| bits[any(bits.len())]).collect();
            if name.trim_matches('.').is_empty() {
                continue;
            }
            std::fs::write(dir.join(&name), &name).unwrap();
        }
        let old = see();
        let pick: Vec<PathBuf> = old
            .keys()
            .filter(|_| any(4) > 0)
            .map(|n| dir.join(n))
            .collect();
        let known = read(dir.clone(), &pick).unwrap();
        let mut steps = vec![];
        for _ in 0..1 + any(3) {
            let text = bits[any(bits.len())].to_owned();
            let place = [Place::Start, Place::End, Place::After(any(4))][any(3)];
            steps.push(match any(6) {
                0 | 1 => Step::Replace {
                    find: text,
                    with: bits[any(bits.len())].into(),
                    pattern: false,
                    case: any(2) == 0,
                    first: any(2) == 0,
                    part: [Part::Name, Part::Ending, Part::Both][any(3)],
                },
                2 => Step::Insert { text, place },
                3 => Step::Number {
                    place: [Some(place), None][any(2)],
                    start: 1,
                    step: 1,
                    digits: any(3),
                    between: text,
                },
                4 => Step::Case([Case::Lower, Case::Upper, Case::Title][any(3)]),
                _ => Step::Ending {
                    only: ["", "jpg"][any(2)].into(),
                    how: [How::Set(text), How::Remove, How::Lower, How::Upper][any(4)].clone(),
                },
            });
        }
        let plan = plan(&steps, &known.olds, &known.others, known.windows);
        let mut want = old.clone();
        let mut pairs = vec![];
        for (r, o) in plan.rows.iter().zip(&known.olds) {
            if let Some(new) = &r.new {
                want.insert(o.name.to_str().unwrap().into(), new.clone());
                pairs.push((o.name.clone(), new.into()));
            }
        }
        let bad = plan.rows.iter().any(|r| r.problem.is_some());
        let went = ops.rename_many(&dir, &pairs);
        assert_eq!(
            went.is_ok(),
            !bad && !pairs.is_empty(),
            "{steps:?} {old:?} {went:?}"
        );
        if went.is_err() {
            assert_eq!(see(), old);
            refused += 1;
            continue;
        }
        assert_eq!(see(), want, "{steps:?}");
        ops.undo().unwrap();
        assert_eq!(see(), old, "{steps:?}");
        done += 1;
    }
    assert!(done > 100 && refused > 50, "{done} done, {refused} refused");
    std::fs::remove_dir_all(&work).unwrap();
}
