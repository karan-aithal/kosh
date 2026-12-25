//! The pages of a PDF file, one below the other. Only those near what is seen are drawn, by the
//! worker, one at a time; those far away are forgotten again.
use super::{open, texture};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
};

/// More are not offered.
pub const MOST: usize = 2000;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Empty,
    There,
    /// It could not be drawn, and is not tried again.
    Bad,
}

struct Sheet {
    look: gtk::Picture,
    state: Cell<State>,
}

struct Doc {
    path: PathBuf,
    side: u16,
    sheets: Vec<Sheet>,
    stop: Arc<AtomicBool>,
}
impl Drop for Doc {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

type Told = Box<dyn Fn(usize)>;

pub struct Pages {
    pub root: gtk::ScrolledWindow,
    column: gtk::Box,
    doc: RefCell<Option<Rc<Doc>>>,
    busy: Cell<bool>,
    /// Told which page is in the middle, from 1.
    pub on_page: RefCell<Option<Told>>,
}

impl Pages {
    pub fn new() -> Rc<Pages> {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 8);
        // As high as the pages are at this width, not as low as they could be.
        let port = gtk::Viewport::builder()
            .child(&column)
            .vscroll_policy(gtk::ScrollablePolicy::Natural)
            .build();
        let root = gtk::ScrolledWindow::builder()
            .child(&port)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vexpand(true)
            .build();
        let p = Rc::new(Pages {
            root,
            column,
            doc: RefCell::default(),
            busy: Cell::default(),
            on_page: RefCell::default(),
        });
        let adj = p.root.vadjustment();
        let w = Rc::downgrade(&p);
        let moved = move |_: &gtk::Adjustment| {
            // Not now: the pages may be in the middle of finding their places.
            let w = w.clone();
            glib::idle_add_local_once(move || {
                if let Some(p) = w.upgrade() {
                    p.look();
                }
            });
        };
        adj.connect_value_changed(moved.clone());
        adj.connect_changed(moved);
        p
    }

    pub fn close(&self) {
        self.doc.take();
        while let Some(c) = self.column.first_child() {
            self.column.remove(&c);
        }
    }

    /// With the first page, that is there already.
    pub fn open(self: &Rc<Self>, path: PathBuf, side: u16, first: &gdk::Texture, count: usize) {
        self.close();
        // Until a page is there, it is taken to be like the first.
        let blank = gdk::Paintable::new_empty(first.width(), first.height());
        let sheet = |i: usize| {
            let look = gtk::Picture::builder()
                .can_shrink(true)
                .css_classes(["sheet"])
                .alternative_text(format!("Page {}", i + 1))
                .build();
            look.set_paintable(Some(if i == 0 { first.upcast_ref() } else { &blank }));
            self.column.append(&look);
            let state = if i == 0 { State::There } else { State::Empty };
            Sheet {
                look,
                state: Cell::new(state),
            }
        };
        let sheets = (0..count.min(MOST)).map(sheet).collect();
        self.doc.replace(Some(Rc::new(Doc {
            path,
            side,
            sheets,
            stop: Arc::default(),
        })));
        self.root.vadjustment().set_value(0.0);
        // As soon as they have their places. The position alone may stay as it was.
        let w = Rc::downgrade(self);
        self.root.add_tick_callback(move |_, _| {
            let Some(p) = w.upgrade() else {
                return glib::ControlFlow::Break;
            };
            match p.look() {
                true => glib::ControlFlow::Break,
                false => glib::ControlFlow::Continue,
            }
        });
    }

    /// False if it is too early for that.
    fn look(self: &Rc<Self>) -> bool {
        let Some(doc) = self.doc.borrow().clone() else {
            return true;
        };
        let adj = self.root.vadjustment();
        let (top, high) = (adj.value(), adj.page_size());
        // Top and bottom of a page, if it has a place yet.
        let place = |s: &Sheet| {
            let b = s.look.compute_bounds(&self.column)?;
            let (y, h) = (f64::from(b.y()), f64::from(b.height()));
            (h > 1.0).then_some((y, y + h))
        };
        if high < 1.0 || place(&doc.sheets[0]).is_none() {
            return false;
        }
        // The pages of which something is so near.
        let near = |far: f64| {
            let (from, to) = (top - far * high, top + (1.0 + far) * high);
            let first = doc
                .sheets
                .partition_point(|s| place(s).is_some_and(|p| p.1 <= from));
            let end = doc
                .sheets
                .partition_point(|s| place(s).is_some_and(|p| p.0 < to));
            first..end.max(first)
        };
        let middle = top + high / 2.0;
        let at = doc
            .sheets
            .partition_point(|s| place(s).is_some_and(|p| p.1 < middle));
        if let Some(f) = &*self.on_page.borrow() {
            f(at.min(doc.sheets.len() - 1) + 1);
        }
        let keep = near(3.0);
        for (i, s) in doc.sheets.iter().enumerate() {
            if s.state.get() == State::There && !keep.contains(&i) {
                let size = s.look.paintable();
                let size = size.map(|p| (p.intrinsic_width(), p.intrinsic_height()));
                let (w, h) = size.unwrap_or((1, 1));
                s.look.set_paintable(Some(&gdk::Paintable::new_empty(w, h)));
                s.state.set(State::Empty);
            }
        }
        let empty = |i: &usize| {
            doc.sheets
                .get(*i)
                .is_some_and(|s| s.state.get() == State::Empty)
        };
        // First what is seen, then what comes next, then what was before.
        let want = near(0.0).chain(near(1.0).rev()).find(empty);
        if let (Some(i), false) = (want, self.busy.get()) {
            self.draw(doc.clone(), i);
        }
        true
    }

    fn draw(self: &Rc<Self>, doc: Rc<Doc>, i: usize) {
        self.busy.set(true);
        let (path, side, stop) = (doc.path.clone(), doc.side, doc.stop.clone());
        let (doc, w) = (Rc::downgrade(&doc), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            let work = move || {
                let worker = worker::beside().unwrap_or_default();
                let file = open(&path).ok()?;
                let p = worker::page(&worker, file, i as u32, side, &|| stop.load(Relaxed));
                Some(texture(p.ok()?.0))
            };
            let drawn = gio::spawn_blocking(work).await.ok().flatten();
            let Some(p) = w.upgrade() else { return };
            p.busy.set(false);
            if let Some(s) = doc.upgrade().as_ref().and_then(|d| d.sheets.get(i)) {
                s.state.set(match &drawn {
                    Some(_) => State::There,
                    None => State::Bad,
                });
                match &drawn {
                    Some(t) => s.look.set_paintable(Some(t)),
                    None => {
                        s.look.add_css_class("bad");
                        s.look
                            .set_tooltip_text(Some("This page could not be drawn"));
                    }
                }
            }
            p.look();
        });
    }
}
