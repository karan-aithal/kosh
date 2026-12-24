//! The window that fetches the language model for sorting, and takes it away again. It says where
//! the model comes from, how large it is and under which licence before anything is fetched. The
//! download goes on when the window is closed, and ends with the program.
use crate::{data_dir, look, props, App};
use classify::model::{self, Stand};
use gtk::{gio, glib, prelude::*};
use std::{
    path::PathBuf,
    rc::Rc,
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
    });
}
