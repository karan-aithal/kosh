//! Every shortcut, its key, and the F1 window that lists and changes them.
//! Only keys that differ from the defaults are stored, one `id key` per line.
use crate::{data_dir, pane::View, App};
use gtk::{
    gdk::{Key, ModifierType as Mods},
    glib::{self, translate::IntoGlib},
    prelude::*,
};
use listing::SortBy;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub struct Action {
    pub id: &'static str,
    pub what: &'static str,
    default: &'static str,
    /// File keys act only while a file list has focus, so Delete and Ctrl+X in the
    /// address or filter box edit text instead of touching files. Others work window-wide.
    pub on_files: bool,
    pub run: fn(&Rc<App>),
}

impl Action {
    /// Not possible in a folder whose server is not connected.
    pub fn changes_files(&self) -> bool {
        [
            "cut",
            "paste",
            "rename",
            "new-folder",
            "new-file",
            "duplicate",
            "link",
            "trash",
            "delete",
        ]
        .contains(&self.id)
    }

    /// Not built yet for WebDAV, where so far one can only look.
    pub fn touches_files(&self) -> bool {
        let more = [
            "copy",
            "open-with",
            "send-copy",
            "send-move",
            "search-inside",
        ];
        self.changes_files() || more.contains(&self.id)
    }

    /// It works with files of the open folder, more than looking at their names.
    pub fn needs_files(&self) -> bool {
        let looks = [
            "open",
            "undo",
            "redo",
            "copy",
            "cut",
            "paste",
            "rename",
            "new-folder",
            "new-file",
            "trash",
            "delete",
            "copy-path",
            "properties",
            "open-tab",
            "open-with",
            "reveal",
            "menu",
        ];
        self.on_files && !looks.contains(&self.id)
    }
}

const fn act(
    id: &'static str,
    what: &'static str,
    default: &'static str,
    on_files: bool,
    run: fn(&Rc<App>),
) -> Action {
    Action {
        id,
        what,
        default,
        on_files,
        run,
    }
}

/// Defaults are written the way GTK names them (Shift before Control before Alt).
#[rustfmt::skip]
pub const ACTIONS: &[Action] = &[
    act("open", "Open", "", true, |a| a.with_pane(|p| p.open_selected())),
    act("copy", "Copy", "<Control>c", true, |a| a.copy_sel(false)),
    act("cut", "Cut", "<Control>x", true, |a| a.copy_sel(true)),
    act("paste", "Paste", "<Control>v", true, App::paste),
    act("rename", "Rename", "F2", true, App::rename_sel),
    act("new-folder", "New folder", "<Shift><Control>n", true, App::new_folder),
    act("new-file", "New file", "<Control><Alt>n", true, App::new_file),
    act("duplicate", "Duplicate", "<Shift><Control>d", true, App::duplicate),
    act("link", "Make a link", "<Shift><Control>l", true, App::make_link),
    act("extract", "Extract here", "<Shift><Control>e", true, crate::archives::extract),
    act("extract-some", "Choose what to extract…", "", true, crate::archives::choose),
    act("compress", "Compress…", "", true, crate::archives::compress),
    act("trash", "Move to trash", "Delete", true, App::trash_sel),
    act("delete", "Delete permanently", "<Shift>Delete", true, App::delete_sel),
    act("undo", "Undo", "<Control>z", true, |a| a.with_ops("Undo", |o| o.undo())),
    act("redo", "Redo", "<Shift><Control>z", true, |a| a.with_ops("Redo", |o| o.redo())),
    act("copy-path", "Copy path", "<Shift><Control>c", true, |a| a.copy_path()),
    act("open-tab", "Open in new tab", "<Control>Return", true, App::open_in_tabs),
    act("reveal", "Show in its folder", "<Control><Alt>Return", true, |a| a.with_pane(|p| p.show_in_folder())),
    act("open-with", "Open with…", "<Shift><Control>o", true, crate::open::open_with),
    act("terminal", "Open the terminal program here", "<Shift><Control>j", true, crate::open::terminal),
    act("properties", "Properties", "<Alt>Return", true, crate::props::open),
    act("quick-view", "Look into the selected file", "space", true, crate::preview::quick),
    act("edit", "Edit the text of a small file", "F4", true, crate::editor::open),
    act("menu", "Open the menu", "<Shift>F10", true, |a| a.with_pane(|p| a.popup_menu(p, None))),
    act("back", "Back", "<Alt>Left", false, |a| a.with_pane(|p| p.back())),
    act("forward", "Forward", "<Alt>Right", false, |a| a.with_pane(|p| p.forward())),
    act("up", "Parent folder", "<Alt>Up", false, |a| a.with_pane(|p| p.up())),
    act("refresh", "Refresh", "F5", false, |a| a.with_pane(|p| p.reload())),
    act("address", "Type an address", "<Control>l", false, |a| a.with_pane(|p| p.focus_address())),
    act("search", "Search for names here and below", "<Control>f", false, |a| a.with_pane(|p| p.open_search(false))),
    act("search-inside", "Search inside files here and below", "<Shift><Control>f", false, |a| a.with_pane(|p| p.open_search(true))),
    act("save-search", "Save this search", "<Shift><Control>s", false, crate::saved::save),
    act("edited", "Files of servers that are open here", "", false, crate::edits::show),
    act("add-server", "Add a server", "", false, crate::servers::ask_add),
    act("filter", "Filter this folder", "", false, |a| a.with_pane(|p| p.focus_filter())),
    act("hidden", "Show or hide hidden files", "<Control>h", false, |a| a.with_pane(|p| p.toggle_hidden())),
    act("view-list", "Show as a list", "<Control>1", false, |a| a.with_pane(|p| p.choose_view(View::List))),
    act("view-grid", "Show as a grid", "<Control>2", false, |a| a.with_pane(|p| p.choose_view(View::Grid))),
    act("view-columns", "Show as columns", "<Control>3", false, |a| a.with_pane(|p| p.choose_view(View::Columns))),
    act("by-name", "Sort by name", "", false, |a| a.with_pane(|p| p.sort_by(SortBy::Name))),
    act("by-size", "Sort by size", "", false, |a| a.with_pane(|p| p.sort_by(SortBy::Size))),
    act("by-type", "Sort by type", "", false, |a| a.with_pane(|p| p.sort_by(SortBy::Kind))),
    act("by-date", "Sort by date modified", "", false, |a| a.with_pane(|p| p.sort_by(SortBy::Modified))),
    act("trash-open", "Open the trash", "", false, crate::trash::open),
    act("sort-review", "Tidy up this drive", "", false, crate::review::open),
    act("sort-folders", "Folders to sort into", "", false, crate::sorting::open),
    act("sort-rules", "Rules for sorting", "", false, crate::rules::open),
    act("sort-learned", "What sorting has learned from you", "", false, crate::learned::open),
    act("sort-model", "Language model for sorting", "", false, crate::language::open),
    act("usage", "Disk usage: what takes up room here", "", false, crate::usage::open),
    act("copies", "Find duplicate files here and below", "", false, crate::copies::open),
    act("compare", "Compare or sync two folders", "", false, crate::compare::open),
    act("backup", "Encrypted backup: make or restore one", "", false, crate::backups::open),
    act("history", "History: undo or redo earlier actions", "<Shift><Control>h", false, crate::history::open),
    act("bookmark", "Bookmark this folder, or remove it", "<Control>d", false, App::toggle_bookmark),
    act("jump", "Go to a folder you use", "<Control>k", false, App::open_jump),
    act("goto", "Go to a file here or below", "<Control>p", false, crate::goto::open),
    act("workspaces", "Workspaces: other tabs for other work", "<Shift><Control>w", false, crate::spaces::choose),
    act("new-tab", "New tab", "<Control>t", false, App::new_tab),
    act("close-tab", "Close tab", "<Control>w", false, |a| a.close_page(a.at.get(), a.half().book.current_page())),
    act("reopen-tab", "Reopen closed tab", "<Shift><Control>t", false, App::reopen_tab),
    act("next-tab", "Next tab", "<Control>Tab", false, |a| a.next_tab()),
    act("dual", "Show or hide the second pane", "F3", false, App::toggle_dual),
    act("other-pane", "Go to the other pane", "F6", false, |a| a.other_pane()),
    act("send-copy", "Copy to the other pane", "F7", false, |a| a.send_to_other(false)),
    act("send-move", "Move to the other pane", "F8", false, |a| a.send_to_other(true)),
    act("sidebar", "Show or hide the sidebar", "F9", false, |a| a.side_box.set_visible(!a.side_box.is_visible())),
    act("preview", "Show or hide the preview", "<Alt>p", false, |a| a.toggle_preview()),
    act("terminal-panel", "Show or hide the terminal of this tab", "<Control>j", false, crate::terminal::toggle),
    act("terminal-go", "Take the terminal to this folder", "<Shift><Control>g", false, crate::terminal::go),
    act("terminal-new", "Another terminal for this tab", "", false, crate::terminal::another),
    act("job-hold", "Pause the running job, or let it go on", "", false, App::hold_or_resume),
    act("job-stop", "Cancel the running job, or clear what failed", "", false, App::cancel_or_dismiss),
    act("job-retry", "Try again what failed", "", false, |a| a.with_queue(|q| q.retry())),
    act("palette", "Find a command", "<Shift><Control>p", false, open_palette),
    act("settings", "Settings", "<Control>comma", false, crate::prefs::open),
    act("keys", "Keyboard shortcuts", "F1", false, open),
];

/// Built into the lists by GTK; shown for information.
const FIXED: &[(&str, &str)] = &[
    ("Open, in the file list", "Enter"),
    ("Parent folder", "Backspace"),
    ("Select all", "Ctrl+A"),
    ("Tab 1 to 9", "Alt+1 to Alt+9"),
    ("Filter by typing", "Any letter"),
    ("Close the filter", "Escape"),
    ("Copy or paste in the terminal", "Ctrl+Shift+C or V"),
    ("Open a path or link in the terminal", "Ctrl+click"),
    ("Find in the terminal while typing in it", "Ctrl+Shift+F"),
    ("Hide the terminal while typing in it", "Ctrl+Shift+J"),
    ("Older lines of the terminal", "Shift+Page Up"),
];

/// The key of each action, in the order of `ACTIONS`. Empty means none.
#[derive(Debug, PartialEq)]
pub struct Keys(Vec<String>);

impl Keys {
    fn defaults() -> Self {
        Keys(ACTIONS.iter().map(|a| a.default.into()).collect())
    }

    /// `check` returns a key's standard spelling, or why it cannot be used. Lines that make no
    /// sense are ignored. A chosen key wins over a default that uses the same one.
    fn parse(text: &str, check: impl Fn(&Action, &str) -> Result<String, String>) -> Self {
        let mut keys = Self::defaults();
        let mut chosen = vec![false; ACTIONS.len()];
        for line in text.lines() {
            let (id, key) = line.split_once(' ').unwrap_or((line, ""));
            let Some(i) = ACTIONS.iter().position(|a| a.id == id) else {
                continue;
            };
            let key = match key.trim() {
                "" => String::new(),
                k => match check(&ACTIONS[i], k) {
                    Ok(k) => k,
                    Err(_) => continue,
                },
            };
            if keys.holder(&key, i).is_some_and(|h| chosen[h]) {
                continue;
            }
            chosen[i] = true;
            keys.assign(i, key);
        }
        keys
    }

    fn to_text(&self) -> String {
        ACTIONS
            .iter()
            .zip(&self.0)
            .filter(|(a, k)| a.default != k.as_str())
            .map(|(a, k)| format!("{} {k}\n", a.id))
            .collect()
    }

    pub fn load() -> Self {
        let text = std::fs::read_to_string(data_dir().join("keys")).unwrap_or_default();
        Self::parse(&text, |a, s| {
            let (key, mods) = gtk::accelerator_parse(s).ok_or("unknown key")?;
            spell(a, key, mods)
        })
    }

    fn save(&self) -> std::io::Result<()> {
        let (tmp, path) = (data_dir().join("keys.new"), data_dir().join("keys"));
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(tmp, path)
    }

    pub fn get(&self, i: usize) -> &str {
        &self.0[i]
    }

    /// The key to show in menus. Enter opens files whatever key "Open" has.
    pub fn shown(&self, i: usize) -> &str {
        match self.get(i) {
            "" if ACTIONS[i].id == "open" => "Return",
            key => key,
        }
    }

    /// Which other action uses this key.
    fn holder(&self, key: &str, not: usize) -> Option<usize> {
        (0..self.0.len()).find(|&j| j != not && !key.is_empty() && self.0[j] == key)
    }

    /// Gives the key to `i`; whoever had it is left without one.
    fn assign(&mut self, i: usize, key: String) {
        if let Some(h) = self.holder(&key, i) {
            self.0[h].clear();
        }
        self.0[i] = key;
    }
}

/// Keys that the window keeps while a terminal is typed into: F-keys, and Ctrl+Shift with a key,
/// but for F, which searches in the terminal then.
pub fn above_terminal(key: &str) -> bool {
    let both = Mods::CONTROL_MASK | Mods::SHIFT_MASK;
    gtk::accelerator_parse(key).is_some_and(|(key, mods)| {
        (Key::F1.into_glib()..=Key::F35.into_glib()).contains(&key.into_glib())
            || (mods == both && key != Key::f)
    })
}

/// Why this key would break typing or moving around, if it would.
fn refuse(on_files: bool, key: Key, mods: Mods) -> Option<&'static str> {
    let function_key = (Key::F1.into_glib()..=Key::F35.into_glib()).contains(&key.into_glib());
    let held = mods.intersects(Mods::CONTROL_MASK | Mods::ALT_MASK | Mods::SUPER_MASK);
    if matches!(
        key,
        Key::Tab | Key::ISO_Left_Tab | Key::Escape | Key::Return | Key::KP_Enter
    ) {
        return Some("Tab, Escape and Enter are needed to move around");
    }
    if !held
        && !function_key
        && !(on_files && matches!(key, Key::Delete | Key::Insert | Key::space))
    {
        return Some("Add Ctrl or Alt, or use a function key (F1 to F12)");
    }
    let ctrl_only = mods & !Mods::SHIFT_MASK == Mods::CONTROL_MASK;
    if ctrl_only && matches!(key, Key::a | Key::space | Key::Up | Key::Down) {
        return Some("The file list needs that key to select files");
    }
    let edits = matches!(
        key,
        Key::c
            | Key::v
            | Key::x
            | Key::z
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::BackSpace
            | Key::Delete
            | Key::Insert
    );
    if ctrl_only && edits && !on_files {
        return Some("Text boxes need that key");
    }
    None
}

fn spell(a: &Action, key: Key, mods: Mods) -> Result<String, String> {
    let mods = mods & (Mods::CONTROL_MASK | Mods::SHIFT_MASK | Mods::ALT_MASK | Mods::SUPER_MASK);
    let key = key.to_lower();
    match refuse(a.on_files, key, mods) {
        Some(why) => Err(why.into()),
        None => Ok(gtk::accelerator_name(key, mods).into()),
    }
}

/// How a key is shown to people: "Ctrl+C".
pub fn pretty(key: &str) -> String {
    match gtk::accelerator_parse(key) {
        Some((k, m)) if !key.is_empty() => gtk::accelerator_get_label(k, m).into(),
        _ => "None".into(),
    }
}

pub fn trigger(key: &str) -> gtk::ShortcutTrigger {
    gtk::ShortcutTrigger::parse_string(key).unwrap_or_else(|| gtk::NeverTrigger::get().upcast())
}

/// The actions whose title has every word of `q` in it, best first: the one called exactly
/// that, then those that begin with it.
fn hits(q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    let fits = |&i: &usize| {
        let what = ACTIONS[i].what.to_lowercase();
        ACTIONS[i].id != "palette" && q.split_whitespace().all(|w| what.contains(w))
    };
    let mut hits: Vec<usize> = (0..ACTIONS.len()).filter(fits).collect();
    if !q.is_empty() {
        hits.sort_by_key(|&i| {
            let what = ACTIONS[i].what.to_lowercase();
            (what != q, !what.starts_with(&q))
        });
    }
    hits
}

/// Ctrl+Shift+P: type part of what you want done.
fn open_palette(app: &Rc<App>) {
    let shown = Rc::new(RefCell::new(Vec::<usize>::new()));
    let (keep, a) = (shown.clone(), app.clone());
    let find = move |q: &str, show: &crate::picker::Show| {
        let hits = hits(q);
        let keys = a.keys.borrow();
        let row = |&i: &usize| {
            let key = Some(keys.shown(i)).filter(|k| !k.is_empty());
            let why = a.why_not(&ACTIONS[i]);
            crate::picker::Row {
                text: ACTIONS[i].what.to_owned(),
                side: why.map_or_else(|| key.map_or(String::new(), pretty), str::to_owned),
                marks: vec![],
            }
        };
        let rows = hits.iter().map(row).collect();
        *keep.borrow_mut() = hits;
        show(rows, "", true);
    };
    let a = app.clone();
    let go = move |i: usize| {
        let hit = shown.borrow().get(i).copied();
        if let Some(i) = hit {
            a.run(&ACTIONS[i]);
        }
    };
    let cut = gtk::pango::EllipsizeMode::End;
    crate::picker::open(
        &app.win,
        "Find a command",
        "Type what you want to do",
        cut,
        find,
        go,
    );
}

struct Editor {
    app: Rc<App>,
    win: gtk::Window,
    buttons: Vec<gtk::Button>,
    note: gtk::Label,
    /// "Use it here", shown when the key pressed belongs to another action.
    take: gtk::Button,
    waiting: Cell<Option<usize>>,
    wanted: RefCell<Option<(usize, String)>>,
}

const HINT: &str = "Choose a key to change it.";

impl Editor {
    /// Shows the keys in force and forgets any half-made change.
    fn show(&self, note: &str) {
        self.waiting.set(None);
        self.wanted.take();
        self.take.set_visible(false);
        for (i, b) in self.buttons.iter().enumerate() {
            let key = pretty(self.app.keys.borrow().shown(i));
            b.set_label(&key);
            crate::look::spoken(b, &format!("{}: {key}", ACTIONS[i].what));
        }
        self.note.set_text(note);
    }

    fn ask(&self, i: usize) {
        self.show(
            "Press the new keys. Escape keeps the old ones, Backspace leaves it without a key.",
        );
        self.buttons[i].set_label("Press keys…");
        crate::look::spoken(&self.buttons[i], "Press the new keys");
        self.waiting.set(Some(i));
    }

    fn change(&self, f: impl FnOnce(&mut Keys)) {
        f(&mut self.app.keys.borrow_mut());
        self.app.apply_keys();
        let saved = self.app.keys.borrow().save();
        match saved {
            Ok(()) => self.show("Saved."),
            Err(e) => self.show(&format!(
                "Works until you close the app; could not be saved: {e}"
            )),
        }
    }

    fn pressed(&self, key: Key, mods: Mods) -> glib::Propagation {
        let Some(i) = self.waiting.get() else {
            if key != Key::Escape {
                return glib::Propagation::Proceed;
            }
            let wanted = self.wanted.take();
            if let Some((i, _)) = wanted {
                self.buttons[i].grab_focus();
                self.show(HINT);
            } else {
                self.win.close();
            }
            return glib::Propagation::Stop;
        };
        let bare = !mods.intersects(Mods::CONTROL_MASK | Mods::ALT_MASK | Mods::SUPER_MASK);
        match key {
            Key::Escape if bare => self.show(HINT),
            Key::BackSpace if bare => self.change(|k| k.assign(i, String::new())),
            _ => match spell(&ACTIONS[i], key, mods) {
                Err(why) => self.note.set_text(&format!("{why}. Press other keys.")),
                Ok(k) => {
                    let holder = self.app.keys.borrow().holder(&k, i);
                    let Some(h) = holder else {
                        self.change(|keys| keys.assign(i, k));
                        return glib::Propagation::Stop;
                    };
                    self.show(&format!(
                        "{} already does “{}”. Use it for “{}” instead? “{}” will have no key.",
                        pretty(&k),
                        ACTIONS[h].what,
                        ACTIONS[i].what,
                        ACTIONS[h].what
                    ));
                    *self.wanted.borrow_mut() = Some((i, k));
                    self.take.set_visible(true);
                    self.take.grab_focus();
                }
            },
        }
        glib::Propagation::Stop
    }
}

/// F1: the shortcuts in force. A click on a key changes it.
pub fn open(app: &Rc<App>) {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .modal(true)
        .title("Keyboard shortcuts")
        .default_width(520)
        .default_height(620)
        .build();
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    crate::look::spoken(&list, "Actions and their keys");
    let add = |what: &str, key: &gtk::Widget| {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.append(
            &gtk::Label::builder()
                .label(what)
                .xalign(0.0)
                .hexpand(true)
                .build(),
        );
        row.append(key);
        list.append(
            &gtk::ListBoxRow::builder()
                .child(&row)
                .activatable(false)
                .focusable(false)
                .build(),
        );
    };
    let mut buttons = Vec::new();
    for a in ACTIONS {
        let b = gtk::Button::new();
        b.set_tooltip_text(Some(&format!("Change the key for: {}", a.what)));
        add(a.what, b.upcast_ref());
        buttons.push(b);
    }
    for (what, key) in FIXED {
        add(
            what,
            gtk::Label::new(Some(&format!("{key} (fixed)"))).upcast_ref(),
        );
    }
    let note = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .build();
    let take = gtk::Button::with_label("Use it here");
    let reset = gtk::Button::with_label("Reset all");
    crate::look::name(&reset, "Reset all: give every action its original key");
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bottom.append(&note);
    bottom.append(&take);
    bottom.append(&reset);
    let all = gtk::Box::new(gtk::Orientation::Vertical, 8);
    all.set_margin_top(8);
    all.set_margin_bottom(8);
    all.set_margin_start(8);
    all.set_margin_end(8);
    all.append(
        &gtk::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .build(),
    );
    all.append(&bottom);
    win.set_child(Some(&all));

    let ed = Rc::new(Editor {
        app: app.clone(),
        win: win.clone(),
        buttons,
        note,
        take,
        waiting: Cell::new(None),
        wanted: RefCell::new(None),
    });
    ed.show(HINT);
    for (i, b) in ed.buttons.iter().enumerate() {
        let e = Rc::downgrade(&ed);
        b.connect_clicked(move |_| {
            if let Some(e) = e.upgrade() {
                e.ask(i);
            }
        });
    }
    let e = Rc::downgrade(&ed);
    ed.take.connect_clicked(move |_| {
        let Some(e) = e.upgrade() else { return };
        let wanted = e.wanted.take();
        if let Some((i, k)) = wanted {
            e.buttons[i].grab_focus();
            e.change(|keys| keys.assign(i, k));
        }
    });
    let e = Rc::downgrade(&ed);
    reset.connect_clicked(move |_| {
        if let Some(e) = e.upgrade() {
            e.change(|k| *k = Keys::defaults());
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    // This handler owns the editor; both go away with the window.
    keys.connect_key_pressed(move |c, key, _, mods| {
        let modifier = c
            .current_event()
            .and_then(|e| e.downcast::<gtk::gdk::KeyEvent>().ok())
            .is_some_and(|e| e.is_modifier());
        if modifier {
            return glib::Propagation::Proceed;
        }
        ed.pressed(key, mods)
    });
    win.add_controller(keys);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: &str) -> usize {
        ACTIONS.iter().position(|a| a.id == id).unwrap()
    }

    #[test]
    fn keys_never_clash_and_survive_a_round_trip() {
        let parse = |t: &str| Keys::parse(t, |_, k| Ok(k.into()));
        let no_clash = |k: &Keys| (0..ACTIONS.len()).all(|i| k.holder(k.get(i), i).is_none());
        assert!(no_clash(&Keys::defaults()));
        assert_eq!(Keys::defaults().to_text(), "");

        // Swapped keys, a removed key, a taken key, and lines that make no sense.
        let k = parse("rename F3\ndual F2\nundo \nup F5\nnonsense F9\n\ncopy F3\n");
        assert_eq!([k.get(at("rename")), k.get(at("dual"))], ["F3", "F2"]);
        assert_eq!([k.get(at("undo")), k.get(at("refresh"))], ["", ""]);
        assert_eq!(
            k.get(at("copy")),
            "<Control>c",
            "a key chosen twice stays with the first"
        );
        assert!(no_clash(&k));
        assert_eq!(parse(&k.to_text()), k);

        let refused = Keys::parse("copy F9", |_, _| Err("no".into()));
        assert_eq!(refused, Keys::defaults());
    }

    #[test]
    fn the_palette_finds_every_action_by_its_title() {
        for (i, a) in ACTIONS
            .iter()
            .enumerate()
            .filter(|(_, a)| a.id != "palette")
        {
            assert_eq!(hits(a.what).first(), Some(&i), "{}", a.what);
            assert_eq!(hits(&a.what.to_uppercase()).first(), Some(&i));
            assert_eq!(at(a.id), i, "{} is there twice", a.id);
        }
        assert_eq!(hits("").len(), ACTIONS.len() - 1);
        assert_eq!(hits("folder new"), [at("new-folder")]);
        assert_eq!(hits("sort by")[0], at("by-name"));
        assert!(hits("no such thing").is_empty());
        // In the right-click menu of a server too, and to look at what is still shown there.
        let open = &ACTIONS[at("open")];
        assert!(!open.needs_files() && !open.changes_files());
    }

    /// A menu item or button with a wrong name would be missing, or do nothing.
    #[test]
    fn menus_and_buttons_only_name_actions_that_exist() {
        let known = |id: &str| ACTIONS.iter().any(|a| a.id == id);
        for id in crate::MENU.iter().copied().flatten() {
            assert!(known(id), "{id}");
        }
        for n in 0..32 {
            let on = |bit: usize| n >> bit & 1 == 1;
            let groups = crate::menu_groups(on(0), on(1), on(2), on(3), on(4));
            for id in groups.iter().copied().flatten() {
                assert!(known(id), "{id}");
            }
        }
        let (mut folders, mut seen) = (vec![format!("{}/src", env!("CARGO_MANIFEST_DIR"))], 0);
        while let Some(dir) = folders.pop() {
            for f in std::fs::read_dir(dir).unwrap() {
                let f = f.unwrap().path();
                if f.is_dir() {
                    folders.push(f.display().to_string());
                    continue;
                }
                let text = std::fs::read_to_string(&f).unwrap();
                // Not written as one, or it would find this line.
                for part in text.split(&format!("{}win.", '"')).skip(1) {
                    let id = part.split('"').next().unwrap();
                    // Put together while the program runs, or with a number: the tabs.
                    if id.contains(['{', '(', ')']) {
                        continue;
                    }
                    assert!(known(id), "{id} in {}", f.display());
                    seen += 1;
                }
            }
        }
        assert!(seen > 30, "only {seen} found");
    }

    #[test]
    fn keys_that_break_typing_are_refused() {
        let (none, ctrl) = (Mods::empty(), Mods::CONTROL_MASK);
        for (on_files, key, mods, ok) in [
            (true, Key::a, none, false),
            (true, Key::a, Mods::SHIFT_MASK, false),
            (true, Key::a, ctrl, false),
            (true, Key::Delete, none, true),
            (false, Key::Delete, none, false),
            (true, Key::c, ctrl, true),
            (false, Key::c, ctrl, false),
            (false, Key::F7, none, true),
            (false, Key::g, ctrl, true),
            (true, Key::Tab, ctrl, false),
        ] {
            assert_eq!(
                refuse(on_files, key, mods).is_none(),
                ok,
                "{key:?} {mods:?}"
            );
        }
    }
}
