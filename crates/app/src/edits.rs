//! Files of servers that are open in programs here. The rules for the copies are in
//! `ops::Edit`; this watches them, sends what was saved, and asks when that is not clear.
use crate::{data_dir, history, look, open, pane::Pane, props, servers, App};
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use ops::{Bytes, Edit, Look, Ops, Put, Sig};
use remote::Address;
use std::{
    cell::{Cell, RefCell},
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};

/// Programs save in several steps, so it has to be quiet for this long.
const QUIET: Duration = Duration::from_millis(600);
/// Above this the user is asked before it is fetched.
const LARGE: u64 = 100 << 20;
/// A copy without changes is removed at a later start of the program.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// Sending is never stopped: written into the old file, half of it would be on the server.
static NEVER: AtomicBool = AtomicBool::new(false);

enum State {
    /// The same here and on the server.
    Same,
    Sending,
    /// Goes on by itself when the server is connected.
    Waiting,
    /// Needs the user, and why.
    Stuck(String),
}

struct One {
    edit: Arc<Mutex<Edit>>,
    file: PathBuf,
    far: RefCell<PathBuf>,
    state: RefCell<State>,
    busy: Cell<bool>,
    /// Something happened to it while `busy`.
    more: Cell<bool>,
    /// How it looked when it was last tried. The same is not tried again without a reason, or a
    /// question that was answered with "Not now" would come again and again.
    tried: Cell<Option<Sig>>,
    watch: RefCell<Option<listing::Watch>>,
}

pub struct Edits {
    all: RefCell<Vec<Rc<One>>>,
    /// A handle of its own, so that nothing waits for a long upload.
    ops: Arc<Mutex<Ops>>,
    fetching: RefCell<Vec<PathBuf>>,
    window: RefCell<Option<(gtk::Window, gtk::ListBox)>>,
    /// The user has agreed to close the window.
    leaving: Cell<bool>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn root() -> PathBuf {
    data_dir().join("edits")
}

fn name(p: &Path) -> String {
    format!("“{}”", p.file_name().unwrap_or_default().to_string_lossy())
}

fn server(p: &Path) -> String {
    remote::split(p).map_or(String::new(), |s| s.0.to_string())
}

/// Off the UI thread. A panic there is an error here.
pub async fn away<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let r = gio::spawn_blocking(f).await;
    r.unwrap_or_else(|_| Err(io::Error::other("it crashed")))
}

impl Edits {
    pub fn new(ops: Ops) -> Edits {
        Edits {
            all: RefCell::default(),
            ops: Arc::new(Mutex::new(ops)),
            fetching: RefCell::default(),
            window: RefCell::default(),
            leaving: Cell::default(),
        }
    }

    /// Does something that was saved here still have to go to this server?
    pub fn wait_for(&self, a: &Address) -> bool {
        let all = self.all.borrow();
        all.iter()
            .any(|o| matches!(*o.state.borrow(), State::Waiting) && o.is_on(a))
    }

    fn add(&self, app: &Rc<App>, e: Edit, state: State, tried: Option<Sig>) -> Rc<One> {
        let one = Rc::new(One {
            file: e.file(),
            far: RefCell::new(e.far().to_owned()),
            edit: Arc::new(Mutex::new(e)),
            state: RefCell::new(state),
            busy: Cell::default(),
            more: Cell::default(),
            tried: Cell::new(tried),
            watch: RefCell::default(),
        });
        self.all.borrow_mut().push(one.clone());
        watch(app, &one);
        fill(app);
        one
    }
}

impl One {
    fn is_on(&self, a: &Address) -> bool {
        remote::split(&self.far.borrow()).is_some_and(|s| s.0 == *a)
    }

    fn set(&self, app: &Rc<App>, s: State) {
        self.state.replace(s);
        fill(app);
    }
}

fn watch(app: &Rc<App>, one: &Rc<One>) {
    let (tx, mut rx) = futures_channel::mpsc::unbounded();
    let dir = one.file.parent().unwrap_or(&one.file);
    let w = listing::watch(dir, move |_| tx.unbounded_send(()).is_ok());
    let (app, weak) = (Rc::downgrade(app), Rc::downgrade(one));
    match w {
        Ok(w) => {
            one.watch.replace(Some(w));
            glib::spawn_future_local(async move {
                while rx.next().await.is_some() {
                    let (Some(app), Some(one)) = (app.upgrade(), weak.upgrade()) else {
                        return;
                    };
                    touched(&app, &one);
                }
            });
        }
        // The system allows only so many watches. Then it is looked at now and then.
        Err(_) => {
            glib::timeout_add_seconds_local(2, move || {
                let (Some(app), Some(one)) = (app.upgrade(), weak.upgrade()) else {
                    return glib::ControlFlow::Break;
                };
                touched(&app, &one);
                glib::ControlFlow::Continue
            });
        }
    }
}

/// Sends it, also if that was tried before.
fn again(app: &Rc<App>, one: &Rc<One>) {
    one.tried.set(None);
    touched(app, one);
}

/// Something may have happened to the copy.
fn touched(app: &Rc<App>, one: &Rc<One>) {
    if one.busy.replace(true) {
        return one.more.set(true);
    }
    let (app, one) = (app.clone(), one.clone());
    glib::spawn_future_local(async move {
        loop {
            glib::timeout_future(QUIET).await;
            if one.more.take() {
                continue;
            }
            let e = one.edit.clone();
            let now = away(move || Ok(lock(&e).unsent())).await.unwrap_or(None);
            if now.is_some() {
                if one.tried.replace(now) != now {
                    send(&app, &one).await;
                }
            } else if !matches!(*one.state.borrow(), State::Same) {
                one.set(&app, State::Same); // changed back
            }
            if !one.more.take() {
                break;
            }
        }
        one.busy.set(false);
    });
}

async fn send(app: &Rc<App>, one: &Rc<One>) {
    loop {
        one.set(app, State::Sending);
        let (e, ops) = (one.edit.clone(), app.edits.ops.clone());
        let r = away(move || {
            let mut e = lock(&e);
            lock(&ops).put(&mut e, &NEVER)
        });
        let r = r.await;
        let far = one.far.borrow().clone();
        let (what, to) = (name(&far), server(&far));
        match r {
            Ok(Put::Done) => {
                one.set(app, State::Same);
                app.say(&format!("Saved {what} on {to}"));
                for p in app.all_panes() {
                    if far.parent() == Some(&p.path()) {
                        p.refresh();
                    }
                }
            }
            Ok(Put::Differs(there)) => match ask(app, &far, there).await {
                Some(Answer::Replace) => {
                    let e = one.edit.clone();
                    let _ = away(move || {
                        lock(&e).accept(there);
                        Ok(())
                    })
                    .await;
                    continue;
                }
                Some(Answer::Beside) => {
                    let e = one.edit.clone();
                    let moved = away(move || {
                        let mut e = lock(&e);
                        e.beside(&NEVER)?;
                        Ok(e.far().to_owned())
                    });
                    match moved.await {
                        Ok(far) => {
                            one.far.replace(far);
                            continue;
                        }
                        Err(e) => failed(app, one, &e),
                    }
                }
                None => one.set(
                    app,
                    State::Stuck("Not uploaded: the server has another version".into()),
                ),
            },
            Err(e) => failed(app, one, &e),
        }
        history::refresh(app);
        return;
    }
}

fn failed(app: &Rc<App>, one: &One, e: &io::Error) {
    let far = one.far.borrow().clone();
    let (what, to) = (name(&far), server(&far));
    if e.kind() == io::ErrorKind::NotConnected {
        one.set(app, State::Waiting);
        app.say(&format!(
            "{what} is saved here only. It is uploaded when {to} is connected"
        ));
        return servers::look_again(app);
    }
    let why = ops::why(e);
    app.say(&format!("{what} is saved here, but not on {to}: {why}"));
    one.set(app, State::Stuck(format!("Not uploaded: {why}")));
}

/// Goes on with what waited for this server.
pub fn online(app: &Rc<App>, server: &Address) {
    let all = app.edits.all.borrow().clone();
    for one in all.iter().filter(|o| o.is_on(server)) {
        if matches!(*one.state.borrow(), State::Waiting) {
            again(app, one);
        }
    }
}

enum Answer {
    Replace,
    Beside,
}

pub fn question(app: &App, title: &str, more: &str, choices: &[&str]) -> gtk::MessageDialog {
    let win = app.win.application().and_then(|a| a.active_window());
    let d = gtk::MessageDialog::builder()
        .transient_for(win.as_ref().unwrap_or(app.win.upcast_ref()))
        .modal(true)
        .message_type(gtk::MessageType::Question)
        .text(title)
        .secondary_text(more)
        .build();
    for (i, c) in choices.iter().enumerate() {
        d.add_button(c, gtk::ResponseType::Other(i as u16));
    }
    d.set_default_response(gtk::ResponseType::Other(0));
    d
}

/// Which choice it was. Escape is the first.
pub async fn chosen(d: gtk::MessageDialog) -> u16 {
    let r = d.run_future().await;
    d.destroy();
    match r {
        gtk::ResponseType::Other(i) => i,
        _ => 0,
    }
}

/// The file on the server is not the one that was opened. Nothing is done without an answer.
async fn ask(app: &Rc<App>, far: &Path, there: Option<Look>) -> Option<Answer> {
    let (what, to) = (name(far), server(far));
    let Some(there) = there else {
        let title = format!("{what} is no longer on {to}");
        let more = "It was deleted, renamed or moved there while it was open here. \
                    Your version is safe on this computer.";
        let d = question(app, &title, more, &["Not now", "Upload it again"]);
        return (chosen(d).await == 1).then_some(Answer::Replace);
    };
    let at = glib::DateTime::from_unix_local(there.mtime)
        .and_then(|t| t.format("%Y-%m-%d %H:%M:%S"))
        .unwrap_or_default();
    let title = format!("{what} was also changed on {to}");
    let more = format!(
        "The version there is from {at} and has {}. Your version is safe on this computer.\n\n\
         A server has no trash: if you replace the version there, it is gone for good.",
        glib::format_size_full(there.size, glib::FormatSizeFlags::LONG_FORMAT)
    );
    let d = question(
        app,
        &title,
        &more,
        &["Not now", "Upload beside it", "Replace"],
    );
    match chosen(d).await {
        1 => Some(Answer::Beside),
        2 => Some(Answer::Replace),
        _ => None,
    }
}

/// Goes into one folder of a server, or fetches files and opens them.
pub fn open(app: &Rc<App>, pane: Pane, items: Vec<PathBuf>, with: bool) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let from = pane.path();
        let all = items.clone();
        let sizes = away(move || {
            all.iter()
                .map(|p| remote::size(p))
                .collect::<io::Result<Vec<_>>>()
        });
        let sizes = match (sizes.await, items.as_slice()) {
            _ if pane.path() != from => return,
            (Ok(s), [one]) if s == [None] && !with => return pane.navigate(one.clone()),
            (Ok(s), _) => s.into_iter().collect::<Option<Vec<u64>>>(),
            // Connects, and goes there.
            (Err(e), [one]) if e.kind() == io::ErrorKind::NotConnected => {
                return pane.navigate(one.clone())
            }
            (Err(e), _) => return app.say(&format!("Couldn't open this: {}", ops::why(&e))),
        };
        let Some(sizes) = sizes else {
            return app.say("Select one folder, or only files, to open");
        };
        let size: u64 = sizes.iter().sum();
        if size > LARGE {
            let title = format!("Fetch {} from the server?", glib::format_size(size));
            let more = "To be opened here, it is copied to this computer first.";
            if chosen(question(&app, &title, more, &["Cancel", "Fetch"])).await != 1 {
                return;
            }
        }
        if app
            .edits
            .fetching
            .borrow()
            .iter()
            .any(|f| items.contains(f))
        {
            return app.say("This is already being fetched");
        }
        app.edits.fetching.borrow_mut().extend(items.clone());
        let files = bring(&app, &items).await;
        app.edits
            .fetching
            .borrow_mut()
            .retain(|f| !items.contains(f));
        match files {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => app.say("Cancelled"),
            Err(e) => app.say(&format!("Couldn't fetch this: {}", ops::why(&e))),
            Ok(files) if with => open::pick(pane, files).await,
            Ok(files) => open::start(pane, files).await,
        }
    });
}

/// The copies of these files. Those already open here are used again.
async fn bring(app: &Rc<App>, items: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let (bytes, stop) = (Arc::new(Bytes::default()), Arc::new(AtomicBool::new(false)));
    let shown = progress(app, &bytes, &stop);
    let mut files = vec![];
    let r = async {
        for far in items {
            let known = app
                .edits
                .all
                .borrow()
                .iter()
                .find(|o| *o.far.borrow() == *far)
                .cloned();
            let (b, s) = (bytes.clone(), stop.clone());
            if let Some(one) = known {
                let e = one.edit.clone();
                let r = away(move || {
                    let mut e = lock(&e);
                    e.renew(&s, &b)?;
                    Ok(e.is_changed())
                });
                match r.await {
                    Ok(true) => app.say(&format!(
                        "This is your copy of {}, with changes that are not on the server",
                        name(far)
                    )),
                    Ok(false) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
                    Err(e) => app.say(&format!(
                        "This is the copy from before. The server's couldn't be fetched: {}",
                        ops::why(&e)
                    )),
                }
                files.push(one.file.clone());
                continue;
            }
            let from = far.clone();
            let e = away(move || Edit::fetch(&root(), &from, &s, &b)).await?;
            let (what, to) = (name(far), server(far));
            // ponytail: until writing over WebDAV is built. What is saved is kept here, and shown
            // as not uploaded.
            app.say(&match remote::split(far).is_some_and(|s| s.0.is_web()) {
                true => format!(
                    "What you save in {what} stays on this computer: uploading to a WebDAV server \
                     is not built yet"
                ),
                false => format!("What you save in {what} is uploaded to {to}"),
            });
            files.push(app.edits.add(app, e, State::Same, None).file.clone());
        }
        Ok(())
    };
    let r = r.await;
    shown.set(false);
    r.map(|()| files)
}

/// Shows how far it is, once it has lasted a moment, until the answer is set to false.
fn progress(app: &Rc<App>, bytes: &Arc<Bytes>, stop: &Arc<AtomicBool>) -> Rc<Cell<bool>> {
    let on = Rc::new(Cell::new(true));
    let (app, bytes, stop, busy) = (app.clone(), bytes.clone(), stop.clone(), on.clone());
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(700)).await;
        if !busy.get() {
            return;
        }
        let d = question(&app, "Fetching from the server", "", &["Cancel"]);
        let bar = gtk::ProgressBar::new();
        look::name(&bar, "Fetched so far");
        if let Ok(area) = d.message_area().downcast::<gtk::Box>() {
            area.append(&bar);
        }
        d.connect_response(move |_, _| stop.store(true, Ordering::Relaxed));
        d.present();
        while busy.get() {
            let size = bytes.size.load(Ordering::Relaxed);
            let moved = bytes.moved.load(Ordering::Relaxed).min(size);
            bar.set_fraction(moved as f64 / size.max(1) as f64);
            let (moved, size) = (glib::format_size(moved), glib::format_size(size));
            d.set_secondary_text(Some(&format!("{moved} of {size}")));
            glib::timeout_future(Duration::from_millis(200)).await;
        }
        d.destroy();
    });
    on
}

/// Takes care of the copies from last time. Those that nobody needs any more are removed.
pub fn load(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let found = away(|| {
            let mut all = vec![];
            for e in Edit::all(&root())? {
                let changed = e.unsent();
                // What a program or the user has put beside it is not ours to remove.
                if changed.is_some() || e.idle() < KEPT || e.others() > 0 {
                    all.push((e, changed));
                } else if let Err(why) = e.remove() {
                    eprintln!("can't remove {}: {why}", e.file().display());
                }
            }
            Ok(all)
        });
        let all = match found.await {
            Ok(a) => a,
            Err(e) => return app.say(&format!("Files that were open can't be read: {e}")),
        };
        let mut left = 0;
        for (e, changed) in all {
            let state = match changed.is_some() {
                true => State::Stuck("Changed here, but not uploaded".into()),
                false => State::Same,
            };
            left += u32::from(changed.is_some());
            app.edits.add(&app, e, state, changed);
        }
        if left > 0 {
            app.say(&format!(
                "{left} file(s) changed here are not on their server yet"
            ));
            show(&app);
        }
    });
}

/// Before the window closes. What is not uploaded yet stays on this computer.
pub fn may_close(app: &Rc<App>) -> glib::Propagation {
    if app.edits.leaving.get() || app.edits.all.borrow().is_empty() {
        return glib::Propagation::Proceed;
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let mut left = 0;
        let all = app.edits.all.borrow().clone();
        for one in all {
            let sending = matches!(*one.state.borrow(), State::Sending);
            let e = one.edit.clone();
            let changed = sending
                || away(move || Ok(lock(&e).is_changed()))
                    .await
                    .unwrap_or(true);
            left += u32::from(changed);
        }
        if left > 0 {
            let title = format!("{left} file(s) changed here are not on their server yet");
            let more = "They stay on this computer, and you can upload them the next time. \
                        If one is being uploaded right now, the server may be left with half of it.";
            let d = question(&app, &title, more, &["Keep open", "Close"]);
            if chosen(d).await != 1 {
                return;
            }
        }
        app.edits.leaving.set(true);
        app.win.close();
    });
    glib::Propagation::Stop
}

fn row(app: &Rc<App>, one: &Rc<One>) -> gtk::ListBoxRow {
    let far = one.far.borrow().clone();
    let state = one.state.borrow();
    let (word, unsent, still) = match &*state {
        State::Same => ("Up to date", false, true),
        State::Sending => ("Uploading…", false, false),
        State::Waiting => ("Saved here only. Uploaded when connected", false, true),
        State::Stuck(why) => (why.as_str(), true, true),
    };
    let title = props::text(&name(&far));
    let more = props::text(&format!("{word}\n{}", remote::shown(&far)));
    more.add_css_class("small");
    let lines = gtk::Box::new(gtk::Orientation::Vertical, 0);
    lines.append(&title);
    lines.append(&more);
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    b.append(&lines);
    let button = |what: &str, on: bool, f: fn(&Rc<App>, &Rc<One>)| {
        let button = gtk::Button::builder()
            .label(what)
            .valign(gtk::Align::Center)
            .sensitive(on)
            .build();
        look::spoken(&button, &format!("{what}: {}", name(&far)));
        let (app, one) = (Rc::downgrade(app), Rc::downgrade(one));
        button.connect_clicked(move |_| {
            if let Some((a, o)) = app.upgrade().zip(one.upgrade()) {
                f(&a, &o);
            }
        });
        b.append(&button);
    };
    if unsent {
        button("Upload", true, again);
    }
    button("Open", true, |a, o| {
        if let Some(p) = a.current() {
            glib::spawn_future_local(open::start(p, vec![o.file.clone()]));
        }
    });
    button("Remove copy", still, remove);
    let r = gtk::ListBoxRow::builder()
        .child(&b)
        .activatable(false)
        .build();
    look::spoken(&r, &format!("{}, {word}", name(&far)));
    r
}

fn remove(app: &Rc<App>, one: &Rc<One>) {
    let (app, one) = (app.clone(), one.clone());
    glib::spawn_future_local(async move {
        let e = one.edit.clone();
        let look = away(move || {
            let e = lock(&e);
            Ok((e.is_changed(), e.others()))
        });
        let (changed, others) = look.await.unwrap_or((true, 0));
        let mut more = String::new();
        if changed {
            more += "It has changes that are not on the server. They would be lost.\n";
        }
        if others > 0 {
            more += &format!("{others} other file(s) beside it are removed too.\n");
        }
        if !more.is_empty() {
            let title = format!("Remove the copy of {}?", name(&one.far.borrow()));
            let d = question(&app, &title, more.trim(), &["Cancel", "Remove it"]);
            if chosen(d).await != 1 {
                return;
            }
        }
        if matches!(*one.state.borrow(), State::Sending) {
            return app.say("It is being uploaded right now");
        }
        app.edits.all.borrow_mut().retain(|o| !Rc::ptr_eq(o, &one));
        one.watch.take();
        fill(&app);
        let e = one.edit.clone();
        if let Err(e) = away(move || lock(&e).remove()).await {
            app.say(&format!("The copy could not be removed: {e}"));
        }
    });
}

fn fill(app: &Rc<App>) {
    let Some((_, list)) = app.edits.window.borrow().clone() else {
        return;
    };
    let at = list.focus_child().and_downcast::<gtk::ListBoxRow>();
    let at = at.map(|r| r.index());
    while let Some(r) = list.row_at_index(0) {
        list.remove(&r);
    }
    for one in app.edits.all.borrow().iter() {
        list.append(&row(app, one));
    }
    if let Some(r) = at.and_then(|i| list.row_at_index(i).or_else(|| list.row_at_index(0))) {
        r.grab_focus();
    }
}

/// The window with all copies.
pub fn show(app: &Rc<App>) {
    let open = app.edits.window.borrow().clone();
    if let Some((win, _)) = open {
        return win.present();
    }
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Files of servers open here")
        .default_width(620)
        .default_height(400)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["picker"])
        .build();
    look::spoken(&list, "Files of servers open here");
    let none = gtk::Label::builder()
        .label("No file of a server is open here")
        .margin_top(24)
        .build();
    list.set_placeholder(Some(&none));
    win.set_child(Some(&gtk::ScrolledWindow::builder().child(&list).build()));
    look::escape_closes(&win);
    let a = Rc::downgrade(app);
    win.connect_close_request(move |_| {
        if let Some(a) = a.upgrade() {
            a.edits.window.take();
        }
        glib::Propagation::Proceed
    });
    app.edits.window.replace(Some((win.clone(), list)));
    fill(app);
    win.present();
}
