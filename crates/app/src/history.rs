//! The window with the latest actions, each with its own Undo or Redo.
use crate::{look, App};
use gtk::{gio, glib, prelude::*};
use ops::Past;
use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
};

/// The open history window, if there is one.
#[derive(Default)]
pub struct Shown(RefCell<Option<(gtk::Window, gtk::ListBox)>>, Cell<u32>);

/// How many are shown.
const LATEST: u32 = 200;

fn name(p: &Path) -> String {
    let n = p.file_name().unwrap_or(p.as_os_str());
    format!("“{}”", n.to_string_lossy())
}

/// What was done, and the smaller line below it.
fn words(p: &Past) -> (String, String) {
    let what = match p.items {
        1 => name(if p.kind == "restore" { &p.to } else { &p.from }),
        n => format!("{n} items"),
    };
    let folder = |p: &Path| remote::shown(p.parent().unwrap_or(p));
    let (from, to) = (folder(&p.from), folder(&p.to));
    let (title, place) = match p.kind.as_str() {
        "copy" => (format!("Copied {what}"), format!("{from} to {to}")),
        // One item that stayed in its folder.
        "move" if p.items == 1 && from == to => {
            (format!("Renamed {what} to {}", name(&p.to)), from)
        }
        "move" => (format!("Moved {what}"), format!("{from} to {to}")),
        "sync" => (format!("Synced {what}"), format!("one way, {from} to {to}")),
        "sort" => (format!("Sorted {what}"), format!("{from} to {to}")),
        "rename" => (format!("Renamed {what}"), from),
        "trash" => (format!("Moved {what} to the trash"), from),
        "upload" => (format!("Saved {what} on its server"), from),
        "delete" => (format!("Permanently deleted {what}"), from),
        "mkdir" => (format!("New folder {what}"), from),
        "new file" => (format!("New file {what}"), from),
        "link" => (format!("Made a link: {what}"), to),
        "edit" => (format!("Changed the text of {what}"), from),
        "extract" => (format!("Extracted {what}"), format!("{to}/{}", name(&p.to))),
        "compress" => (format!("Compressed {what} into {}", name(&p.to)), to),
        "restore" => (format!("Restored {what} from the trash"), to),
        k => (format!("{k} {what}"), from),
    };
    let at = p.at.and_then(|t| glib::DateTime::from_unix_local(t).ok());
    let at = at.and_then(|t| t.format("%Y-%m-%d %H:%M").ok());
    (title, at.map_or(place.clone(), |t| format!("{t}, {place}")))
}

fn row(app: &Rc<App>, p: &Past) -> gtk::ListBoxRow {
    let (title, more) = words(p);
    let text = |s: &str, class: &str| {
        // Never markup: names are untrusted.
        gtk::Label::builder()
            .label(s)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes([class])
            .build()
    };
    let lines = gtk::Box::new(gtk::Orientation::Vertical, 0);
    lines.set_hexpand(true);
    let small = text(&more, "small");
    small.set_tooltip_text(Some(&more));
    lines.append(&text(&title, "title"));
    lines.append(&small);
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&lines);
    let group = p.group;
    let button = |what: &'static str| {
        let button = gtk::Button::builder()
            .label(what)
            .valign(gtk::Align::Center)
            .build();
        look::spoken(&button, &format!("{what}: {title}"));
        let app = Rc::downgrade(app);
        button.connect_clicked(move |b| {
            if let Some(a) = app.upgrade() {
                b.set_sensitive(false); // until the list is filled again
                a.with_ops(what, move |o| match what {
                    "Undo" => o.undo_group(group),
                    _ => o.redo_group(group),
                });
            }
        });
        button
    };
    // Both, when only a part could be undone.
    if p.can_undo {
        b.append(&button("Undo"));
    }
    if p.can_redo {
        b.append(&button("Redo"));
    }
    if !p.can_undo && !p.can_redo {
        b.append(&text("Can't be undone", "small"));
    }
    let r = gtk::ListBoxRow::builder()
        .child(&b)
        .activatable(false)
        .build();
    look::spoken(&r, &format!("{title}, {more}"));
    r
}

pub fn refresh(app: &Rc<App>) {
    let shown = &app.history;
    if shown.0.borrow().is_none() {
        return;
    }
    let round = shown.1.get().wrapping_add(1);
    shown.1.set(round);
    let (app, quick) = (app.clone(), app.quick.clone());
    glib::spawn_future_local(async move {
        let read = gio::spawn_blocking(move || {
            let o = quick.lock().unwrap_or_else(|e| e.into_inner());
            o.history(LATEST)
        });
        let found = read.await;
        let Some((win, list)) = app.history.0.borrow().clone() else {
            return;
        };
        if app.history.1.get() != round {
            return;
        }
        let at = list.focus_child().and_downcast::<gtk::ListBoxRow>();
        let at = at.map_or(0, |r| r.index());
        while let Some(c) = list.row_at_index(0) {
            list.remove(&c);
        }
        match found {
            Ok(Ok(all)) => {
                for p in &all {
                    list.append(&row(&app, p));
                }
            }
            Ok(Err(e)) => app.say(&format!("Couldn't read the history: {e}")),
            Err(_) => app.say("Couldn't read the history"),
        }
        if let Some(r) = list.row_at_index(at).or_else(|| list.row_at_index(0)) {
            if win.is_visible() {
                r.grab_focus();
            }
        }
    });
}

pub fn open(app: &Rc<App>) {
    let open = app.history.0.borrow().clone();
    if let Some((win, _)) = open {
        return win.present();
    }
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("History")
        .default_width(620)
        .default_height(520)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["picker"])
        .build();
    look::spoken(&list, "Latest actions");
    let none = gtk::Label::builder()
        .label("Nothing has been done yet")
        .margin_top(24)
        .build();
    list.set_placeholder(Some(&none));
    win.set_child(Some(&gtk::ScrolledWindow::builder().child(&list).build()));
    look::escape_closes(&win);
    let a = Rc::downgrade(app);
    win.connect_close_request(move |_| {
        if let Some(a) = a.upgrade() {
            a.history.0.take();
        }
        glib::Propagation::Proceed
    });
    *app.history.0.borrow_mut() = Some((win.clone(), list));
    win.present();
    refresh(app);
}
