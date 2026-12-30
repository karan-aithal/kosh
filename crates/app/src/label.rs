//! For measuring how good suggestions are: asks the owner where files belong, one at a time and
//! without showing what the program thinks. Only with `--label`. Moves nothing. The answers stay
//! in one file beside the settings; `--label-report` compares the rules with them, and the
//! language model.
use crate::{
    data_dir,
    find::number,
    language, look, open as launch, prefs, props,
    review::Going,
    rules,
    sorting::category,
    suggest::{self, With},
    unix_now, App,
};
use gtk::{gdk, gio, glib, prelude::*};
use organizer::{
    sample::{draw, labels, needs_reading, truth, Label, Score},
    visible, Category, Drive, Found, Item, Note, Own, Pick, Reason, Rules,
};
use std::{
    cell::{Cell, RefCell},
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicUsize},
};

pub const ASK: &str = "--label";
/// So many are enough, on at least two drives.
const ENOUGH: usize = 300;

pub fn on() -> bool {
    std::env::args_os().skip(1).any(|a| a == ASK)
}

fn file() -> PathBuf {
    data_dir().join("labels")
}

struct Asked {
    app: std::rc::Weak<App>,
    drive: Found,
    base: PathBuf,
    cats: Vec<Category>,
    /// In the order they are asked.
    items: Vec<Item>,
    at: Cell<usize>,
    /// Answers on all drives.
    done: Cell<usize>,
    /// What was answered here, by the number of the file.
    given: RefCell<Vec<bool>>,
    /// An answer is being written.
    busy: Cell<bool>,
    count: gtk::Label,
    name: gtk::Label,
    from: gtk::Label,
    note: gtk::Label,
    answers: gtk::Box,
    back: gtk::Button,
    skip: gtk::Button,
    look: gtk::Button,
}

impl Asked {
    fn show(&self) {
        let n = self.done.get();
        self.count
            .set_text(&format!("{} of about {ENOUGH} labelled", number(n as u64)));
        self.note.set_text("");
        let item = self.items.get(self.at.get());
        for w in [&self.skip, &self.look] {
            w.set_sensitive(item.is_some());
        }
        self.answers.set_sensitive(item.is_some());
        self.back.set_sensitive(self.at.get() > 0);
        let Some(item) = item else {
            self.name.set_text("No more files here");
            self.from.set_text("Close this, and choose other folders.");
            return;
        };
        let name = visible(item.path.file_name().unwrap_or_default());
        let dir = item.path.parent().unwrap_or(Path::new(""));
        let day = glib::DateTime::from_unix_local(item.mtime);
        let day = day.and_then(|d| d.format("%x")).unwrap_or_default();
        let size = glib::format_size(item.size);
        let from = format!("in {}, {size}, {day}", rules::short(dir, &self.base));
        self.name.set_text(&name);
        self.from.set_text(&from);
        look::spoken(
            &self.answers,
            &format!("Where does {name} belong? It is {from}"),
        );
    }

    fn go(&self, by: isize) {
        if !self.busy.get() {
            let at = self.at.get().saturating_add_signed(by);
            self.at.set(at.min(self.items.len()));
            self.show();
        }
    }

    /// The number of a category, or none of them. The next file comes when it is on the disk.
    fn answer(self: &Rc<Self>, cat: Option<usize>) {
        let at = self.at.get();
        let Some(item) = self.items.get(at).filter(|_| !self.busy.get()) else {
            return;
        };
        self.busy.set(true);
        let label = Label {
            drive: self.drive.uuid.clone(),
            item: item.clone(),
            belongs: cat.map(|c| self.cats[c].folder.clone()),
        };
        let me = self.clone();
        glib::spawn_future_local(async move {
            let kept = gio::spawn_blocking(move || label.keep(&file())).await;
            me.busy.set(false);
            match kept {
                Ok(Ok(())) => {
                    if !me
                        .given
                        .borrow_mut()
                        .get_mut(at)
                        .is_none_or(|g| std::mem::replace(g, true))
                    {
                        me.done.set(me.done.get() + 1);
                    }
                    me.go(1);
                }
                Ok(Err(e)) => me.note.set_text(&format!("Could not be saved: {e}")),
                Err(_) => me.note.set_text("Could not be saved"),
            }
        });
    }

    fn look(&self) {
        let item = self.items.get(self.at.get());
        let pane = self.app.upgrade().and_then(|a| a.current());
        if let (Some(item), Some(pane)) = (item, pane) {
            launch::open(&pane, vec![self.drive.path.join(&item.path)]);
        }
    }

    fn key(self: &Rc<Self>, key: gdk::Key) -> bool {
        match key.to_unicode() {
            Some('0') => self.answer(None),
            Some(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if i < self.cats.len() {
                    self.answer(Some(i));
                }
            }
            Some('s') => self.go(1),
            Some('o') => self.look(),
            _ if key == gdk::Key::BackSpace => self.go(-1),
            _ => return false,
        }
        true
    }
}

pub fn open(
    app: &Rc<App>,
    parent: &gtk::Window,
    drive: Found,
    base: PathBuf,
    cats: Vec<Category>,
    groups: Vec<Vec<Item>>,
    picks: Vec<Pick>,
) {
    let (app, parent) = (app.clone(), parent.clone());
    glib::spawn_future_local(async move {
        let uuid = drive.uuid.clone();
        let work = gio::spawn_blocking(move || {
            let all = labels(&file())?;
            let here = all.iter().filter(|l| l.drive == uuid);
            let here = here.map(|l| l.item.path.clone()).collect();
            let which = draw(&groups, &picks, &here).into_iter();
            let items = which.map(|i| groups[i][0].clone()).collect();
            io::Result::Ok((all.len(), items))
        });
        match work.await {
            Ok(Ok((done, items))) => show(&app, &parent, (drive, base, cats), items, done),
            Ok(Err(e)) => app.say(&format!("The labels could not be read: {e}")),
            Err(_) => app.say("The labels could not be read"),
        }
    });
}

fn show(
    app: &Rc<App>,
    parent: &gtk::Window,
    (drive, base, cats): (Found, PathBuf, Vec<Category>),
    items: Vec<Item>,
    done: usize,
) {
    let win = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Where does this file belong?")
        .default_width(620)
        .default_height(560)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.add_css_class("props");
    let words = |class: &str| {
        let l = props::text("");
        l.set_selectable(false);
        l.add_css_class(class);
        page.append(&l);
        l
    };
    let count = words("dim-label");
    let (name, from) = (words("state-title"), words("dim-label"));
    let answers = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&answers)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    page.append(&scroll);
    let note = words("dim-label");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let button = |text: &str| {
        let b = gtk::Button::with_label(text);
        row.append(&b);
        b
    };
    let back = button("Back (Backspace)");
    let see = button("Open the file (O)");
    let skip = button("Skip (S)");
    let close = button("Close");
    close.set_hexpand(true);
    close.set_halign(gtk::Align::End);
    page.append(&row);
    win.set_child(Some(&page));

    let given = RefCell::new(vec![false; items.len()]);
    let me = Rc::new(Asked {
        app: Rc::downgrade(app),
        drive,
        base,
        cats,
        items,
        at: Cell::default(),
        done: Cell::new(done),
        given,
        busy: Cell::default(),
        count,
        name,
        from,
        note,
        answers,
        back,
        skip,
        look: see,
    });
    let choices = me.cats.iter().enumerate().map(|(i, c)| {
        let title = visible(Path::new(&rules::short(&c.folder, &me.base)).as_os_str());
        let about = match c.about.trim() {
            "" => String::new(),
            a => format!(": {a}"),
        };
        (Some(i), format!("{title}{about}"))
    });
    let none = (None, "None of these".to_owned());
    for (cat, text) in choices.chain([none]) {
        let key = cat.map_or(0, |i| i + 1);
        let text = match key {
            0..=9 => format!("{key}   {text}"),
            _ => format!("     {text}"),
        };
        let l = gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let b = gtk::Button::builder().child(&l).build();
        let w = Rc::downgrade(&me);
        b.connect_clicked(move |_| w.upgrade().iter().for_each(|m| m.answer(cat)));
        me.answers.append(&b);
    }
    let on = |b: &gtk::Button, f: fn(&Asked)| {
        let w = Rc::downgrade(&me);
        b.connect_clicked(move |_| w.upgrade().iter().for_each(|m| f(m)));
    };
    on(&me.back, |m| m.go(-1));
    on(&me.skip, |m| m.go(1));
    on(&me.look, Asked::look);
    let w = win.downgrade();
    close.connect_clicked(move |_| w.upgrade().iter().for_each(gtk::Window::close));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    // This one keeps it as long as the window is there.
    let m = me.clone();
    keys.connect_key_pressed(move |_, key, _, held| {
        let other = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK;
        glib::Propagation::from(!held.intersects(other) && m.key(key))
    });
    win.add_controller(keys);
    me.show();
    win.present();
}

/// How good the rules alone are, and with the language model, for the terminal.
pub fn report() -> glib::ExitCode {
    match compare() {
        Ok(text) => {
            println!("{text}");
            glib::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            glib::ExitCode::FAILURE
        }
    }
}

fn compare() -> io::Result<String> {
    let all = labels(&file())?;
    if all.is_empty() {
        return Ok("Nothing is labelled yet. Start the program with --label.".into());
    }
    let (ops, _) = ops::Ops::open(&data_dir().join("journal.db"), ops::TrashCfg::for_user())?;
    let kept = ops::Sorting::open(&ops)?;
    let mut out = format!(
        "{} files labelled. By folder, suggestions by rules alone:\n",
        all.len()
    );
    // For tuning, the held back third, and those that have to be read.
    let mut sums = [Score::default(); 4];
    let mut with_model = sums;
    // What would move without another look, for the two parts.
    let mut ticked = [Score::default(); 2];
    let mut its_own = Score::default();
    let mut by_local = its_own;
    let local = prefs::load(&prefs::file()).map_or(None, |(p, _)| p.local());
    let key = |l| glib::MainContext::default().block_on(language::with_key(l, false));
    let local = local.map(key);
    let model = classify::model::stand(&language::folder()) == classify::model::Stand::Ready;
    let mut drives: Vec<_> = all.iter().map(|l| &l.drive).collect();
    drives.sort();
    drives.dedup();
    let (there, home) = (organizer::drives()?, glib::home_dir());
    for (n, uuid) in drives.into_iter().enumerate() {
        let mut mine: Vec<_> = all.iter().filter(|l| l.drive == *uuid).collect();
        let Some(d) = there.iter().find(|d| d.uuid == *uuid) else {
            out += &format!(
                "\nDrive {}: not connected, {} files left out\n",
                n + 1,
                mine.len()
            );
            continue;
        };
        let on = Drive::open(&d.path)?;
        let own_home = home.strip_prefix(&d.path).ok();
        let labelled = mine.len();
        // What a newer version leaves alone would only be counted as wrong.
        mine.retain(|l| {
            let folder = l.item.path.parent().unwrap_or(Path::new(""));
            !matches!(on.left_alone(folder, own_home), Ok(Some(_)))
        });
        let alone = labelled - mine.len();
        let cats: Vec<_> = kept.categories(uuid)?.into_iter().map(category).collect();
        let own: Vec<_> = kept.rules(uuid)?.iter().map(rules::rule).collect();
        let (own, worker) = (Own::new(&own, &cats), worker::beside().unwrap_or_default());
        let rules = Rules {
            cats: &cats,
            own: &own,
            worker: &worker,
            now: unix_now() as i64,
            seen: &AtomicUsize::new(0),
        };
        let groups: Vec<_> = mine.iter().map(|l| vec![l.item.clone()]).collect();
        let picks = rules.picks(&on, &groups, &AtomicBool::new(false))?;
        let mut better = picks.clone();
        let with = With {
            lessons: &[],
            local: local.clone(),
        };
        let silent = suggest::add(
            &on,
            &cats,
            &groups,
            &mut better,
            with,
            &worker,
            &Going::default(),
        )?;
        let base = own_home.unwrap_or(Path::new(""));
        let mut by = vec![Score::default(); cats.len()];
        let mut lost = 0;
        for ((l, p), b) in mine.iter().zip(&picks).zip(&better) {
            let gone = matches!(p, Pick::NotSure(Note::Changed | Note::Unread(_)));
            let Some(truth) = truth(l, &cats).filter(|_| !gone) else {
                lost += 1;
                continue;
            };
            let kind = if needs_reading(p) { 2 } else { 3 };
            for i in [usize::from(l.held_back()), kind] {
                sums[i].count(truth, p);
                with_model[i].count(truth, b);
            }
            if matches!(b, Pick::To(_, r) if !r.asks_first()) {
                ticked[usize::from(l.held_back())].count(truth, b);
            }
            if matches!(b, Pick::To(_, Reason::Contents)) {
                its_own.count(truth, b);
            }
            if matches!(b, Pick::To(_, Reason::Local)) {
                by_local.count(truth, b);
            }
            if let Pick::To(place, _) = p {
                by[place.category].count(truth, p);
            }
        }
        out += &format!("\nDrive {}, {labelled} files:\n", n + 1);
        if alone > 0 {
            out += &format!("  not counted: {alone}, in folders that are left alone now\n");
        }
        for (c, s) in cats.iter().zip(&by).filter(|(_, s)| s.files > 0) {
            let name = visible(Path::new(&rules::short(&c.folder, base)).as_os_str());
            out += &format!(
                "  to {name}: {} suggested, {} right\n",
                s.suggested, s.right
            );
        }
        out += &silent.map_or(String::new(), |why| format!("  {why}\n"));
        if lost > 0 {
            out +=
                &format!("  left out: {lost}, moved, changed, or their folder is no choice now\n");
        }
    }
    let names = [
        "Two thirds, for tuning",
        "One third, held back",
        "Have to be read",
        "Known by kind",
    ];
    out += "\nWith a tick, so these move unless the user takes it away:\n";
    for (name, s) in names.iter().zip(ticked) {
        out += &format!("  {name}: {}, {} of these right\n", s.suggested, s.right);
    }
    let mut table = |title: &str, sums: [Score; 4]| {
        out += &format!("\n{title}\n");
        for (name, s) in names.iter().zip(sums) {
            out += &format!("  {name}: {}\n", s.text());
        }
    };
    table("By rules alone:", sums);
    match model || local.is_some() {
        true => {
            table("With the language model:", with_model);
            let (right, all) = (its_own.right, its_own.suggested);
            out += &format!("  Chosen by the model itself: {all}, {right} of these right\n");
        }
        false => out += "\nThe language model is not here, so it was not asked.\n",
    }
    if by_local.suggested > 0 {
        let (right, all) = (by_local.right, by_local.suggested);
        out += &format!("  Chosen by your local model: {all}, {right} of these right\n");
    }
    Ok(out.trim_end().into())
}
