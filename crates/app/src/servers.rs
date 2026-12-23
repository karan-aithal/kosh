//! Servers: those named in the user's SSH settings, and those added here. The SSH settings
//! themselves are never written.
use crate::{data_dir, look, props, session, App};
use gtk::{gio, glib, prelude::*};
use remote::{Address, Settings};
use std::{
    io,
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub address: Address,
    /// Added here, so it can be removed here.
    pub added: bool,
}

/// One address on each line.
fn file() -> PathBuf {
    data_dir().join("servers")
}

fn text(file: &Path) -> io::Result<String> {
    match std::fs::read_to_string(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        r => r,
    }
}

/// Lines that are not understood are passed over, and stay in the file.
fn added(text: &str) -> impl Iterator<Item = Address> + '_ {
    text.lines().filter_map(|l| Address::parse(l).ok())
}

fn add(file: &Path, new: &str) -> io::Result<()> {
    let new = Address::parse(new).map_err(io::Error::other)?;
    let mut all = text(file)?;
    if added(&all).any(|a| a == new) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if !all.is_empty() && !all.ends_with('\n') {
        all.push('\n');
    }
    all += &format!("{new}\n");
    session::write(file, all.as_bytes())
}

fn remove(file: &Path, old: &Address) -> io::Result<()> {
    let all = text(file)?;
    let keep = |l: &&str| Address::parse(l).as_ref() != Ok(old);
    let left: String = all.split_inclusive('\n').filter(keep).collect();
    session::write(file, left.as_bytes())
}

fn all(file: &Path) -> io::Result<Vec<Server>> {
    let named = remote::from_config().into_iter();
    let mut all: Vec<Server> = named
        .map(|address| Server {
            address,
            added: false,
        })
        .collect();
    for address in added(&text(file)?) {
        if !all.iter().any(|s| s.address == address) {
            all.push(Server {
                address,
                added: true,
            });
        }
    }
    Ok(all)
}

/// Reads the list again. The sidebar changes only if the list did.
pub fn load(app: &Rc<App>) {
    let app = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let read = gio::spawn_blocking(|| all(&file())).await;
        let Some(app) = app.upgrade() else { return };
        match read {
            Ok(Ok(all)) if *app.side.servers.borrow() != all => {
                app.side.servers.replace(all);
                app.side.fill(&app);
                app.sync();
            }
            Ok(Err(e)) => app.say(&format!("The list of servers can't be read: {e}")),
            _ => {}
        }
    });
}

pub fn ask_add(app: &Rc<App>) {
    let a = app.clone();
    let problem = |t: &str| match t {
        "" => "",
        t => Address::parse(t).err().unwrap_or(""),
    };
    let f = |t: &str| add(&file(), t);
    let entry = app.ask("Add a server", "Add", "", problem, f, move |()| {
        load(&a);
        a.side_box.set_visible(true);
        a.say("Server added");
    });
    entry.set_placeholder_text(Some("me@example.org or me@example.org:2222"));
}

pub fn ask_remove(app: &Rc<App>, address: &Address) {
    let d = gtk::MessageDialog::builder()
        .transient_for(&app.win)
        .modal(true)
        .message_type(gtk::MessageType::Question)
        .text(format!("Remove “{address}” from the list?"))
        .secondary_text("Nothing changes on the server.")
        .build();
    d.add_button("Cancel", gtk::ResponseType::Cancel);
    d.add_button("Remove", gtk::ResponseType::Accept);
    d.set_default_response(gtk::ResponseType::Cancel);
    let (app, address) = (app.clone(), address.clone());
    d.connect_response(move |d, r| {
        d.close();
        if r == gtk::ResponseType::Accept {
            match remove(&file(), &address) {
                Ok(()) => app.say("Server removed from the list"),
                Err(e) => app.say(&format!("Couldn't remove the server: {e}")),
            }
            load(&app);
        }
    });
    d.present();
}

fn rows(s: Settings) -> Vec<(&'static str, String)> {
    let mut rows = vec![("Address", s.host), ("Port", s.port), ("User", s.user)];
    rows.extend(s.jump.map(|j| ("Goes through", j)));
    rows.extend(s.command.map(|c| ("Connects with", c)));
    let keys = match s.keys.is_empty() {
        true => "None found".into(),
        false => s.keys.join("\n"),
    };
    rows.push(("Keys", keys));
    rows
}

/// Shows what `ssh` would use for this server. Nothing is sent to it.
pub fn open(app: &Rc<App>, address: &Address) {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Server")
        .default_width(460)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 8);
    page.add_css_class("props");
    let head = props::text(&address.to_string());
    head.add_css_class("state-title");
    let note = props::text("Reading your SSH settings…");
    let grid = gtk::Grid::builder()
        .row_spacing(5)
        .column_spacing(12)
        .build();
    page.append(&head);
    page.append(&grid);
    page.append(&note);
    win.set_child(Some(&page));
    win.present();
    let address = address.clone();
    glib::spawn_future_local(async move {
        let asked = gio::spawn_blocking(move || {
            let mut s = remote::settings(&address, None)?;
            // Without a setting, `ssh` names every key there could be.
            let home = glib::home_dir();
            s.keys.retain(|k| match k.strip_prefix("~/") {
                Some(k) => home.join(k).exists(),
                None => Path::new(k).exists(),
            });
            io::Result::Ok(s)
        });
        match asked.await {
            Ok(Ok(s)) => {
                for (y, (label, value)) in (0..).zip(rows(s)) {
                    props::row(&grid, y, label, &props::text(&value));
                }
                note.set_text("Opening its files isn't built yet. Nothing was sent to the server.");
            }
            Ok(Err(e)) => note.set_text(&format!("Your SSH settings can't be used: {e}")),
            Err(_) => note.set_text("Your SSH settings can't be read"),
        }
    });
}

#[test]
fn added_and_removed_and_nothing_else_is_lost() {
    let f = std::env::temp_dir().join(format!("fm-servers-{}", std::process::id()));
    std::fs::write(&f, "# mine\nme@h:22\n-x y").unwrap();
    add(&f, " ssh://you@h ").unwrap();
    assert_eq!(
        add(&f, "you@h").unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(add(&f, "-oProxyCommand=x").is_err());
    let now = || std::fs::read_to_string(&f).unwrap();
    assert_eq!(now(), "# mine\nme@h:22\n-x y\nyou@h\n");
    remove(&f, &Address::parse("me@h:22").unwrap()).unwrap();
    assert_eq!(now(), "# mine\n-x y\nyou@h\n");
    std::fs::remove_file(f).unwrap();
}
