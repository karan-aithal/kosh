//! The window with what sorting has learned: documents the user sorted by hand on this drive, and
//! into which folder. Each can be forgotten, and all of them. The files are never touched here.
use crate::{
    look, props,
    rules::short,
    sorting::{category, drive_of},
    suggest::takes_documents,
    App,
};
use gtk::{gio, glib, prelude::*};
use organizer::{visible, Drive, Found};
use std::{
    cell::Cell,
    io,
    path::{Path, PathBuf},
    rc::Rc,
};

/// One lesson, and why it says nothing at the moment, if so.
type Line = (ops::Lesson, Option<&'static str>);

struct Known {
    drive: Found,
    base: PathBuf,
    lines: Vec<Line>,
}

fn read(folder: &Path, home: &Path, ops: &ops::Ops) -> io::Result<Known> {
    let (drive, base) = drive_of(folder, home).map_err(io::Error::other)?;
    let kept = ops::Sorting::open(ops)?;
    let cats: Vec<_> = kept.categories(&drive.uuid)?;
    let cats: Vec<_> = cats.into_iter().map(category).collect();
    let on = Drive::open(&drive.path)?;
    let lines = kept.lessons(&drive.uuid)?.into_iter().map(|l| {
        let open = cats.iter().any(|c| c.folder == l.1 && takes_documents(c));
        let why = match on.open_file(&l.0) {
            Ok(Some(_)) if open => None,
            Ok(Some(_)) => Some("Doesn't count: the folder is not chosen for documents"),
            _ => Some("Doesn't count: the file is no longer there"),
        };
        (l, why)
    });
    let lines = lines.collect();
    Ok(Known { drive, base, lines })
}

struct Win {
    app: std::rc::Weak<App>,
    drive: Found,
    base: PathBuf,
    list: gtk::ListBox,
    state: gtk::Label,
    all: gtk::Button,
    /// The next press on `all` does it.
    sure: Cell<bool>,
}

impl Win {
    fn say(&self, text: &str) {
        self.state.set_text(text);
        look::spoken(&self.state, text);
    }

    fn count(&self) {
        let n = std::iter::successors(self.list.first_child(), |w| w.next_sibling()).count();
        self.all.set_visible(n > 0);
        self.say(&match n {
            0 => "Nothing yet. When you tidy up and send a document to another folder with M, it \
                  becomes an example for files like it."
                .into(),
            1 => "1 example".into(),
            n => format!("{n} examples"),
        });
    }

    /// One, or all without a row.
    fn forget(self: &Rc<Self>, one: Option<(PathBuf, gtk::ListBoxRow)>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let (w, quick, uuid) = (self.clone(), app.quick.clone(), self.drive.uuid.clone());
        glib::spawn_future_local(async move {
            let (path, row) = one.unzip();
            let work = gio::spawn_blocking(move || {
                let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling()?;
                ops::Sorting::open(&ops)?.forget(&uuid, path.as_deref())
            });
            match work.await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return w.say(&format!("It could not be forgotten: {e}")),
                Err(_) => return w.say("It could not be forgotten"),
            }
            match row {
                Some(row) => {
                    // The keyboard goes on with the one below.
                    let next = row.next_sibling().or_else(|| row.prev_sibling());
                    w.list.remove(&row);
                    if let Some(n) = next {
                        n.child_focus(gtk::DirectionType::TabForward);
                    }
                }
                None => {
                    while let Some(row) = w.list.first_child() {
                        w.list.remove(&row);
                    }
                }
            }
            w.count();
        });
    }

    fn add(self: &Rc<Self>, ((path, folder), why): Line) {
        let label = |text: &str, class: &str| {
            let l = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            l.set_text(text);
            l.set_tooltip_text(Some(text));
            if !class.is_empty() {
                l.add_css_class(class);
            }
            l
        };
        let name = visible(path.file_name().unwrap_or_default());
        let to = visible(short(&folder, &self.base).as_ref());
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.append(&label(&name, ""));
        let below = match why {
            Some(why) => format!("{to}. {why}"),
            None => to.clone(),
        };
        texts.append(&label(&below, "dim-label"));
        let forget = gtk::Button::with_label("Forget");
        forget.set_valign(gtk::Align::Center);
        look::name(&forget, &format!("Forget that {name} belongs in {to}"));
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        b.append(&texts);
        b.append(&forget);
        let row = gtk::ListBoxRow::builder()
            .child(&b)
            .activatable(false)
            .focusable(false)
            .build();
        self.list.append(&row);
        let (w, row) = (Rc::downgrade(self), row.downgrade());
        forget.connect_clicked(move |_| {
            if let (Some(w), Some(row)) = (w.upgrade(), row.upgrade()) {
                w.forget(Some((path.clone(), row)));
            }
        });
    }
}

/// For the drive that the folder being shown is on.
pub fn open(app: &Rc<App>) {
    let Some(folder) = app.current().map(|p| p.path()) else {
        return;
    };
    if remote::split(&folder).is_some() {
        return app.say("Files on a server can't be sorted");
    }
    let (home, quick, app) = (glib::home_dir(), app.quick.clone(), app.clone());
    glib::spawn_future_local(async move {
        let work = gio::spawn_blocking(move || {
            let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
            read(&folder, &home, &ops?)
        });
        match work.await {
            Ok(Ok(known)) => show(&app, known),
            Ok(Err(e)) => app.say(&e.to_string()),
            Err(_) => app.say("What was learned could not be read"),
        }
    });
}

fn show(app: &Rc<App>, known: Known) {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .modal(true)
        .title("What sorting has learned from you")
        .default_width(620)
        .default_height(520)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.add_css_class("props");
    let words = |t: &str, class: &str| {
        let l = props::text(t);
        l.set_selectable(false);
        l.add_css_class(class);
        page.append(&l);
        l
    };
    words("What sorting has learned from you", "state-title");
    words(
        "Documents on this drive that you sent to a folder yourself. The language model compares \
         new ones with them; three that are alike count in full. LM Studio or llama.cpp, if on, is \
         shown those most like a new one. Only the name and the folder are \
         kept, not the text. Other drives know nothing of it.",
        "dim-label",
    );
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["review"])
        .build();
    look::spoken(&list, "Examples");
    page.append(
        &gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build(),
    );
    let state = words("", "dim-label");
    let all = gtk::Button::with_mnemonic("Forget _all");
    all.set_halign(gtk::Align::Start);
    page.append(&all);
    win.set_child(Some(&page));
    let w = Rc::new(Win {
        app: Rc::downgrade(app),
        drive: known.drive,
        base: known.base,
        list,
        state,
        all,
        sure: Cell::new(false),
    });
    known.lines.into_iter().for_each(|l| w.add(l));
    w.count();
    // Lives as long as the window.
    let own = w.clone();
    win.connect_destroy(move |_| {
        let _ = &own;
    });
    let me = Rc::downgrade(&w);
    w.all.connect_clicked(move |b| {
        let Some(w) = me.upgrade() else { return };
        if w.sure.replace(true) {
            w.sure.set(false);
            b.set_label("Forget _all");
            w.forget(None);
        } else {
            b.set_label("Really forget _all");
            w.say("It can't be undone. Press again to forget all examples. The files stay.");
        }
    });
    win.present();
}
