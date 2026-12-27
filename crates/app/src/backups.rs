//! The windows for encrypted backups. The program `restic` does the work, see the crate `backup`.
//! The password is in the entry, and in the system's keyring if the user wants that.
use crate::{
    batch::items, copies::size, edits, find::number, keep, look, model::Rows, props, session, App,
};
use backup::{place, restored, Entry, Missing, Place, Progress, Restic, Snapshot, Trouble};
use gtk::{gdk, gio, glib, prelude::*};
use organizer::visible;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::Duration,
};
use zeroize::Zeroizing;

const LEAST: usize = 8;

/// What `restic` is doing for a window: a bar, a line of text, and a button to stop it.
struct Work {
    root: gtk::Box,
    bar: gtk::ProgressBar,
    end: gtk::Button,
    said: gtk::Label,
    busy: Cell<bool>,
    stop: RefCell<Arc<AtomicBool>>,
    /// Told when `busy` changes.
    changed: RefCell<Option<Rc<dyn Fn()>>>,
}

/// Work that must not end unasked with the main window.
#[derive(Default)]
pub struct Now(RefCell<Vec<Weak<Work>>>);

impl Now {
    fn busy(&self) -> Vec<Rc<Work>> {
        let all = self.0.borrow();
        all.iter()
            .filter_map(Weak::upgrade)
            .filter(|w| w.busy.get())
            .collect()
    }
}

fn label(class: &str) -> gtk::Label {
    let l = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(70)
        .build();
    l.add_css_class(class);
    l
}

fn line() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, 8)
}

fn doing(p: &Progress) -> String {
    format!(
        "{} of {} files, {} of {}",
        number(p.files),
        number(p.of_files),
        size(p.bytes),
        size(p.of_bytes)
    )
}

impl Work {
    fn new(app: &App) -> Rc<Work> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let (bar, end, said) = (
            gtk::ProgressBar::builder()
                .hexpand(true)
                .valign(gtk::Align::Center)
                .build(),
            gtk::Button::with_label("Stop"),
            label("dim-label"),
        );
        let l = line();
        l.append(&bar);
        l.append(&end);
        bar.bind_property("visible", &end, "visible").build();
        bar.set_visible(false);
        end.set_visible(false);
        root.append(&l);
        root.append(&said);
        let w = Rc::new(Work {
            root,
            bar,
            end,
            said,
            busy: Cell::default(),
            stop: RefCell::default(),
            changed: RefCell::default(),
        });
        let own = Rc::downgrade(&w);
        w.end.connect_clicked(move |_| {
            if let Some(w) = own.upgrade() {
                w.said.set_text("Stopping…");
                w.stop.borrow().store(true, Relaxed);
            }
        });
        let mut all = app.backing.0.borrow_mut();
        all.retain(|w| w.strong_count() > 0);
        all.push(Rc::downgrade(&w));
        w
    }

    fn set(&self, busy: bool) {
        self.busy.set(busy);
        self.bar.set_visible(busy);
        let f = self.changed.borrow().clone();
        f.iter().for_each(|f| f());
    }

    fn say(&self, text: &str, class: &str) {
        self.said.set_text(text);
        self.said.set_tooltip_text(None);
        self.said.set_css_classes(&[class]);
    }

    /// The first few that are missing, and more of them on hover.
    fn say_missing(&self, text: &str, m: &Missing) {
        let mut all = format!("{text}\n{}", m.named[..m.named.len().min(3)].join("\n"));
        if m.count > 3 {
            all += &format!("\nand {} more", number(m.count as u64 - 3));
        }
        self.say(&all, "problem");
        let list = m.named.iter().take(30).cloned().collect::<Vec<_>>();
        self.said.set_tooltip_text(Some(&list.join("\n")));
    }

    async fn run<T: Send + 'static>(
        self: &Rc<Self>,
        what: &str,
        f: impl FnOnce(&AtomicBool, &Mutex<Progress>) -> Result<T, Trouble> + Send + 'static,
    ) -> Result<T, Trouble> {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(stop.clone());
        let now = Arc::new(Mutex::new(Progress::default()));
        self.say(what, "dim-label");
        self.bar.set_fraction(0.0);
        self.set(true);
        let (w, p, s) = (Rc::downgrade(self), now.clone(), stop.clone());
        let what = what.to_owned();
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let w = w.upgrade().filter(|w| w.busy.get());
            // The next one has its own.
            let Some(w) = w.filter(|w| Arc::ptr_eq(&w.stop.borrow(), &s)) else {
                return glib::ControlFlow::Break;
            };
            if s.load(Relaxed) {
                return glib::ControlFlow::Continue;
            }
            let p = p.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if p.of_files == 0 {
                w.bar.pulse();
            } else {
                let f = p.bytes as f64 / p.of_bytes.max(1) as f64;
                w.bar.set_fraction(f.min(1.0));
                w.said.set_text(&format!("{what} {}", doing(&p)));
            }
            glib::ControlFlow::Continue
        });
        let r = gio::spawn_blocking(move || f(&stop, &now)).await;
        self.said.set_text("");
        self.set(false);
        r.unwrap_or_else(|_| Err(Trouble::Other("Something went wrong".into())))
    }
}

/// Asks before work ends, and says whether to close now.
fn ask(app: &Rc<App>, all: Vec<Rc<Work>>, win: &gtk::Window) -> glib::Propagation {
    if all.is_empty() {
        return glib::Propagation::Proceed;
    }
    let (app, win) = (app.clone(), win.clone());
    glib::spawn_future_local(async move {
        let title = "restic is still working";
        let more = "If you stop a backup now, the next one goes on from there. \
                    If you stop restoring, what is restored by then stays.";
        let d = edits::question(&app, title, more, &["Go on", "Stop it and close"]);
        if edits::chosen(d).await == 1 {
            for w in all {
                w.stop.borrow().store(true, Relaxed);
                w.busy.set(false);
            }
            win.close();
        }
    });
    glib::Propagation::Stop
}

pub fn may_close(app: &Rc<App>) -> glib::Propagation {
    ask(app, app.backing.busy(), app.win.upcast_ref())
}

fn hold<T: 'static>(app: &Rc<App>, win: &gtk::Window, work: &Rc<Work>, view: Rc<T>) {
    // Kept until the window closes.
    let own = RefCell::new(Some(view));
    let (a, w) = (Rc::downgrade(app), Rc::downgrade(work));
    win.connect_close_request(move |win| {
        if let (Some(a), Some(w)) = (a.upgrade(), w.upgrade().filter(|w| w.busy.get())) {
            return ask(&a, vec![w], win);
        }
        own.take();
        glib::Propagation::Proceed
    });
}

async fn choose(win: &gtk::Window, title: &str, at: Option<&Path>) -> Option<PathBuf> {
    let action = gtk::FileChooserAction::SelectFolder;
    let d = gtk::FileChooserNative::new(Some(title), Some(win), action, Some("_Choose"), None);
    d.set_modal(true);
    if let Some(p) = at {
        let _ = d.set_current_folder(Some(&gio::File::for_path(p)));
    }
    let r = d.run_future().await;
    let file = d.file().filter(|_| r == gtk::ResponseType::Accept)?;
    d.destroy();
    file.path()
}

/// What is remembered: the place, when the last backup was made, and the folders.
#[derive(Debug, Default, PartialEq)]
struct Set {
    to: Option<PathBuf>,
    last: i64,
    folders: Vec<PathBuf>,
}

fn encode(s: &Set) -> Vec<u8> {
    let to = s.to.as_ref().map_or(OsStr::new(""), |p| p.as_os_str());
    let last = s.last.to_string();
    let mut all = vec![b"1", to.as_bytes(), last.as_bytes()];
    all.extend(s.folders.iter().map(|f| f.as_os_str().as_bytes()));
    all.join(&0)
}

fn decode(b: &[u8]) -> Option<Set> {
    let mut all = b.split(|b| *b == 0);
    all.next().filter(|v| v == b"1")?;
    let path = |b: &[u8]| PathBuf::from(OsString::from_vec(b.into()));
    let to = Some(path(all.next()?)).filter(|p| p.is_absolute());
    let last = std::str::from_utf8(all.next()?).ok()?.parse().ok()?;
    let folders = all.map(path).filter(|p| p.is_absolute()).collect();
    Some(Set { to, last, folders })
}

fn file() -> PathBuf {
    crate::data_dir().join("backup")
}

/// Takes the place of those in it, and is left out if one of them holds it.
fn add(all: &mut Vec<PathBuf>, new: PathBuf) {
    if !all.iter().any(|a| new.starts_with(a)) {
        all.retain(|a| !a.starts_with(&new));
        all.push(new);
    }
}

/// How things are before a backup.
struct Look {
    place: Option<Result<Place, String>>,
    gone: Option<PathBuf>,
    within: bool,
    same_drive: bool,
}

fn survey(folders: &[PathBuf], to: Option<PathBuf>) -> Look {
    let real = |p: &Path| p.canonicalize().unwrap_or(p.into());
    let to = to.map(|t| real(&t));
    let gone = folders.iter().find(|f| !f.is_dir()).cloned();
    let place = to.as_ref().map(|t| place(t));
    let at = match &place {
        Some(Ok(Place::New(p) | Place::Has(p))) => Some(p),
        _ => None,
    };
    let folders: Vec<_> = folders.iter().map(|f| real(f)).collect();
    let drive = |p: &Path| p.metadata().ok().map(|m| m.dev());
    let of = to.as_ref().and_then(|t| drive(t));
    Look {
        within: at.is_some_and(|p| backup::within(&folders, p)),
        same_drive: of.is_some() && folders.iter().any(|f| drive(f) == of),
        place,
        gone,
    }
}

struct View {
    app: Weak<App>,
    win: gtk::Window,
    set: RefCell<Set>,
    /// Where the backup is or will be, once that is known and good.
    place: RefCell<Option<Place>>,
    kept: RefCell<Option<Zeroizing<String>>>,
    installed: Cell<bool>,
    round: Cell<u32>,
    counting: RefCell<Arc<AtomicBool>>,
    big: gtk::Label,
    install: gtk::Box,
    list: gtk::Box,
    amount: gtk::Label,
    to: gtk::Label,
    about: gtk::Label,
    pass: gtk::PasswordEntry,
    again: gtk::PasswordEntry,
    warning: gtk::Label,
    remember: gtk::CheckButton,
    inputs: gtk::Box,
    go: gtk::Button,
    past: gtk::Button,
    check: gtk::Button,
    work: Rc<Work>,
}

impl View {
    fn dir(&self) -> Option<PathBuf> {
        match &*self.place.borrow() {
            Some(Place::New(p) | Place::Has(p)) => Some(p.clone()),
            None => None,
        }
    }

    fn is_new(&self) -> bool {
        matches!(*self.place.borrow(), Some(Place::New(_)))
    }

    fn show(&self) {
        let ready = self.installed.get() && !self.work.busy.get() && self.place.borrow().is_some();
        let has = ready && !self.is_new();
        self.inputs.set_sensitive(!self.work.busy.get());
        self.go
            .set_sensitive(ready && !self.set.borrow().folders.is_empty());
        self.past.set_sensitive(has);
        self.check.set_sensitive(has);
        self.again.set_visible(self.is_new());
        self.warning.set_visible(self.is_new());
        self.pass
            .set_placeholder_text(Some(match self.kept.borrow().is_some() {
                true => "Password: from the keyring",
                false => "Password",
            }));
        let last = Some(self.set.borrow().last).filter(|l| *l > 0);
        let last = last.and_then(props::when);
        self.big.set_text(&match last {
            Some(t) => format!("Last backup {}", &t[..t.len() - 3]),
            None => "No backup made here yet".into(),
        });
    }

    /// After the folders or the place have changed.
    fn look(self: &Rc<Self>) {
        while let Some(w) = self.list.first_child() {
            self.list.remove(&w);
        }
        let folders = self.set.borrow().folders.clone();
        for f in &folders {
            let l = line();
            l.append(&look::icon("fm-folder-symbolic"));
            let name = props::text(&visible(f.as_os_str()));
            name.set_hexpand(true);
            l.append(&name);
            let b = gtk::Button::from_icon_name("fm-x-symbolic");
            b.add_css_class("flat");
            look::name(&b, &format!("Leave out {}", visible(f.as_os_str())));
            let (v, f) = (Rc::downgrade(self), f.clone());
            b.connect_clicked(move |_| {
                if let Some(v) = v.upgrade() {
                    v.set.borrow_mut().folders.retain(|o| *o != f);
                    v.look();
                }
            });
            l.append(&b);
            self.list.append(&l);
        }
        self.place.take();
        self.kept.take();
        self.show();
        self.counting.borrow().store(true, Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.counting.replace(stop.clone());
        self.amount.set_text(match folders.is_empty() {
            true => "Add the folders that should be in the backup",
            false => "Counting…",
        });
        let round = self.round.get().wrapping_add(1);
        self.round.set(round);
        let (v, to) = (Rc::downgrade(self), self.set.borrow().to.clone());
        glib::spawn_future_local(async move {
            let f = folders.clone();
            let found = gio::spawn_blocking(move || survey(&f, to)).await;
            let now = || v.upgrade().filter(|v| v.round.get() == round);
            let (Some(own), Ok(found)) = (now(), found) else {
                return;
            };
            own.placed(found);
            let dir = own.dir();
            drop(own);
            if let Some(d) = dir {
                let kept = keep::backup(&d).find(true).await;
                let Some(own) = now() else { return };
                if let keep::Found::Text(t) = kept {
                    own.kept.replace(Some(t));
                    own.remember.set_active(true);
                }
                own.show();
            }
            if folders.is_empty() {
                return;
            }
            let all = gio::spawn_blocking(move || {
                let one = |f: &PathBuf| search::usage(f, &stop, &Default::default());
                folders.iter().map(one).collect::<Result<Vec<_>, _>>()
            });
            let (all, Some(own)) = (all.await, now()) else {
                return;
            };
            match all {
                Ok(Ok(all)) => own.amount.set_text(&amount(&all)),
                Ok(Err(why)) => own.amount.set_text(&why),
                Err(_) => {}
            }
        });
    }

    fn placed(&self, l: Look) {
        let mut good = None;
        let mut class = "problem";
        let text = match l.place {
            _ if l.gone.is_some() => {
                let f = l.gone.unwrap_or_default();
                format!("{} isn't there now", visible(f.as_os_str()))
            }
            None => {
                class = "dim-label";
                "Choose another drive, so that a broken one takes only one of the two".into()
            }
            Some(Err(why)) => why,
            Some(Ok(_)) if l.within => {
                "The backup can't be inside a folder that is backed up, nor the other way round"
                    .into()
            }
            Some(Ok(p)) => {
                class = "dim-label";
                let mut text = match &p {
                    Place::New(_) => "A new backup is made there".to_owned(),
                    Place::Has(_) => "There is a backup already. Another one is added, which \
                                      takes room only for what is new"
                        .into(),
                };
                if l.same_drive {
                    class = "problem";
                    text += ". It is on the same drive as your files: this helps if you delete \
                             something, but not if the drive breaks";
                }
                good = Some(p);
                text
            }
        };
        self.about.set_text(&text);
        self.about.set_css_classes(&[class]);
        if matches!(good, Some(Place::Has(_))) {
            self.pass.grab_focus();
        }
        self.place.replace(good);
        let to = self.set.borrow().to.clone();
        let to = self.dir().or(to);
        self.to.set_text(&match to {
            Some(p) => visible(p.as_os_str()),
            None => "No place chosen yet".into(),
        });
        self.show();
    }

    /// With the password that was typed, or else the one from the keyring.
    fn restic(&self) -> Option<Restic> {
        let typed = Zeroizing::new(self.pass.text().to_string());
        // `restic` leaves out white space around it.
        let typed = Zeroizing::new(typed.trim().to_owned());
        let problem = match () {
            _ if typed.is_empty() && self.kept.borrow().is_none() => "Type the password",
            _ if !self.is_new() => "",
            _ if typed.is_empty() => "",
            _ if typed.chars().count() < LEAST => "The password needs at least 8 characters",
            _ if self.again.text().trim() != &**typed => "The two passwords are not the same",
            _ => "",
        };
        if !problem.is_empty() {
            self.work.say(problem, "problem");
            self.pass.grab_focus();
            return None;
        }
        let word = match typed.is_empty() {
            true => self.kept.borrow().clone()?,
            false => typed,
        };
        Some(Restic::new(OsStr::new("restic"), &self.dir()?, word))
    }

    /// The password was right: now it is kept or forgotten, as the user wants.
    async fn proved(&self) {
        let Some(dir) = self.dir() else { return };
        let what = keep::backup(&dir);
        let typed = Zeroizing::new(self.pass.text().trim().to_owned());
        let r = match self.remember.is_active() {
            true if typed.is_empty() => return,
            true => what.keep(&typed).await.map(|()| {
                self.kept.replace(Some(typed));
            }),
            false if self.kept.borrow().is_some() => {
                let r = what.forget().await;
                // Still needed while the window is open, but no longer from there.
                if r.is_ok() {
                    if let Some(k) = self.kept.take().filter(|_| typed.is_empty()) {
                        self.pass.set_text(&k);
                    }
                }
                r
            }
            false => return,
        };
        if let (Err(e), Some(app)) = (r, self.app.upgrade()) {
            app.say(&format!("The keyring could not be changed: {e}"));
        }
        self.show();
    }

    fn save(&self) {
        let all = encode(&self.set.borrow());
        let app = self.app.clone();
        glib::spawn_future_local(async move {
            let r = gio::spawn_blocking(move || session::write(&file(), &all)).await;
            if let (Ok(Err(e)), Some(a)) = (r, app.upgrade()) {
                a.say(&format!(
                    "The settings of the backup could not be saved: {e}"
                ));
            }
        });
    }

    async fn make(self: Rc<Self>) {
        let Some(r) = self.restic() else { return };
        let (new, folders) = (self.is_new(), self.set.borrow().folders.clone());
        // Remembered even if it is stopped: the next one goes on from there.
        self.save();
        let made = self.work.run("Saving.", move |stop, now| {
            if new {
                r.create(stop)?;
            }
            // It may have been unplugged since it was looked at.
            if let Some(f) = folders.iter().find(|f| !f.is_dir()) {
                let f = visible(f.as_os_str());
                return Err(Trouble::Other(format!("{f} isn't there now")));
            }
            r.backup(&folders, stop, |p| {
                *now.lock().unwrap_or_else(|e| e.into_inner()) = p;
            })
        });
        let made = made.await;
        if new {
            // Also if only that much was done.
            if let Some(d) = self.dir().filter(|d| d.join("config").is_file()) {
                self.place.replace(Some(Place::Has(d)));
                self.again.set_text("");
                self.about.set_text("There is a backup");
                self.about.set_css_classes(&["dim-label"]);
            }
        }
        match made {
            Ok(s) => {
                self.proved().await;
                let now = glib::DateTime::now_utc().map_or(0, |t| t.to_unix());
                self.set.borrow_mut().last = now;
                self.save();
                self.show();
                let text = format!(
                    "Done: {} new, {} changed, {} as before. The backup grew by {}.",
                    number(s.new),
                    number(s.changed),
                    number(s.same),
                    size(s.added)
                );
                match s.missing.count {
                    0 => self.work.say(&text, "dim-label"),
                    n => {
                        let text = format!(
                            "{text}\n{} could not be read, and what is in there is not in the backup:",
                            items(n)
                        );
                        self.work.say_missing(&text, &s.missing);
                    }
                }
            }
            Err(Trouble::Stopped) => {
                let text = "Stopped. The next backup goes on from there.";
                self.work.say(text, "dim-label");
            }
            Err(e) => self.wrong(&e),
        }
        self.show();
    }

    fn wrong(&self, e: &Trouble) {
        self.work.say(&e.to_string(), "problem");
        if *e == Trouble::WrongPassword {
            self.pass.grab_focus();
        }
    }

    async fn test(self: Rc<Self>) {
        let Some(r) = self.restic() else { return };
        let what = "Reading and checking all of the backup…";
        match self.work.run(what, move |stop, _| r.check(stop)).await {
            Ok(()) => {
                self.proved().await;
                self.work.say(
                    "The whole backup was read, and all of it is good.",
                    "dim-label",
                );
            }
            Err(Trouble::Stopped) => self.work.say("Stopped", "dim-label"),
            Err(Trouble::Other(why)) => {
                let text = format!(
                    "The backup is damaged or can't be read: {why}\nDon't delete it: what is \
                     good in it can still be restored. Make a new one in another place."
                );
                self.work.say(&text, "problem");
            }
            Err(e) => self.wrong(&e),
        }
    }

    async fn look_back(self: Rc<Self>) {
        let (Some(r), Some(app)) = (self.restic(), self.app.upgrade()) else {
            return;
        };
        let got = self.work.run("Opening the backup…", move |stop, _| {
            r.snapshots(stop).map(|s| (r, s))
        });
        match got.await {
            Ok((_, s)) if s.is_empty() => self.work.say("There is nothing in it yet", "dim-label"),
            Ok((r, s)) => {
                self.proved().await;
                past(&app, &self.win, r, s);
            }
            Err(Trouble::Stopped) => self.work.say("Stopped", "dim-label"),
            Err(e) => self.wrong(&e),
        }
    }
}

/// What a backup of these would hold.
fn amount(all: &[search::Usage]) -> String {
    let top = |f: fn(&search::Node) -> u64| -> u64 { all.iter().map(|u| f(&u.nodes[0])).sum() };
    let n = top(|n| u64::from(n.items));
    let mut text = format!("{}, about {}", items(n as usize), size(top(|n| n.size)));
    let sum = |f: fn(&search::Usage) -> usize| all.iter().map(f).sum::<usize>();
    let (skipped, drives) = (sum(|u| u.skipped), sum(|u| u.other_drives));
    if skipped > 0 {
        let n = number(skipped as u64);
        text += &format!(". {n} can't be read and would be missing");
    }
    if drives > 0 {
        let s = if drives == 1 { "" } else { "s" };
        text += &format!(". Without {drives} other drive{s} in there");
    }
    text
}

pub fn open(app: &Rc<App>) {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Encrypted backup")
        .default_width(620)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.add_css_class("props");
    let entry = |what: &str| {
        let e = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .placeholder_text(what)
            .build();
        look::name(&e, what);
        e
    };
    let button = |text: &str| gtk::Button::with_mnemonic(text);
    let head = |text: &str| {
        let l = label("heading");
        l.set_text(text);
        l
    };
    let install = gtk::Box::new(gtk::Orientation::Vertical, 4);
    install.set_visible(false);
    let inputs = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let warning = label("problem");
    warning.set_text(
        "Write the password down and keep it away from this computer. Without it nobody can \
         open the backup, not even you.",
    );
    let (choose_to, add_folder) = (button("Ch_oose…"), button("_Add a folder…"));
    let v = Rc::new(View {
        app: Rc::downgrade(app),
        win,
        set: RefCell::default(),
        place: RefCell::default(),
        kept: RefCell::default(),
        installed: Cell::default(),
        round: Cell::default(),
        counting: RefCell::default(),
        big: label("big"),
        install,
        list: gtk::Box::new(gtk::Orientation::Vertical, 2),
        amount: label("dim-label"),
        to: label("name"),
        about: label("dim-label"),
        pass: entry("Password"),
        again: entry("The same password again"),
        warning,
        remember: gtk::CheckButton::with_mnemonic("Re_member in the system's keyring"),
        inputs,
        go: button("_Back up now"),
        past: button("_Restore…"),
        check: button("_Check the backup"),
        work: Work::new(app),
    });
    v.go.add_css_class("suggested-action");
    add_folder.set_halign(gtk::Align::Start);
    let to = line();
    to.append(&look::icon("fm-hard-drive-symbolic"));
    v.to.set_hexpand(true);
    to.append(&v.to);
    to.append(&choose_to);
    let (what, wher, word) = (head("What"), head("Where"), head("Password"));
    for w in [
        what.upcast_ref::<gtk::Widget>(),
        v.list.upcast_ref(),
        add_folder.upcast_ref(),
        v.amount.upcast_ref(),
        wher.upcast_ref(),
        to.upcast_ref(),
        v.about.upcast_ref(),
        word.upcast_ref(),
        v.pass.upcast_ref(),
        v.again.upcast_ref(),
        v.warning.upcast_ref(),
        v.remember.upcast_ref(),
    ] {
        v.inputs.append(w);
    }
    let last = line();
    last.append(&v.past);
    last.append(&v.check);
    v.go.set_hexpand(true);
    v.go.set_halign(gtk::Align::End);
    last.append(&v.go);
    for w in [
        v.big.upcast_ref::<gtk::Widget>(),
        v.install.upcast_ref(),
        v.inputs.upcast_ref(),
        v.work.root.upcast_ref(),
        last.upcast_ref(),
    ] {
        page.append(w);
    }
    v.win.set_child(Some(&page));

    let own = Rc::downgrade(&v);
    v.work.changed.replace(Some(Rc::new(move || {
        own.upgrade().iter().for_each(|v| v.show());
    })));
    let own = Rc::downgrade(&v);
    v.go.connect_clicked(move |_| {
        if let Some(v) = own.upgrade() {
            glib::spawn_future_local(v.make());
        }
    });
    let own = Rc::downgrade(&v);
    v.check.connect_clicked(move |_| {
        if let Some(v) = own.upgrade() {
            glib::spawn_future_local(v.test());
        }
    });
    let own = Rc::downgrade(&v);
    v.past.connect_clicked(move |_| {
        if let Some(v) = own.upgrade() {
            glib::spawn_future_local(v.look_back());
        }
    });
    for (b, folder) in [(&add_folder, true), (&choose_to, false)] {
        let own = Rc::downgrade(&v);
        b.connect_clicked(move |_| {
            let Some(v) = own.upgrade() else { return };
            glib::spawn_future_local(async move {
                let title = match folder {
                    true => "Add a folder to the backup",
                    false => "Where to put the backup",
                };
                let at = v.set.borrow().to.clone().filter(|_| !folder);
                let Some(p) = choose(&v.win, title, at.as_deref()).await else {
                    return;
                };
                match folder {
                    true => add(&mut v.set.borrow_mut().folders, p),
                    false => v.set.borrow_mut().to = Some(p),
                }
                v.look();
            });
        });
    }

    // At first what is selected, or else the folder being shown.
    let mut here = app.current().map_or(vec![], |p| p.selected());
    here.extend(app.current().map(|p| p.path()));
    let own = v.clone();
    glib::spawn_future_local(async move {
        let start = gio::spawn_blocking(move || {
            let set = std::fs::read(file()).ok().and_then(|b| decode(&b));
            let set = set.unwrap_or_else(|| {
                let shown = here.pop();
                here.retain(|p| remote::split(p).is_none() && p.is_dir());
                if here.is_empty() {
                    here.extend(shown.filter(|p| remote::split(p).is_none()));
                }
                let mut folders = vec![];
                here.into_iter().for_each(|p| add(&mut folders, p));
                Set {
                    folders,
                    ..Set::default()
                }
            });
            (set, backup::installed(OsStr::new("restic")))
        });
        let Ok((set, there)) = start.await else {
            return;
        };
        own.set.replace(set);
        own.installed.set(there.is_ok());
        if let Err(e) = there {
            let problem = label("problem");
            problem.set_text(&format!(
                "{e}. It makes the backups, and is free. Install it with this command in a \
                 terminal, then open this window again:"
            ));
            let command = props::text("sudo apt install restic");
            command.add_css_class("monospace");
            command.set_selectable(true);
            own.install.append(&problem);
            own.install.append(&command);
            own.install.set_visible(true);
        }
        own.look();
    });
    v.show();
    v.win.present();
    let work = v.work.clone();
    let win = v.win.clone();
    hold(app, &win, &work, v);
}

/// The window with what is in the backups.
struct Past {
    app: Weak<App>,
    win: gtk::Window,
    restic: Arc<Restic>,
    all: Vec<Snapshot>,
    which: gtk::DropDown,
    dir: RefCell<String>,
    list: RefCell<Vec<Entry>>,
    /// By path, from any folder. What is in a folder that goes too is not in here.
    ticks: RefCell<BTreeMap<String, Entry>>,
    rows: Rows,
    sel: gtk::SingleSelection,
    bound: RefCell<Vec<gtk::ListItem>>,
    filling: Cell<bool>,
    up: gtk::Button,
    place: gtk::Label,
    /// The new folder is made in here.
    into: RefCell<PathBuf>,
    to: gtk::Label,
    choose: gtk::Button,
    go: gtk::Button,
    work: Rc<Work>,
}

struct Parts {
    tick: gtk::CheckButton,
    icon: gtk::Image,
    name: gtk::Label,
    size: gtk::Label,
    time: gtk::Label,
}

fn parts(item: &gtk::ListItem) -> Option<Parts> {
    let tick: gtk::CheckButton = item.child()?.first_child().and_downcast()?;
    let icon: gtk::Image = tick.next_sibling().and_downcast()?;
    let name: gtk::Label = icon.next_sibling().and_downcast()?;
    let size: gtk::Label = name.next_sibling().and_downcast()?;
    Some(Parts {
        time: size.next_sibling().and_downcast()?,
        tick,
        icon,
        name,
        size,
    })
}

fn row() -> gtk::Box {
    let all = line();
    all.append(&gtk::CheckButton::new());
    all.append(&look::icon(""));
    let name = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .build();
    all.append(&name);
    for (class, width) in [("number", 9), ("dim-label", 17)] {
        let l = gtk::Label::builder().xalign(1.0).width_chars(width).build();
        l.add_css_class(class);
        all.append(&l);
    }
    all
}

/// The folder above, "/" at the top.
fn above(dir: &str) -> &str {
    match dir.rfind('/') {
        None | Some(0) => "/",
        Some(i) => &dir[..i],
    }
}

/// Whether one of the folders it is in is ticked.
fn goes_with<T>(ticks: &BTreeMap<String, T>, path: &str) -> bool {
    let mut p = path;
    while p != "/" {
        p = above(p);
        if ticks.contains_key(p) {
            return true;
        }
    }
    false
}

impl Past {
    fn id(&self) -> Option<String> {
        self.all
            .get(self.which.selected() as usize)
            .map(|s| s.id.clone())
    }

    fn fill(&self, item: &gtk::ListItem) {
        let list = self.list.borrow();
        let (Some(p), Some(e)) = (parts(item), list.get(item.position() as usize)) else {
            return;
        };
        let icon = listing::kind(e.name().as_bytes(), e.is_dir).1;
        p.icon.set_icon_name(Some(icon));
        p.icon.set_css_classes(&["kind", icon]);
        let name = visible(OsStr::new(e.name()));
        p.name.set_text(&name);
        let size = match e.is_dir {
            true => "Folder".into(),
            false => size(e.size),
        };
        p.size.set_text(&size);
        let time = props::when(e.time).unwrap_or_default();
        let time = time.get(..16).unwrap_or_default();
        p.time.set_text(time);
        let ticks = self.ticks.borrow();
        let with = goes_with(&ticks, &e.path);
        self.filling.set(true);
        p.tick.set_active(with || ticks.contains_key(&e.path));
        self.filling.set(false);
        p.tick.set_sensitive(!with);
        look::spoken(&p.tick, &format!("Restore {name}"));
        if let Some(row) = item.child() {
            look::spoken(&row, &format!("{name}, {size}, {time}"));
        }
    }

    fn show(&self) {
        for item in &*self.bound.borrow() {
            self.fill(item);
        }
        let busy = self.work.busy.get();
        let dir = self.dir.borrow();
        self.place.set_text(&visible(OsStr::new(&*dir)));
        self.up.set_sensitive(!busy && *dir != "/");
        self.which.set_sensitive(!busy);
        self.choose.set_sensitive(!busy);
        self.go.set_sensitive(!busy);
        self.go.set_label(&match self.ticks.borrow().len() {
            0 => "_Restore everything…".into(),
            n => format!("_Restore {}…", items(n)),
        });
        let into = self.into.borrow();
        let text = format!("Into a new folder in {}", visible(into.as_os_str()));
        self.to.set_text(&text);
    }

    fn set(&self, i: u32, on: bool) {
        let Some(e) = self.list.borrow().get(i as usize).cloned() else {
            return;
        };
        let mut ticks = self.ticks.borrow_mut();
        if on && !goes_with(&ticks, &e.path) {
            let below = format!("{}/", e.path);
            ticks.retain(|p, _| !e.is_dir || !p.starts_with(&below));
            ticks.insert(e.path.clone(), e);
        } else if !on {
            ticks.remove(&e.path);
        }
        drop(ticks);
        self.show();
    }

    async fn enter(self: Rc<Self>, dir: String) {
        let (Some(id), false) = (self.id(), self.work.busy.get()) else {
            return;
        };
        let (r, d) = (self.restic.clone(), dir.clone());
        let got = self
            .work
            .run("Reading…", move |stop, _| r.list(&id, &d, stop));
        match got.await {
            Ok(list) => {
                let n = list.len() as u32;
                self.list.replace(list);
                self.dir.replace(dir);
                self.rows.set(n);
                self.work.say(
                    if n == 0 { "This folder is empty" } else { "" },
                    "dim-label",
                );
            }
            Err(Trouble::Stopped) => {}
            Err(e) => self.work.say(&e.to_string(), "problem"),
        }
        self.show();
    }

    fn activate(self: &Rc<Self>, i: u32) {
        let Some(e) = self.list.borrow().get(i as usize).cloned() else {
            return;
        };
        if e.is_dir && e.unclear() {
            let text = "The name of this folder has characters that can't be shown, so it can't \
                        be opened here. It can be restored.";
            self.work.say(text, "dim-label");
        } else if e.is_dir {
            glib::spawn_future_local(self.clone().enter(e.path));
        }
    }

    /// Another backup, from its top or its only folder.
    fn start(self: &Rc<Self>) {
        self.ticks.borrow_mut().clear();
        let one = self.all.get(self.which.selected() as usize);
        let one = one.and_then(|s| match &s.folders[..] {
            [f] if !f.contains('\u{fffd}') => Some(f.clone()),
            _ => None,
        });
        glib::spawn_future_local(self.clone().enter(one.unwrap_or("/".into())));
    }

    async fn restore(self: Rc<Self>) {
        let (Some(id), Some(app)) = (self.id(), self.app.upgrade()) else {
            return;
        };
        let when = self.all.get(self.which.selected() as usize).map(|s| s.time);
        let when = when.and_then(props::when).unwrap_or_default();
        let when = when.get(..16).unwrap_or_default().replace(':', ".");
        let pick: Vec<_> = self.ticks.borrow().values().cloned().collect();
        let into = self.into.borrow().clone();
        let (r, i, p, d) = (self.restic.clone(), id.clone(), pick.clone(), into.clone());
        let counted = self.work.run("Counting…", move |stop, _| {
            let (n, bytes) = r.count(&i, &p, stop)?;
            Ok((n, bytes, free(&d)?))
        });
        let (n, bytes, free) = match counted.await {
            Ok(c) => c,
            Err(Trouble::Stopped) => return,
            Err(e) => return self.work.say(&e.to_string(), "problem"),
        };
        if bytes > free {
            let text = format!(
                "These are {}, but only {} are free there. Choose another place.",
                size(bytes),
                size(free)
            );
            return self.work.say(&text, "problem");
        }
        let title = format!("Restore {}, {}?", items(n as usize), size(bytes));
        let more = format!(
            "All of it goes into a new folder in {}. Nothing that is there now is changed.",
            visible(into.as_os_str())
        );
        let d = edits::question(&app, &title, &more, &["Cancel", "Restore"]);
        if edits::chosen(d).await != 1 {
            return;
        }
        let only = match &pick[..] {
            [e] if !e.unclear() => Some(e.path.clone()),
            _ => None,
        };
        let r = self.restic.clone();
        let done = self
            .work
            .run("Restoring, and comparing all of it…", move |stop, _| {
                let base = format!("Restored from {when}");
                let names = (1..100).map(|i| match i {
                    1 => into.join(&base),
                    i => into.join(format!("{base} ({i})")),
                });
                let mut free = names.filter(|p| p.symlink_metadata().is_err());
                let into = free.next().unwrap_or_else(|| into.join(&base));
                let r = r.restore(&id, &pick, &into, stop);
                let some = into.is_dir();
                Ok((r, into, some))
            });
        let (done, into, some) = match done.await {
            Ok(d) => d,
            Err(e) => return self.work.say(&e.to_string(), "problem"),
        };
        let place = visible(into.as_os_str());
        let part = match some {
            true => format!(". What was restored by then is in {place}"),
            false => String::new(),
        };
        match done {
            Ok(m) if m.count == 0 => {
                let text = format!("Restored and compared: {} in {place}", items(n as usize));
                self.work.say(&text, "dim-label");
            }
            Ok(m) => {
                let text = format!(
                    "There were problems with {}. What could be restored is in {place}, but was \
                     not compared:",
                    items(m.count)
                );
                self.work.say_missing(&text, &m);
            }
            Err(e) => self.work.say(&format!("{e}{part}"), "problem"),
        }
        if some {
            let show = only.map_or(into.clone(), |p| restored(&into, &p));
            app.with_pane(|p| p.go_to_item(&show));
        }
    }
}

/// Bytes that this user can still write there.
fn free(dir: &Path) -> Result<u64, Trouble> {
    let s = rustix::fs::statvfs(dir).map_err(std::io::Error::from)?;
    Ok(s.f_bavail.saturating_mul(s.f_frsize))
}

fn past(app: &Rc<App>, behind: &gtk::Window, restic: Restic, all: Vec<Snapshot>) {
    let win = gtk::Window::builder()
        .transient_for(behind)
        .title("Restore from the backup")
        .default_width(820)
        .default_height(620)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.add_css_class("props");
    let several = all.iter().any(|s| s.host != all[0].host);
    let names: Vec<_> = all
        .iter()
        .map(|s| {
            let t = props::when(s.time).unwrap_or_default();
            match several {
                true => format!("{t}, {}", s.host),
                false => t,
            }
        })
        .collect();
    let names: Vec<_> = names.iter().map(|n| &**n).collect();
    let which = gtk::DropDown::from_strings(&names);
    look::name(&which, "Which backup");
    let up = gtk::Button::from_icon_name("fm-arrow-up-symbolic");
    look::name(&up, "The folder above");
    let place = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::Start)
        .build();
    let top = line();
    top.append(&gtk::Label::new(Some("As it was on")));
    top.append(&which);
    top.append(&up);
    top.append(&place);
    page.append(&top);

    let rows = Rows::new();
    let sel = gtk::SingleSelection::new(Some(rows.clone()));
    let factory = gtk::SignalListItemFactory::new();
    let list = gtk::ListView::new(Some(sel.clone()), Some(factory.clone()));
    look::spoken(&list, "What is in the backup");
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    for c in ["review", "copies"] {
        scroll.add_css_class(c);
    }
    page.append(&scroll);
    let work = Work::new(app);
    page.append(&work.root);
    let go = gtk::Button::builder().use_underline(true).build();
    go.add_css_class("suggested-action");
    let choose_to = gtk::Button::with_mnemonic("Another _place…");
    let to = label("dim-label");
    to.set_hexpand(true);
    let last = line();
    for w in [
        to.upcast_ref::<gtk::Widget>(),
        choose_to.upcast_ref(),
        go.upcast_ref(),
    ] {
        last.append(w);
    }
    page.append(&last);
    win.set_child(Some(&page));

    let here = app.current().map(|p| p.path());
    let here = here.filter(|p| remote::split(p).is_none());
    let v = Rc::new(Past {
        app: Rc::downgrade(app),
        win,
        restic: Arc::new(restic),
        all,
        which,
        dir: RefCell::new("/".into()),
        list: RefCell::default(),
        ticks: RefCell::default(),
        rows,
        sel,
        bound: RefCell::default(),
        filling: Cell::default(),
        up,
        place,
        into: RefCell::new(here.unwrap_or_else(glib::home_dir)),
        to,
        choose: choose_to,
        go,
        work,
    });

    let own = Rc::downgrade(&v);
    v.work.changed.replace(Some(Rc::new(move || {
        own.upgrade().iter().for_each(|v| v.show());
    })));
    let own = Rc::downgrade(&v);
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_child(Some(&row()));
        let Some(p) = parts(item) else { return };
        let (v, i) = (own.clone(), item.downgrade());
        p.tick.connect_toggled(move |t| {
            if let (Some(v), Some(i)) = (v.upgrade().filter(|v| !v.filling.get()), i.upgrade()) {
                v.set(i.position(), t.is_active());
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
    let own = Rc::downgrade(&v);
    list.connect_activate(move |_, i| own.upgrade().iter().for_each(|v| v.activate(i)));
    let up = {
        let own = Rc::downgrade(&v);
        move || {
            if let Some(v) = own.upgrade() {
                let dir = above(&v.dir.borrow()).to_owned();
                if dir != *v.dir.borrow() {
                    glib::spawn_future_local(v.enter(dir));
                }
            }
        }
    };
    let f = up.clone();
    v.up.connect_clicked(move |_| f());
    let own = Rc::downgrade(&v);
    v.which
        .connect_selected_notify(move |_| own.upgrade().iter().for_each(|v| v.start()));
    let own = Rc::downgrade(&v);
    v.go.connect_clicked(move |_| {
        if let Some(v) = own.upgrade() {
            glib::spawn_future_local(v.restore());
        }
    });
    let own = Rc::downgrade(&v);
    v.choose.connect_clicked(move |_| {
        let Some(v) = own.upgrade() else { return };
        glib::spawn_future_local(async move {
            let at = v.into.borrow().clone();
            if let Some(p) = choose(&v.win, "Where to restore to", Some(&at)).await {
                v.into.replace(p);
                v.show();
            }
        });
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let own = Rc::downgrade(&v);
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(v) = own.upgrade() else {
            return glib::Propagation::Proceed;
        };
        match key {
            gdk::Key::space => {
                let i = v.sel.selected();
                let path = v.list.borrow().get(i as usize).map(|e| e.path.clone());
                if let Some(p) = path {
                    let on = v.ticks.borrow().contains_key(&p);
                    v.set(i, !on);
                }
            }
            gdk::Key::BackSpace => up(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    list.add_controller(keys);
    v.start();
    v.win.present();
    let (win, work) = (v.win.clone(), v.work.clone());
    hold(app, &win, &work, v);
}

#[test]
fn settings_survive_a_round_trip_and_damage() {
    let s = Set {
        to: Some("/media/x y".into()),
        last: 1_800_000_000,
        folders: vec![
            OsString::from_vec(b"/a/\xff\n".to_vec()).into(),
            "/b".into(),
        ],
    };
    assert_eq!(decode(&encode(&s)), Some(s));
    assert_eq!(decode(&encode(&Set::default())), Some(Set::default()));
    for bad in [&b""[..], b"2\0/a\x000", b"1\0/a", b"1\0/a\0x"] {
        assert_eq!(decode(bad), None);
    }
}

#[test]
fn folders_in_folders_count_once() {
    let mut all = vec!["/a/b".into(), "/c".into()];
    add(&mut all, "/a/b/d".into());
    assert_eq!(all, [Path::new("/a/b"), Path::new("/c")]);
    add(&mut all, "/a".into());
    assert_eq!(all, [Path::new("/c"), Path::new("/a")]);
    let ticks = BTreeMap::from([("/a/b".to_owned(), ())]);
    assert!(goes_with(&ticks, "/a/b/c/d") && !goes_with(&ticks, "/a/b"));
    assert!(!goes_with(&ticks, "/a/bc/d"));
    assert_eq!((above("/a"), above("/a/b"), above("/")), ("/", "/a", "/"));
}
