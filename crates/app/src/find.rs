//! The parts of a pane for searching by name or inside files: the box in the header, the line with what limits
//! the search, and the line that says how it ended. The hits are shown by the pane's own list.
use crate::{look, names};
use gtk::prelude::*;
use search::{End, Query, Report};
use std::{cell::Cell, cell::RefCell, rc::Rc, sync::atomic::Ordering::Relaxed};

pub struct Find {
    pub entry: gtk::SearchEntry,
    /// Above the list.
    pub bar: gtk::Box,
    /// Below the list, when something hidden was passed over.
    pub hidden: gtk::Box,
    pub stop: gtk::Button,
    save: gtk::Button,
    line: gtk::Label,
    skipped: gtk::Button,
    chips: gtk::Box,
    /// What is found is shown as a tree, not as a flat list.
    pub tree: gtk::ToggleButton,
    shape: gtk::Box,
    here: gtk::ToggleButton,
    inside: gtk::ToggleButton,
    regex: gtk::CheckButton,
    case: gtk::CheckButton,
    accents: gtk::CheckButton,
    drives: gtk::CheckButton,
    excluded: gtk::Entry,
    /// The first line means any kind.
    kind: gtk::DropDown,
    /// In the order of `LIMITS`.
    limits: [gtk::Entry; 5],
    report: RefCell<Option<Report>>,
    /// Being set by the program, not by the user.
    setting: Cell<bool>,
    changed: Box<dyn Fn()>,
}

/// What it is called for screen readers, what stands in it as an example, and what comes before
/// the typed words when it is shown as active.
const LIMITS: [(&str, &str, &str); 5] = [
    ("File endings", "pdf, txt", "Ending in"),
    ("Smallest size", "10 MB", "At least"),
    ("Largest size", "2 GB", "At most"),
    ("Changed since", "7 days", "Changed since"),
    ("Changed until", "2026-12-31", "Changed until"),
];

impl Find {
    /// `changed` runs when anything about the search was changed by the user.
    pub fn new(changed: impl Fn() + 'static) -> Rc<Find> {
        let entry = gtk::SearchEntry::builder().hexpand(true).build();
        let (what, by_name, inside) = pair("Names", "Inside files");
        by_name.set_active(true);
        let (place, here, below) = pair("This folder", "Subfolders");
        below.set_active(true);

        let options = gtk::Box::new(gtk::Orientation::Vertical, 6);
        options.add_css_class("props");
        let check = |text: &str| {
            let c = gtk::CheckButton::with_label(text);
            options.append(&c);
            c
        };
        let grid = gtk::Grid::builder()
            .row_spacing(6)
            .column_spacing(8)
            .margin_bottom(6)
            .build();
        let label = |text: &str, x, y| {
            let l = gtk::Label::builder().label(text).xalign(0.0).build();
            grid.attach(&l, x, y, 1, 1);
        };
        let kinds: Vec<&str> = std::iter::once("Any").chain(listing::kinds()).collect();
        let kind = gtk::DropDown::from_strings(&kinds);
        look::spoken(&kind, "Kind of file");
        label("Kind", 0, 0);
        grid.attach(&kind, 1, 0, 3, 1);
        let limits = LIMITS.map(|(name, example, _)| {
            let e = gtk::Entry::builder()
                .placeholder_text(example)
                .width_chars(11)
                .max_width_chars(11)
                .hexpand(true)
                .build();
            look::spoken(&e, name);
            e
        });
        for (y, text) in [(1, "Endings"), (2, "Size from"), (3, "Changed from")] {
            label(text, 0, y);
        }
        grid.attach(&limits[0], 1, 1, 3, 1);
        for (i, y) in [(1, 2), (3, 3)] {
            grid.attach(&limits[i], 1, y, 1, 1);
            label("to", 2, y);
            grid.attach(&limits[i + 1], 3, y, 1, 1);
        }
        options.append(&grid);
        let case = check("Upper and lower case are different");
        let accents = check("Accents matter (é is not e)");
        let regex = check("Regular expression");
        let drives = check("Also other drives below this folder");
        let label = gtk::Label::builder()
            .label("Folders not to look into, with commas between")
            .xalign(0.0)
            .margin_top(6)
            .build();
        options.append(&label);
        let excluded = gtk::Entry::new();
        look::spoken(&excluded, "Folders not to look into");
        options.append(&excluded);
        let filters = gtk::MenuButton::builder()
            .label("Filters")
            .popover(&gtk::Popover::builder().child(&options).build())
            .css_classes(["flat"])
            .build();
        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let chip_scroll = gtk::ScrolledWindow::builder()
            .child(&chips)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .build();
        let first = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        first.append(&what);
        first.append(&place);
        first.append(&filters);
        first.append(&chip_scroll);

        let line = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let skipped = gtk::Button::builder().css_classes(["flat"]).build();
        let stop = gtk::Button::with_label("Stop");
        stop.set_focus_on_click(false); // it vanishes, and the focus with it
        let second = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        second.append(&line);
        let save = gtk::Button::builder()
            .label("Save…")
            .tooltip_text("Save this search, to open it from the sidebar")
            .action_name("win.save-search")
            .css_classes(["flat"])
            .visible(false)
            .build();
        second.append(&skipped);
        second.append(&save);
        second.append(&stop);
        let (shape, _, tree) = pair("Flat", "Tree");
        choose(&tree, false);
        second.append(&shape);
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 4);
        bar.add_css_class("find");
        bar.append(&first);
        bar.append(&second);

        let hidden = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        hidden.add_css_class("foot");
        let words = gtk::Label::builder()
            .label("Hidden files and folders were not searched.")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        hidden.append(&words);
        let also = gtk::Button::builder()
            .label("Also search them")
            .action_name("win.hidden")
            .css_classes(["flat"])
            .build();
        hidden.append(&also);
        for w in [&bar, &hidden] {
            w.set_visible(false);
        }

        let f = Rc::new(Find {
            entry,
            bar,
            hidden,
            stop,
            save,
            line,
            skipped,
            chips,
            tree,
            shape,
            here,
            inside,
            regex,
            case,
            accents,
            drives,
            excluded,
            kind,
            limits,
            report: RefCell::default(),
            setting: Cell::new(false),
            changed: Box::new(changed),
        });
        f.show(&Query::default());
        let tell = |f: &Rc<Find>| {
            let f = Rc::downgrade(f);
            move || {
                if let Some(f) = f.upgrade().filter(|f| !f.setting.get()) {
                    f.show_mode();
                    f.show_chips();
                    (f.changed)();
                }
            }
        };
        let t = tell(&f);
        f.entry.connect_search_changed(move |_| t());
        let t = tell(&f);
        f.here.connect_toggled(move |_| t());
        let t = tell(&f);
        f.inside.connect_toggled(move |_| t());
        for c in [&f.regex, &f.case, &f.accents, &f.drives] {
            let t = tell(&f);
            c.connect_toggled(move |_| t());
        }
        // When done with it, not at every letter: half a name would let folders in.
        for e in f.limits.iter().chain([&f.excluded]) {
            let t = tell(&f);
            e.connect_activate(move |_| t());
            let left = gtk::EventControllerFocus::new();
            let t = tell(&f);
            left.connect_leave(move |_| t());
            e.add_controller(left);
        }
        let t = tell(&f);
        f.kind.connect_selected_notify(move |_| t());
        let g = Rc::downgrade(&f);
        f.skipped.connect_clicked(move |b| {
            if let Some(f) = g.upgrade() {
                f.show_skipped(b);
            }
        });
        f
    }

    /// What is asked for now.
    pub fn query(&self, hidden: bool) -> Query {
        let (excluded, text) = (self.excluded.text(), self.entry.text());
        let inside = self.inside.is_active();
        let typed = |e: &gtk::Entry| e.text().trim().to_owned();
        let [endings, least, most, since, until] = self.limits.each_ref().map(typed);
        let names = excluded.split(',').map(str::trim);
        Query {
            // In a file a space before a word can matter.
            text: match text.trim() {
                "" => String::new(),
                _ if inside => text.into(),
                words => words.into(),
            },
            inside,
            regex: self.regex.is_active(),
            case: self.case.is_active(),
            accents: self.accents.is_active(),
            subfolders: !self.here.is_active(),
            hidden,
            other_drives: self.drives.is_active(),
            excluded: names.filter(|n| !n.is_empty()).map(Into::into).collect(),
            kind: match self.kind.selected() as usize {
                0 => String::new(),
                i => listing::kinds().nth(i - 1).unwrap_or_default().into(),
            },
            endings,
            least,
            most,
            since,
            until,
        }
    }

    /// Sets everything to an earlier search.
    pub fn show(&self, q: &Query) {
        self.setting.set(true);
        self.entry.set_text(&q.text);
        self.regex.set_active(q.regex);
        self.case.set_active(q.case);
        self.accents.set_active(q.accents);
        if self.here.is_active() == q.subfolders {
            choose(&self.here, !q.subfolders);
        }
        self.set_inside(q.inside);
        self.drives.set_active(q.other_drives);
        self.excluded.set_text(&q.excluded.join(", "));
        let kind = listing::kinds().position(|k| k == q.kind);
        self.kind.set_selected(kind.map_or(0, |i| i as u32 + 1));
        let typed = [&q.endings, &q.least, &q.most, &q.since, &q.until];
        for (e, text) in self.limits.iter().zip(typed) {
            e.set_text(text);
        }
        self.setting.set(false);
        self.show_mode();
        self.show_chips();
    }

    /// Looks inside files, or at names.
    pub fn set_inside(&self, on: bool) {
        if self.inside.is_active() != on {
            choose(&self.inside, on);
        }
    }

    pub fn show_tree(&self, on: bool) {
        choose(&self.tree, on);
    }

    pub fn tree_possible(&self, yes: bool) {
        self.shape.set_sensitive(yes);
        let why = (!yes).then_some("The grid shows no tree");
        self.shape.set_tooltip_text(why);
    }

    fn show_mode(&self) {
        let inside = self.inside.is_active();
        let (hint, name) = match inside {
            true => ("Search for text inside files", "Search inside files"),
            false => ("Search by name: words, *.pdf", "Search by name"),
        };
        self.entry.set_placeholder_text(Some(hint));
        look::spoken(&self.entry, name);
        // Text in files is compared as it stands.
        self.accents.set_sensitive(!inside);
    }

    /// Everything that changes what is found stands in the bar, and a click takes it away.
    fn show_chips(self: &Find) {
        while let Some(c) = self.chips.first_child() {
            self.chips.remove(&c);
        }
        let chip = |text: &str, off: Box<dyn Fn()>| {
            let words = gtk::Label::new(None);
            words.set_text(text); // never markup
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            b.append(&words);
            b.append(&look::icon("fm-x-symbolic"));
            let button = gtk::Button::builder()
                .child(&b)
                .css_classes(["chip"])
                .valign(gtk::Align::Center)
                .tooltip_text("Remove")
                .build();
            look::spoken(&button, &format!("Remove: {text}"));
            button.connect_clicked(move |_| off());
            self.chips.append(&button);
        };
        let q = self.query(false);
        if !q.kind.is_empty() {
            let k = self.kind.clone();
            chip(&q.kind, Box::new(move || k.set_selected(0)));
        }
        for (e, (_, _, what)) in self.limits.iter().zip(LIMITS) {
            let text = e.text();
            if !text.trim().is_empty() {
                let e = e.clone();
                let off = move || {
                    e.set_text("");
                    e.emit_activate();
                };
                chip(&format!("{what} {}", text.trim()), Box::new(off));
            }
        }
        for (c, text) in [
            (&self.case, "Exact case"),
            (&self.accents, "Accents matter"),
            (&self.regex, "Regular expression"),
            (&self.drives, "Other drives too"),
        ] {
            if c.is_active() && c.is_sensitive() {
                let c = c.clone();
                chip(text, Box::new(move || c.set_active(false)));
            }
        }
        for name in q.excluded {
            let e = self.excluded.clone();
            let text = format!("Not in {name}");
            let off = move || {
                let all = e.text();
                let rest = all.split(',').map(str::trim).filter(|n| *n != name);
                e.set_text(&rest.collect::<Vec<_>>().join(", "));
                e.emit_activate();
            };
            chip(&text, Box::new(off));
        }
    }

    /// While it runs.
    pub fn searching(&self, found: usize, p: &search::Progress) {
        self.report.take();
        self.stop.set_visible(true);
        self.save.set_visible(false);
        self.skipped.set_visible(false);
        self.entry.remove_css_class("error");
        let looked = number(p.looked.load(Relaxed));
        let made = p.list_made.load(Relaxed);
        self.line.set_text(&match self.inside.is_active() {
            true => {
                let found = files(found as u64);
                let fetched = match p.fetched.load(Relaxed) {
                    0 => String::new(),
                    n => format!(", {} fetched from the server", gtk::glib::format_size(n)),
                };
                format!("Searching… found in {found}, {looked} read{fetched}")
            }
            false if made != 0 => format!(
                "{} from a list made {}. Still searching, {looked} names looked at",
                number(found as u64),
                names::ago(made)
            ),
            false => format!(
                "Searching… {} found, {looked} names looked at",
                number(found as u64)
            ),
        });
    }

    /// What was typed could not be understood.
    pub fn is_wrong(&self) -> bool {
        self.entry.has_css_class("error")
    }

    /// How it ended, or nothing at all when there is no search.
    pub fn ended(&self, r: Option<Result<Report, String>>) {
        self.stop.set_visible(false);
        self.entry.remove_css_class("error");
        let (text, report) = match r {
            None if self.inside.is_active() => ("Type a part of the text".into(), None),
            None => ("Type part of a name, or choose filters".into(), None),
            Some(Err(e)) => {
                self.entry.add_css_class("error");
                (e, None)
            }
            Some(Ok(r)) => (words(&r, self.inside.is_active()), Some(r)),
        };
        self.line.set_text(&text);
        let n = report.as_ref().map_or(0, |r| r.skipped);
        self.skipped.set_visible(n > 0);
        self.skipped
            .set_label(&format!("{} not searched", number(n as u64)));
        self.hidden
            .set_visible(report.as_ref().is_some_and(|r| r.hidden > 0));
        self.save.set_visible(report.is_some());
        *self.report.borrow_mut() = report;
    }

    fn show_skipped(&self, over: &gtk::Button) {
        let report = self.report.borrow();
        let Some(r) = &*report else { return };
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["picker"])
            .build();
        look::spoken(&list, "Not searched");
        let more = r.skipped - r.list.len();
        let rows = r.list.iter().map(|(p, why)| (remote::shown(p), &**why));
        let rest = format!("and {} more", number(more as u64));
        let rest = (more > 0).then_some((rest, ""));
        for (path, why) in rows.chain(rest) {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
            for (text, class) in [(&*path, "title"), (why, "small")] {
                // Never markup: names are untrusted.
                let l = gtk::Label::builder()
                    .label(text)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes([class])
                    .build();
                b.append(&l);
            }
            b.set_tooltip_text(Some(&path));
            list.append(&b);
        }
        let win = gtk::Window::builder()
            .title("Not searched")
            .default_width(620)
            .default_height(420)
            .child(&gtk::ScrolledWindow::builder().child(&list).build())
            .build();
        win.set_transient_for(over.root().and_downcast::<gtk::Window>().as_ref());
        look::escape_closes(&win);
        win.present();
    }
}

/// Two buttons of which one is pressed.
fn pair(one: &str, other: &str) -> (gtk::Box, gtk::ToggleButton, gtk::ToggleButton) {
    let one = gtk::ToggleButton::with_label(one);
    let other = gtk::ToggleButton::with_label(other);
    other.set_group(Some(&one));
    let b = gtk::Box::builder().css_classes(["choice"]).build();
    b.append(&one);
    b.append(&other);
    (b, one, other)
}

/// Of a pair, only switching one on works.
fn choose(b: &gtk::ToggleButton, on: bool) {
    let other = b.next_sibling().or_else(|| b.prev_sibling());
    match other.and_downcast::<gtk::ToggleButton>() {
        Some(other) if !on => other.set_active(true),
        _ => b.set_active(true),
    }
}

fn words(r: &Report, inside: bool) -> String {
    let (hits, looked) = (number(r.hits as u64), number(r.looked));
    if inside {
        let text = match r.end {
            End::Complete | End::Partial => {
                format!("Found in {}, {looked} read", files(r.hits as u64))
            }
            End::Stopped => format!(
                "Stopped: found in {} so far, {looked} read",
                files(r.hits as u64)
            ),
            End::Limited => format!("The first {hits} files, there are more. Search for more text"),
        };
        return match r.not_text {
            0 => text,
            n => format!("{text}, {} without text left out", number(n)),
        };
    }
    if let (true, Some(made)) = (r.from_list, r.made) {
        let made = names::ago(made);
        return format!("Stopped: {hits} from a list made {made}. Newer files may be missing");
    }
    match r.end {
        End::Complete => format!("{hits} found, all {looked} names looked at"),
        End::Partial => format!("{hits} found in {looked} names, but not everywhere"),
        End::Stopped => format!("Stopped: {hits} found so far in {looked} names"),
        End::Limited => format!("The first {hits} found, there are more. Search for more words"),
    }
}

fn files(n: u64) -> String {
    match n {
        1 => "1 file".into(),
        n => format!("{} files", number(n)),
    }
}

/// 12345 as "12,345".
pub fn number(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The folder and the name of a hit. Names in a folder have no slash.
pub fn split(name: &[u8]) -> (&[u8], &[u8]) {
    match name.iter().rposition(|b| *b == b'/') {
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (&[], name),
    }
}

#[test]
fn numbers_and_places() {
    let all = [0, 999, 1000, 1234567].map(number);
    assert_eq!(all, ["0", "999", "1,000", "1,234,567"]);
    assert_eq!(split(b"a/b/c.txt"), (&b"a/b"[..], &b"c.txt"[..]));
    assert_eq!(split(b"c.txt"), (&b""[..], &b"c.txt"[..]));
}
