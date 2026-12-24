//! The window that fetches the language model for sorting, and takes it away again. It says where
//! the model comes from, how large it is and under which licence before anything is fetched. The
//! download goes on when the window is closed, and ends with the program. Below it Ollama can be
//! turned on, which is off until then.
use crate::{data_dir, look, props, App};
use classify::{
    model::{self, Stand},
    ollama::{self, Trouble},
};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::Cell,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};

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

/// The switch for Ollama, and which of its models. Nothing is asked while it is off.
struct Other {
    app: Weak<App>,
    on: gtk::Switch,
    choice: gtk::DropDown,
    state: gtk::Label,
    /// The list is being changed, not by the user.
    filling: Cell<bool>,
}

impl Other {
    /// The models that are on this computer, after "Choose a model".
    async fn fill(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let which = app.prefs.borrow().ollama();
        self.choice.set_visible(false);
        self.state.set_visible(which.is_some());
        let Some((at, chosen)) = which else {
            return;
        };
        self.state.set_text("Asking Ollama for its models…");
        let work = gio::spawn_blocking(move || ollama::models(at, &|| false)).await;
        if !self.on.is_active() {
            return;
        }
        let names = match work.unwrap_or(Err(Trouble::Odd)) {
            Ok(names) => names,
            Err(e) => {
                let more = match e {
                    Trouble::NotRunning => " Start it, then turn this off and on again.",
                    _ => "",
                };
                return self
                    .state
                    .set_text(&format!("Ollama could not be asked: {e}.{more}"));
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
            (true, _) => "Ollama has no model on this computer that can answer questions.".into(),
            (_, "") => "Until a model is chosen, Ollama is not asked.".into(),
            (_, gone) => format!("“{gone}” is not on this computer any more. Choose another one."),
        });
    }

    fn chosen(&self) -> Option<String> {
        let item = self.choice.selected_item()?;
        let text = item.downcast_ref::<gtk::StringObject>()?.string();
        (self.choice.selected() > 0).then(|| text.into())
    }
}

/// Works as long as the result is kept.
fn other(app: &Rc<App>, page: &gtk::Box) -> Rc<Other> {
    let now = app.prefs.borrow().clone();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let title = gtk::Label::builder()
        .label("Ask Ollama as well")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let on = gtk::Switch::builder()
        .active(now.ollama().is_some())
        .valign(gtk::Align::Center)
        .build();
    look::name(&on, "Ask Ollama as well");
    let choice = gtk::DropDown::from_strings(&[]);
    look::name(&choice, "Model for Ollama");
    if let Some(inner) = choice.first_child() {
        look::spoken(&inner, "Model for Ollama"); // this part takes the focus
    }
    row.append(&title);
    row.append(&choice);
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
        "Ollama is a separate program that runs larger language models. When this is on, the \
         name, the folder's name and the beginning of the text of each document that is still \
         unsure are given to it, on this computer. What Ollama does with them is up to that \
         program. Models that it runs in the cloud are refused.",
    );
    words(
        "It is asked about one document at a time, and each can take many seconds. Its \
         suggestions are marked too and have no tick.",
    );
    let state = words("");
    state.add_css_class("dim-label");
    let o = Rc::new(Other {
        app: Rc::downgrade(app),
        on,
        choice,
        state,
        filling: Cell::new(false),
    });
    let fill = |o: &Rc<Other>| {
        let o = o.clone();
        glib::spawn_future_local(async move { o.fill().await });
    };
    fill(&o);
    let w = Rc::downgrade(&o);
    o.choice.connect_selected_notify(move |_| {
        let Some(o) = w.upgrade().filter(|o| !o.filling.get()) else {
            return;
        };
        let name = o.chosen().unwrap_or_default();
        o.state.set_visible(name.is_empty());
        o.state
            .set_text("Until a model is chosen, Ollama is not asked.");
        if let Some(app) = o.app.upgrade() {
            app.set_ollama(true, &name);
        }
    });
    let w = Rc::downgrade(&o);
    o.on.connect_active_notify(move |on| {
        let Some(o) = w.upgrade() else {
            return;
        };
        if let Some(app) = o.app.upgrade() {
            let model = app.prefs.borrow().model().to_owned();
            app.set_ollama(on.is_active(), &model);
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
