//! The parts of a pane for searching by name: the box in the header, the line with what limits
//! the search, and the line that says how it ended. The hits are shown by the pane's own list.
use crate::look;
use gtk::{glib, prelude::*};
use search::{End, Query, Report};
use std::{cell::Cell, cell::RefCell, rc::Rc};

pub struct Find {
    pub entry: gtk::SearchEntry,
    /// Above the list.
    pub bar: gtk::Box,
    /// Below the list, when something hidden was passed over.
    pub hidden: gtk::Box,
    pub stop: gtk::Button,
    line: gtk::Label,
    skipped: gtk::Button,
    chips: gtk::Box,
    here: gtk::ToggleButton,
    regex: gtk::CheckButton,
    case: gtk::CheckButton,
    accents: gtk::CheckButton,
    drives: gtk::CheckButton,
    excluded: gtk::Entry,
    report: RefCell<Option<Report>>,
    /// Being set by the program, not by the user.
    setting: Cell<bool>,
    changed: Box<dyn Fn()>,
}

impl Find {
    /// `changed` runs when anything about the search was changed by the user.
    pub fn new(changed: impl Fn() + 'static) -> Rc<Find> {
        let entry = gtk::SearchEntry::builder()
            .hexpand(true)
            .placeholder_text("Search by name: words, *.pdf")
            .build();
        look::spoken(&entry, "Search by name");
        let here = gtk::ToggleButton::with_label("This folder");
        let below = gtk::ToggleButton::with_label("Subfolders");
        below.set_group(Some(&here));
        below.set_active(true);
        let place = gtk::Box::default();
        place.add_css_class("choice");
        place.append(&here);
        place.append(&below);

        let options = gtk::Box::new(gtk::Orientation::Vertical, 6);
        options.add_css_class("props");
        let check = |text: &str| {
            let c = gtk::CheckButton::with_label(text);
            options.append(&c);
            c
        };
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
        second.append(&skipped);
        second.append(&stop);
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
            line,
            skipped,
            chips,
            here,
            regex,
            case,
            accents,
            drives,
            excluded,
            report: RefCell::default(),
            setting: Cell::new(false),
            changed: Box::new(changed),
        });
        f.show(&Query::default());
        let tell = |f: &Rc<Find>| {
            let f = Rc::downgrade(f);
            move || {
                if let Some(f) = f.upgrade().filter(|f| !f.setting.get()) {
                    f.show_chips();
                    (f.changed)();
                }
            }
        };
        let t = tell(&f);
        f.entry.connect_search_changed(move |_| t());
        let t = tell(&f);
        f.here.connect_toggled(move |_| t());
        for c in [&f.regex, &f.case, &f.accents, &f.drives] {
            let t = tell(&f);
            c.connect_toggled(move |_| t());
        }
        // When done with it, not at every letter: half a name would let folders in.
        let t = tell(&f);
        f.excluded.connect_activate(move |_| t());
        let left = gtk::EventControllerFocus::new();
        let t = tell(&f);
        left.connect_leave(move |_| t());
        f.excluded.add_controller(left);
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
        let excluded = self.excluded.text();
        let names = excluded.split(',').map(str::trim);
        Query {
            text: self.entry.text().trim().into(),
            regex: self.regex.is_active(),
            case: self.case.is_active(),
            accents: self.accents.is_active(),
            subfolders: !self.here.is_active(),
            hidden,
            other_drives: self.drives.is_active(),
            excluded: names.filter(|n| !n.is_empty()).map(Into::into).collect(),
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
            // Of a pair, only switching one on works.
            let other = self.here.next_sibling();
            match other.and_downcast::<gtk::ToggleButton>() {
                Some(below) if q.subfolders => below.set_active(true),
                _ => self.here.set_active(true),
            }
        }
        self.drives.set_active(q.other_drives);
        self.excluded.set_text(&q.excluded.join(", "));
        self.setting.set(false);
        self.show_chips();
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
        for (c, text) in [
            (&self.case, "Exact case"),
            (&self.accents, "Accents matter"),
            (&self.regex, "Regular expression"),
            (&self.drives, "Other drives too"),
        ] {
            if c.is_active() {
                let c = c.clone();
                chip(text, Box::new(move || c.set_active(false)));
            }
        }
        for name in self.query(false).excluded {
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
    pub fn searching(&self, found: usize, looked: u64) {
        self.report.take();
        self.stop.set_visible(true);
        self.skipped.set_visible(false);
        self.entry.remove_css_class("error");
        self.line.set_text(&format!(
            "Searching… {} found, {} names looked at",
            number(found as u64),
            number(looked)
        ));
    }

    /// How it ended, or nothing at all when there is no search.
    pub fn ended(&self, r: Option<Result<Report, String>>) {
        self.stop.set_visible(false);
        self.entry.remove_css_class("error");
        let (text, report) = match r {
            None => ("Type part of a name".into(), None),
            Some(Err(e)) => {
                self.entry.add_css_class("error");
                (e, None)
            }
            Some(Ok(r)) => (words(&r), Some(r)),
        };
        self.line.set_text(&text);
        let n = report.as_ref().map_or(0, |r| r.skipped);
        self.skipped.set_visible(n > 0);
        self.skipped
            .set_label(&format!("{} not searched inside", number(n as u64)));
        self.hidden
            .set_visible(report.as_ref().is_some_and(|r| r.hidden > 0));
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
        let rows = r.list.iter().map(|(p, why)| (p.to_string_lossy(), &**why));
        let rest = format!("and {} more", number(more as u64));
        let rest = (more > 0).then_some((rest.into(), ""));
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
        let esc = gtk::EventControllerKey::new();
        let w = win.downgrade();
        esc.connect_key_pressed(move |_, key, _, _| match (key, w.upgrade()) {
            (gtk::gdk::Key::Escape, Some(w)) => {
                w.close();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        win.add_controller(esc);
        win.present();
    }
}

fn words(r: &Report) -> String {
    let (hits, looked) = (number(r.hits as u64), number(r.looked));
    match r.end {
        End::Complete => format!("{hits} found, all {looked} names looked at"),
        End::Partial => format!("{hits} found in {looked} names, but not everywhere"),
        End::Stopped => format!("Stopped: {hits} found so far in {looked} names"),
        End::Limited => format!("The first {hits} found, there are more. Search for more words"),
    }
}

/// 12345 as "12,345".
fn number(n: u64) -> String {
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
