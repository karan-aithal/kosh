//! The terminals below the files. Each tab has its own, one or more, which go on while other
//! tabs are shown.
mod find;
mod follow;
mod view;

use crate::{edits, look, pane::Pane, App};
use futures_util::StreamExt;
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use term::{Said, Shell, Start};
use view::View;

/// The terminals of one tab.
struct Set {
    /// The tab they belong to.
    pane: gtk::Widget,
    book: gtk::Notebook,
    shown: Cell<bool>,
    /// The files go where the shell goes.
    follow: Cell<bool>,
    /// Where the shell was when the files last followed it.
    last: RefCell<Option<PathBuf>>,
    views: RefCell<Vec<View>>,
}

pub struct Terminals {
    pub root: gtk::Box,
    stack: gtk::Stack,
    sets: RefCell<Vec<Rc<Set>>>,
    /// The user has said that what runs may end.
    leaving: Cell<bool>,
    /// A terminal has the keyboard, so most keys go to the program in it.
    pub typing: Cell<bool>,
}

impl Terminals {
    pub fn new() -> Self {
        let stack = gtk::Stack::new();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("terminals");
        root.append(&stack);
        root.set_visible(false);
        Self {
            root,
            stack,
            sets: RefCell::default(),
            leaving: Cell::default(),
            typing: Cell::default(),
        }
    }

    fn of(&self, pane: &Pane) -> Option<Rc<Set>> {
        let root = pane.0.root.upcast_ref::<gtk::Widget>();
        self.sets.borrow().iter().find(|s| s.pane == *root).cloned()
    }

    pub fn has(&self, pane: &Pane) -> bool {
        self.of(pane).is_some()
    }

    /// Shows those of this tab, if it has any and they are not hidden.
    pub fn follow(&self, pane: &Pane) {
        let set = self.of(pane).filter(|s| s.shown.get());
        self.root.set_visible(set.is_some());
        if let Some(s) = set {
            self.stack.set_visible_child(&s.book);
        }
    }

    /// Ends all terminals of a tab.
    pub fn forget(&self, pane: &Pane) {
        if let Some(set) = self.of(pane) {
            self.sets.borrow_mut().retain(|s| !Rc::ptr_eq(s, &set));
            self.stack.remove(&set.book);
        }
    }
}

impl Set {
    fn view(&self) -> Option<View> {
        let i = self.book.current_page()? as usize;
        self.views.borrow().get(i).cloned()
    }

    fn focus(&self) {
        if let Some(v) = self.view() {
            v.grab_focus();
        }
    }
}

/// Shows or hides the terminals of this tab. The first time, one starts.
pub fn toggle(app: &Rc<App>) {
    let Some(pane) = app.current() else { return };
    match app.terminals.of(&pane) {
        None => add(app, &pane),
        Some(set) if set.shown.get() => {
            set.shown.set(false);
            app.terminals.follow(&pane);
            pane.focus_list();
        }
        Some(set) => {
            set.shown.set(true);
            app.terminals.follow(&pane);
            set.focus();
        }
    }
}

/// One more, also when those there are hidden.
pub fn another(app: &Rc<App>) {
    let Some(pane) = app.current() else { return };
    if let Some(set) = app.terminals.of(&pane) {
        set.shown.set(true);
    }
    add(app, &pane);
}

/// Moves the keyboard into the terminal, if one is to be seen here.
pub fn focus(app: &App) -> bool {
    let set = app.current().and_then(|p| app.terminals.of(&p));
    let set = set.filter(|s| s.shown.get());
    if let Some(s) = &set {
        s.focus();
    }
    set.is_some()
}

fn new_set(app: &Rc<App>, pane: &Pane) -> Rc<Set> {
    let book = gtk::Notebook::builder().scrollable(true).build();
    let ends = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let plus = look::button("fm-plus-symbolic", "Another terminal for this tab", "");
    let hide = look::button(
        "fm-x-symbolic",
        "Hide the terminal. What runs in it goes on",
        "win.terminal-panel",
    );
    let go = look::button(
        "fm-arrow-down-symbolic",
        "Take the terminal to this folder",
        "",
    );
    let follow = gtk::ToggleButton::builder()
        .icon_name("fm-arrow-up-symbolic")
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();
    look::name(&follow, "Files follow the terminal to its folder");
    ends.append(&go);
    ends.append(&follow);
    ends.append(&plus);
    ends.append(&hide);
    book.set_action_widget(&ends, gtk::PackType::End);
    let (a, p) = (Rc::downgrade(app), Rc::downgrade(&pane.0));
    plus.connect_clicked(move |_| {
        if let (Some(a), Some(p)) = (a.upgrade(), p.upgrade()) {
            add(&a, &Pane(p));
        }
    });
    let (a, p) = (Rc::downgrade(app), Rc::downgrade(&pane.0));
    go.connect_clicked(move |_| {
        if let (Some(a), Some(p)) = (a.upgrade(), p.upgrade()) {
            go_to(&a, &Pane(p));
        }
    });
    app.terminals.stack.add_child(&book);
    let set = Rc::new(Set {
        pane: pane.0.root.clone().upcast(),
        book,
        shown: Cell::new(true),
        follow: Cell::default(),
        last: RefCell::default(),
        views: RefCell::default(),
    });
    let (s, p) = (Rc::downgrade(&set), Rc::downgrade(&pane.0));
    let a = Rc::downgrade(app);
    follow.connect_toggled(move |b| {
        if let (Some(a), Some(s), Some(p)) = (a.upgrade(), s.upgrade(), p.upgrade()) {
            if b.is_active() && s.view().is_some_and(|v| v.is_far()) {
                a.say("The folder of a shell on a server can't be seen from here");
            }
            s.follow.set(b.is_active());
            s.last.take();
            files_follow(&s, &Pane(p));
        }
    });
    let (s, p) = (Rc::downgrade(&set), Rc::downgrade(&pane.0));
    set.book.connect_page_notify(move |_| {
        if let (Some(s), Some(p)) = (s.upgrade(), p.upgrade()) {
            files_follow(&s, &Pane(p));
        }
    });
    app.terminals.sets.borrow_mut().push(set.clone());
    set
}

/// Takes the shell of this tab to the folder that is shown. Nothing is typed into a program.
pub fn go(app: &Rc<App>) {
    if let Some(p) = app.current() {
        go_to(app, &p);
    }
}

fn go_to(app: &Rc<App>, pane: &Pane) {
    let Some(set) = app.terminals.of(pane) else {
        // A new one starts there.
        return add(app, pane);
    };
    set.shown.set(true);
    app.terminals.follow(pane);
    let Some(view) = set.view() else { return };
    if pane.is_remote() && !view.is_far() {
        return app.say("This terminal is on this computer, the folder is on a server");
    }
    let (app, folder) = (app.clone(), pane.path());
    glib::spawn_future_local(async move {
        if let Err(why) = view.go(folder).await {
            app.say(&format!("{why}, so nothing was typed"));
        }
        view.grab_focus();
    });
}

/// If the user wants that, shows the folder the shell has gone to.
fn files_follow(set: &Set, pane: &Pane) {
    if !set.follow.get() || !set.shown.get() {
        return;
    }
    let Some(folder) = set.view().and_then(|v| v.folder()) else {
        return;
    };
    // Only when the shell moves, or nobody could look at another folder meanwhile.
    if set.last.replace(Some(folder.clone())).as_ref() == Some(&folder) {
        return;
    }
    let (pane, shown) = (pane.clone(), pane.path());
    glib::spawn_future_local(async move {
        // The shell's folder has no links in it, that of the tab can have some.
        let (to, seen) = (folder.clone(), shown.clone());
        let same = gio::spawn_blocking(move || seen.canonicalize().is_ok_and(|s| s == to));
        if !same.await.unwrap_or(false) && pane.path() == shown {
            pane.navigate(folder);
        }
    });
}

/// The user's own shell.
fn shell() -> PathBuf {
    let own = std::env::var_os("SHELL").map(PathBuf::from);
    own.filter(|s| s.is_absolute())
        .unwrap_or_else(|| "/bin/bash".into())
}

/// Starts a shell in the folder of this tab.
fn add(app: &Rc<App>, pane: &Pane) {
    let (mut run, mut args, mut folder, mut far) = (shell(), vec![], pane.path(), None);
    if let Some((server, there)) = remote::split(&folder) {
        if server.is_web() {
            return app.say("A server with WebDAV has files, but no terminal");
        }
        let Some(join) = app.links.terminal(&server, &there) else {
            return app.say(&format!("Connect to {server} first"));
        };
        (run, args, folder) = ("ssh".into(), join, glib::home_dir());
        far = Some(server.to_string());
    }
    let name = far.clone().unwrap_or_else(|| {
        let name = run.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    });
    let is_far = far.is_some();
    app.terminals.leaving.set(false);
    let t = &app.terminals;
    let set = t.of(pane).unwrap_or_else(|| new_set(app, pane));
    let (to, mut said) = futures_channel::mpsc::unbounded();
    let weak = Rc::downgrade(app);
    let begin = {
        let weak = weak.clone();
        move |cols, rows, colours| {
            let start = Start {
                shell: run,
                args,
                far,
                folder,
                home: glib::home_dir(),
                cols,
                rows,
                colours,
            };
            let open = Shell::open(start, move |s| drop(to.unbounded_send(s)));
            if let (Err(e), Some(a)) = (&open, weak.upgrade()) {
                a.say(&format!("Couldn't start a terminal: {e}"));
            }
            open.ok()
        }
    };
    let on_type = {
        let weak = weak.clone();
        move || {
            if let Some(a) = weak.upgrade() {
                a.terminals.leaving.set(false);
            }
        }
    };
    // The view does not exist yet, but its keys and its menu need it.
    let this = Rc::new(glib::WeakRef::<View>::new());
    let on_key = {
        let (this, weak) = (this.clone(), weak.clone());
        move |key: gdk::Key, m: term::Mods| {
            let Some(v) = this.upgrade() else {
                return false;
            };
            match (key.to_lower(), m.ctrl && m.shift && !m.alt) {
                (gdk::Key::c, true) => copy(&v),
                (gdk::Key::v, true) => paste(&v, &v.clipboard()),
                (gdk::Key::f, true) => find::open(&v),
                (gdk::Key::j, true) => {
                    if let Some(a) = weak.upgrade() {
                        toggle(&a)
                    }
                }
                (gdk::Key::Insert, false) if m.shift && !m.ctrl && !m.alt => {
                    paste(&v, &v.display().primary_clipboard());
                }
                _ => return false,
            }
            true
        }
    };
    let on_menu = {
        let this = this.clone();
        move |x, y| {
            if let Some(v) = this.upgrade() {
                menu(&v, x, y);
            }
        }
    };
    let on_open = {
        let (this, weak, p) = (this.clone(), weak.clone(), Rc::downgrade(&pane.0));
        move |at| {
            if let (Some(v), Some(a), Some(p)) = (this.upgrade(), weak.upgrade(), p.upgrade()) {
                glib::spawn_future_local(follow::open(a, Pane(p), v, at));
            }
        }
    };
    let view = View::new(begin, on_type, on_key, on_menu, on_open);
    this.set(Some(&view));
    view.set_far(is_far);

    let page = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let bar = gtk::Scrollbar::new(gtk::Orientation::Vertical, Some(view.bar()));
    page.append(&view);
    page.append(&bar);
    let whole = gtk::Box::new(gtk::Orientation::Vertical, 0);
    whole.append(&page);
    whole.append(&find::bar(&view));
    let title = gtk::Label::builder()
        .label(&name)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .width_chars(10)
        .max_width_chars(28)
        .build();
    let label = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    label.add_css_class("tab-label");
    let x = look::button("fm-x-symbolic", "Close this terminal", "");
    x.set_valign(gtk::Align::Center);
    label.append(&look::icon(match is_far {
        true => "fm-server-symbolic",
        false => "fm-terminal-symbolic",
    }));
    label.append(&title);
    label.append(&x);
    let (a, v) = (weak.clone(), view.downgrade());
    x.connect_clicked(move |_| {
        let (Some(a), Some(v)) = (a.upgrade(), v.upgrade()) else {
            return;
        };
        glib::spawn_future_local(async move {
            if may_end(&a, vec![v.clone()], "close this terminal").await {
                remove(&a, &v);
            }
        });
    });

    let focus = gtk::EventControllerFocus::new();
    for on in [true, false] {
        let a = weak.clone();
        let act = move |_: &gtk::EventControllerFocus| {
            if let Some(a) = a.upgrade() {
                a.terminals.typing.set(on);
                a.apply_keys();
            }
        };
        match on {
            true => focus.connect_enter(act),
            false => focus.connect_leave(act),
        };
    }
    view.add_controller(focus);

    let (v, usual, begun) = (view.downgrade(), name, Instant::now());
    let (s, p) = (Rc::downgrade(&set), Rc::downgrade(&pane.0));
    glib::spawn_future_local(async move {
        let mut ended = false;
        while let Some(what) = said.next().await {
            let (Some(a), Some(v)) = (weak.upgrade(), v.upgrade()) else {
                return;
            };
            match what {
                Said::Screen(screen) => {
                    let now = match screen.title.as_str() {
                        "" => &usual,
                        _ => &screen.title,
                    };
                    if !ended && title.text() != *now {
                        title.set_text(now);
                        title.set_tooltip_text(Some(now));
                    }
                    v.show_screen(screen);
                    if let (Some(s), Some(p)) = (s.upgrade(), p.upgrade()) {
                        files_follow(&s, &Pane(p));
                    }
                }
                Said::Lost => {
                    title.set_text(&format!("{usual} (ended)"));
                    title.set_tooltip_text(None);
                    a.say(&format!(
                        "The terminal on {usual} has ended. What it shows can still be read"
                    ));
                    ended = true;
                }
                Said::Ended(why) => {
                    if let Some(why) = why {
                        a.say(&format!("Couldn't start a terminal: {why}"));
                    } else if begun.elapsed() < Duration::from_secs(1) {
                        a.say(&format!("{usual} ended at once"));
                    }
                    return remove(&a, &v);
                }
            }
        }
    });

    set.views.borrow_mut().push(view.clone());
    let i = set.book.append_page(&whole, Some(&label));
    set.shown.set(true);
    t.follow(pane);
    set.book.set_current_page(Some(i));
    view.grab_focus();
}

/// Takes one terminal away, and the panel with the last of a tab.
fn remove(app: &Rc<App>, view: &View) {
    let sets = app.terminals.sets.borrow().clone();
    for set in sets {
        let at = set.views.borrow().iter().position(|v| v == view);
        let Some(i) = at else { continue };
        let had_focus = app.terminals.typing.get();
        set.views.borrow_mut().remove(i);
        set.book.remove_page(Some(i as u32));
        let left = !set.views.borrow().is_empty();
        if !left {
            app.terminals.stack.remove(&set.book);
            let mut all = app.terminals.sets.borrow_mut();
            all.retain(|s| !Rc::ptr_eq(s, &set));
        }
        let Some(pane) = app.current() else { return };
        app.terminals.follow(&pane);
        if had_focus && !(left && focus(app)) {
            pane.focus_list();
        }
        return;
    }
}

/// Asks if a program still runs in one of these. `what` is what the user is about to do.
async fn may_end(app: &Rc<App>, views: Vec<View>, what: &str) -> bool {
    let mut names = vec![];
    for v in views {
        names.extend(v.busy().await);
    }
    let title = match names.as_slice() {
        [] => return true,
        [one] => format!("“{one}” is still running in the terminal"),
        all => format!("{} programs are still running in terminals", all.len()),
    };
    let which = match names.len() {
        1 => String::new(),
        _ => format!("{}.\n", names.join(", ")),
    };
    let more = format!("{which}What runs there ends if you {what}.");
    let d = edits::question(app, &title, &more, &["Keep open", "End it and close"]);
    edits::chosen(d).await == 1
}

/// Before tabs close.
pub async fn may_close_tabs(app: &Rc<App>, panes: &[Pane]) -> bool {
    let sets = panes.iter().filter_map(|p| app.terminals.of(p));
    let views = sets.flat_map(|s| s.views.borrow().clone()).collect();
    let what = match panes.len() {
        1 => "close this tab",
        _ => "close these tabs",
    };
    may_end(app, views, what).await
}

/// Before the window closes.
pub fn may_close(app: &Rc<App>) -> glib::Propagation {
    let t = &app.terminals;
    if t.leaving.get() || t.sets.borrow().is_empty() {
        return glib::Propagation::Proceed;
    }
    let all = t.sets.borrow().clone();
    let views = all.iter().flat_map(|s| s.views.borrow().clone()).collect();
    let app = app.clone();
    glib::spawn_future_local(async move {
        if may_end(&app, views, "close the window").await {
            // Until something is typed into a terminal again.
            app.terminals.leaving.set(true);
            app.win.close();
        }
    });
    glib::Propagation::Stop
}

fn copy(view: &View) {
    let v = view.clone();
    glib::spawn_future_local(async move {
        let text = v.marked().await;
        if !text.is_empty() {
            v.clipboard().set_text(&text);
        }
    });
}

/// A line end works like the Enter key, so text with one is shown before it goes in.
fn paste(view: &View, from: &gdk::Clipboard) {
    let (v, from) = (view.clone(), from.clone());
    glib::spawn_future_local(async move {
        let Ok(Some(text)) = from.read_text_future().await else {
            return;
        };
        if text.contains(['\n', '\r']) {
            let n = text.lines().count();
            let mut some: Vec<String> = text
                .lines()
                .take(6)
                .map(|l| l.chars().filter(|c| !c.is_control()).take(80).collect())
                .collect();
            if n > some.len() {
                some.push("…".into());
            }
            let title = match n {
                1 => "Paste a whole line into the terminal?".into(),
                n => format!("Paste {n} lines into the terminal?"),
            };
            let win = v.root().and_downcast::<gtk::Window>();
            let d = gtk::MessageDialog::builder()
                .modal(true)
                .message_type(gtk::MessageType::Question)
                .text(title)
                .secondary_text(format!(
                    "A shell can run each line at once, without waiting for Enter.\n\n{}",
                    some.join("\n")
                ))
                .build();
            d.set_transient_for(win.as_ref());
            d.add_button("Cancel", gtk::ResponseType::Other(0));
            d.add_button("Paste", gtk::ResponseType::Other(1));
            d.set_default_response(gtk::ResponseType::Other(0));
            if edits::chosen(d).await != 1 {
                return;
            }
        }
        v.paste(text.into());
        v.grab_focus();
    });
}

fn menu(view: &View, x: f64, y: f64) {
    let Some(page) = view.parent() else { return };
    let items = gio::Menu::new();
    items.append(Some("Copy"), Some("term.copy"));
    items.append(Some("Paste"), Some("term.paste"));
    items.append(Some("Find…"), Some("term.find"));
    let acts = gio::SimpleActionGroup::new();
    for (name, act) in [
        ("copy", copy as fn(&View)),
        ("paste", |v| paste(v, &v.clipboard())),
        ("find", find::open),
    ] {
        let (one, v) = (gio::SimpleAction::new(name, None), view.downgrade());
        one.connect_activate(move |_, _| {
            if let Some(v) = v.upgrade() {
                act(&v)
            }
        });
        acts.add_action(&one);
    }
    page.insert_action_group("term", Some(&acts));
    let m = gtk::PopoverMenu::from_model(Some(&items));
    m.set_parent(&page);
    m.set_has_arrow(false);
    m.set_halign(gtk::Align::Start);
    m.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    let v = view.downgrade();
    m.connect_closed(move |m| {
        if let Some(v) = v.upgrade() {
            v.grab_focus();
        }
        // The action of the chosen line runs after this.
        let m = m.clone();
        glib::idle_add_local_once(move || m.unparent());
    });
    m.popup();
}
