//! Workspaces: tabs, panes and colours under a name. Changing to another one only puts the tabs
//! aside. They stay open out of sight with their terminals, and jobs don't belong to tabs at all.
use crate::{
    batch::Choice,
    data_dir, edits, look,
    pane::{Pane, Place},
    picker, session,
    session::Session,
    terminal, App,
};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    rc::Rc,
};

const FIRST: &str = "Main";
const COLOURS: [&str; 3] = ["As in the settings", "Light", "Dark"];

/// Tabs that are open and out of sight, each with its label.
struct Aside {
    halves: [Vec<(Pane, gtk::Widget)>; 2],
    front: [Option<u32>; 2],
    right: bool,
}

struct Space {
    /// The name of its file. `None`: a window that was opened for a folder, which is not kept.
    id: Option<String>,
    name: String,
    /// In `COLOURS`.
    theme: usize,
    /// What to open, if it is not open yet.
    tabs: Session,
    aside: Option<Aside>,
    /// For reopening closed tabs.
    closed: Vec<PathBuf>,
    /// The higher, the later it was used.
    used: u64,
}

impl Space {
    fn new(id: Option<String>, name: &str, tabs: Session) -> Space {
        Space {
            id,
            name: name.into(),
            theme: 0,
            tabs,
            aside: None,
            closed: vec![],
            used: 0,
        }
    }

    fn count(&self) -> usize {
        match &self.aside {
            Some(a) => a.halves.iter().map(Vec::len).sum(),
            None => self.tabs.tabs.len(),
        }
    }
}

#[derive(Default)]
pub struct Spaces {
    /// Never empty once the window is there.
    all: RefCell<Vec<Space>>,
    now: Cell<usize>,
    /// Another one is being opened.
    busy: Cell<bool>,
}

fn folder() -> PathBuf {
    data_dir().join("workspaces")
}

/// Holds the name of the file of the one used last.
fn last() -> PathBuf {
    data_dir().join("workspace")
}

/// Fields end with a zero byte, as in the session that follows them.
fn encode(name: &str, theme: usize, tabs: &[u8]) -> Vec<u8> {
    let mut out = format!("1\0{name}\0{theme}\0").into_bytes();
    out.extend(tabs);
    out
}

fn decode(all: &[u8]) -> Option<(String, usize, Session)> {
    let mut fields = all.splitn(4, |b| *b == 0);
    if fields.next() != Some(b"1") {
        return None;
    }
    let name = String::from_utf8_lossy(fields.next()?).into_owned();
    let theme = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
    let tabs = session::decode(fields.next()?);
    (problem(&name).is_empty() && theme < COLOURS.len()).then_some((name, theme, tabs))
}

fn is_id(name: &OsStr) -> Option<String> {
    let name = name.to_str()?;
    let good = !name.is_empty() && name.bytes().all(|b| b.is_ascii_hexdigit());
    good.then(|| name.to_owned())
}

/// All that can be read, with the name of its file.
fn read(folder: &Path) -> io::Result<Vec<Space>> {
    let all = match std::fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        r => r?,
    };
    let mut out = vec![];
    for e in all {
        let e = e?;
        let Some(id) = is_id(&e.file_name()) else {
            continue;
        };
        match std::fs::read(e.path()).map(|b| decode(&b)) {
            Ok(Some((name, theme, tabs))) => out.push(Space {
                theme,
                ..Space::new(Some(id), &name, tabs)
            }),
            // Left as it is.
            _ => eprintln!("{} is not a workspace", e.path().display()),
        }
    }
    out.sort_by(|a, b| listing::natural_cmp(a.name.as_bytes(), b.name.as_bytes()));
    Ok(out)
}

fn write(folder: &Path, id: &str, all: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    session::write(&folder.join(id), all)
}

fn new_id() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    format!("{:x}", now.map_or(0, |d| d.as_nanos()))
}

fn problem(name: &str) -> &'static str {
    match name.trim() {
        "" => "Type a name",
        t if t.chars().count() > 60 => "That name is too long",
        t if t.chars().any(char::is_control) => "That name has a line break or the like in it",
        _ => "",
    }
}

fn tabs(n: usize) -> String {
    format!("{n} tab{}", if n == 1 { "" } else { "s" })
}

/// Always something on the left side.
fn whole(mut s: Session, or: &Path) -> Session {
    if !s.tabs.iter().any(|t| t.half == 0) {
        s.tabs.push(session::Tab {
            half: 0,
            front: true,
            place: Place {
                dir: or.to_owned(),
                ..Place::default()
            },
        });
    }
    s
}

impl Spaces {
    /// Also those out of sight.
    pub fn panes(&self) -> Vec<Pane> {
        let all = self.all.borrow();
        let aside = all.iter().filter_map(|s| s.aside.as_ref());
        let panes = aside.flat_map(|a| a.halves.iter().flatten());
        panes.map(|p| p.0.clone()).collect()
    }

    /// Reads what there is, and gives the tabs to open. With a folder the window belongs to no
    /// workspace, so that the tabs of one are not replaced.
    pub fn start(&self, only: Option<&Path>) -> Session {
        let mut all = read(&folder()).unwrap_or_else(|e| {
            eprintln!("the workspaces can't be read: {e}");
            vec![]
        });
        let home = glib::home_dir();
        let used = std::fs::read_to_string(last()).unwrap_or_default();
        let now = match only {
            Some(dir) => {
                all.push(Space::new(
                    None,
                    "This window",
                    whole(Session::default(), dir),
                ));
                all.len() - 1
            }
            None => {
                let is = |s: &Space| s.id.as_deref() == Some(used.trim());
                all.iter().position(is).unwrap_or_else(|| {
                    if all.is_empty() {
                        // From before there were workspaces.
                        let old = std::fs::read(data_dir().join("session")).unwrap_or_default();
                        all.push(Space::new(Some(new_id()), FIRST, session::decode(&old)));
                    }
                    0
                })
            }
        };
        let open = whole(std::mem::take(&mut all[now].tabs), &home);
        all[now].used = 1;
        self.all.replace(all);
        self.now.set(now);
        open
    }

    /// The colours of the one shown, or else those of the settings.
    pub fn theme(&self, settings: usize) -> usize {
        let all = self.all.borrow();
        let own = all.get(self.now.get()).map_or(0, |s| s.theme);
        if own > 0 {
            own
        } else {
            settings
        }
    }

    /// The name of the one shown, if there is more than one.
    pub fn name(&self) -> Option<String> {
        let all = self.all.borrow();
        let s = all.get(self.now.get()).filter(|_| all.len() > 1)?;
        Some(s.name.clone())
    }

    /// Of each its number, its name, what to say below it, and whether it is the one shown.
    pub fn rows(&self) -> Vec<(usize, String, String, bool)> {
        let all = self.all.borrow();
        let row = |(i, s): (usize, &Space)| {
            let shown = i == self.now.get();
            let more = match shown {
                true => "Shown now".into(),
                false => tabs(s.count()),
            };
            (i, s.name.clone(), more, shown)
        };
        all.iter().enumerate().map(row).collect()
    }
}

/// What to write about the workspace shown: the name of its file, and what goes into it.
pub fn state(app: &App) -> Option<(String, Vec<u8>)> {
    let all = app.spaces.all.borrow();
    let s = all.get(app.spaces.now.get())?;
    // While another one is opened, the tabs are not those of this one.
    let id = s.id.clone().filter(|_| !app.spaces.busy.get())?;
    let tabs = session::encode(&app.session());
    Some((id, encode(&s.name, s.theme, &tabs)))
}

/// Blocks.
pub fn keep(id: &str, all: &[u8]) -> io::Result<()> {
    write(&folder(), id, all)?;
    session::write(&last(), id.as_bytes())
}

fn save(app: &Rc<App>) {
    let Some((id, all)) = state(app) else { return };
    let app = app.clone();
    glib::spawn_future_local(async move {
        if let Ok(Err(e)) = gio::spawn_blocking(move || keep(&id, &all)).await {
            app.say(&format!("The workspace could not be saved: {e}"));
        }
    });
}

/// Sidebar, title and colours.
fn show(app: &Rc<App>) {
    let settings = app.prefs.borrow().theme();
    look::set_theme(app.spaces.theme(settings));
    app.side.fill(app);
    app.sync();
}

/// Takes all tabs out of the window. Nothing in them ends.
fn put_aside(app: &App) -> Aside {
    let front = [0, 1].map(|i| app.halves[i].book.current_page());
    let right = app.at.get() == 1;
    let halves = [0, 1].map(|i| {
        let h = &app.halves[i];
        let panes = h.panes.take();
        let label = |p: Pane| {
            let label = h.book.tab_label(&p.0.root)?;
            Some((p, label))
        };
        let all: Vec<_> = panes.into_iter().filter_map(label).collect();
        while h.book.n_pages() > 0 {
            h.book.remove_page(Some(0));
        }
        all
    });
    Aside {
        halves,
        front,
        right,
    }
}

fn bring_back(app: &App, a: Aside) {
    for ((h, panes), front) in app.halves.iter().zip(a.halves).zip(a.front) {
        for (p, label) in panes {
            h.panes.borrow_mut().push(p.clone());
            h.book.append_page(&p.0.root, Some(&label));
        }
        h.book.set_current_page(front);
    }
    app.at.set(usize::from(a.right && app.is_dual()));
}

/// Shows another workspace. Asks nothing, and nothing that runs ends.
pub fn go(app: &Rc<App>, to: usize) {
    let spaces = &app.spaces;
    if to == spaces.now.get() || to >= spaces.all.borrow().len() || spaces.busy.get() {
        return;
    }
    let old = state(app);
    spaces.busy.set(true);
    let open = spaces.all.borrow()[to].aside.is_some();
    let id = spaces.all.borrow()[to].id.clone();
    let app = app.clone();
    glib::spawn_future_local(async move {
        let work = move || {
            let kept = old.map_or(Ok(()), |(id, all)| write(&folder(), &id, &all));
            let Some(id) = id else { return (kept, None) };
            let new = std::fs::read(folder().join(&id)).ok();
            let now = session::write(&last(), id.as_bytes());
            // Another window may have changed it since this one started.
            (kept.and(now), new.and_then(|b| decode(&b)))
        };
        let (kept, new) = gio::spawn_blocking(work).await.unwrap_or((Ok(()), None));
        let spaces = &app.spaces;
        let aside = put_aside(&app);
        let (aside, new) = {
            let mut all = spaces.all.borrow_mut();
            let used = all.iter().map(|s| s.used).max().unwrap_or(0) + 1;
            let from = &mut all[spaces.now.get()];
            from.aside = Some(aside);
            from.closed = app.closed.take();
            let s = &mut all[to];
            if let Some((name, theme, tabs)) = new.filter(|_| !open) {
                (s.name, s.theme, s.tabs) = (name, theme, tabs);
            }
            s.used = used;
            app.closed.replace(std::mem::take(&mut s.closed));
            (s.aside.take(), std::mem::take(&mut s.tabs))
        };
        spaces.now.set(to);
        match aside {
            Some(a) => bring_back(&app, a),
            None => app.restore(whole(new, &glib::home_dir()), String::new()),
        }
        spaces.busy.set(false);
        show(&app);
        app.with_pane(|p| p.focus_list());
        if let Err(e) = kept {
            app.say(&format!("The workspace could not be saved: {e}"));
        }
    });
}

/// Name and colours, of a new one if there is no number.
pub fn edit(app: &Rc<App>, which: Option<usize>) {
    let (name, theme, shown) = {
        let all = app.spaces.all.borrow();
        let s = which.and_then(|i| all.get(i));
        let shown = which == Some(app.spaces.now.get());
        (
            s.map_or(String::new(), |s| s.name.clone()),
            s.map_or(0, |s| s.theme),
            shown,
        )
    };
    let title = match which {
        None => "New workspace",
        Some(_) => "Workspace",
    };
    let button = if which.is_none() { "Create" } else { "Save" };
    let d = gtk::Dialog::with_buttons(
        Some(title),
        Some(&app.win),
        gtk::DialogFlags::MODAL,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            (button, gtk::ResponseType::Accept),
        ],
    );
    d.set_default_response(gtk::ResponseType::Accept);
    d.set_default_width(440);
    if which.is_some() {
        let b = d.add_button("Remove…", gtk::ResponseType::Reject);
        b.set_sensitive(!shown);
        if shown {
            b.set_tooltip_text(Some("Go to another workspace first"));
        }
    }
    let entry = gtk::Entry::builder()
        .text(&name)
        .placeholder_text("Name")
        .activates_default(true)
        .build();
    look::name(&entry, "Name of the workspace");
    let small = |text: &str| {
        gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(50)
            .css_classes(["small"])
            .build()
    };
    let colours = Choice::new("Colours", &COLOURS, theme);
    let note = small("");
    let about = small(
        "It keeps its own tabs and panes. Jobs and terminals go on while another workspace \
         is shown.",
    );
    let page = d.content_area();
    for c in ["props", "batch"] {
        page.add_css_class(c);
    }
    page.set_spacing(10);
    for w in [
        entry.upcast_ref::<gtk::Widget>(),
        note.upcast_ref(),
        colours.0.upcast_ref(),
        about.upcast_ref(),
    ] {
        page.append(w);
    }
    let check = {
        let (app, d, note) = (Rc::downgrade(app), d.downgrade(), note.clone());
        move |e: &gtk::Entry| {
            let (Some(app), Some(d)) = (app.upgrade(), d.upgrade()) else {
                return;
            };
            let text = e.text();
            let all = app.spaces.all.borrow();
            let mut others = all.iter().enumerate().filter(|(i, _)| Some(*i) != which);
            let why = match problem(&text) {
                "" if others.any(|(_, s)| s.name == text.trim()) => {
                    "There is a workspace with this name"
                }
                why => why,
            };
            d.set_response_sensitive(gtk::ResponseType::Accept, why.is_empty());
            // Nothing is wrong yet with a name nobody has typed.
            let quiet = text.is_empty();
            note.set_text(if quiet { "" } else { why });
            note.set_visible(!quiet && !why.is_empty());
        }
    };
    check(&entry);
    entry.connect_changed(check);
    let app = app.clone();
    d.connect_response(move |d, r| {
        d.close();
        match (r, which) {
            (gtk::ResponseType::Accept, _) => {
                set(&app, which, entry.text().trim(), colours.get());
            }
            (gtk::ResponseType::Reject, Some(i)) => ask_remove(&app, i),
            _ => {}
        }
    });
    d.present();
}

/// A new one starts with the folder being shown.
fn set(app: &Rc<App>, which: Option<usize>, name: &str, theme: usize) {
    let dir = app.current().map_or_else(glib::home_dir, |p| p.path());
    let (at, id, tabs) = {
        let mut all = app.spaces.all.borrow_mut();
        let at = which.unwrap_or(all.len());
        if which.is_none() {
            all.push(Space::new(None, name, whole(Session::default(), &dir)));
        }
        let Some(s) = all.get_mut(at) else { return };
        (s.name, s.theme) = (name.into(), theme);
        // From now on it is kept, also if it was that of one window only.
        let id = s.id.get_or_insert_with(new_id).clone();
        let tabs = match &s.aside {
            Some(a) => session::encode(&Session {
                right: a.right,
                tabs: (0..2)
                    .flat_map(|half| {
                        let front = a.front[half];
                        let all = a.halves[half].iter().enumerate();
                        all.map(move |(i, (p, _))| session::Tab {
                            half,
                            front: front == Some(i as u32),
                            place: p.place_to_keep(),
                        })
                    })
                    .collect(),
            }),
            None => session::encode(&s.tabs),
        };
        (at, id, encode(name, theme, &tabs))
    };
    if at == app.spaces.now.get() {
        save(app);
        return show(app);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let r = gio::spawn_blocking(move || write(&folder(), &id, &tabs)).await;
        if let Ok(Err(e)) = r {
            app.say(&format!("The workspace could not be saved: {e}"));
        }
        match which {
            None => go(&app, at),
            Some(_) => show(&app),
        }
    });
}

fn ask_remove(app: &Rc<App>, which: usize) {
    let name = match app.spaces.all.borrow().get(which) {
        Some(s) if which != app.spaces.now.get() => s.name.clone(),
        _ => return,
    };
    let app = app.clone();
    glib::spawn_future_local(async move {
        let title = format!("Remove the workspace “{name}”?");
        let more = "Its tabs are closed. The files and folders stay as they are.";
        let d = edits::question(&app, &title, more, &["Cancel", "Remove"]);
        if edits::chosen(d).await != 1 {
            return;
        }
        // Meanwhile there may be another number for it.
        let find = |app: &App| {
            let all = app.spaces.all.borrow();
            let at = all.iter().position(|s| s.name == name);
            at.filter(|i| *i != app.spaces.now.get() && !app.spaces.busy.get())
        };
        let open = |app: &App| -> Vec<Pane> {
            let all = app.spaces.all.borrow();
            let aside = find(app).and_then(|i| all[i].aside.as_ref());
            let panes = aside.into_iter().flat_map(|a| a.halves.iter().flatten());
            panes.map(|p| p.0.clone()).collect()
        };
        if !terminal::may_close_tabs(&app, &open(&app)).await {
            return;
        }
        let Some(at) = find(&app) else { return };
        for p in open(&app) {
            app.terminals.forget(&p);
            p.close();
        }
        let gone = app.spaces.all.borrow_mut().remove(at);
        let now = app.spaces.now.get();
        app.spaces.now.set(now - usize::from(at < now));
        if let Some(id) = gone.id {
            let r = gio::spawn_blocking(move || std::fs::remove_file(folder().join(id))).await;
            match r {
                Ok(Err(e)) if e.kind() != io::ErrorKind::NotFound => {
                    app.say(&format!("The workspace could not be removed: {e}"));
                }
                _ => app.say("Workspace removed"),
            }
        }
        show(&app);
    });
}

/// Which ones fit what was typed: the one used before comes first, the one shown last.
fn fitting(all: &[Space], now: usize, typed: &str) -> Vec<usize> {
    let typed = typed.trim().to_lowercase();
    let mut out: Vec<usize> = (0..all.len())
        .filter(|i| all[*i].name.to_lowercase().contains(&typed))
        .collect();
    out.sort_by_key(|i| (*i == now, std::cmp::Reverse(all[*i].used)));
    out
}

/// A list to choose from, with a row for a new one at the end.
pub fn choose(app: &Rc<App>) {
    let rows: Rc<RefCell<Vec<usize>>> = Rc::default();
    let (a, keep) = (Rc::downgrade(app), rows.clone());
    let find = move |typed: &str, show: &picker::Show| {
        let Some(app) = a.upgrade() else { return };
        let all = app.spaces.all.borrow();
        let now = app.spaces.now.get();
        let hits = fitting(&all, now, typed);
        let row = |i: &usize| picker::Row {
            text: all[*i].name.clone(),
            side: match *i == now {
                true => "Shown now".into(),
                false => tabs(all[*i].count()),
            },
            marks: vec![],
        };
        let mut out: Vec<_> = hits.iter().map(row).collect();
        out.push(picker::Row {
            text: "New workspace…".into(),
            side: String::new(),
            marks: vec![],
        });
        drop(all);
        keep.replace(hits);
        show(out, "", true);
    };
    let a = Rc::downgrade(app);
    let chosen = move |i: usize| {
        let Some(app) = a.upgrade() else { return };
        let to = rows.borrow().get(i).copied();
        match to {
            Some(to) => go(&app, to),
            None => edit(&app, None),
        }
    };
    let cut = gtk::pango::EllipsizeMode::End;
    let hint = "Type part of the name of a workspace";
    picker::open(&app.win, "Workspaces", hint, cut, find, chosen);
}

#[test]
fn kept_in_files_and_damage_is_left_alone() {
    let d = std::env::temp_dir().join(format!("fm-spaces-{}", std::process::id()));
    assert!(read(&d).unwrap().is_empty());
    let s = whole(Session::default(), Path::new("/a b"));
    let tabs = session::encode(&s);
    write(&d, "2f", &encode("Zoo 10", 2, &tabs)).unwrap();
    write(&d, "1", &encode("Zoo é 9", 0, &tabs)).unwrap();
    // Damaged, of a later version, not from here, and with a name that can't be.
    for (id, all) in [
        ("3", &b"1\0x\0"[..]),
        ("4", b"9\0x\x000\0"),
        ("x.tmp", b""),
        ("5", b"1\0\x000\0"),
    ] {
        write(&d, id, all).unwrap();
    }
    let all = read(&d).unwrap();
    let names: Vec<_> = all.iter().map(|s| (&*s.name, s.theme, s.count())).collect();
    assert_eq!(names, [("Zoo 10", 2, 1), ("Zoo é 9", 0, 1)]);
    assert_eq!(all[0].tabs, s);
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 6);
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn the_one_used_before_comes_first() {
    let one = |name: &str, used| Space {
        used,
        ..Space::new(None, name, Session::default())
    };
    let all = [one("Alpha", 3), one("beta", 1), one("Gamma", 2)];
    assert_eq!(fitting(&all, 0, ""), [2, 1, 0]);
    assert_eq!(fitting(&all, 0, " MM"), [2]);
    assert!(fitting(&all, 0, "x").is_empty());
    assert_eq!(problem(" "), "Type a name");
    assert!(!problem("a\nb").is_empty() && problem("Projekt é").is_empty());
}
