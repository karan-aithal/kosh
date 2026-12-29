//! `settings.toml` and the window that edits it.
//! A wrong value falls back alone, unknown keys and comments are kept, and a file that is not
//! TOML at all is set aside, never overwritten.
use crate::{look, pane::View, App};
use classify::local;
use gtk::{gio, glib, prelude::*};
use std::{
    fs,
    io::{self, Write},
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    rc::Rc,
};
use toml_edit::{DocumentMut, Item, Table, Value};

/// Key, label, and each value with its label. The first value is the default.
type Pick = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);
/// Position in `PICKS`. Shown as pictures.
const ICON: usize = 3;
const KEPT: usize = 4;
const PICKS: [Pick; 5] = [
    (
        "theme",
        "Colours",
        &[
            ("system", "Same as the desktop"),
            ("light", "Light"),
            ("dark", "Dark"),
        ],
    ),
    (
        "row_height",
        "Row height",
        &[
            ("normal", "Normal"),
            ("compact", "Compact"),
            ("comfortable", "Comfortable"),
        ],
    ),
    (
        "default",
        "Show folders as",
        &[("list", "List"), ("grid", "Grid"), ("columns", "Columns")],
    ),
    (
        "icon",
        "Icon of this program",
        &[
            ("box", "Box"),
            ("folder", "Folder"),
            ("cube", "Cube"),
            ("maze", "Maze"),
        ],
    ),
    (
        "keep_document_text",
        "Keep text of PDF and Office files",
        &[
            ("200 MB", "Up to 200 MB"),
            ("1 GB", "Up to 1 GB"),
            ("no", "No"),
        ],
    ),
];
/// Whether the program was built with the pictures of its own icons.
const PICTURES: bool = option_env!("APP_PICTURES").is_some();
/// In the order of the values of "icon".
const ICONS: [&str; 4] = [
    "filemanager-dev",
    "filemanager-dev-folder",
    "filemanager-dev-cube",
    "filemanager-dev-maze",
];
/// Key, label, default.
/// Position in `FLAGS`.
const PREVIEW: usize = 4;
const REVIEW_PREVIEW: usize = 5;
const FLAGS: [(&str, &str, bool); 6] = [
    ("folders_first", "Folders before files", true),
    ("show_hidden", "Show hidden files", false),
    ("confirm_trash", "Ask before moving to the trash", false),
    (
        "results_as_tree",
        "Show what a search finds as a tree",
        false,
    ),
    ("preview", "Show a preview beside the files", false),
    (
        "review_preview",
        "Show a preview beside suggestions for sorting",
        false,
    ),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    picks: [usize; PICKS.len()],
    flags: [bool; FLAGS.len()],
    /// Section "ai": whether LM Studio or llama.cpp is asked, which of its models, and where it
    /// listens. An address other than the usual two is only set in the file.
    local: bool,
    model: String,
    at: SocketAddr,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            picks: [0; PICKS.len()],
            flags: FLAGS.map(|f| f.2),
            local: false,
            model: String::new(),
            at: local::PROGRAMS[0].1,
        }
    }
}

impl Prefs {
    pub fn theme(&self) -> usize {
        self.picks[0]
    }
    /// The style class of the chosen row height.
    pub fn row_class(&self) -> &'static str {
        ["rows-normal", "rows-compact", "rows-comfortable"][self.picks[1]]
    }
    /// How folders without a view of their own are shown.
    pub fn view(&self) -> View {
        [View::List, View::Grid, View::Columns][self.picks[2]]
    }
    /// Whether the window that tidies up shows what is in the selected file.
    pub fn review_preview(&self) -> bool {
        self.flags[REVIEW_PREVIEW]
    }
    /// The name of the program's icon.
    pub fn icon(&self) -> &'static str {
        if PICTURES {
            ICONS[self.picks[ICON]]
        } else {
            crate::ID
        }
    }
    /// In bytes. 0 is nothing.
    fn kept_text(&self) -> u64 {
        [200 << 20, 1 << 30, 0][self.picks[KEPT]]
    }
    pub fn folders_first(&self) -> bool {
        self.flags[0]
    }
    pub fn show_hidden(&self) -> bool {
        self.flags[1]
    }
    pub fn confirm_trash(&self) -> bool {
        self.flags[2]
    }

    pub fn results_as_tree(&self) -> bool {
        self.flags[3]
    }
    /// Where the local model program is, and its model. Nothing if it is not to be asked.
    pub fn local(&self) -> Option<(SocketAddr, String)> {
        self.local.then(|| (self.at, self.model.clone()))
    }
    /// Also when it is off.
    pub fn at(&self) -> SocketAddr {
        self.at
    }
    /// Also when it is off.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// The settings, and what was wrong with single lines. `Err` if the file makes no sense.
    fn parse(text: &str) -> Result<(Prefs, Vec<String>), String> {
        let doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
            let line = e
                .span()
                .and_then(|s| text.get(..s.start))
                .map_or(1, |t| t.matches('\n').count() + 1);
            format!("line {line} is not valid")
        })?;
        let mut p = Prefs::default();
        let mut wrong = Vec::new();
        for (key, item) in doc.iter() {
            match key {
                "version" => {}
                "view" | "ai" if item.is_table_like() => {}
                "view" | "ai" => return Err(format!("\"{key}\" must be a section")),
                _ => wrong.push(format!("\"{key}\" is not known")),
            }
        }
        let view = doc.get("view").and_then(Item::as_table_like);
        for (key, item) in view.iter().flat_map(|v| v.iter()) {
            let known = if let Some(i) = PICKS.iter().position(|x| x.0 == key) {
                let at = item
                    .as_str()
                    .and_then(|s| PICKS[i].2.iter().position(|v| v.0 == s));
                at.map(|v| p.picks[i] = v)
            } else if let Some(i) = FLAGS.iter().position(|x| x.0 == key) {
                item.as_bool().map(|v| p.flags[i] = v)
            } else {
                wrong.push(format!("\"view.{key}\" is not known"));
                continue;
            };
            if known.is_none() {
                wrong.push(format!("\"view.{key}\" has a value that is not allowed"));
            }
        }
        let ai = doc.get("ai").and_then(Item::as_table_like);
        for (key, item) in ai.iter().flat_map(|v| v.iter()) {
            let known = match key {
                "local" => item.as_bool().map(|v| p.local = v),
                "local_model" => item.as_str().map(|v| p.model = v.into()),
                "local_url" => item.as_str().and_then(local::address).map(|v| p.at = v),
                // From versions that asked Ollama. A yes to that is no yes to another program.
                "ollama" | "ollama_model" | "ollama_url" => continue,
                _ => {
                    wrong.push(format!("\"ai.{key}\" is not known"));
                    continue;
                }
            };
            if known.is_none() {
                wrong.push(format!("\"ai.{key}\" has a value that is not allowed"));
            }
        }
        Ok((p, wrong))
    }

    /// `text` with these settings in it. Everything that need not change stays as it was.
    fn put_into(&self, text: &str) -> Result<String, String> {
        let (old, _) = Prefs::parse(text)?;
        let mut doc: DocumentMut = text.parse().map_err(|_| "not valid")?;
        if doc.is_empty() {
            doc["version"] = toml_edit::value(1);
        }
        let mut set = |section: &str, key: &str, new: Value| {
            let part = doc.entry(section).or_insert(Item::Table(Table::new()));
            // `parse` has seen that it is one.
            let Some(part) = part.as_table_like_mut() else {
                return;
            };
            match part.get_mut(key).and_then(Item::as_value_mut) {
                Some(v) => {
                    let around = v.decor().clone(); // the comment behind it
                    *v = new;
                    *v.decor_mut() = around;
                }
                None => {
                    part.insert(key, toml_edit::value(new));
                }
            }
        };
        for (i, p) in PICKS.iter().enumerate() {
            if self.picks[i] != old.picks[i] {
                set("view", p.0, p.2[self.picks[i]].0.into());
            }
        }
        for (i, f) in FLAGS.iter().enumerate() {
            if self.flags[i] != old.flags[i] {
                set("view", f.0, self.flags[i].into());
            }
        }
        if self.local != old.local {
            set("ai", "local", self.local.into());
        }
        if self.at != old.at {
            set("ai", "local_url", format!("http://{}", self.at).into());
        }
        if self.model != old.model {
            set("ai", "local_model", self.model.as_str().into());
        }
        Ok(doc.to_string())
    }
}

pub fn file() -> PathBuf {
    crate::home::config().join("settings.toml")
}

fn read(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        r => r,
    }
}

/// The settings, and a message if something is wrong with the file.
/// `Err` holds the message when nothing in it can be used.
pub fn load(path: &Path) -> Result<(Prefs, String), String> {
    let bad = |why: String| format!("The settings file can't be used: {why}. It was left as it is");
    let text = read(path).map_err(|e| bad(e.to_string()))?;
    let (p, wrong) = Prefs::parse(&text).map_err(bad)?;
    let note = match wrong.as_slice() {
        [] => String::new(),
        [one] => format!("In the settings file, {one}"),
        [one, more @ ..] => format!("In the settings file, {one}, and {} more", more.len()),
    };
    Ok((p, note))
}

/// Writes through a temporary file. Returns where a file that could not be used was put.
fn save(p: &Prefs, path: &Path) -> io::Result<Option<PathBuf>> {
    // A link to a file kept elsewhere stays a link.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if let Some(dir) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let mut aside = None;
    let text = match read(&path).map(|t| p.put_into(&t)) {
        Ok(Ok(t)) => t,
        // Only when the content is the problem. Another error, such as a failing drive, is
        // no reason to replace the file.
        Err(e) if e.kind() != io::ErrorKind::InvalidData => return Err(e),
        _ => {
            aside = Some(set_aside(&path)?);
            p.put_into("").map_err(io::Error::other)?
        }
    };
    let tmp = path.with_extension("toml.new");
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, &path)?;
    Ok(aside)
}

/// Copies the file to a free name beside it, so the broken one survives being replaced.
fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let bytes = fs::read(path)?;
    for i in 1.. {
        let to = path.with_extension(format!("broken-{i}.toml"));
        let new = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&to);
        match new {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            r => {
                let mut f = r?;
                f.write_all(&bytes)?;
                f.sync_all()?;
                return Ok(to);
            }
        }
    }
    Err(io::Error::other("no free name"))
}

/// Gives the entry in the applications menu the same icon, if `install-launcher.sh` made one.
/// The desktop takes the icon of a running program from there too, not from its window.
fn icon_in_menu(icon: &str) -> io::Result<()> {
    if !PICTURES {
        return Ok(());
    }
    let data = glib::user_data_dir();
    let entry = data.join(format!("applications/{}.desktop", crate::ID));
    let text = read(&entry)?;
    let old = text.lines().find(|l| l.starts_with("Icon="));
    let new = format!("Icon={icon}");
    // An icon that is not ours was put there by hand and stays.
    let Some(old) = old.filter(|o| *o != new && o.starts_with("Icon=filemanager-dev")) else {
        return Ok(());
    };
    for s in [32, 48, 128, 256] {
        let part = format!("{s}x{s}/apps/{icon}.png");
        let png = gio::resources_lookup_data(
            &format!("/fm/icons/{part}"),
            gio::ResourceLookupFlags::NONE,
        )
        .map_err(io::Error::other)?;
        let to = data.join("icons/hicolor").join(part);
        fs::create_dir_all(to.parent().unwrap_or(&data))?;
        fs::write(to, png)?;
    }
    let tmp = entry.with_extension("new");
    fs::write(&tmp, text.replacen(old, &new, 1))?;
    fs::rename(tmp, entry)
}

impl App {
    /// Uses new settings at once. The file is written by `save_prefs`.
    pub fn use_prefs(&self, new: Prefs) {
        let old = self.prefs.replace(new.clone());
        if old.row_class() != new.row_class() {
            self.win.remove_css_class(old.row_class());
        }
        self.win.add_css_class(new.row_class());
        look::set_theme(self.spaces.theme(new.theme()));
        gtk::Window::set_default_icon_name(new.icon());
        if self.win.icon_name().as_deref() != Some(new.icon()) {
            self.win.set_icon_name(Some(new.icon()));
            let icon = new.icon();
            gio::spawn_blocking(move || {
                if let Err(e) = icon_in_menu(icon) {
                    eprintln!("the icon in the applications menu was not changed: {e}");
                }
            });
        }
        search::keep_texts(crate::home::cache().join("text"), new.kept_text());
        let shown = new.flags[PREVIEW];
        if self.preview.root.is_visible() != shown {
            self.preview.root.set_visible(shown);
            match shown {
                true => self.preview_button.add_css_class("on"),
                false => {
                    self.preview_button.remove_css_class("on");
                    self.preview.clear();
                    look::return_memory();
                }
            }
            self.show_preview();
        }
        if old.kept_text() > new.kept_text() {
            gio::spawn_blocking(|| {
                if let Err(e) = search::tidy_texts() {
                    eprintln!("kept text of documents was not removed: {e}");
                }
            });
        }
        for p in self.all_panes() {
            if old.show_hidden() != new.show_hidden() {
                p.show_hidden(new.show_hidden());
            }
            if old.results_as_tree() != new.results_as_tree() {
                p.show_tree(new.results_as_tree());
            }
            p.folders_first(new.folders_first());
            p.default_view(new.view());
        }
    }

    /// One write at a time; a change made meanwhile is written after it.
    fn save_prefs(self: &Rc<Self>) {
        self.prefs_dirty.set(true);
        if self.prefs_saving.replace(true) {
            return;
        }
        let app = self.clone();
        glib::spawn_future_local(async move {
            while app.prefs_dirty.replace(false) {
                let p = app.prefs.borrow().clone();
                match gio::spawn_blocking(move || save(&p, &file())).await {
                    Ok(Ok(None)) => {}
                    Ok(Ok(Some(old))) => app.say(&format!(
                        "The old settings file could not be used. It is kept as {}",
                        old.display()
                    )),
                    Ok(Err(e)) => app.say(&format!("The settings could not be saved: {e}")),
                    Err(_) => app.say("The settings could not be saved"),
                }
            }
            app.prefs_saving.set(false);
        });
    }

    pub fn toggle_preview(self: &Rc<Self>) {
        let mut p = self.prefs.borrow().clone();
        p.flags[PREVIEW] = !p.flags[PREVIEW];
        self.use_prefs(p);
        self.save_prefs();
    }

    pub fn set_review_preview(self: &Rc<Self>, on: bool) {
        let mut p = self.prefs.borrow().clone();
        p.flags[REVIEW_PREVIEW] = on;
        self.use_prefs(p);
        self.save_prefs();
    }

    pub fn set_local(self: &Rc<Self>, on: bool, at: SocketAddr, model: &str) {
        let mut p = self.prefs.borrow().clone();
        (p.local, p.at, p.model) = (on, at, model.into());
        self.use_prefs(p);
        self.save_prefs();
    }

    /// Picks up changes made to the file in an editor. Called when the window comes to the front:
    /// that needs no file watch, and those are often used up on this kind of machine.
    pub fn check_prefs(self: &Rc<Self>) {
        if self.prefs_saving.get() {
            return;
        }
        let (app, before) = (self.clone(), self.prefs.borrow().clone());
        glib::spawn_future_local(async move {
            let Ok(found) = gio::spawn_blocking(|| load(&file())).await else {
                return;
            };
            if app.prefs_saving.get() || *app.prefs.borrow() != before {
                return; // changed here in the meantime, which is newer
            }
            let note = match found {
                Ok((p, note)) => {
                    if p != before {
                        app.use_prefs(p);
                    }
                    note
                }
                Err(e) => e, // half-written, perhaps: keep what is in use
            };
            app.tell_prefs(note);
        });
    }

    /// Says each problem once, not every time the window comes to the front.
    pub fn tell_prefs(self: &Rc<Self>, note: String) {
        if !note.is_empty() && *self.prefs_note.borrow() != note {
            self.say(&note);
        }
        *self.prefs_note.borrow_mut() = note;
    }
}

/// The icons to choose from, as pictures.
fn icon_row(app: &Rc<App>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let mut group: Option<gtk::ToggleButton> = None;
    for (i, icon) in ICONS.into_iter().enumerate() {
        let picture = look::icon(icon);
        picture.set_pixel_size(32);
        let b = gtk::ToggleButton::builder()
            .child(&picture)
            .active(app.prefs.borrow().picks[ICON] == i)
            .css_classes(["icon-choice"])
            .build();
        look::name(&b, PICKS[ICON].2[i].1);
        b.set_group(group.as_ref());
        let app = Rc::downgrade(app);
        b.connect_toggled(move |b| {
            if let Some(app) = app.upgrade().filter(|_| b.is_active()) {
                let mut p = app.prefs.borrow().clone();
                p.picks[ICON] = i;
                app.use_prefs(p);
                app.save_prefs();
            }
        });
        row.append(&b);
        group.get_or_insert(b);
    }
    row
}

/// Shows on the button how much text of documents is kept, after removing it if `clear`.
fn show_kept(b: &gtk::Button, clear: bool) {
    let b = b.clone();
    b.set_sensitive(false);
    glib::spawn_future_local(async move {
        let work = gio::spawn_blocking(move || {
            match clear {
                true => search::clear_texts()?,
                false => search::tidy_texts()?, // the limit may just have been changed
            }
            search::kept_texts()
        });
        let text = match work.await {
            Ok(Ok(0)) => "No kept text".into(),
            Ok(Ok(n)) => format!("Clear kept text ({})", glib::format_size(n)),
            Ok(Err(e)) => format!("Clear kept text (did not work: {e})"),
            Err(_) => "Clear kept text (did not work)".into(),
        };
        b.set_sensitive(text != "No kept text");
        b.set_label(&text);
    });
}

/// Ctrl+comma. Every change counts at once, so there is no Save button.
pub fn open(app: &Rc<App>) {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .modal(true)
        .title("Settings")
        .default_width(460)
        .resizable(false)
        .build();
    let grid = gtk::Grid::builder()
        .row_spacing(12)
        .column_spacing(18)
        .build();
    let label = |text: &str, y: i32, control: &gtk::Widget| {
        let l = gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .hexpand(true)
            .mnemonic_widget(control)
            .build();
        control.set_halign(gtk::Align::End);
        control.set_valign(gtk::Align::Center);
        look::name(control, text);
        if control.is::<gtk::DropDown>() {
            if let Some(inner) = control.first_child() {
                look::spoken(&inner, text); // this part takes the focus
            }
        }
        grid.attach(&l, 0, y, 1, 1);
        grid.attach(control, 1, y, 1, 1);
    };
    let clear = gtk::Button::with_label("Clear kept text");
    clear.set_halign(gtk::Align::Start);
    clear.connect_clicked(|b| show_kept(b, true));
    show_kept(&clear, false);
    let now = app.prefs.borrow().clone();
    let mut y = 0;
    for (i, (_, what, values)) in PICKS.iter().enumerate() {
        if i == ICON && !PICTURES {
            continue;
        }
        if i == ICON {
            label(what, y, icon_row(app).upcast_ref());
            y += 1;
            continue;
        }
        let texts: Vec<&str> = values.iter().map(|v| v.1).collect();
        let d = gtk::DropDown::from_strings(&texts);
        d.set_selected(now.picks[i] as u32);
        label(what, y, d.upcast_ref());
        let (app, clear) = (Rc::downgrade(app), clear.clone());
        d.connect_selected_notify(move |d| {
            if let Some(app) = app.upgrade() {
                let mut p = app.prefs.borrow().clone();
                p.picks[i] = (d.selected() as usize).min(PICKS[i].2.len() - 1);
                app.use_prefs(p);
                app.save_prefs();
                if i == KEPT {
                    show_kept(&clear, false);
                }
            }
        });
        y += 1;
    }
    for (i, (_, what, _)) in FLAGS.iter().enumerate() {
        let s = gtk::Switch::builder().active(now.flags[i]).build();
        label(what, y, s.upcast_ref());
        let app = Rc::downgrade(app);
        s.connect_active_notify(move |s| {
            if let Some(app) = app.upgrade() {
                let mut p = app.prefs.borrow().clone();
                p.flags[i] = s.is_active();
                app.use_prefs(p);
                app.save_prefs();
            }
        });
        y += 1;
    }
    let page = gtk::Box::new(gtk::Orientation::Vertical, 14);
    page.add_css_class("props");
    page.append(&grid);
    page.append(&crate::folders::part());
    let keys = gtk::Button::with_label("Keyboard shortcuts");
    keys.set_halign(gtk::Align::Start);
    let (a, w) = (Rc::downgrade(app), win.downgrade());
    keys.connect_clicked(move |_| {
        if let (Some(a), Some(w)) = (a.upgrade(), w.upgrade()) {
            w.close();
            crate::keys::open(&a);
        }
    });
    let lists = gtk::Label::builder()
        .label("Keep a list of all names on")
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    page.append(&lists);
    page.append(&crate::names::switches(app));
    page.append(&keys);
    page.append(&clear);
    let foot = |text: &str| {
        let l = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .width_chars(44)
            .max_width_chars(44)
            .build();
        l.set_text(text);
        l.add_css_class("dim-label");
        page.append(&l);
    };
    foot(
        "With a list of names, a search by name shows what is in the list at once, while it still \
         looks through the drive. Lists stay in your cache folder when a drive is unplugged.",
    );
    foot(
        "Kept text makes the next search inside the same files faster. It stays in your cache \
         folder, even when a file is deleted or its drive is unplugged, until it is cleared or \
         the space is needed.",
    );
    foot(&format!("Settings are kept in {}", file().display()));
    let note = app.prefs_note.borrow();
    if !note.is_empty() {
        foot(&note);
    }
    // For small screens.
    let scroll = gtk::ScrolledWindow::builder()
        .child(&page)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(640)
        .build();
    win.set_child(Some(&scroll));
    look::escape_closes(&win);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_file_is_kept_and_a_good_one_keeps_its_comments() {
        let d = std::env::temp_dir().join(format!("fm-prefs-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let f = d.join("settings.toml");
        let mut p = Prefs::default();
        assert_eq!(load(&f).unwrap(), (p.clone(), String::new()), "no file");

        let text = "# mine\n[view]\ntheme = \"dark\" # night\nshow_hidden = 7\n[later]\nx = 1\n";
        fs::write(&f, text).unwrap();
        let (got, note) = load(&f).unwrap();
        assert_eq!((got.theme(), got.show_hidden()), (2, false));
        assert!(note.contains("later") && note.contains("1 more"), "{note}");
        p = got;
        p.picks[0] = 1;
        p.flags[2] = true;
        assert_eq!(save(&p, &f).unwrap(), None);
        let now = fs::read_to_string(&f).unwrap();
        for part in ["# mine", "\"light\" # night", "show_hidden = 7", "x = 1"] {
            assert!(now.contains(part), "{now}");
        }
        assert_eq!(load(&f).unwrap().0, p);

        for broken in [&b"[view\ntheme="[..], b"\xff\xfe", b"view = 3"] {
            fs::write(&f, broken).unwrap();
            assert!(load(&f).is_err());
            assert_eq!(fs::read(&f).unwrap(), broken, "reading must not touch it");
            let kept = save(&p, &f).unwrap().unwrap();
            assert_eq!(fs::read(kept).unwrap(), broken);
            assert_eq!(load(&f).unwrap(), (p.clone(), String::new()));
        }
        let far = "[ai]\nollama = false\nlocal = true\nlocal_url = \"http://192.168.1.4:11434\"\n";
        fs::write(&f, far).unwrap();
        let (mut got, note) = load(&f).unwrap();
        assert_eq!(got.local(), Some((local::PROGRAMS[0].1, String::new())));
        assert!(
            note.contains("ai.local_url") && !note.contains("more"),
            "{note}"
        );
        (got.local, got.at) = (false, local::PROGRAMS[1].1);
        got.model = "a \"b\"".into();
        assert_eq!(save(&got, &f).unwrap(), None);
        assert_eq!(load(&f).unwrap().0, got);
        assert_eq!(got.local(), None);
        fs::write(&f, "[ai]\nollama = true\nollama_model = \"x\"\n").unwrap();
        assert_eq!(load(&f).unwrap(), (Prefs::default(), String::new()));
        fs::remove_dir_all(d).unwrap();
    }
}
