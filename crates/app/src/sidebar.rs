//! The list of places at the left: usual folders, bookmarks, and drives with free space and eject.
use crate::{data_dir, App};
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
}

pub struct Sidebar {
    pub list: gtk::ListBox,
    targets: RefCell<Vec<Target>>,
    bookmarks: RefCell<Vec<PathBuf>>,
}

/// "12.3 GB free of 500 GB". Asked without blocking: a dead network drive may never answer.
pub async fn free_space(path: &Path) -> Option<(u64, u64)> {
    let info = gio::File::for_path(path)
        .query_filesystem_info_future("filesystem::size,filesystem::free", glib::Priority::LOW)
        .await
        .ok()?;
    let size = info.attribute_uint64("filesystem::size");
    (size > 0).then(|| (info.attribute_uint64("filesystem::free"), size))
}

impl Sidebar {
    pub fn new() -> Self {
        let list = gtk::ListBox::new();
        list.add_css_class("sidebar");
        list.set_tooltip_text(Some("Places"));
        let bookmarks = std::fs::read(data_dir().join("bookmarks"))
            .unwrap_or_default()
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| PathBuf::from(std::ffi::OsString::from_vec(s.to_vec())))
            .collect();
        Sidebar {
            list,
            targets: RefCell::default(),
            bookmarks: RefCell::new(bookmarks),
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
        row.append(&gtk::Image::from_icon_name(icon));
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
        self.targets.borrow_mut().push(t);
        (row, small)
    }

    fn drive(&self, icon: &str, name: &str, path: PathBuf) -> gtk::Box {
        let (row, small) = self.row(icon, name, Target::Path(path.clone()));
        glib::spawn_future_local(async move {
            if let Some((free, _)) = free_space(&path).await {
                small.set_text(&format!("{} free", glib::format_size(free)));
                small.set_visible(true);
            }
        });
        row
    }

    pub fn fill(&self, app: &Rc<App>) {
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        self.targets.borrow_mut().clear();
        self.heading("Places");
        self.row("user-home-symbolic", "Home", Target::Path(glib::home_dir()));
        for (name, icon, dir) in [
            (
                "Documents",
                "folder-documents-symbolic",
                glib::UserDirectory::Documents,
            ),
            (
                "Downloads",
                "folder-download-symbolic",
                glib::UserDirectory::Downloads,
            ),
            (
                "Pictures",
                "folder-pictures-symbolic",
                glib::UserDirectory::Pictures,
            ),
            ("Music", "folder-music-symbolic", glib::UserDirectory::Music),
            (
                "Videos",
                "folder-videos-symbolic",
                glib::UserDirectory::Videos,
            ),
        ] {
            // An unset folder is reported as the home folder itself.
            if let Some(p) = glib::user_special_dir(dir).filter(|p| *p != glib::home_dir()) {
                self.row(icon, name, Target::Path(p));
            }
        }
        let bookmarks = self.bookmarks.borrow().clone();
        if !bookmarks.is_empty() {
            self.heading("Bookmarks");
        }
        for b in bookmarks {
            let name = b
                .file_name()
                .map_or("/".into(), |n| n.to_string_lossy().into_owned());
            self.row("folder-symbolic", &name, Target::Path(b));
        }
        self.heading("Drives");
        self.drive("drive-harddisk-symbolic", "System", "/".into());
        let mon = gio::VolumeMonitor::get();
        for m in mon.mounts().iter().filter(|m| !m.is_shadowed()) {
            let Some(p) = m.root().path() else { continue };
            let row = self.drive("drive-removable-media-symbolic", &m.name(), p);
            if m.can_eject() || m.can_unmount() {
                let b = gtk::Button::from_icon_name("media-eject-symbolic");
                b.add_css_class("flat");
                b.set_valign(gtk::Align::Center);
                b.set_tooltip_text(Some(&format!("Eject {}", m.name())));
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
                let (_, small) = self.row(
                    "drive-harddisk-symbolic",
                    &name,
                    Target::Volume(name.clone(), v),
                );
                small.set_text("Not mounted");
                small.set_visible(true);
            }
        }
    }

    /// Marks the row of the folder being shown, if it has one.
    pub fn select(&self, path: &Path) {
        let t = self.targets.borrow();
        let i = t
            .iter()
            .position(|t| matches!(t, Target::Path(p) if p == path));
        let row = i.and_then(|i| self.list.row_at_index(i as i32));
        self.list.select_row(row.as_ref());
    }

    pub fn activated(&self, row: &gtk::ListBoxRow, app: &Rc<App>) {
        // Cloned out: opening may refill the list.
        let to = match self.targets.borrow().get(row.index() as usize) {
            Some(Target::Path(p)) => Ok(p.clone()),
            Some(Target::Volume(n, v)) => Err((n.clone(), v.clone())),
            _ => return,
        };
        match to {
            Ok(p) => app.with_pane(|pane| pane.navigate(p)),
            Err((name, v)) => app.mount(&name, &v),
        }
    }
}
