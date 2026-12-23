//! Below the hits of a search inside files: the lines of the selected file that match.
use crate::{find::number, look};
use gtk::{gio, glib, pango, prelude::*};
use search::Query;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
};

/// More than anyone reads here. Reaching it is said.
const MOST: usize = 500;

pub struct Lines {
    pub root: gtk::Box,
    title: gtk::Label,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    /// What is shown, or being read.
    of: RefCell<Option<(PathBuf, Query)>>,
    cancel: RefCell<Arc<AtomicBool>>,
}

impl Lines {
    /// `open` runs when a line was double-clicked, or chosen with Enter.
    pub fn new(open: impl Fn() + 'static) -> Rc<Lines> {
        let title = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::Middle)
            .css_classes(["title"])
            .build();
        let list = gtk::ListBox::builder()
            .activate_on_single_click(false)
            .build();
        look::spoken(&list, "Lines that match");
        list.connect_row_activated(move |_, _| open());
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .height_request(170)
            .build();
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["lines"])
            .visible(false)
            .build();
        root.append(&title);
        root.append(&scroll);
        Rc::new(Lines {
            root,
            title,
            list,
            scroll,
            of: RefCell::default(),
            cancel: RefCell::default(),
        })
    }

    /// The file may have changed: the next `show` reads it again.
    pub fn forget(&self) {
        self.cancel.borrow().store(true, Relaxed);
        self.of.take();
    }

    /// The lines of this file, or a hint if there is not exactly one.
    pub fn show(self: &Rc<Self>, file: Option<PathBuf>, q: &Query) {
        let of = file.map(|f| (f, q.clone()));
        if of.is_some() && *self.of.borrow() == of {
            return;
        }
        self.cancel.borrow().store(true, Relaxed);
        self.of.borrow_mut().clone_from(&of);
        let Some((path, q)) = of else {
            self.fill(&[]);
            return self.title.set_text("Select one file to see its lines");
        };
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.borrow_mut() = cancel.clone();
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (p, stop) = (path.clone(), cancel.clone());
            let read = gio::spawn_blocking(move || search::lines(&p, &q, MOST, &stop)).await;
            let Some(me) = me.upgrade().filter(|_| !cancel.load(Relaxed)) else {
                return;
            };
            let read = read.unwrap_or_else(|_| Err("Reading the file failed unexpectedly".into()));
            let (found, title) = match read {
                Ok((found, more)) => {
                    let title = heading(&path, found.len(), more);
                    (found, title)
                }
                Err(e) => (vec![], e),
            };
            me.fill(&found);
            me.title.set_text(&title);
        });
    }

    fn fill(&self, lines: &[search::Line]) {
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        self.scroll.vadjustment().set_value(0.0);
        for l in lines {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let number = gtk::Label::builder()
                .label(l.number.map_or(String::new(), |n| n.to_string()))
                .xalign(1.0)
                .width_chars(5)
                .css_classes(["number", "small"])
                .build();
            let text = gtk::Label::builder()
                .label(&l.text)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(pango::EllipsizeMode::End)
                .attributes(&marked(&l.marks))
                .build();
            row.append(&number);
            row.append(&text);
            self.list.append(&row);
        }
    }
}

/// Bold and underlined. Attributes, never markup: the text comes from a file.
pub fn marked(ranges: &[std::ops::Range<usize>]) -> pango::AttrList {
    let marks = pango::AttrList::new();
    for m in ranges {
        let mut bold = pango::AttrInt::new_weight(pango::Weight::Bold);
        let mut under = pango::AttrInt::new_underline(pango::Underline::Single);
        bold.set_start_index(m.start as u32);
        bold.set_end_index(m.end as u32);
        under.set_start_index(m.start as u32);
        under.set_end_index(m.end as u32);
        marks.insert(bold);
        marks.insert(under);
    }
    marks
}

fn heading(path: &Path, found: usize, more: bool) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match (found, more) {
        (0, _) => format!("{name} has changed: nothing in it matches any more"),
        (1, _) => format!("1 line in {name}"),
        (n, false) => format!("{} lines in {name}", number(n as u64)),
        (n, true) => format!(
            "The first {} lines in {name}, there are more",
            number(n as u64)
        ),
    }
}
