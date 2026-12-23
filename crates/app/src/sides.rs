//! The folders beside the open one in the columns view: those above it on the left, the
//! selected one on the right. The open folder itself is the usual list of the pane.
use crate::{
    model::FileModel,
    pane::{name_cells, next_frame, row_under},
};
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use listing::{Delta, Listing, Order};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{atomic::AtomicBool, atomic::Ordering, Arc},
};

pub const WIDTH: i32 = 220;

/// What is shown of a folder, and in which order.
#[derive(Clone, Copy, PartialEq)]
pub struct Shape {
    pub order: Order,
    pub hidden: bool,
    pub mixed: bool,
}

pub struct Side {
    pub dir: PathBuf,
    pub root: gtk::ScrolledWindow,
    list: gtk::ListView,
    model: FileModel,
    sel: gtk::SingleSelection,
    /// The name that stays selected: the way down to the open folder.
    marked: RefCell<Option<Vec<u8>>>,
    shape: Shape,
    cancel: Arc<AtomicBool>,
    watch: RefCell<Option<listing::Watch>>,
    /// A folder that changed completely is read again, but not again and again.
    reading: Cell<bool>,
}

impl Drop for Side {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Side {
    /// `go` gets the name that was clicked.
    pub fn new(dir: &Path, shape: Shape, go: impl Fn(&Path, Vec<u8>) + 'static) -> Rc<Side> {
        let model = FileModel::new();
        let sel = gtk::SingleSelection::builder()
            .model(&model)
            .autoselect(false)
            .can_unselect(true)
            .build();
        // The keyboard stays in the open folder; Left and Right change which one that is.
        let list = gtk::ListView::builder()
            .model(&sel)
            .factory(&name_cells(&model))
            .can_focus(false)
            .build();
        let root = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(WIDTH)
            .css_classes(["files", "side"])
            .build();
        let side = Rc::new(Side {
            dir: dir.to_owned(),
            root,
            list,
            model,
            sel,
            marked: RefCell::default(),
            shape,
            cancel: Arc::default(),
            watch: RefCell::default(),
            reading: Cell::new(false),
        });
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(&side);
        click.connect_released(move |_, _, x, y| {
            let Some(s) = weak.upgrade() else { return };
            let Some((i, _)) = row_under(s.list.upcast_ref(), x, y) else {
                return;
            };
            let name = {
                let l = s.model.list();
                ((i as usize) < l.len()).then(|| l.name(i as usize).to_vec())
            };
            if let Some(name) = name {
                go(&s.dir, name);
            }
        });
        side.list.add_controller(click);
        side.read();
        side
    }

    pub fn is(&self, dir: &Path, shape: Shape) -> bool {
        self.dir == dir && self.shape == shape
    }

    pub fn mark(self: &Rc<Self>, name: Option<Vec<u8>>) {
        if self.marked.replace(name.clone()) != name {
            self.show_mark(true);
        }
    }

    fn show_mark(self: &Rc<Self>, scroll: bool) {
        let at = self
            .marked
            .borrow()
            .as_ref()
            .and_then(|n| self.model.list().position_of(n));
        let at = at.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32);
        self.sel.set_selected(at);
        if scroll && at != gtk::INVALID_LIST_POSITION {
            let list = self.list.clone();
            glib::spawn_future_local(async move {
                next_frame(&list).await; // it has no height before
                let _ = list.activate_action("list.scroll-to-item", Some(&at.to_variant()));
            });
        }
    }

    fn read(self: &Rc<Self>) {
        if self.reading.replace(true) {
            return;
        }
        let (dir, cancel, shape) = (self.dir.clone(), self.cancel.clone(), self.shape);
        let (tx, mut rx) = futures_channel::mpsc::unbounded::<Vec<Delta>>();
        let work = gio::spawn_blocking(move || {
            // First the watch, so nothing is missed in between.
            let far = remote::split(&dir).is_some();
            let watch = (!far).then(|| listing::watch(&dir, move |b| tx.unbounded_send(b).is_ok()));
            let mut l = Listing::default();
            if far {
                remote::read(&dir, &cancel, |all| {
                    l = all;
                    true
                })?;
            } else {
                l = listing::read(&dir, &cancel)?.unwrap_or_default();
            }
            if shape.mixed {
                l.mix_folders();
            }
            l.set_order(shape.order);
            l.set_view(shape.hidden, "");
            std::io::Result::Ok((l, watch.and_then(Result::ok)))
        });
        let weak: Weak<Side> = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = work.await;
            {
                let Some(s) = weak.upgrade() else { return };
                s.reading.set(false);
                match found {
                    Ok(Ok((l, watch))) => {
                        let empty = l.is_empty();
                        s.model.replace(l);
                        *s.watch.borrow_mut() = watch;
                        s.show_mark(true);
                        s.note(empty.then_some("Nothing to show"));
                    }
                    Ok(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                        return s.note(Some("No permission"));
                    }
                    _ => {
                        s.model.replace(Listing::default());
                        return s.note(Some("This folder could not be read"));
                    }
                }
            }
            while let Some(batch) = rx.next().await {
                let Some(s) = weak.upgrade() else { return };
                if batch.contains(&Delta::Reload) {
                    *s.watch.borrow_mut() = None;
                    return s.read();
                }
                batch.iter().for_each(|d| s.model.apply(d));
                s.show_mark(false);
                s.note(s.model.list().is_empty().then_some("Nothing to show"));
            }
        });
    }

    /// Words instead of the list, or the list again.
    fn note(&self, text: Option<&str>) {
        match text {
            Some(t) => {
                let l = gtk::Label::builder()
                    .label(t)
                    .wrap(true)
                    .css_classes(["note"])
                    .build();
                self.root.set_child(Some(&l));
            }
            None if self.list.parent().is_none() => self.root.set_child(Some(&self.list)),
            None => {}
        }
    }
}
