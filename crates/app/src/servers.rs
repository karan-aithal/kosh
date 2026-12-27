//! Servers: those named in the user's SSH settings, and those added here. The SSH settings
//! themselves are never written.
use crate::{
    data_dir, edits,
    keep::{self, Found, What},
    look, props, session, App,
};
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use remote::{Address, Connection, End, Event, Failure, Question, Reply, Settings, Way};
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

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
    entry.set_placeholder_text(Some("me@example.org, or davs://me@example.org/folder"));
    entry.set_tooltip_text(Some(
        "me@example.org or me@example.org:2222 for SSH.\nFor WebDAV the address its settings show, \
         with your user name in front: davs://me@example.org/remote.php/dav/files/me",
    ));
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

/// One server that was asked for since the start of the program.
struct Link {
    address: Address,
    state: RefCell<State>,
    /// Dropping it ends the connection.
    connection: RefCell<Option<Connection>>,
    /// Others join it through this.
    socket: RefCell<PathBuf>,
    /// To see that an answer was not accepted: the same `ssh` asks the same again.
    asked: RefCell<Vec<(u32, Question)>>,
    dialogs: RefCell<Vec<(u64, gtk::MessageDialog)>>,
    /// Where to go when connected. Nowhere if nobody asked for this connection.
    then: RefCell<Option<Goal>>,
    /// How many times it was tried without the user, one after the other.
    tries: Cell<usize>,
    ready: Cell<Option<Instant>>,
    /// Time for the next try, but no tab in sight needs it.
    due: Cell<bool>,
    /// Where the keyring was asked, and whether its answer was used. `None` if there is none.
    looked: RefCell<Vec<(u32, What, Option<bool>)>>,
    /// To keep, or to forget, once it is known to be right.
    to_keep: RefCell<Vec<(What, Option<Zeroizing<String>>)>>,
    /// Questions nobody is shown. Closed only when `ssh` is gone, see `ask`.
    unasked: RefCell<Vec<Reply>>,
}

/// The folder, nothing for the usual one, and the tab for it.
type Goal = (Option<PathBuf>, Weak<crate::pane::Inner>);

/// Seconds before each new try. Then it is up to the user.
const WAITS: [u32; 5] = [1, 2, 5, 15, 30];
/// A connection that ends sooner counts as one more failed try.
const LASTING: Duration = Duration::from_secs(60);

enum State {
    Connecting,
    /// With the user's own folder there.
    Ready(PathBuf),
    /// Lost, and why. Will be tried again without the user.
    Waiting(String),
    /// Failed or lost, and why.
    Over(String),
}

type Shown = (glib::WeakRef<gtk::Window>, Box<dyn Fn()>);

/// At most one connection to each server, whoever asks for it.
#[derive(Default)]
pub struct Links {
    all: RefCell<Vec<Rc<Link>>>,
    /// Brings the open server window up to date.
    window: RefCell<Option<Shown>>,
}

impl Links {
    fn get(&self, a: &Address) -> Option<Rc<Link>> {
        self.all.borrow().iter().find(|l| l.address == *a).cloned()
    }

    /// What `ssh` needs for a terminal in this folder of a server. None if it isn't connected.
    pub fn terminal(&self, address: &Address, folder: &Path) -> Option<Vec<OsString>> {
        let link = self.get(address).filter(|_| !address.is_web())?;
        let State::Ready(home) = &*link.state.borrow() else {
            return None;
        };
        // In the user's own folder it is a plain sign-in, which every server understands.
        let run = match remote::split(home).is_some_and(|h| h.1 == folder) {
            true => None,
            false => term::start_in(folder),
        };
        let socket = link.socket.borrow();
        Some(remote::terminal(&socket, run))
    }

    /// For the sidebar.
    pub fn word(&self, a: &Address) -> &'static str {
        let Some(link) = self.get(a) else { return "" };
        let state = link.state.borrow();
        match *state {
            State::Connecting if link.alone() => "Reconnecting…",
            State::Connecting => "Connecting…",
            State::Ready(_) => "Connected",
            State::Waiting(_) => "Reconnecting…",
            State::Over(_) => "Not connected",
        }
    }

    pub fn finish(&self) {
        let all = self.all.take();
        Connection::finish(all.iter().filter_map(|l| l.connection.take()).collect());
    }

    fn end(&self, a: &Address) {
        if let Some(l) = self.get(a) {
            self.all.borrow_mut().retain(|o| !Rc::ptr_eq(o, &l));
            l.connection.take();
            remote::set_open(a, None);
            for (_, d) in l.dialogs.take() {
                d.destroy();
            }
        }
    }
}

impl Link {
    /// The user did not ask for it, and is not waiting for it.
    fn alone(&self) -> bool {
        self.tries.get() > 0 && self.then.borrow().is_none()
    }
}

fn changed(app: &Rc<App>) {
    app.all_panes().iter().for_each(|p| p.show_age());
    app.side.fill(app);
    app.sync();
    if let Some((_, f)) = &*app.links.window.borrow() {
        f();
    }
}

/// The certificates of servers with WebDAV that the user agreed to.
fn certificates() -> PathBuf {
    data_dir().join("certificates")
}

fn failure(name: &Address, f: Failure) -> String {
    match f {
        Failure::NoSuchName => format!("Couldn't find a server called {name}."),
        Failure::NoAnswer => format!("{name} didn't answer. It may be switched off, or something in between blocks it."),
        Failure::ChangedKey => format!("Connection blocked. {name} is identifying itself with a different key than before. The server may have been reinstalled, or someone may be intercepting the connection.\n\nAsk the server's owner whether the key was changed. Only then remove the old one from ~/.ssh/known_hosts."),
        Failure::UnknownKey => format!("{name} is not a known server, and your SSH settings say to refuse those without asking."),
        Failure::Refused(ways) => format!("{name} didn't accept the sign-in. Methods it allows: {ways}."),
        Failure::Other(why) => format!("Couldn't connect to {name}: {why}"),
    }
}

/// Goes to the user's own folder on a server.
pub fn enter(app: &Rc<App>, address: &Address) {
    connect(app, address, None);
}

/// Goes to a folder of a server, and connects first if that is needed.
pub fn connect(app: &Rc<App>, address: &Address, to: Option<PathBuf>) {
    let tab = app.current().map_or(Weak::new(), |p| Rc::downgrade(&p.0));
    if let Some(l) = app.links.get(address) {
        let state = l.state.borrow();
        if matches!(*state, State::Connecting | State::Ready(_)) {
            l.then.replace(Some((to, tab)));
            if let State::Ready(home) = &*state {
                arrive(app, &l, home);
            }
            return;
        }
    }
    begin(app, address, Some((to, tab)), 0);
}

/// `tries` is 0 if the user asked for it.
fn begin(app: &Rc<App>, address: &Address, then: Option<Goal>, tries: usize) {
    app.links.end(address);
    let link = Rc::new(Link {
        address: address.clone(),
        state: RefCell::new(State::Connecting),
        connection: RefCell::default(),
        socket: RefCell::default(),
        asked: RefCell::default(),
        dialogs: RefCell::default(),
        then: RefCell::new(then),
        tries: Cell::new(tries),
        ready: Cell::default(),
        due: Cell::default(),
        looked: RefCell::default(),
        to_keep: RefCell::default(),
        unasked: RefCell::default(),
    });
    let helper = std::env::current_exe()
        .unwrap_or_default()
        .with_file_name("askpass");
    let (tx, mut rx) = futures_channel::mpsc::unbounded();
    let tell = move |e| drop(tx.unbounded_send(e));
    let started = match address.is_web() {
        true => remote::connect_web(address, certificates(), tell),
        false => remote::connect(address, None, helper, tell),
    };
    match started {
        Ok(c) => drop(link.connection.replace(Some(c))),
        Err(e) => return app.say(&format!("Couldn't connect to {address}: {e}")),
    }
    app.links.all.borrow_mut().push(link.clone());
    changed(app);
    let (app, link) = (Rc::downgrade(app), Rc::downgrade(&link));
    glib::spawn_future_local(async move {
        while let Some(e) = rx.next().await {
            // Without the link the user has ended it, and an open question is dropped here.
            let (Some(app), Some(link)) = (app.upgrade(), link.upgrade()) else {
                return;
            };
            let name = &link.address;
            match e {
                Event::Ask(n, from, q, reply) => {
                    let what = keep::what(name, &q).await;
                    let known = |w: &What| {
                        let looked = link.looked.borrow();
                        looked
                            .iter()
                            .find(|l| l.0 == from && l.1 == *w)
                            .map(|l| l.2)
                    };
                    let mut had = what.as_ref().and_then(known);
                    // Once only: the same question again means that the answer was wrong.
                    if let (Some(w), None) = (&what, had) {
                        let found = w.find(!link.alone()).await;
                        let used = match &found {
                            Found::NoKeyring => None,
                            Found::Nothing => Some(false),
                            Found::Text(_) => Some(true),
                        };
                        link.looked.borrow_mut().push((from, w.clone(), used));
                        had = Some(used);
                        if let Found::Text(t) = found {
                            link.asked.borrow_mut().push((from, q));
                            let _ = reply.answer(&t); // if it fails, `ssh` is gone
                            continue;
                        }
                    }
                    if !app.links.get(name).is_some_and(|l| Rc::ptr_eq(&l, &link)) {
                        return; // ended meanwhile
                    }
                    if !link.alone() {
                        ask(&app, &link, (n, from), q, reply, what.zip(had.flatten()));
                        continue;
                    }
                    // A window that comes up by itself could catch what is typed elsewhere.
                    link.unasked.borrow_mut().push(reply);
                    link.connection.take();
                    let why = format!("{name} needs you to sign in again");
                    app.say(&why);
                    link.state.replace(State::Over(why));
                    changed(&app);
                }
                Event::Over(n) => {
                    let mut all = link.dialogs.borrow_mut();
                    if let Some(i) = all.iter().position(|d| d.0 == n) {
                        let (_, d) = all.swap_remove(i);
                        drop(all);
                        d.destroy();
                    }
                }
                Event::Ready(way) => {
                    if let Way::Ssh(socket) = &way {
                        link.socket.replace(socket.clone());
                    }
                    for (what, text) in link.to_keep.take() {
                        let app = app.clone();
                        glib::spawn_future_local(async move {
                            let r = match &text {
                                Some(t) => what.keep(t).await,
                                None => what.forget().await,
                            };
                            if let Err(e) = r {
                                app.say(&format!("The keyring could not be changed: {e}"));
                            }
                        });
                    }
                    let open = gio::spawn_blocking(move || match way {
                        Way::Ssh(socket) => remote::Sftp::open(&socket),
                        Way::Files(files) => Ok(*files),
                    })
                    .await;
                    if !app.links.get(name).is_some_and(|l| Rc::ptr_eq(&l, &link)) {
                        return; // ended meanwhile
                    }
                    let why = match open {
                        Ok(Ok(files)) => {
                            let home = remote::at(name, &files.home);
                            remote::set_open(name, Some(Arc::new(files)));
                            link.state.replace(State::Ready(home.clone()));
                            link.ready.set(Some(Instant::now()));
                            let again = if link.alone() { " again" } else { "" };
                            app.say(&format!("Connected{again} to {name}"));
                            app.back_online();
                            edits::online(&app, name);
                            changed(&app);
                            app.all_panes().iter().for_each(|p| p.online(name));
                            // After it, because the tab may be about to leave its folder.
                            arrive(&app, &link, &home);
                            continue;
                        }
                        Ok(Err(e)) if e.kind() == io::ErrorKind::Unsupported => {
                            "this server doesn't offer file access (SFTP).".into()
                        }
                        Ok(Err(e)) => format!("its files can't be reached: {e}"),
                        Err(_) => "its files can't be reached.".into(),
                    };
                    let why = format!("Connected to {name}, but {why}");
                    app.say(&why);
                    link.connection.take();
                    link.state.replace(State::Over(why));
                    changed(&app);
                }
                Event::Ended(end) => {
                    link.unasked.take();
                    let alone = link.alone();
                    let (why, lost, again) = match end {
                        End::Stopped => return,
                        End::Lost(why) => {
                            let why = format!("The connection to {name} was lost: {why}");
                            (why, true, true)
                        }
                        // Never after a refused sign-in: that can lock the account.
                        End::Failed(f) => {
                            let silent = matches!(f, Failure::NoAnswer | Failure::NoSuchName);
                            (failure(name, f), false, alone && silent)
                        }
                    };
                    if link.ready.get().is_some_and(|t| t.elapsed() >= LASTING) {
                        link.tries.set(0);
                    }
                    let wait = WAITS.get(link.tries.get()).filter(|_| again);
                    remote::set_open(name, None);
                    if lost || wait.is_none() {
                        app.say(why.lines().next().unwrap_or_default());
                    }
                    link.state.replace(match wait {
                        Some(_) => State::Waiting(why),
                        None => State::Over(why),
                    });
                    changed(&app);
                    if let Some(wait) = wait {
                        try_later(&app, &link, *wait);
                    }
                }
            }
        }
    });
}

fn try_later(app: &Rc<App>, link: &Rc<Link>, wait: u32) {
    let (app, link) = (Rc::downgrade(app), Rc::downgrade(link));
    glib::timeout_add_seconds_local_once(wait, move || {
        // Without the link the user has ended it, or connected again meanwhile.
        if let (Some(app), Some(link)) = (app.upgrade(), link.upgrade()) {
            link.due.set(true);
            look_again(&app);
        }
    });
}

/// Tries the lost connections whose time has come, if a tab in sight, a copy or a file that was
/// changed here needs them.
pub fn look_again(app: &Rc<App>) {
    let seen: Vec<_> = app.halves.iter().filter_map(|h| h.shown()).collect();
    let seen: Vec<_> = seen
        .iter()
        .filter_map(|p| remote::split(&p.path()))
        .collect();
    let due = app.links.all.borrow().clone();
    for l in due.iter().filter(|l| l.due.get()) {
        let edited = app.edits.wait_for(&l.address);
        if app.cut.get() || edited || seen.iter().any(|s| s.0 == l.address) {
            begin(app, &l.address, None, l.tries.get() + 1);
        }
    }
}

/// Goes where the user wanted to be on this server, in the tab they asked from.
fn arrive(app: &Rc<App>, link: &Link, home: &Path) {
    let Some((to, tab)) = link.then.take() else {
        return;
    };
    let pane = tab
        .upgrade()
        .map(crate::pane::Pane)
        .or_else(|| app.current());
    if let Some(p) = pane {
        p.navigate(to.unwrap_or_else(|| home.to_owned()));
        p.focus_list();
    }
}

/// Shows what `ssh` or the server asks. "Cancel" ends the connection: `ssh` would take a
/// missing answer for an empty one, and try to sign in with it.
///
/// `keep` is there if the answer may be kept, and says whether the kept one was just refused.
fn ask(
    app: &Rc<App>,
    link: &Rc<Link>,
    (n, from): (u64, u32),
    q: Question,
    reply: Reply,
    keep: Option<(What, bool)>,
) {
    let times = link
        .asked
        .borrow()
        .iter()
        .filter(|a| a.0 == from && a.1 == q)
        .count();
    let had = keep.as_ref().is_some_and(|k| k.1);
    link.asked.borrow_mut().push((from, q.clone()));
    let name = link.address.to_string();
    let (title, mut text, button) = match &q {
        Question::HostKey { host, .. } => (
            format!("First time connecting to {host}"),
            "Check that this fingerprint matches one from the server's owner:".to_owned(),
            "Trust and connect",
        ),
        Question::Certificate {
            host, why, changed, ..
        } => (
            match changed {
                true => format!("{host} has another certificate than before"),
                false => format!("Is this really {host}?"),
            },
            format!(
                "Its certificate could not be verified: {why}. {}Check that this fingerprint \
                 (SHA-256) matches one from the server's owner:",
                if *changed {
                    "It may have been renewed, or someone may be intercepting the connection. "
                } else {
                    "That is usual for a server at home. "
                }
            ),
            "Trust and connect",
        ),
        Question::Passphrase(key) => (
            "This key is locked".into(),
            format!("Type the passphrase of {key}"),
            "Unlock",
        ),
        Question::Password(who) => (
            format!("Password for {who}"),
            match link.address.is_plain() {
                true => {
                    "This connection is not encrypted. Others on the way can read the password \
                         and all files. If the server can do it, use davs:// instead of dav://."
                        .into()
                }
                false => String::new(),
            },
            "Sign in",
        ),
        Question::Server { who, text } => (
            format!("Signing in as {who}"),
            format!("The server asks:\n{text}"),
            "Answer",
        ),
        Question::Note(text) => (format!("Connecting to {name}"), text.clone(), ""),
        Question::Unknown(text) => (
            format!("A question while connecting to {name}"),
            text.clone(),
            "Answer",
        ),
    };
    if times > 0 && !button.is_empty() {
        let what = if had && times == 1 {
            "The saved answer"
        } else {
            "That"
        };
        text = format!("{what} wasn't accepted. Try again.\n{text}");
    }
    // The server chooses the length.
    let text: String = text.trim().chars().take(1000).collect();
    let win = app.win.application().and_then(|a| a.active_window());
    let d = gtk::MessageDialog::builder()
        .transient_for(win.as_ref().unwrap_or(app.win.upcast_ref()))
        .modal(true)
        .text(title.chars().take(300).collect::<String>())
        .secondary_text(text.as_str())
        .build();
    d.add_button("Cancel", gtk::ResponseType::Cancel);
    let area = d.message_area().downcast::<gtk::Box>().ok();
    let add = |w: &gtk::Widget| area.iter().for_each(|a| a.append(w));
    let mut entry = None;
    if !button.is_empty() {
        d.add_button(button, gtk::ResponseType::Accept);
    }
    match &q {
        Question::HostKey {
            kind,
            fingerprint,
            others,
            ..
        } => {
            let l = props::text(&format!("{kind}\n{fingerprint}"));
            l.add_css_class("monospace");
            l.set_wrap(false);
            l.set_max_width_chars(-1);
            add(l.upcast_ref());
            if !others.is_empty() {
                add(props::text(others).upcast_ref());
            }
            d.set_default_response(gtk::ResponseType::Cancel);
        }
        Question::Certificate { fingerprint, .. } => {
            // On two lines, so that it can be compared piece by piece.
            let (a, b) = fingerprint
                .split_at_checked(48)
                .unwrap_or((fingerprint, ""));
            let l = props::text(&format!("{a}\n{b}"));
            l.add_css_class("monospace");
            l.set_wrap(false);
            l.set_max_width_chars(-1);
            add(l.upcast_ref());
            d.set_default_response(gtk::ResponseType::Cancel);
        }
        Question::Note(_) => {}
        _ => {
            let e = gtk::PasswordEntry::builder()
                .show_peek_icon(true)
                .activates_default(true)
                .build();
            look::name(&e, &format!("{title}. {text}"));
            add(e.upcast_ref());
            d.set_default_response(gtk::ResponseType::Accept);
            entry = Some(e);
        }
    }
    let (a, l) = (Rc::downgrade(app), Rc::downgrade(link));
    let tick = keep.map(|(what, _)| {
        let t = gtk::CheckButton::with_label("Remember in the system's keyring");
        let ticked = |k: &(What, _)| k.0 == what && Option::is_some(&k.1);
        t.set_active(had || link.to_keep.borrow().iter().any(ticked));
        add(t.upcast_ref());
        (what, t)
    });
    let (reply, e) = (Cell::new(Some(reply)), entry.clone());
    d.connect_response(move |d, r| {
        let (Some(app), Some(link)) = (a.upgrade(), l.upgrade()) else {
            return;
        };
        link.dialogs.borrow_mut().retain(|o| o.0 != n);
        if r == gtk::ResponseType::Accept {
            let text = e.as_ref().map_or("yes".into(), |e| e.text());
            if let Some((what, t)) = &tick {
                let mut all = link.to_keep.borrow_mut();
                all.retain(|k| k.0 != *what);
                let kept = t.is_active().then(|| Zeroizing::new(text.to_string()));
                if kept.is_some() || had {
                    all.push((what.clone(), kept));
                }
            }
            // If it fails, `ssh` is gone, and that is reported by itself.
            let _ = reply.take().map(|r| r.answer(&text));
            if let Some(e) = &e {
                e.set_text("");
            }
            d.destroy();
        } else {
            d.destroy();
            app.links.end(&link.address);
            changed(&app);
        }
    });
    link.dialogs.borrow_mut().push((n, d.clone()));
    d.present();
    // Without an entry on "Cancel": Enter pressed by habit must not trust a server.
    let first = entry.map(|e| e.upcast());
    let first = first.or_else(|| d.widget_for_response(gtk::ResponseType::Cancel));
    first.map(|w| w.grab_focus());
}

fn rows(s: Settings, web: bool) -> Vec<(&'static str, String)> {
    let mut rows = vec![("Address", s.host), ("Port", s.port), ("User", s.user)];
    if web {
        return rows;
    }
    rows.extend(s.jump.map(|j| ("Goes through", j)));
    rows.extend(s.command.map(|c| ("Connects with", c)));
    let keys = match s.keys.is_empty() {
        true => "None found".into(),
        false => s.keys.join("\n"),
    };
    rows.push(("Keys", keys));
    rows
}

/// Shows what `ssh` would use for this server, and connects when asked to.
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
    let grid = gtk::Grid::builder()
        .row_spacing(5)
        .column_spacing(12)
        .build();
    let note = props::text("");
    let button = gtk::Button::builder().halign(gtk::Align::End).build();
    let forget = gtk::Button::builder()
        .label("Forget saved passwords")
        .halign(gtk::Align::End)
        .visible(false)
        .build();
    for w in [
        head.upcast_ref::<gtk::Widget>(),
        grid.upcast_ref(),
        note.upcast_ref(),
        forget.upcast_ref(),
        button.upcast_ref(),
    ] {
        page.append(w);
    }
    win.set_child(Some(&page));

    let (a, to, b, l) = (
        Rc::downgrade(app),
        address.clone(),
        button.clone(),
        note.clone(),
    );
    let show = move || {
        let Some(link) = a.upgrade().map(|a| a.links.get(&to)) else {
            return;
        };
        let state = link.as_deref().map(|l| l.state.borrow());
        let (text, label) = match state.as_deref() {
            None => ("Not connected.", "Connect"),
            Some(State::Connecting) => ("Connecting…", "Cancel"),
            Some(State::Ready(_)) => ("Connected.", "Disconnect"),
            Some(State::Waiting(why)) => (why.as_str(), "Reconnect now"),
            Some(State::Over(why)) => (why.as_str(), "Try again"),
        };
        l.set_text(text);
        look::spoken(&l, text);
        b.set_label(label);
    };
    show();
    // One server window at a time.
    let old = app
        .links
        .window
        .replace(Some((win.downgrade(), Box::new(show))));
    if let Some(old) = old.and_then(|(w, _)| w.upgrade()) {
        old.close();
    }
    let (a, to) = (Rc::downgrade(app), address.clone());
    button.connect_clicked(move |_| {
        let Some(app) = a.upgrade() else { return };
        match app.links.get(&to) {
            Some(l) if matches!(*l.state.borrow(), State::Connecting | State::Ready(_)) => {
                app.links.end(&to);
                changed(&app);
            }
            _ => connect(&app, &to, None),
        }
    });
    win.present();
    button.grab_focus();
    let (address, web) = (address.clone(), address.is_web());
    let app = Rc::downgrade(app);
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
        let mut kept = vec![];
        let rows = match asked.await {
            Ok(Ok(s)) => {
                kept = keep::all(&s);
                rows(s, web)
            }
            Ok(Err(e)) => vec![("SSH settings", format!("Can't be used: {e}"))],
            Err(_) => vec![("SSH settings", "Can't be read".into())],
        };
        for (y, (label, value)) in (0..).zip(rows) {
            props::row(&grid, y, label, &props::text(&value));
        }
        for w in &kept {
            if w.is_kept().await {
                forget.set_visible(true);
            }
        }
        forget.connect_clicked(move |b| {
            let (kept, b, app) = (kept.clone(), b.clone(), app.clone());
            glib::spawn_future_local(async move {
                let mut said = "Forgotten. You will be asked again".to_owned();
                for w in kept {
                    if let Err(e) = w.forget().await {
                        said = format!("The keyring could not be changed: {e}");
                    }
                }
                b.set_visible(false);
                app.upgrade().iter().for_each(|a| a.say(&said));
            });
        });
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
