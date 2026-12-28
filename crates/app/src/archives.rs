//! Archives: getting everything or some of it out, and making new ones. What is in one is read by
//! the worker in its sandbox, never here.
use crate::{find::number, look, props, App};
use gtk::{gio, glib, prelude::*};
use ops::Limits;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
};
use worker::{
    archive::{self, Entry},
    Trouble,
};

/// So long a window looks for what is in an archive, in seconds.
const LONG: u32 = 15;

pub fn is_archive(p: &Path) -> bool {
    let name = p.file_name().unwrap_or_default();
    archive::stem(name.as_bytes()).is_some()
}

/// What to show of an archive: folders without a line of their own are added, and what is in a
/// folder follows it.
pub fn tidy(all: Vec<Entry>) -> Vec<Entry> {
    // So sorted, "a/b" comes before "a.txt": nothing is smaller than this byte.
    let key = |name: &[u8]| -> Vec<u8> {
        let swap = |b: &u8| if *b == b'/' { 0 } else { *b };
        name.iter().map(swap).collect()
    };
    let mut sorted = BTreeMap::new();
    for e in all {
        let name = archive::plain(&e.name);
        if name.is_empty() {
            continue;
        }
        for (end, _) in name.iter().enumerate().filter(|(_, b)| **b == b'/').rev() {
            let above = key(&name[..end]);
            if sorted.contains_key(&above) {
                break; // and so are those above it
            }
            let name = name[..end].to_vec();
            let (is_dir, size) = (true, 0);
            sorted.insert(above, Entry { name, is_dir, size });
        }
        sorted.insert(key(&name), Entry { name, ..e });
    }
    sorted.into_values().collect()
}

/// The archives among the selected items, if there is nothing else among them.
fn chosen(app: &Rc<App>) -> Option<Vec<PathBuf>> {
    let pane = app.current()?;
    let all = pane.selected();
    if all.is_empty() || !all.iter().all(|p| is_archive(p)) {
        app.say("Select an archive first: ZIP, TAR or 7z");
        return None;
    }
    if pane.is_remote() {
        app.say("Copy the archive to this computer first");
        return None;
    }
    Some(all)
}

/// Everything, into a new folder beside each archive.
pub fn extract(app: &Rc<App>) {
    let Some(all) = chosen(app) else { return };
    // What a search found can be in several folders.
    let mut by_folder: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for p in all {
        let dir = p.parent().unwrap_or(Path::new("/")).to_owned();
        by_folder.entry(dir).or_default().push(p);
    }
    app.tell_added(by_folder.values().map(Vec::len).sum());
    app.with_queue(move |q| {
        let limits = Limits::default();
        let mut all = by_folder.iter();
        all.try_for_each(|(dir, some)| q.extract(some, dir, &limits, &[]))
    });
}

pub fn compress(app: &Rc<App>) {
    let Some(pane) = app.current() else { return };
    let items = pane.selected();
    if items.is_empty() {
        return app.say("Nothing is selected");
    }
    if pane.is_remote() {
        return app.say("Copy the files to this computer first");
    }
    let Some(dir) = pane.folder_of(&items) else {
        return app.say("Select items of one folder only");
    };
    let names = items.iter().filter_map(|p| p.file_name());
    let names: Vec<OsString> = names.map(OsStr::to_owned).collect();
    let base = match items.as_slice() {
        [one] if one.is_dir() => one.file_name(),
        [one] => one.file_stem(),
        _ => dir.file_name(),
    };
    let base = base.map_or("Archive".into(), |b| {
        b.to_string_lossy().replace('\u{fffd}', "_")
    });
    let (a, to) = (app.clone(), dir.clone());
    let e = app.ask(
        "Compress into a ZIP or TAR file",
        "Compress",
        &format!("{base}.zip"),
        |name| {
            let low = name.to_ascii_lowercase();
            let known = [".zip", ".tar"].iter().any(|e| low.ends_with(e));
            match crate::name_problem(name) {
                "" if !known || low.len() < 5 => {
                    "End the name with .zip or .tar. Only ZIP makes the files smaller"
                }
                other => other,
            }
        },
        move |name| match to.join(name).symlink_metadata() {
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(_) => Ok(OsString::from(name)),
        },
        move |name| {
            let (dir, names) = (dir.clone(), names.clone());
            a.tell_added(1);
            a.with_queue(move |q| q.compress(&dir, &names, &name));
        },
    );
    e.select_region(0, base.chars().count() as i32);
}

/// Says after an extraction what is missing, and why.
pub fn tell_left(app: &App, notes: &[String]) {
    let win = window(app, "Some things were left out", 560, 420);
    let page = page(&win);
    let title = match notes {
        [_] => "This was not extracted".into(),
        n => format!("{} things were not extracted", number(n.len() as u64)),
    };
    let title = props::text(&title);
    title.add_css_class("state-title");
    page.append(&title);
    let l = props::text(&notes.join("\n"));
    l.set_valign(gtk::Align::Start);
    page.append(&scrolled(&l));
    win.present();
}

fn window(app: &App, title: &str, width: i32, height: i32) -> gtk::Window {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title(title)
        .default_width(width)
        .default_height(height)
        .build();
    look::escape_closes(&win);
    win
}
fn page(win: &gtk::Window) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.add_css_class("props");
    win.set_child(Some(&page));
    page
}
fn scrolled(w: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(w)
        .vexpand(true)
        .build()
}

fn item(o: &glib::Object) -> std::cell::Ref<'_, Entry> {
    // Only `fill` puts things in the list.
    o.downcast_ref::<glib::BoxedAnyObject>().unwrap().borrow()
}

fn column(title: &str, named: bool) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(move |_, it| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if named {
            b.append(&look::icon(""));
        }
        let l = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        if !named {
            l.set_css_classes(&["number", "note"]);
        }
        b.append(&l);
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        it.set_child(Some(&b));
        // The row takes the click. A cell that took it too would undo it, with Ctrl held.
        it.set_selectable(false);
    });
    f.connect_bind(move |_, it| {
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(o), Some(b)) = (it.item(), it.child()) else {
            return;
        };
        let e = item(&o);
        if let Some(img) = b.first_child().and_downcast::<gtk::Image>() {
            let icon = listing::kind(&e.name, e.is_dir).1;
            img.set_icon_name(Some(icon));
            img.set_css_classes(&["kind", icon]);
        }
        if let Some(l) = b.last_child().and_downcast::<gtk::Label>() {
            let text = match named {
                true => organizer::visible(OsStr::from_bytes(&e.name)),
                false if e.is_dir => String::new(),
                false => glib::format_size(e.size).into(),
            };
            l.set_text(&text); // never markup: names are untrusted
        }
    });
    let c = gtk::ColumnViewColumn::new(Some(title), Some(f));
    match named {
        true => c.set_expand(true),
        false => c.set_fixed_width(110),
    }
    c
}

struct View {
    app: Rc<App>,
    archive: PathBuf,
    items: gio::ListStore,
    sel: gtk::MultiSelection,
    some: gtk::Button,
    all: gtk::Button,
    state: gtk::Label,
    /// What is said about the list, before how many are selected.
    about: RefCell<String>,
    /// Most files, most GB, and how many times larger than the archive.
    limits: [gtk::SpinButton; 3],
}

impl View {
    fn fill(self: &Rc<Self>, stop: Arc<AtomicBool>) {
        let (v, archive) = (Rc::downgrade(self), self.archive.clone());
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                let file = crate::preview::open(&archive).map_err(|e| ops::why(&e))?;
                let worker = worker::beside().unwrap_or_default();
                let read = archive::list(&worker, file, LONG, &|| stop.load(Relaxed));
                let (all, more) = read.map_err(|t| match t {
                    Trouble::NoSandbox(why) => {
                        format!("The safety sandbox isn't working ({why}), so it was not read")
                    }
                    t => format!("The archive {t}"),
                })?;
                Ok::<_, String>((tidy(all), more))
            });
            let read = work.await;
            let Some(v) = v.upgrade() else { return };
            let (all, more) = match read {
                Ok(Ok(read)) => read,
                Ok(Err(why)) => return v.tell(why),
                Err(_) => return v.tell("The archive could not be read".into()),
            };
            let files = all.iter().filter(|e| !e.is_dir);
            let (n, size) = files.fold((0, 0u64), |(n, s), e| (n + 1, s.saturating_add(e.size)));
            let new: Vec<_> = all.into_iter().map(glib::BoxedAnyObject::new).collect();
            v.items.extend_from_slice(&new);
            v.all.set_sensitive(true);
            let (n, size) = (number(n), glib::format_size(size));
            v.tell(match more {
                false if n == "1" => format!("1 file, {size} unpacked"),
                false => format!("{n} files, {size} unpacked"),
                true => format!(
                    "Only the first {n} files, {size} unpacked. “Extract all” takes the others too"
                ),
            });
        });
    }

    fn tell(&self, about: String) {
        *self.about.borrow_mut() = about;
        self.count();
    }

    fn count(&self) {
        let n = self.sel.selection().size();
        self.some.set_sensitive(n > 0);
        let about = self.about.borrow();
        self.state.set_text(&match n {
            0 => about.clone(),
            n => format!("{about}. {} selected", number(n)),
        });
    }

    fn go(&self, all: bool) {
        let s = self.sel.selection();
        let n = if all { 0 } else { s.size() as u32 };
        let rows = (0..n).filter_map(|n| self.sel.item(s.nth(n)));
        let wanted: Vec<_> = rows.map(|o| item(&o).name.clone()).collect();
        let [files, gb, ratio] = &self.limits;
        let limits = Limits {
            entries: files.value() as u64,
            bytes: (gb.value() * 1e9) as u64,
            ratio: ratio.value() as u64,
        };
        let archive = self.archive.clone();
        self.app.tell_added(1);
        self.app.with_queue(move |q| {
            let dir = archive.parent().unwrap_or(Path::new("/"));
            q.extract(std::slice::from_ref(&archive), dir, &limits, &wanted)
        });
    }
}

/// A window with what is in the archive.
pub fn choose(app: &Rc<App>) {
    let Some(all) = chosen(app) else { return };
    let [archive] = all.as_slice() else {
        return app.say("Select exactly one archive");
    };
    let name = organizer::visible(archive.file_name().unwrap_or_default());
    let win = window(app, &name, 720, 560);
    let page = page(&win);
    let items = gio::ListStore::new::<glib::BoxedAnyObject>();
    let find = gtk::SearchEntry::builder()
        .placeholder_text("Show only names with…")
        .build();
    look::name(&find, "Show only names with these letters");
    page.append(&find);
    let typed = Rc::new(RefCell::new(String::new()));
    let t = typed.clone();
    let filter = gtk::CustomFilter::new(move |o| {
        let t = t.borrow();
        t.is_empty() || {
            let name = String::from_utf8_lossy(&item(o).name).to_lowercase();
            name.contains(&*t)
        }
    });
    let shown = gtk::FilterListModel::new(Some(items.clone()), Some(filter.clone()));
    find.connect_search_changed(move |e| {
        *typed.borrow_mut() = e.text().to_lowercase();
        filter.changed(gtk::FilterChange::Different);
    });
    let sel = gtk::MultiSelection::new(Some(shown));
    let list = gtk::ColumnView::builder()
        .model(&sel)
        .css_classes(["files"])
        .build();
    look::spoken(&list, "In the archive");
    list.append_column(&column("Name", true));
    list.append_column(&column("Size", false));
    page.append(&scrolled(&list));
    let state = props::text("Reading…");
    state.set_selectable(false);
    state.add_css_class("dim-label");
    page.append(&state);

    let usual = Limits::default();
    let grid = gtk::Grid::builder()
        .row_spacing(6)
        .column_spacing(12)
        .margin_top(6)
        .build();
    let mut y = 0;
    let mut limit = |what: &str, value: f64, most: f64| {
        let spin = gtk::SpinButton::with_range(1.0, most, 1.0);
        spin.set_value(value);
        look::name(&spin, what);
        let l = gtk::Label::builder().label(what).xalign(0.0).build();
        grid.attach(&l, 0, y, 1, 1);
        grid.attach(&spin, 1, y, 1, 1);
        y += 1;
        spin
    };
    let limits = [
        limit("Files and folders, at most", usual.entries as f64, 1e8),
        limit(
            "Gigabytes on the drive, at most",
            usual.bytes as f64 / 1e9,
            1e5,
        ),
        limit(
            "Times the size of the archive, at most",
            usual.ratio as f64,
            1e6,
        ),
    ];
    let more = gtk::Expander::builder()
        .label("Limits, against archives made to fill a drive")
        .child(&grid)
        .build();
    page.append(&more);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::End);
    let (some, all) = (
        gtk::Button::with_mnemonic("Extract _selected"),
        gtk::Button::with_mnemonic("Extract _all"),
    );
    all.add_css_class("suggested-action");
    for b in [&some, &all] {
        b.set_sensitive(false);
        row.append(b);
    }
    page.append(&row);
    let v = Rc::new(View {
        app: app.clone(),
        archive: archive.clone(),
        items,
        sel,
        some,
        all,
        state,
        about: RefCell::new("Reading…".into()),
        limits,
    });
    let w = Rc::downgrade(&v);
    v.sel.connect_selection_changed(move |_, _, _| {
        if let Some(v) = w.upgrade() {
            v.count();
        }
    });
    for (b, all) in [(&v.some, false), (&v.all, true)] {
        let (v, win) = (Rc::downgrade(&v), win.downgrade());
        b.connect_clicked(move |_| {
            if let (Some(v), Some(win)) = (v.upgrade(), win.upgrade()) {
                v.go(all);
                win.close();
            }
        });
    }
    let stop = Arc::new(AtomicBool::new(false));
    v.fill(stop.clone());
    // Lives as long as the window.
    let own = RefCell::new(Some(v));
    win.connect_close_request(move |_| {
        stop.store(true, Relaxed);
        own.take();
        look::return_memory();
        glib::Propagation::Proceed
    });
    win.present();
}

#[test]
fn folders_first_and_none_missing() {
    let e = |name: &str, is_dir| Entry {
        name: name.into(),
        is_dir,
        size: 1,
    };
    let all = tidy(vec![
        e("./a.txt", false),
        e("a/b/c", false),
        e("a/", true),
        e("./", true),
    ]);
    let names: Vec<_> = all.iter().map(|e| (e.name.as_slice(), e.is_dir)).collect();
    let want: [(&[u8], bool); 4] = [
        (b"a", true),
        (b"a/b", true),
        (b"a/b/c", false),
        (b"a.txt", false),
    ];
    assert_eq!(names, want);
    assert!(is_archive(Path::new("/x/a.tar.gz")) && !is_archive(Path::new("/x/zip")));
}
