//! The window with the user's own rules for sorting one drive. It shows at once how many files
//! each rule would take. It only keeps the rules: nothing is moved here.
use crate::{
    look, props,
    sorting::{category, drive_of, usual},
    App,
};
use gtk::{gio, glib, prelude::*};
use ops::KeptRule;
use organizer::{in_use, Category, Count, Drive, Found, How, Item, Own, Rule};
use search::Query;
use std::{
    cell::{Cell, RefCell},
    io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

/// After the last key, before the files are counted again.
const PAUSE: Duration = Duration::from_millis(150);

pub struct Known {
    pub drive: Found,
    pub base: PathBuf,
    pub cats: Vec<Category>,
    pub rules: Vec<KeptRule>,
    /// Folders whose files can be counted, and sorted.
    pub places: Vec<PathBuf>,
}

pub fn read(folder: &Path, home: &Path, usual: &[PathBuf], ops: &ops::Ops) -> io::Result<Known> {
    let (drive, base) = drive_of(folder, home).map_err(io::Error::other)?;
    let kept = ops::Sorting::open(ops)?;
    let cats = kept.categories(&drive.uuid)?;
    let cats = cats.into_iter().map(category).collect();
    let rules = kept.rules(&drive.uuid)?;
    let here = folder.strip_prefix(&drive.path).unwrap_or(Path::new(""));
    let mut places = drive.offers(home, usual)?;
    places.retain(|p| p != here);
    // Of the home folder itself nobody sorts the files first.
    let at = if here == base { places.len() } else { 0 };
    places.insert(at, here.to_owned());
    Ok(Known {
        drive,
        base,
        cats,
        rules,
        places,
    })
}

/// As it is shown: without the way to the home folder.
pub fn short(p: &Path, base: &Path) -> String {
    match p.strip_prefix(base).unwrap_or(p) {
        p if p.as_os_str().is_empty() && base == Path::new("") => "The top of this drive".into(),
        p if p.as_os_str().is_empty() => "Home".into(),
        p => p.display().to_string(),
    }
}

/// Sizes, dates and the folder the files come from.
const MORE: [(&str, &str); 5] = [
    ("Smallest size", "10 MB"),
    ("Largest size", "2 GB"),
    ("Changed since", "7 days"),
    ("Changed until", "2026-12-31"),
    ("Only from the folder", "Downloads"),
];

/// One rule in the window.
struct Row {
    all: gtk::Box,
    number: gtk::Label,
    name: gtk::Entry,
    endings: gtk::Entry,
    kind: gtk::DropDown,
    more: [gtk::Entry; 5],
    regex: gtk::CheckButton,
    folder: gtk::DropDown,
    /// In the order of `folder`, without its first line.
    folders: Vec<PathBuf>,
    /// The folder as it was kept, if it is not text and can't be typed.
    from: PathBuf,
    count: gtk::Label,
    up: gtk::Button,
    down: gtk::Button,
    remove: gtk::Button,
}

fn kinds() -> impl Iterator<Item = &'static str> {
    listing::kinds().filter(|k| *k != "Folder")
}

fn entry(name: &str, example: &str, text: &str) -> gtk::Entry {
    let e = gtk::Entry::builder()
        .placeholder_text(example)
        .text(text)
        .max_length(1000)
        .hexpand(true)
        .build();
    look::spoken(&e, name);
    e
}

impl Row {
    fn new(r: &KeptRule, w: &Win) -> Row {
        let [name, endings, kind, least, most, since, until] = &r.words;
        let number = gtk::Label::builder().width_chars(3).xalign(1.0).build();
        number.add_css_class("number");
        let name = entry(
            "What the name has in it. With * or ? it is the whole name",
            "Name has: invoice, or the whole name: *.part",
            name,
        );
        let folders = w
            .known
            .cats
            .iter()
            .map(|c| c.folder.clone())
            .collect::<Vec<_>>();
        let mut texts = vec!["Choose a folder".to_owned()];
        texts.extend(folders.iter().map(|f| short(f, &w.known.base)));
        let texts: Vec<&str> = texts.iter().map(|t| &t[..]).collect();
        let folder = gtk::DropDown::from_strings(&texts);
        folder.set_width_request(190);
        look::name(&folder, "The folder for these files");
        let at = folders.iter().position(|f| *f == r.folder);
        folder.set_selected(at.map_or(0, |i| i as u32 + 1));
        let up = look::button("fm-arrow-up-symbolic", "Earlier", "");
        let down = look::button("fm-arrow-down-symbolic", "Later", "");
        let remove = look::button("fm-x-symbolic", "Remove this rule", "");
        let line = |y: &[&gtk::Widget]| {
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            y.iter().for_each(|w| b.append(*w));
            b
        };
        let first = line(&[
            number.upcast_ref(),
            name.upcast_ref(),
            look::icon("fm-arrow-right-symbolic").upcast_ref(),
            folder.upcast_ref(),
            up.upcast_ref(),
            down.upcast_ref(),
            remove.upcast_ref(),
        ]);

        let endings = entry(
            "Endings of the files",
            "Endings, such as: pdf, jpg",
            endings,
        );
        let texts: Vec<&str> = std::iter::once("Any kind").chain(kinds()).collect();
        let kind_box = gtk::DropDown::from_strings(&texts);
        look::name(&kind_box, "Kind of file");
        let at = kinds().position(|k| k == kind);
        kind_box.set_selected(at.map_or(0, |i| i as u32 + 1));
        let open = gtk::ToggleButton::with_label("More");
        open.set_tooltip_text(Some("Sizes, dates and the folder the files come from"));
        let second = line(&[
            endings.upcast_ref(),
            kind_box.upcast_ref(),
            open.upcast_ref(),
        ]);

        let from = r.from.strip_prefix(&w.known.base).unwrap_or(&r.from);
        let from = from.to_string_lossy();
        let texts = [&least[..], most, since, until, &from];
        let grid = gtk::Grid::builder()
            .row_spacing(6)
            .column_spacing(8)
            .build();
        let mut i = 0;
        let more = MORE.map(|(what, example)| {
            let e = entry(what, example, texts[i]);
            let l = gtk::Label::builder().label(what).xalign(0.0).build();
            let (x, y) = (i as i32 % 2 * 2, i as i32 / 2);
            grid.attach(&l, x, y, 1, 1);
            grid.attach(&e, x + 1, y, 1, 1);
            i += 1;
            e
        });
        let regex = gtk::CheckButton::with_label("The name is a regular expression");
        regex.set_active(r.regex);
        grid.attach(&regex, 2, 2, 2, 1);
        open.set_active(r.regex || texts.iter().any(|t| !t.is_empty()));
        let flags = glib::BindingFlags::SYNC_CREATE;
        open.bind_property("active", &grid, "visible")
            .flags(flags)
            .build();

        let count = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(60)
            .build();
        count.add_css_class("dim-label");
        let all = gtk::Box::new(gtk::Orientation::Vertical, 6);
        all.append(&first);
        for w in [
            second.upcast_ref::<gtk::Widget>(),
            grid.upcast_ref(),
            count.upcast_ref(),
        ] {
            w.set_margin_start(34);
            all.append(w);
        }
        Row {
            all,
            number,
            name,
            endings,
            kind: kind_box,
            more,
            regex,
            folder,
            folders,
            from: r.from.clone(),
            count,
            up,
            down,
            remove,
        }
    }

    fn kept(&self, base: &Path) -> KeptRule {
        let text = |e: &gtk::Entry| e.text().trim().to_owned();
        let chosen = |d: &gtk::DropDown| d.selected().checked_sub(1).map(|i| i as usize);
        let kind = chosen(&self.kind)
            .and_then(|i| kinds().nth(i))
            .unwrap_or("");
        let [least, most, since, until, from] = self.more.each_ref().map(text);
        let was = self.from.strip_prefix(base).unwrap_or(&self.from);
        let from = match &from[..] {
            "" => PathBuf::new(),
            // Unchanged, so with every byte it had.
            t if t == was.to_string_lossy() => self.from.clone(),
            t => base.join(t.trim_end_matches('/')),
        };
        let folder = chosen(&self.folder).and_then(|i| self.folders.get(i).cloned());
        KeptRule {
            folder: folder.unwrap_or_default(),
            from,
            regex: self.regex.is_active(),
            words: [
                text(&self.name),
                text(&self.endings),
                kind.to_owned(),
                least,
                most,
                since,
                until,
            ],
        }
    }

    /// Says what the rule does, or what is wrong with it.
    fn tell(&self, problem: bool, text: &str, examples: &str) {
        match problem {
            true => self.count.add_css_class("problem"),
            false => self.count.remove_css_class("problem"),
        }
        self.count.set_text(text);
        look::spoken(&self.count, text);
        self.count
            .set_tooltip_text(Some(examples).filter(|e| !e.is_empty()));
    }
}

pub fn rule(k: &KeptRule) -> Rule {
    let [text, endings, kind, least, most, since, until] = k.words.clone();
    Rule {
        folder: k.folder.clone(),
        from: k.from.clone(),
        query: Query {
            text,
            regex: k.regex,
            endings,
            kind,
            least,
            most,
            since,
            until,
            ..Query::default()
        },
    }
}

type Groups = Arc<Vec<Vec<Item>>>;

struct Win {
    win: gtk::Window,
    list: gtk::Box,
    known: Known,
    rows: RefCell<Vec<Rc<Row>>>,
    place: gtk::DropDown,
    inside: gtk::CheckButton,
    /// About all rules together, or why nothing is counted.
    line: gtk::Label,
    /// The files that are counted. Nothing while they are looked up.
    groups: RefCell<Option<Groups>>,
    /// Ends the looking up that is under way.
    stop: RefCell<Arc<AtomicBool>>,
    /// Grows with every change, so that a late answer is not shown.
    round: Cell<u32>,
    /// Runs when the rules were saved.
    saved: Rc<dyn Fn()>,
}

pub fn files(n: usize) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{} file{s}", crate::find::number(n as u64))
}

fn said(c: &Count) -> String {
    let before = match c.before {
        0 => String::new(),
        1 => ". 1 more goes to a rule above".into(),
        n => format!(
            ". {} more go to a rule above",
            crate::find::number(n as u64)
        ),
    };
    format!("Takes {}{before}", files(c.files))
}

impl Win {
    fn kept(&self) -> Vec<KeptRule> {
        let rows = self.rows.borrow();
        rows.iter().map(|r| r.kept(&self.known.base)).collect()
    }

    /// Numbers, and which way each rule can go.
    fn number(&self) {
        let rows = self.rows.borrow();
        for (i, r) in rows.iter().enumerate() {
            r.number.set_text(&format!("{}.", i + 1));
            look::spoken(&r.name, &format!("Rule {}: what the name has in it", i + 1));
            r.up.set_sensitive(i > 0);
            r.down.set_sensitive(i + 1 < rows.len());
        }
    }

    fn add(self: &Rc<Self>, k: &KeptRule) -> Rc<Row> {
        let row = Rc::new(Row::new(k, self));
        self.list.append(&row.all);
        self.rows.borrow_mut().push(row.clone());
        let again = |w: &Rc<Win>| {
            let w = Rc::downgrade(w);
            move || w.upgrade().iter().for_each(|w| w.count_soon())
        };
        for e in [&row.name, &row.endings].into_iter().chain(&row.more) {
            let f = again(self);
            e.connect_changed(move |_| f());
        }
        for d in [&row.kind, &row.folder] {
            let f = again(self);
            d.connect_selected_notify(move |_| f());
        }
        let f = again(self);
        row.regex.connect_toggled(move |_| f());
        let act = |b: &gtk::Button, what: fn(&Win, usize)| {
            let (w, r) = (Rc::downgrade(self), Rc::downgrade(&row));
            b.connect_clicked(move |_| {
                let (Some(w), Some(r)) = (w.upgrade(), r.upgrade()) else {
                    return;
                };
                let at = w.rows.borrow().iter().position(|x| Rc::ptr_eq(x, &r));
                if let Some(i) = at {
                    what(&w, i);
                    w.number();
                    w.count_soon();
                }
            });
        };
        act(&row.up, |w, i| w.swap(i.saturating_sub(1)));
        act(&row.down, |w, i| w.swap(i));
        act(&row.remove, |w, i| {
            let gone = w.rows.borrow_mut().remove(i);
            w.list.remove(&gone.all);
        });
        self.number();
        row
    }

    /// The rule at `i` and the one after it change places.
    fn swap(&self, i: usize) {
        let mut rows = self.rows.borrow_mut();
        if i + 1 < rows.len() {
            rows.swap(i, i + 1);
            self.list
                .reorder_child_after(&rows[i + 1].all, Some(&rows[i].all));
        }
    }

    fn next(&self) -> u32 {
        self.round.set(self.round.get().wrapping_add(1));
        self.round.get()
    }

    fn count_soon(self: &Rc<Self>) {
        let (round, w) = (self.next(), Rc::downgrade(self));
        glib::timeout_add_local_once(PAUSE, move || {
            if let Some(w) = w.upgrade().filter(|w| w.round.get() == round) {
                w.count(round);
            }
        });
    }

    fn count(self: &Rc<Self>, round: u32) {
        let Some(groups) = self.groups.borrow().clone() else {
            return;
        };
        let (kept, cats) = (self.kept(), self.known.cats.clone());
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                let rules: Vec<_> = kept.iter().map(rule).collect();
                let own = Own::new(&rules, &cats);
                let mut bad = vec![None; rules.len()];
                own.problems()
                    .for_each(|(i, p)| bad[i] = Some(p.to_owned()));
                let all: usize = groups.iter().map(Vec::len).sum();
                (own.count(&groups), bad, all)
            });
            let (Ok((counts, bad, all)), Some(w)) = (work.await, w.upgrade()) else {
                return;
            };
            if w.round.get() != round {
                return;
            }
            for ((r, c), bad) in w.rows.borrow().iter().zip(&counts).zip(bad) {
                match bad {
                    // Nobody has done anything wrong in a new one.
                    Some(why) => r.tell(r.kept(&w.known.base) != KeptRule::default(), &why, ""),
                    None => r.tell(false, &said(c), &c.examples.join("\n")),
                }
            }
            let taken: usize = counts.iter().map(|c| c.files).sum();
            let text = match all {
                0 => "There are no files to sort here".into(),
                n => format!(
                    "Your rules take {} of {}",
                    crate::find::number(taken as u64),
                    files(n)
                ),
            };
            w.line.set_text(&text);
        });
    }

    /// Looks up the files of the chosen folder. Reads names, sizes and dates only.
    fn look(self: &Rc<Self>) {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(stop.clone()).store(true, Relaxed);
        self.groups.replace(None);
        self.next();
        self.line.set_text("Looking at the files…");
        let Some(folder) = self
            .known
            .places
            .get(self.place.selected() as usize)
            .cloned()
        else {
            return;
        };
        let (path, inside) = (self.known.drive.path.clone(), self.inside.is_active());
        let (home, own) = (glib::home_dir(), stop.clone());
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                let how = How {
                    inside,
                    home: home.strip_prefix(&path).ok(),
                    now: crate::unix_now() as i64,
                    in_use: &in_use(&path),
                };
                Drive::open(&path)?.scan(&folder, &how, &stop)
            });
            let done = work.await;
            // Another folder was chosen since, or the window closed.
            let Some(w) = w.upgrade().filter(|_| !own.load(Relaxed)) else {
                return;
            };
            match done {
                Ok(Ok(found)) => {
                    w.groups.replace(Some(Arc::new(found.groups)));
                    let round = w.next();
                    w.count(round);
                }
                Ok(Err(e)) => w.not_counted(&e.to_string()),
                Err(_) => w.not_counted("The files could not be read"),
            }
        });
    }

    fn not_counted(&self, why: &str) {
        self.line
            .set_text(&format!("Nothing is counted here: {why}"));
        self.rows
            .borrow()
            .iter()
            .for_each(|r| r.tell(false, "", ""));
    }

    fn save(self: &Rc<Self>, app: &Rc<App>) {
        let kept = self.kept();
        let (cats, drive) = (self.known.cats.clone(), self.known.drive.uuid.clone());
        let (quick, app, w) = (app.quick.clone(), Rc::downgrade(app), Rc::downgrade(self));
        let n = kept.len();
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                let rules: Vec<_> = kept.iter().map(rule).collect();
                if let Some((i, why)) = Own::new(&rules, &cats).problems().next() {
                    return Err((Some(i), why.to_owned()));
                }
                let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
                ops.and_then(|o| ops::Sorting::open(&o)?.set_rules(&drive, &kept))
                    .map_err(|e| (None, format!("The rules were not saved: {e}")))
            });
            let done = work.await;
            let (Some(app), Some(w)) = (app.upgrade(), w.upgrade()) else {
                return;
            };
            let (row, why) = match done {
                Ok(Ok(())) => {
                    w.win.close();
                    (w.saved)();
                    let s = if n == 1 { "" } else { "s" };
                    return app.say(&format!("Saved. {n} rule{s} for sorting"));
                }
                Ok(Err(e)) => e,
                Err(_) => (None, "The rules were not saved".into()),
            };
            let row = row.and_then(|i| w.rows.borrow().get(i).cloned());
            match row {
                Some(r) => {
                    r.tell(true, &why, "");
                    r.name.grab_focus();
                }
                None => w.line.set_text(&why),
            }
        });
    }
}

/// For the drive that the folder being shown is on.
pub fn open(app: &Rc<App>) {
    let Some(folder) = app.current().map(|p| p.path()) else {
        return;
    };
    open_for(app, folder, app.win.upcast_ref(), None, Rc::new(|| ()));
}

/// Over the window `over`, with one more rule to begin with. `saved` runs when they were saved.
pub fn open_for(
    app: &Rc<App>,
    folder: PathBuf,
    over: &gtk::Window,
    more: Option<KeptRule>,
    saved: Rc<dyn Fn()>,
) {
    if remote::split(&folder).is_some() {
        return app.say("Files on a server can't be sorted");
    }
    let over = over.clone();
    let usual: Vec<_> = usual().into_iter().map(|u| u.0).collect();
    let (home, quick, app) = (glib::home_dir(), app.quick.clone(), app.clone());
    glib::spawn_future_local(async move {
        let work = gio::spawn_blocking(move || {
            let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
            read(&folder, &home, &usual, &ops?)
        });
        match work.await {
            Ok(Ok(k)) if k.cats.is_empty() => {
                crate::sorting::open(&app);
                app.say("First choose the folders to sort into. Then rules can use them");
            }
            Ok(Ok(k)) => show(&app, k, &over, more, saved),
            Ok(Err(e)) => app.say(&e.to_string()),
            Err(_) => app.say("The rules could not be read"),
        }
    });
}

fn show(
    app: &Rc<App>,
    known: Known,
    over: &gtk::Window,
    more: Option<KeptRule>,
    saved: Rc<dyn Fn()>,
) {
    let win = gtk::Window::builder()
        .transient_for(over)
        .modal(true)
        .title("Rules for sorting")
        .default_width(720)
        .default_height(600)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.add_css_class("props");
    let head = props::text("Your rules for sorting");
    head.add_css_class("state-title");
    let hint =
        props::text("The first rule that fits a file decides where it goes. Nothing is moved now.");
    hint.add_css_class("dim-label");
    for l in [&head, &hint] {
        l.set_selectable(false);
        page.append(l);
    }
    let list = gtk::Box::new(gtk::Orientation::Vertical, 18);
    // Room for the scroll bar.
    list.set_margin_end(12);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    page.append(&scroll);

    let places: Vec<_> = known.places.iter().map(|p| short(p, &known.base)).collect();
    let places: Vec<&str> = places.iter().map(|p| &p[..]).collect();
    let place = gtk::DropDown::from_strings(&places);
    look::name(&place, "The folder whose files are counted");
    let inside = gtk::CheckButton::with_label("and folders inside");
    let line = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .max_width_chars(40)
        .build();
    let about = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    about.append(&gtk::Label::new(Some("Count in")));
    about.append(&place);
    about.append(&inside);
    about.append(&line);
    page.append(&about);

    let button = |text: &str| gtk::Button::with_mnemonic(text);
    let (add, cancel, save) = (button("_Add a rule"), button("_Cancel"), button("_Save"));
    save.add_css_class("suggested-action");
    add.set_hexpand(true);
    add.set_halign(gtk::Align::Start);
    let foot = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    foot.append(&add);
    foot.append(&cancel);
    foot.append(&save);
    page.append(&foot);
    win.set_child(Some(&page));

    let w = Rc::new(Win {
        win,
        list,
        known,
        rows: RefCell::default(),
        place,
        inside,
        line,
        groups: RefCell::default(),
        stop: RefCell::default(),
        round: Cell::default(),
        saved,
    });
    for k in &w.known.rules {
        w.add(k);
    }
    let first = w.known.rules.is_empty().then(KeptRule::default);
    let made = more.is_some();
    // The new rule is about files from there.
    let from = more.as_ref().map(|k| &k.from);
    let from = from.and_then(|f| w.known.places.iter().position(|p| p == f));
    w.place.set_selected(from.unwrap_or(0) as u32);
    let last = more.or(first).map(|k| w.add(&k));
    let on = |f: fn(&Rc<Win>)| {
        let w: Weak<Win> = Rc::downgrade(&w);
        move || w.upgrade().iter().for_each(f)
    };
    let f = on(Win::look);
    w.place.connect_selected_notify(move |_| f());
    let f = on(Win::look);
    w.inside.connect_toggled(move |_| f());
    let f = on(|w| {
        let row = w.add(&KeptRule::default());
        row.name.grab_focus();
        w.count_soon();
    });
    // To the last one, once it has its place.
    let down = scroll.vadjustment();
    let down = move || {
        let down = down.clone();
        glib::idle_add_local_once(move || down.set_value(down.upper()));
    };
    let d = down.clone();
    add.connect_clicked(move |_| {
        f();
        d();
    });
    let f = on(|w| w.win.close());
    cancel.connect_clicked(move |_| f());
    let (a, own) = (Rc::downgrade(app), Rc::downgrade(&w));
    save.connect_clicked(move |_| {
        if let (Some(a), Some(w)) = (a.upgrade(), own.upgrade()) {
            w.save(&a);
        }
    });
    w.look();
    w.win.present();
    if let Some(row) = last.filter(|_| made) {
        row.name.grab_focus();
        down();
    }
    // Kept until the window closes.
    let own = RefCell::new(Some(w.clone()));
    w.win.connect_close_request(move |_| {
        if let Some(w) = own.take() {
            w.stop.borrow().store(true, Relaxed);
        }
        glib::Propagation::Proceed
    });
}
