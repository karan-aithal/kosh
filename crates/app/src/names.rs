//! The lists of names on whole drives, which let a search show something at once: the switches
//! for them in the settings, and keeping them from getting old.
use crate::{find::number, look, unix_now, App};
use gtk::{gio, glib, prelude::*};
use search::{Drive, Report, State};
use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

/// After a search, a list older than this many seconds is made again.
const OLD: i64 = 3600;

/// "3 hours ago"
pub fn ago(made: i64) -> String {
    let s = unix_now().saturating_sub(made.max(0) as u64);
    let (n, what) = match s {
        0..60 => return "less than a minute ago".into(),
        60..3600 => (s / 60, "minute"),
        3600..86400 => (s / 3600, "hour"),
        _ => (s / 86400, "day"),
    };
    format!("{n} {what}{} ago", if n == 1 { "" } else { "s" })
}

/// Called when a search is over, so that the two do not get in each other's way.
pub fn renew(folder: PathBuf, r: &Report) {
    let old = r.made.is_some_and(|m| unix_now() as i64 - m > OLD);
    if old {
        gio::spawn_blocking(move || {
            if let Some(Err(e)) = Drive::of(&folder).map(|d| d.make_list()) {
                eprintln!("the list of names was not made again: {e}");
            }
        });
    }
}

fn words(s: State) -> String {
    match (s.making, s.made) {
        (Some(n), None) => format!("Making the list, {} names so far", number(n)),
        (Some(n), Some(_)) => format!("Making it again, {} names so far", number(n)),
        (None, Some((at, size))) => format!("Made {}, {}", ago(at), glib::format_size(size)),
        (None, None) => "No list".into(),
    }
}

/// A switch for each drive that is mounted now.
pub fn switches(app: &Rc<App>) -> gtk::Box {
    let all = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let mut places = vec![("File System".to_owned(), PathBuf::from("/"))];
    places.push(("Home".into(), glib::home_dir()));
    let mounts = gio::VolumeMonitor::get().mounts();
    for m in mounts.iter().filter(|m| !m.is_shadowed()) {
        places.extend(m.root().path().map(|p| (m.name().into(), p)));
    }
    let (app, page) = (Rc::downgrade(app), all.downgrade());
    glib::spawn_future_local(async move {
        let find = move || {
            let mut found: Vec<(String, Drive)> = vec![];
            for (name, path) in places {
                let new = Drive::of(&path).filter(|d| found.iter().all(|f| f.1 != *d));
                found.extend(new.map(|d| (name, d)));
            }
            found
        };
        let drives = gio::spawn_blocking(find).await.unwrap_or_default();
        for (name, drive) in drives {
            if let (Some(app), Some(page)) = (app.upgrade(), page.upgrade()) {
                page.append(&switch(&app, &name, drive));
            }
        }
    });
    all
}

fn switch(app: &Rc<App>, name: &str, drive: Drive) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    let line = |class: &str| {
        gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes([class])
            .build()
    };
    let (title, small) = (line("title"), line("small"));
    title.set_text(name);
    text.append(&title);
    text.append(&small);
    let s = gtk::Switch::builder().valign(gtk::Align::Center).build();
    look::name(&s, &format!("Keep a list of the names on {name}"));
    row.append(&text);
    row.append(&s);

    // Counts what the user did, so that an answer from before does not undo it.
    let (clicks, setting) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(true)));
    let (app, d) = (Rc::downgrade(app), drive.clone());
    let (c, own, title) = (clicks.clone(), setting.clone(), name.to_owned());
    s.connect_active_notify(move |s| {
        if own.get() {
            return;
        }
        c.set(c.get() + 1);
        let (on, d, app, title) = (s.is_active(), d.clone(), app.clone(), title.clone());
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || match on {
                true => d.make_list(),
                false => d.remove_list(),
            });
            let what = if on { "made" } else { "removed" };
            if let (Ok(Err(e)), Some(app)) = (work.await, app.upgrade()) {
                app.say(&format!("The list for {title} was not {what}: {e}"));
            }
        });
    });
    let weak = (s.downgrade(), small.downgrade());
    glib::spawn_future_local(async move {
        // Until the window is closed.
        while let (Some(s), Some(small)) = (weak.0.upgrade(), weak.1.upgrade()) {
            let (d, before) = (drive.clone(), clicks.get());
            let state = gio::spawn_blocking(move || d.state()).await;
            if let (Ok(state), true) = (state, clicks.get() == before) {
                setting.set(true);
                s.set_active(state.making.is_some() || state.made.is_some());
                setting.set(false);
                small.set_text(&words(state));
            }
            drop((s, small));
            glib::timeout_future(Duration::from_millis(500)).await;
        }
    });
    row
}

#[test]
fn ages() {
    let at = |s: i64| ago(unix_now() as i64 - s);
    assert_eq!(at(-50), "less than a minute ago");
    assert_eq!(at(61), "1 minute ago");
    assert_eq!(at(2 * 3600 + 5), "2 hours ago");
    assert_eq!(at(86400 * 40), "40 days ago");
}
