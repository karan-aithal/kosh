//! The window with the folders one drive is sorted into. It only keeps the choice: nothing is
//! made or moved here.
use crate::{look, props, App};
use gtk::{gio, glib, prelude::*};
use organizer::{starters, Category, Drive, Found, Kind, Takes};
use std::{
    cell::RefCell,
    collections::HashSet,
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    rc::Rc,
};

/// The usual folders of a person. In many languages they have other names.
pub type Usual = Vec<(PathBuf, Option<Takes>)>;

struct Known {
    drive: Found,
    base: PathBuf,
    /// With a tick or without.
    cats: Vec<(Category, bool)>,
    /// Those that are not there yet.
    new: HashSet<PathBuf>,
}

pub fn usual() -> Usual {
    use glib::UserDirectory as U;
    let all = [
        (U::Documents, Some(Takes::Documents)),
        (U::Pictures, Some(Takes::Pictures)),
        (U::Videos, Some(Takes::Videos)),
        (U::Music, Some(Takes::Music)),
        (U::Downloads, None),
        (U::Desktop, None),
    ];
    let dir = |(d, takes)| Some((glib::user_special_dir(d)?, takes));
    all.into_iter().filter_map(dir).collect()
}

/// The drive that this folder is on, if it can be sorted, and where new folders go.
pub fn drive_of(folder: &Path, home: &Path) -> Result<(Found, PathBuf), String> {
    let text = |e: io::Error| format!("The drives could not be read: {e}");
    let mut all = organizer::drives().map_err(text)?;
    // The longest path is the drive itself and not the one it is mounted on.
    all.sort_by_key(|d| std::cmp::Reverse(d.path.as_os_str().len()));
    let id = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    let on = |d: &Found| folder.starts_with(&d.path) && id(folder) == id(&d.path);
    let found = all.into_iter().find(on);
    let drive = found.ok_or("Only drives of this computer that can be written to are sorted")?;
    if drive.kind == Kind::Untested {
        let kind = &drive.system_name;
        return Err(format!(
            "Sorting is not available on this drive: moves on {kind} have not been tested yet"
        ));
    }
    let base = drive.base(home);
    let base = base.ok_or("Sorting is not available here: this drive holds the system")?;
    Ok((drive, base))
}

pub fn category((folder, about, takes): ops::Kept) -> Category {
    Category {
        folder,
        about,
        takes: Takes::from_id(&takes),
    }
}

/// What to show for this drive: what was kept, then what is there, then what is usual.
fn read(folder: &Path, home: &Path, usual: &Usual, ops: &ops::Ops) -> Result<Known, String> {
    let (found, base) = drive_of(folder, home)?;
    let text = |e: io::Error| e.to_string();
    let kept = ops::Sorting::open(ops).and_then(|s| s.categories(&found.uuid));
    let kept = kept.map_err(text)?;
    let mut cats: Vec<(Category, bool)> = vec![];
    cats.extend(kept.into_iter().map(|k| (category(k), true)));
    let first = cats.is_empty();
    let drive = Drive::open(&found.path).map_err(text)?;
    let paths: Vec<_> = usual.iter().map(|u| u.0.clone()).collect();
    let offered = found.offers(home, &paths).map_err(text)?;
    for mut c in drive.categories(&offered) {
        let full = found.path.join(&c.folder);
        if let Some((_, takes)) = usual.iter().find(|u| u.0 == full) {
            c.takes = *takes;
        }
        if cats.iter().all(|k| k.0.folder != c.folder) {
            // Others may be anything, so the user has to say so.
            let tick = first && c.takes.is_some();
            cats.push((c, tick));
        }
    }
    let have: Vec<_> = cats.iter().map(|c| c.0.clone()).collect();
    for mut c in starters(&base, &have) {
        // The usual folder may be there but empty, and have another name.
        let own = usual.iter().find(|u| u.1 == c.takes);
        let own = own.and_then(|u| u.0.strip_prefix(&found.path).ok());
        if let Some(own) = own.filter(|p| **p != base) {
            c.folder = own.into();
        }
        if have.iter().all(|h| h.folder != c.folder) {
            cats.push((c, first));
        }
    }
    let gone = |c: &(Category, bool)| !found.path.join(&c.0.folder).is_dir();
    let new = cats.iter().filter(|c| gone(c));
    let new = new.map(|c| c.0.folder.clone()).collect();
    Ok(Known {
        drive: found,
        base,
        cats,
        new,
    })
}

/// One folder in the window.
struct Row {
    all: gtk::Box,
    tick: gtk::CheckButton,
    /// Nothing for one that is typed here.
    folder: Option<PathBuf>,
    name: gtk::Entry,
    takes: gtk::DropDown,
    about: gtk::Entry,
}

impl Row {
    fn new(c: Option<&Category>, base: &Path, tick: bool, is_new: bool) -> Row {
        let folder = c.map(|c| c.folder.clone());
        let shown = folder.as_deref().map(|f| f.strip_prefix(base).unwrap_or(f));
        let shown = shown.map_or("the new folder".into(), |f| f.display().to_string());
        let tick = gtk::CheckButton::builder().active(tick).build();
        look::name(&tick, &format!("Sort into {shown}"));
        let name = gtk::Entry::builder()
            .placeholder_text("Documents/Invoices")
            .hexpand(true)
            .build();
        look::spoken(&name, "Name of the new folder");
        let first = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        first.append(&tick);
        if folder.is_some() {
            let l = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            l.set_text(&shown);
            l.set_tooltip_text(Some(&shown));
            first.append(&l);
            if is_new {
                let l = gtk::Label::new(Some("not there yet"));
                l.add_css_class("dim-label");
                first.append(&l);
            }
        } else {
            first.append(&name);
        }
        let mut texts = vec!["Nothing by itself"];
        texts.extend(Takes::ALL.map(Takes::text));
        let takes = gtk::DropDown::from_strings(&texts);
        let chosen = c.and_then(|c| Takes::ALL.iter().position(|t| Some(*t) == c.takes));
        takes.set_width_request(210);
        takes.set_selected(chosen.map_or(0, |i| i as u32 + 1));
        look::name(&takes, &format!("What goes into {shown} by itself"));
        first.append(&takes);
        let about = gtk::Entry::builder()
            .placeholder_text("What belongs in it? Such as: bills and receipts from shops")
            .margin_start(30)
            .max_length(200)
            .text(c.map_or("", |c| &c.about))
            .build();
        look::spoken(&about, &format!("What belongs in {shown}"));
        let all = gtk::Box::new(gtk::Orientation::Vertical, 6);
        all.append(&first);
        all.append(&about);
        // Only what counts asks for more.
        for w in [takes.upcast_ref::<gtk::Widget>(), about.upcast_ref()] {
            let flags = glib::BindingFlags::SYNC_CREATE;
            tick.bind_property("active", w, "visible")
                .flags(flags)
                .build();
        }
        Row {
            all,
            tick,
            folder,
            name,
            takes,
            about,
        }
    }

    fn takes(&self) -> Option<Takes> {
        let i = self.takes.selected().checked_sub(1)?;
        Takes::ALL.get(i as usize).copied()
    }
}

/// What is ticked: the folder or the name typed, the line about it, and what it takes.
type Typed = (Result<PathBuf, String>, String, Option<Takes>);

/// Checks the names that were typed. An error comes with the number of its row.
fn check(known: &Known, all: Vec<Typed>) -> Result<Vec<ops::Kept>, (Option<usize>, String)> {
    let drive = Drive::open(&known.drive.path).map_err(|e| (None, e.to_string()))?;
    let mut done: Vec<ops::Kept> = vec![];
    for (i, (folder, about, takes)) in all.into_iter().enumerate() {
        let folder = match folder {
            Ok(f) => f,
            Err(typed) => drive
                .category_folder(&known.base, &typed)
                .map_err(|e| (Some(i), e))?,
        };
        // Windows does not tell capital letters apart.
        let low = |p: &Path| p.to_string_lossy().to_lowercase();
        if done.iter().any(|d| low(&d.0) == low(&folder)) {
            return Err((Some(i), "This folder is in the list twice".into()));
        }
        let takes = takes.map_or("", Takes::id).to_owned();
        done.push((folder, about.trim().to_owned(), takes));
    }
    match done.is_empty() {
        true => Err((None, "Tick at least one folder".into())),
        false => Ok(done),
    }
}

/// For the drive that the folder being shown is on.
pub fn open(app: &Rc<App>) {
    let Some(folder) = app.current().map(|p| p.path()) else {
        return;
    };
    open_for(app, folder, app.win.upcast_ref(), Rc::new(|| ()));
}

/// Over the window `over`. `saved` runs when something was saved.
pub fn open_for(app: &Rc<App>, folder: PathBuf, over: &gtk::Window, saved: Rc<dyn Fn()>) {
    if remote::split(&folder).is_some() {
        return app.say("Files on a server can't be sorted");
    }
    let over = over.clone();
    let (home, usual, quick) = (glib::home_dir(), usual(), app.quick.clone());
    let app = app.clone();
    glib::spawn_future_local(async move {
        let work = gio::spawn_blocking(move || {
            let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
            read(&folder, &home, &usual, &ops.map_err(|e| e.to_string())?)
        });
        match work.await {
            Ok(Ok(known)) => show(&app, known, &over, saved),
            Ok(Err(e)) => app.say(&e),
            Err(_) => app.say("The folders of this drive could not be read"),
        }
    });
}

fn show(app: &Rc<App>, known: Known, over: &gtk::Window, saved: Rc<dyn Fn()>) {
    let drive = match (known.drive.path.file_name(), known.base.file_name()) {
        // The home folder is what people know.
        (_, Some(_)) => "your home folder".to_owned(),
        (Some(n), None) => n.to_string_lossy().into_owned(),
        (None, None) => "this drive".to_owned(),
    };
    let win = gtk::Window::builder()
        .transient_for(over)
        .modal(true)
        .title("Folders to sort into")
        .default_width(620)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.add_css_class("props");
    let head = props::text(&format!(
        "Which folders of {drive} may files be sorted into?"
    ));
    head.add_css_class("state-title");
    head.set_selectable(false);
    page.append(&head);
    let hint = props::text(
        "A line about a folder helps to find what belongs in it. Nothing is made or moved now.",
    );
    hint.add_css_class("dim-label");
    hint.set_selectable(false);
    page.append(&hint);

    let list = gtk::Box::new(gtk::Orientation::Vertical, 14);
    // Room for the scroll bar.
    list.set_margin_end(12);
    let rows: Rc<RefCell<Vec<Row>>> = Rc::default();
    for (c, tick) in &known.cats {
        let row = Row::new(Some(c), &known.base, *tick, known.new.contains(&c.folder));
        list.append(&row.all);
        rows.borrow_mut().push(row);
    }
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(420)
        .build();
    page.append(&scroll);
    let problem = props::text("");
    problem.add_css_class("problem");
    problem.set_visible(false);
    page.append(&problem);

    let button = |text: &str| gtk::Button::with_mnemonic(text);
    let (add, cancel, save) = (button("_Add a folder"), button("_Cancel"), button("_Save"));
    save.add_css_class("suggested-action");
    add.set_hexpand(true);
    add.set_halign(gtk::Align::Start);
    let foot = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    foot.append(&add);
    foot.append(&cancel);
    foot.append(&save);
    page.append(&foot);
    win.set_child(Some(&page));

    let known = Rc::new(known);
    let (r, k) = (rows.clone(), known.clone());
    add.connect_clicked(move |_| {
        let row = Row::new(None, &k.base, true, true);
        list.append(&row.all);
        row.name.grab_focus();
        r.borrow_mut().push(row);
        // Down to it, once it has its place.
        let down = scroll.vadjustment();
        glib::idle_add_local_once(move || down.set_value(down.upper()));
    });
    let w = win.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    let (app, w) = (Rc::downgrade(app), win.downgrade());
    save.connect_clicked(move |save| {
        let (rows, known, problem) = (rows.clone(), known.clone(), problem.clone());
        let (app, w, save) = (app.clone(), w.clone(), save.clone());
        let saved = saved.clone();
        glib::spawn_future_local(async move {
            let (Some(app), Some(w)) = (app.upgrade(), w.upgrade()) else {
                return;
            };
            let (ticked, typed): (Vec<_>, Vec<Typed>) = {
                let rows = rows.borrow();
                let on = rows.iter().enumerate().filter(|r| r.1.tick.is_active());
                on.map(|(i, r)| {
                    r.name.remove_css_class("error");
                    let folder = r.folder.clone().ok_or_else(|| r.name.text().into());
                    (i, (folder, r.about.text().into(), r.takes()))
                })
                .unzip()
            };
            save.set_sensitive(false);
            let quick = app.quick.clone();
            let n = typed.len();
            let drive = known.drive.clone();
            let part = Known {
                drive,
                base: known.base.clone(),
                cats: vec![],
                new: HashSet::new(),
            };
            let work = gio::spawn_blocking(move || {
                let all = check(&part, typed)?;
                let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
                let save = |o: ops::Ops| {
                    let mut kept = ops::Sorting::open(&o)?;
                    kept.set_categories(&part.drive.uuid, &all)?;
                    let gone = |r: &ops::KeptRule| all.iter().all(|c| c.0 != r.folder);
                    let rules = kept.rules(&part.drive.uuid)?;
                    Ok(rules.iter().any(gone))
                };
                ops.and_then(save)
                    .map_err(|e| (None, format!("The choice was not saved: {e}")))
            });
            let done = work.await;
            save.set_sensitive(true);
            let (row, text) = match done {
                Ok(Ok(true)) => {
                    w.close();
                    saved();
                    return app.say("Saved. One of your rules needs a folder that is gone now");
                }
                Ok(Ok(false)) => {
                    w.close();
                    saved();
                    let s = if n == 1 { "" } else { "s" };
                    return app.say(&format!("Saved. {n} folder{s} to sort into"));
                }
                Ok(Err(e)) => e,
                Err(_) => (None, "The choice was not saved".into()),
            };
            problem.set_text(&text);
            problem.set_visible(true);
            look::spoken(&problem, &text);
            let rows = rows.borrow();
            if let Some(r) = row.and_then(|i| rows.get(ticked[i])) {
                r.name.add_css_class("error");
                r.name.grab_focus();
            }
        });
    });
    win.present();
}
