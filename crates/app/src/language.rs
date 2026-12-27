//! The window that fetches the language model for sorting, and takes it away again. It says where
//! the model comes from, how large it is and under which licence before anything is fetched. The
//! download goes on when the window is closed, and ends with the program. Below it LM Studio
//! or llama.cpp can be turned on, which is off until then.
use crate::{
    data_dir,
    keep::{self, Found},
    look, props,
    suggest::Which,
    App,
};
use classify::{
    local::{self, Door, Key, Trouble, PROGRAMS},
    model::{self, Stand},
};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    net::SocketAddr,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};
use zeroize::Zeroizing;

/// There is only one download at a time, whatever windows are open.
static STOP: AtomicBool = AtomicBool::new(false);
static SEEN: AtomicU64 = AtomicU64::new(0);
static NOW: Mutex<Now> = Mutex::new(Now {
    busy: false,
    said: String::new(),
});

#[derive(Clone)]
struct Now {
    busy: bool,
    /// How the last one ended.
    said: String,
}

fn now() -> MutexGuard<'static, Now> {
    NOW.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn folder() -> PathBuf {
    model::folder(&data_dir().join("models"))
}

/// In the background. `done` is said when it worked.
fn run(work: fn() -> Result<(), model::Trouble>, done: &'static str) {
    if std::mem::replace(&mut now().busy, true) {
        return;
    }
    STOP.store(false, Relaxed);
    std::thread::spawn(move || {
        let said = match std::panic::catch_unwind(work) {
            Ok(Ok(())) => done.into(),
            Ok(Err(t)) => t.text(),
            Err(_) => "It did not work".into(),
        };
        *now() = Now { busy: false, said };
    });
}

struct Win {
    bar: gtk::ProgressBar,
    state: gtk::Label,
    get: gtk::Button,
    stop: gtk::Button,
    remove: gtk::Button,
}

impl Win {
    fn show(&self, stand: Stand) {
        let Now { busy, said } = now().clone();
        let all = model::size();
        let size = |n: u64| glib::format_size(n);
        let have = match stand {
            _ if busy => SEEN.load(Relaxed),
            Stand::Ready => all,
            Stand::Missing(n) => n,
        };
        self.bar.set_visible(busy);
        self.bar.set_fraction(have as f64 / all as f64);
        let text = match (busy, stand) {
            (true, _) => format!("{} of {}", size(have), size(all)),
            (_, Stand::Ready) => "The model is on this computer.".into(),
            (_, Stand::Missing(0)) => "The model is not on this computer.".into(),
            (_, Stand::Missing(n)) => format!("{} of {} are here.", size(n), size(all)),
        };
        let text = match said.is_empty() || busy {
            true => text,
            false => format!("{said}\n{text}"),
        };
        if self.state.text() != text {
            self.state.set_text(&text);
        }
        self.get.set_visible(!busy && stand != Stand::Ready);
        self.get.set_label(&match have {
            0 => format!("Download {}", size(all)),
            n => format!("Download the other {}", size(all.saturating_sub(n))),
        });
        self.stop.set_visible(busy);
        self.remove.set_visible(!busy && have > 0);
        self.remove
            .set_label(&format!("Delete the model ({})", size(have)));
    }
}

thread_local! {
    /// The key that was entered last, and for which address. Until the program ends.
    static KEY: RefCell<Option<(SocketAddr, Key)>> = const { RefCell::new(None) };
}

/// The key the user entered, or else the one in the keyring. With `ask` the system may ask the
/// user to unlock that.
pub async fn with_key((at, model): (SocketAddr, String), ask: bool) -> Which {
    let entered = KEY.with_borrow(|k| k.as_ref().filter(|k| k.0 == at).map(|k| k.1.clone()));
    let key = match entered {
        Some(k) => Some(k),
        None => match keep::local(at).find(ask).await {
            Found::Text(t) => Key::new(&t),
            _ => None,
        },
    };
    (Door { at, key }, model)
}

/// The switch for a local model program, which one, and which of its models. Nothing is asked while it is off.
struct Other {
    app: Weak<App>,
    on: gtk::Switch,
    program: gtk::DropDown,
    choice: gtk::DropDown,
    state: gtk::Label,
    /// Shows the place to enter one: some programs say only later that they want a key.
    key: gtk::ToggleButton,
    entry: gtk::PasswordEntry,
    remember: gtk::CheckButton,
    forget: gtk::Button,
    /// The key is to be kept once it was accepted.
    to_keep: Cell<bool>,
    /// The list is being changed, not by the user.
    filling: Cell<bool>,
}

impl Other {
    /// The models it has, after "Choose a model".
    async fn fill(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let which = app.prefs.borrow().local();
        self.program.set_visible(which.is_some());
        self.choice.set_visible(false);
        self.key.set_visible(which.is_some());
        self.state.set_visible(which.is_some());
        let Some((at, chosen)) = which else {
            return self.key.set_active(false);
        };
        let name = local::name(at);
        self.state
            .set_text(&format!("Asking {name} for its models…"));
        let work = async move {
            let (door, _) = with_key((at, String::new()), true).await;
            let key = door.key.clone();
            let work = gio::spawn_blocking(move || local::models(&door, &|| false)).await;
            (work.unwrap_or(Err(Trouble::Odd)), key)
        };
        let (work, key) = work.await;
        // Turned off, or another program was chosen in the meantime.
        if app.prefs.borrow().local().is_none_or(|(now, _)| now != at) {
            return;
        }
        if work == Err(Trouble::WantsKey(true)) {
            // One that was mistyped must not stand before the one in the keyring.
            KEY.set(None);
            self.to_keep.set(false);
        }
        let entered = KEY.with_borrow(|k| k.as_ref().is_some_and(|k| k.0 == at));
        self.forget
            .set_visible(entered || key.is_some() && keep::local(at).is_kept().await);
        let names = match work {
            Ok(names) => {
                self.accepted(at, key).await;
                names
            }
            Err(e) => {
                if let Trouble::WantsKey(_) = e {
                    self.key.set_active(true);
                    self.entry.grab_focus();
                }
                let more = match (e == Trouble::NotRunning, at == PROGRAMS[0].1) {
                    (true, true) => {
                        " Start its server, in LM Studio under “Developer”, then turn this off \
                         and on again."
                    }
                    (true, false) => " Start it, then turn this off and on again.",
                    _ => "",
                };
                return self
                    .state
                    .set_text(&format!("{name} could not be asked: {e}.{more}"));
            }
        };
        let at = names.iter().position(|n| *n == chosen);
        let list: Vec<&str> = std::iter::once("Choose a model")
            .chain(names.iter().map(|n| &n[..]))
            .collect();
        self.filling.set(true);
        self.choice.set_model(Some(&gtk::StringList::new(&list)));
        self.choice.set_selected(at.map_or(0, |i| i as u32 + 1));
        self.filling.set(false);
        self.choice.set_visible(!names.is_empty());
        self.state.set_visible(names.is_empty() || at.is_none());
        self.state.set_text(&match (names.is_empty(), &chosen[..]) {
            (true, _) => format!("{name} has no model that can answer questions."),
            (_, "") => UNCHOSEN.into(),
            (_, gone) => format!("{name} no longer has “{gone}”. Choose another one."),
        });
    }

    /// Now it is known to be right, so it can take the place of an older one.
    async fn accepted(&self, at: SocketAddr, key: Option<Key>) {
        let Some(key) = key.filter(|_| self.to_keep.take()) else {
            return;
        };
        self.key.set_active(false);
        if let (Err(e), Some(app)) = (keep::local(at).keep(key.text()).await, self.app.upgrade()) {
            app.say(&format!(
                "The key could not be saved, so it is used until the program ends: {e}"
            ));
        }
    }

    /// The key as it was entered. False if it can't be one.
    fn enter(&self) -> bool {
        let text = Zeroizing::new(self.entry.text().trim().to_owned());
        let (Some(app), Some(key)) = (self.app.upgrade(), Key::new(&text)) else {
            self.state.set_visible(true);
            self.state
                .set_text("A key has only letters, digits and signs, and no spaces.");
            return false;
        };
        KEY.set(Some((app.prefs.borrow().at(), key)));
        self.to_keep.set(self.remember.is_active());
        self.entry.set_text("");
        true
    }

    async fn forget(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let at = app.prefs.borrow().at();
        KEY.set(None);
        self.to_keep.set(false);
        if let Err(e) = keep::local(at).forget().await {
            app.say(&format!("The keyring could not be changed: {e}"));
        }
    }

    fn chosen(&self) -> Option<String> {
        let item = self.choice.selected_item()?;
        let text = item.downcast_ref::<gtk::StringObject>()?.string();
        (self.choice.selected() > 0).then(|| text.into())
    }
}

const UNCHOSEN: &str = "Until a model is chosen, nothing is asked.";

/// Works as long as the result is kept.
fn other(app: &Rc<App>, page: &gtk::Box) -> Rc<Other> {
    let now = app.prefs.borrow().clone();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let title = gtk::Label::builder()
        .label("Ask LM Studio or llama.cpp as well")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let on = gtk::Switch::builder()
        .active(now.local().is_some())
        .valign(gtk::Align::Center)
        .build();
    look::name(&on, "Ask LM Studio or llama.cpp as well");
    // An address from the settings file is a choice too.
    let own = now.at().to_string();
    let mut names: Vec<&str> = PROGRAMS.iter().map(|p| p.0).collect();
    let nth = PROGRAMS.iter().position(|p| p.1 == now.at());
    if nth.is_none() {
        names.push(&own);
    }
    let program = gtk::DropDown::from_strings(&names);
    program.set_selected(nth.unwrap_or(PROGRAMS.len()) as u32);
    let choice = gtk::DropDown::from_strings(&[]);
    for (d, name) in [(&program, "Program"), (&choice, "Its model")] {
        look::name(d, name);
        if let Some(inner) = d.first_child() {
            look::spoken(&inner, name); // this part takes the focus
        }
    }
    row.append(&title);
    row.append(&on);
    page.append(&row);
    let words = |t: &str| {
        let l = props::text(t);
        l.set_selectable(false);
        l.set_max_width_chars(60);
        page.append(&l);
        l
    };
    words(
        "These are separate programs that run larger language models. When this is on, the name, \
         the folder's name and the beginning of the text of each document that is still unsure \
         are given to the one you choose, on this computer. So are the names and first words of up \
         to three documents you have sorted yourself that are like it. What it does with them is \
         up to that program.",
    );
    words(
        "LM Studio can use models on your other computers (LM Link), and does not tell this app. \
         If the texts must stay on this computer, turn LM Link off there.",
    );
    words(
        "It is asked about one document at a time, and each can take many seconds. Its \
         suggestions are marked too and have no tick.",
    );
    let picks = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    picks.append(&program);
    picks.append(&choice);
    let key = gtk::ToggleButton::with_label("Key");
    picks.append(&key);
    page.append(&picks);
    let state = words("");
    state.add_css_class("dim-label");
    let lock = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let entry = gtk::PasswordEntry::builder()
        .show_peek_icon(true)
        .placeholder_text("Key, only if the program wants one")
        .hexpand(true)
        .build();
    look::name(&entry, "Key, only if the program wants one");
    let remember = gtk::CheckButton::with_label("Remember in the system's keyring");
    let enter = gtk::Button::with_label("Use this key");
    let forget = gtk::Button::with_label("Forget the key");
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    line.append(&entry);
    line.append(&enter);
    line.append(&forget);
    lock.append(&line);
    lock.append(&remember);
    page.append(&lock);
    key.bind_property("active", &lock, "visible")
        .sync_create()
        .build();
    let o = Rc::new(Other {
        app: Rc::downgrade(app),
        on,
        program,
        choice,
        state,
        key,
        entry,
        remember,
        forget,
        to_keep: Cell::new(false),
        filling: Cell::new(false),
    });
    let fill = |o: &Rc<Other>| {
        let o = o.clone();
        glib::spawn_future_local(async move { o.fill().await });
    };
    fill(&o);
    let w = Rc::downgrade(&o);
    let use_it = move || {
        if let Some(o) = w.upgrade().filter(|o| o.enter()) {
            fill(&o);
        }
    };
    let also = use_it.clone();
    enter.connect_clicked(move |_| use_it());
    o.entry.connect_activate(move |_| also());
    let w = Rc::downgrade(&o);
    o.forget.connect_clicked(move |_| {
        if let Some(o) = w.upgrade() {
            glib::spawn_future_local(async move {
                o.forget().await;
                o.fill().await;
            });
        }
    });
    let w = Rc::downgrade(&o);
    o.choice.connect_selected_notify(move |_| {
        let Some(o) = w.upgrade().filter(|o| !o.filling.get()) else {
            return;
        };
        let name = o.chosen().unwrap_or_default();
        o.state.set_visible(name.is_empty());
        o.state.set_text(UNCHOSEN);
        if let Some(app) = o.app.upgrade() {
            let at = app.prefs.borrow().at();
            app.set_local(true, at, &name);
        }
    });
    let (w, own) = (Rc::downgrade(&o), now.at());
    o.program.connect_selected_notify(move |p| {
        let Some(o) = w.upgrade() else {
            return;
        };
        if let Some(app) = o.app.upgrade() {
            // The other one has other models.
            let at = PROGRAMS.get(p.selected() as usize).map_or(own, |p| p.1);
            app.set_local(true, at, "");
        }
        o.to_keep.set(false);
        o.key.set_active(false);
        fill(&o);
    });
    let w = Rc::downgrade(&o);
    o.on.connect_active_notify(move |on| {
        let Some(o) = w.upgrade() else {
            return;
        };
        if let Some(app) = o.app.upgrade() {
            let now = app.prefs.borrow().clone();
            app.set_local(on.is_active(), now.at(), now.model());
        }
        fill(&o);
    });
    o
}

pub fn open(app: &Rc<App>) {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .modal(true)
        .title("Language model for sorting")
        .default_width(520)
        .resizable(false)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.add_css_class("props");
    let words = |t: &str, class: &str| {
        let l = props::text(t);
        l.set_selectable(false);
        l.set_max_width_chars(60);
        l.add_css_class(class);
        page.append(&l);
        l
    };
    words("Language model for sorting", "state-title");
    words(
        "It suggests folders for documents that the rules can't place. It works on this \
         computer: nothing about your files is sent anywhere, and after the download it needs \
         no internet.",
        "body",
    );
    words(
        "This is an experiment: how often it is right has not been measured yet. Its suggestions \
         are marked and have no tick until you set one. Without the model, sorting goes by rules \
         only.",
        "heading",
    );
    let grid = gtk::Grid::builder()
        .row_spacing(6)
        .column_spacing(18)
        .build();
    let facts = [
        ("Model", model::NAME.to_owned()),
        ("From", model::SOURCE.to_owned()),
        ("Size", glib::format_size(model::size()).into()),
        ("Licence", model::LICENCE.to_owned()),
        ("Kept in", folder().display().to_string()),
    ];
    for (y, (what, value)) in facts.iter().enumerate() {
        props::row(&grid, y as i32, what, &props::text(value));
    }
    page.append(&grid);
    let state = words("", "dim-label");
    let bar = gtk::ProgressBar::builder().visible(false).build();
    look::name(&bar, "Download");
    page.append(&bar);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let button = |text: &str| {
        let b = gtk::Button::with_label(text);
        b.set_visible(false);
        row.append(&b);
        b
    };
    let w = Win {
        bar,
        state,
        get: button("Download"),
        stop: button("Stop"),
        remove: button("Delete the model"),
    };
    w.get.add_css_class("suggested-action");
    page.append(&row);
    page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let other = other(app, &page);
    win.set_child(Some(&page));
    w.get.connect_clicked(|_| {
        let work = || model::fetch(&folder(), &STOP, &SEEN);
        run(work, "The download is complete and was checked.");
    });
    w.stop.connect_clicked(|_| STOP.store(true, Relaxed));
    w.remove.connect_clicked(|_| {
        run(|| model::remove(&folder()), "The model was deleted.");
    });
    glib::spawn_future_local(async move {
        // It opens as large as it has to be.
        let first = gio::spawn_blocking(|| model::stand(&folder())).await;
        w.show(first.unwrap_or(Stand::Missing(0)));
        win.present();
        let shown = win.downgrade();
        drop(win);
        while shown.upgrade().is_some_and(|w| w.is_visible()) {
            // The folder can be on a drive that sleeps.
            if let Ok(s) = gio::spawn_blocking(|| model::stand(&folder())).await {
                w.show(s);
            }
            glib::timeout_future(Duration::from_millis(250)).await;
        }
        drop(other);
    });
}
