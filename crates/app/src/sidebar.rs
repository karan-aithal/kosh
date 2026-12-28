//! The list of places at the left: usual folders, bookmarks, and drives with free space and eject.
use crate::{data_dir, look, saved, servers, share, spaces, App};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    rc::Rc,
};

pub enum Target {
    Heading,
    Path(PathBuf),
    Volume(String, gio::Volume),
    Search(Box<saved::Saved>),
    Server(remote::Address),
    AddServer,
    Workspace(usize),
    Trash,
}

pub struct Sidebar {
    pub list: gtk::ListBox,
    /// Kept, because GIO ends the monitor, and with it the news of drives, when nobody holds it.
    pub drives: gio::VolumeMonitor,
    targets: RefCell<Vec<Target>>,
    bookmarks: RefCell<Vec<PathBuf>>,
    /// As last read by `servers::load`.
    pub servers: RefCell<Vec<servers::Server>>,
}

/// Free bytes on the drive of a folder. Asked without blocking: a dead network drive may never answer.
pub async fn free_space(path: &Path) -> Option<u64> {
    let info = gio::File::for_path(path)
        .query_filesystem_info_future("filesystem::size,filesystem::free", glib::Priority::LOW)
        .await
        .ok()?;
    let size = info.attribute_uint64("filesystem::size");
    (size > 0).then(|| info.attribute_uint64("filesystem::free"))
}

/// Names the list row around `inside`.
fn speak(inside: &gtk::Box, text: &str) {
    if let Some(row) = inside.parent() {
        look::spoken(&row, text);
    }
}

impl Sidebar {
    pub fn new() -> Self {
        let list = gtk::ListBox::new();
        list.add_css_class("sidebar");
        look::spoken(&list, "Places");
        let bookmarks = std::fs::read(data_dir().join("bookmarks"))
            .unwrap_or_default()
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| PathBuf::from(std::ffi::OsString::from_vec(s.to_vec())))
            .collect();
        Sidebar {
            list,
            drives: gio::VolumeMonitor::get(),
            targets: RefCell::default(),
            bookmarks: RefCell::new(bookmarks),
            servers: RefCell::default(),
        }
    }

    pub fn is_bookmark(&self, p: &Path) -> bool {
        self.bookmarks.borrow().iter().any(|b| b == p)
    }

    /// Adds or removes a bookmark. Returns whether it is one now.
    pub fn toggle_bookmark(&self, p: &Path) -> std::io::Result<bool> {
        let mut all = self.bookmarks.borrow_mut();
        let before = all.len();
        all.retain(|b| b != p);
        let added = all.len() == before;
        if added {
            all.push(p.to_owned());
        }
        let mut out = Vec::new();
        for b in all.iter() {
            out.extend_from_slice(b.as_os_str().as_bytes());
            out.push(0);
        }
        std::fs::write(data_dir().join("bookmarks.new"), out)?;
        std::fs::rename(
            data_dir().join("bookmarks.new"),
            data_dir().join("bookmarks"),
        )?;
        Ok(added)
    }

    fn heading(&self, text: &str) {
        let l = gtk::Label::builder().label(text).xalign(0.0).build();
        l.add_css_class("section");
        let row = gtk::ListBoxRow::builder()
            .child(&l)
            .selectable(false)
            .activatable(false)
            .focusable(false)
            .build();
        self.list.append(&row);
        self.targets.borrow_mut().push(Target::Heading);
    }

    /// Adds a row. The returned label is for a second, smaller line; it starts hidden.
    fn row(&self, icon: &str, name: &str, t: Target) -> (gtk::Box, gtk::Label) {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.append(&look::icon(icon));
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        words.set_hexpand(true);
        words.set_valign(gtk::Align::Center);
        let line = || {
            gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build()
        };
        let (main, small) = (line(), line());
        main.set_text(name);
        small.add_css_class("small");
        small.set_visible(false);
        words.append(&main);
        words.append(&small);
        row.append(&words);
        self.list.append(&row);
        speak(&row, name);
        self.targets.borrow_mut().push(t);
        (row, small)
    }

    fn drive(&self, icon: &str, name: &str, path: PathBuf) -> gtk::Box {
        let (row, small) = self.row(icon, name, Target::Path(path.clone()));
        let (line, name) = (row.clone(), name.to_owned());
        glib::spawn_future_local(async move {
            if let Some(free) = free_space(&path).await {
                let free = format!("{} free", glib::format_size(free));
                speak(&line, &format!("{name}, {free}"));
                small.set_text(&free);
                small.set_visible(true);
            }
        });
        row
    }

    fn search(&self, app: &Rc<App>, s: saved::Saved) {
        let title = s.title.clone();
        let place = match s.dir.file_name() {
            Some(_) => format!("in {}", remote::name(&s.dir)),
            None => "in File System".into(),
        };
        let tip = format!("Searches again in {}", remote::shown(&s.dir));
        let (row, small) = self.row("fm-search-symbolic", &title, Target::Search(Box::new(s)));
        speak(&row, &format!("Search again: {title}, {place}"));
        row.set_tooltip_text(Some(&tip));
        small.set_text(&place);
        small.set_visible(true);
        let b = look::button("fm-x-symbolic", &format!("Remove {title}"), "");
        b.set_valign(gtk::Align::Center);
        let app = Rc::downgrade(app);
        b.connect_clicked(move |_| {
            if let Some(a) = app.upgrade() {
                saved::ask_remove(&a, &title);
            }
        });
        row.append(&b);
    }

    fn workspace(&self, app: &Rc<App>, i: usize, name: &str, more: &str, shown: bool) {
        let (row, small) = self.row("fm-app-window-symbolic", name, Target::Workspace(i));
        speak(&row, &format!("Workspace {name}, {more}"));
        if shown {
            row.add_css_class("shown");
        }
        small.set_text(more);
        small.set_visible(true);
        let b = look::button("fm-ellipsis-symbolic", &format!("Change {name}"), "");
        b.set_valign(gtk::Align::Center);
        let app = Rc::downgrade(app);
        b.connect_clicked(move |_| {
            if let Some(a) = app.upgrade() {
                spaces::edit(&a, Some(i));
            }
        });
        row.append(&b);
    }

    fn server(&self, app: &Rc<App>, s: &servers::Server) {
        let (name, to) = (s.address.to_string(), s.address.clone());
        let (row, small) = self.row(
            "fm-globe-symbolic",
            &s.address.short(),
            Target::Server(to.clone()),
        );
        let state = app.links.word(&to);
        speak(&row, &format!("Server {name} {state}"));
        small.set_text(state);
        small.set_visible(!state.is_empty());
        row.set_tooltip_text(Some(&name));
        let b = look::button("fm-ellipsis-symbolic", &format!("About {name}"), "");
        b.set_valign(gtk::Align::Center);
        let (a, about) = (Rc::downgrade(app), to.clone());
        b.connect_clicked(move |_| {
            if let Some(a) = a.upgrade() {
                servers::open(&a, &about);
            }
        });
        row.append(&b);
        if s.added {
            let b = look::button("fm-x-symbolic", &format!("Remove {name}"), "");
            b.set_valign(gtk::Align::Center);
            let app = Rc::downgrade(app);
            b.connect_clicked(move |_| {
                if let Some(a) = app.upgrade() {
                    servers::ask_remove(&a, &to);
                }
            });
            row.append(&b);
        }
    }

    pub fn fill(&self, app: &Rc<App>) {
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        self.targets.borrow_mut().clear();
        let all = app.spaces.rows();
        if all.len() > 1 {
            self.heading("Workspaces");
            for (i, name, more, shown) in all {
                self.workspace(app, i, &name, &more, shown);
            }
        }
        self.heading("Bookmarks");
        self.row("fm-house-symbolic", "Home", Target::Path(glib::home_dir()));
        for (name, icon, dir) in [
            (
                "Documents",
                "fm-file-text-symbolic",
                glib::UserDirectory::Documents,
            ),
            (
                "Downloads",
                "fm-folder-symbolic",
                glib::UserDirectory::Downloads,
            ),
            (
                "Pictures",
                "fm-image-symbolic",
                glib::UserDirectory::Pictures,
            ),
            ("Music", "fm-music-symbolic", glib::UserDirectory::Music),
            ("Videos", "fm-film-symbolic", glib::UserDirectory::Videos),
        ] {
            // An unset folder is reported as the home folder itself.
            if let Some(p) = glib::user_special_dir(dir).filter(|p| *p != glib::home_dir()) {
                self.row(icon, name, Target::Path(p));
            }
        }
        let bookmarks = self.bookmarks.borrow().clone();
        for b in bookmarks {
            let name = remote::name(&b);
            self.row("fm-folder-symbolic", &name, Target::Path(b));
        }
        match saved::all(&saved::file()) {
            Ok(all) if all.is_empty() => {}
            Ok(all) => {
                self.heading("Saved searches");
                for s in all {
                    self.search(app, s);
                }
            }
            Err(e) => app.say(&format!("The saved searches can't be read: {e}")),
        }
        self.heading("Locations");
        self.drive("fm-server-symbolic", "File System", "/".into());
        for s in self.servers.borrow().iter() {
            self.server(app, s);
        }
        self.row("fm-plus-symbolic", "Add a server…", Target::AddServer);
        let mon = &self.drives;
        for m in mon.mounts().iter().filter(|m| !m.is_shadowed()) {
            let Some(p) = m.root().path() else { continue };
            let row = self.drive("fm-usb-symbolic", &m.name(), p);
            if m.can_eject() || m.can_unmount() {
                let b = look::button("media-eject-symbolic", &format!("Eject {}", m.name()), "");
                b.set_valign(gtk::Align::Center);
                let (m, app) = (m.clone(), Rc::downgrade(app));
                b.connect_clicked(move |_| {
                    if let Some(a) = app.upgrade() {
                        a.eject(&m);
                    }
                });
                row.append(&b);
            }
        }
        for v in mon.volumes() {
            if v.get_mount().is_none() && v.can_mount() {
                let name = v.name().to_string();
                let (row, small) = self.row(
                    "fm-hard-drive-symbolic",
                    &name,
                    Target::Volume(name.clone(), v),
                );
                speak(&row, &format!("{name}, not mounted"));
                small.set_text("Not mounted");
                small.set_visible(true);
            }
        }
        self.row("fm-trash-2-symbolic", "Trash", Target::Trash);
    }

    /// The folder shown at a height of the list, for files dropped there.
    pub fn folder_at(&self, y: f64) -> Option<PathBuf> {
        let row = self.list.row_at_y(y as i32)?;
        match self.targets.borrow().get(row.index() as usize) {
            Some(Target::Path(p)) => Some(p.clone()),
            _ => None,
        }
    }

    /// Marks the row of the folder being shown, if it has one.
    pub fn select(&self, path: &Path) {
        let t = self.targets.borrow();
        let i = t
            .iter()
            .position(|t| matches!(t, Target::Path(p) if p == path));
        let server = remote::split(path).map(|p| p.0);
        let i = i.or_else(|| {
            let is = |t: &Target| matches!((t, &server), (Target::Server(a), Some(b)) if a == b);
            t.iter().position(is)
        });
        let row = i.and_then(|i| self.list.row_at_index(i as i32));
        self.list.select_row(row.as_ref());
    }

    pub fn activated(&self, row: &gtk::ListBoxRow, app: &Rc<App>) {
        // On its own, because connecting fills the list again.
        let server = match self.targets.borrow().get(row.index() as usize) {
            Some(Target::Server(a)) => Some(a.clone()),
            _ => None,
        };
        if let Some(a) = server {
            servers::enter(app, &a);
            return app.sync(); // the mark goes back to the folder being shown
        }
        // Cloned out: opening may refill the list.
        let to = match self.targets.borrow().get(row.index() as usize) {
            Some(Target::Path(p)) => Ok(p.clone()),
            Some(Target::Volume(n, v)) => Err((n.clone(), v.clone())),
            Some(Target::Search(s)) => {
                let s = s.clone();
                return app.with_pane(|pane| pane.search_again(s.dir, s.query));
            }
            Some(Target::AddServer) => {
                servers::ask_add(app);
                return app.sync(); // as above
            }
            Some(Target::Workspace(i)) => {
                let i = *i;
                glib::idle_add_local_once({
                    let app = app.clone();
                    move || {
                        app.sync(); // as above
                        spaces::go(&app, i);
                    }
                });
                return;
            }
            Some(Target::Trash) => {
                crate::trash::open(app);
                return app.sync(); // the mark goes back to the folder being shown
            }
            _ => return,
        };
        match to {
            Ok(p) => app.with_pane(|pane| pane.navigate(p)),
            Err((name, v)) => app.mount(&name, &v),
        }
    }
}

/// Files collected from several folders, to be dragged out together. It holds only their
/// paths: nothing is touched until they are dropped somewhere.
pub fn shelf() -> gtk::Box {
    let held: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("shelf");
    let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
    words.set_hexpand(true);
    let line = || {
        gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build()
    };
    let (title, small) = (line(), line());
    small.add_css_class("small");
    words.append(&title);
    words.append(&small);
    let clear = look::button(
        "fm-x-symbolic",
        "Empty the stack; the files stay where they are",
        "",
    );
    clear.set_valign(gtk::Align::Center);
    row.append(&look::icon("fm-layers-symbolic"));
    row.append(&words);
    row.append(&clear);

    let h = held.clone();
    let c = clear.clone();
    let show = Rc::new(move || {
        let all = h.borrow();
        let name = |p: &PathBuf| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        if all.is_empty() {
            title.set_text("Drop files here");
            small.set_text("Collect now, drag out later");
        } else {
            title.set_text(&format!("{} collected", all.len()));
            small.set_text(
                &all.iter()
                    .rev()
                    .take(5)
                    .map(name)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        c.set_visible(!all.is_empty());
    });
    show();
    let (h, sh) = (held.clone(), show.clone());
    clear.connect_clicked(move |_| {
        h.borrow_mut().clear();
        sh();
    });

    let drop = gtk::DropTarget::new(
        gtk::gdk::FileList::static_type(),
        gtk::gdk::DragAction::COPY,
    );
    let (h, sh) = (held.clone(), show.clone());
    drop.connect_drop(move |_, v, _, _| {
        for f in share::files_of(v) {
            let mut all = h.borrow_mut();
            if !all.contains(&f) {
                all.push(f);
            }
        }
        sh();
        true
    });
    row.add_controller(drop);
    let h = held.clone();
    let done = move |a: gtk::gdk::DragAction| {
        // After a move they are no longer where the stack thinks.
        if a == gtk::gdk::DragAction::MOVE {
            held.borrow_mut().clear();
            show();
        }
    };
    share::drag_from(&row, move |_, _| h.borrow().clone(), done);

    let l = gtk::Label::builder()
        .label("Drop Stack")
        .xalign(0.0)
        .build();
    l.add_css_class("section");
    let all = gtk::Box::new(gtk::Orientation::Vertical, 0);
    all.append(&l);
    all.append(&row);
    all
}
