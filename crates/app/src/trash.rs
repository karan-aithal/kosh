//! The window with everything in the trash of every drive.
use crate::{look, pane, plain, App};
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use ops::{Kind, Trashed};
use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    collections::HashSet,
    path::PathBuf,
    rc::Rc,
};

/// The open trash window, if there is one.
#[derive(Default)]
pub struct Shown(RefCell<Option<Rc<View>>>);

impl Shown {
    pub fn refresh(&self) {
        let view = self.0.borrow().clone();
        if let Some(v) = view {
            v.fill();
        }
    }
}

struct View {
    win: gtk::Window,
    list: gtk::ColumnView,
    items: gio::ListStore,
    sel: gtk::MultiSelection,
    foot: gtk::Label,
    restore: gtk::Button,
    delete: gtk::Button,
    empty: gtk::Button,
    /// Which reading is the latest one, and whether it is still going on.
    round: Cell<u32>,
    reading: Cell<bool>,
    /// Trash folders that could not be used, and why.
    refused: RefCell<Vec<String>>,
}

fn item(o: &glib::Object) -> std::cell::Ref<'_, Trashed> {
    // Only `fill` puts things in the list.
    o.downcast_ref::<glib::BoxedAnyObject>().unwrap().borrow()
}

fn name(t: &Trashed) -> &std::ffi::OsStr {
    // In the trash itself a second "a.txt" is called "a.txt.1".
    let p = t.original.as_ref().unwrap_or(&t.path);
    p.file_name().unwrap_or_default()
}

fn folder(t: &Trashed) -> String {
    let dir = t.original.as_ref().and_then(|p| p.parent());
    dir.map_or("Not known".into(), |p| p.to_string_lossy().into_owned())
}

type Text = fn(&Trashed) -> String;
type Compare = fn(&Trashed, &Trashed) -> Ordering;

fn column(title: &str, width: i32, text: Text, cmp: Compare) -> gtk::ColumnViewColumn {
    let named = title == "Name";
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(move |_, it| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if named {
            b.append(&look::icon(""));
        }
        b.append(
            &gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(if named {
                    vec![]
                } else {
                    vec!["number", "note"]
                })
                .build(),
        );
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        it.set_child(Some(&b));
        // The row takes the click. A cell that took it too would undo it, with Ctrl held.
        it.set_selectable(false);
    });
    f.connect_bind(move |_, it| {
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(o), Some(b)) = (it.item(), it.child()) else {
            return;
        };
        let t = item(&o);
        if let Some(img) = b.first_child().and_downcast::<gtk::Image>() {
            let icon = listing::kind(name(&t).as_encoded_bytes(), t.is_dir).1;
            img.set_icon_name(Some(icon));
            img.set_css_classes(&["kind", icon]);
        }
        if let Some(l) = b.last_child().and_downcast::<gtk::Label>() {
            l.set_text(&text(&t)); // never markup: names are untrusted
        }
    });
    let c = gtk::ColumnViewColumn::new(Some(title), Some(f));
    c.set_sorter(Some(&gtk::CustomSorter::new(move |a, b| {
        cmp(&item(a), &item(b)).into()
    })));
    c.set_resizable(true);
    if width > 0 {
        c.set_fixed_width(width);
    } else {
        c.set_expand(true);
    }
    c
}

impl View {
    /// Reads every trash again. The rows appear drive by drive.
    fn fill(self: &Rc<Self>) {
        let round = self.round.get() + 1;
        self.round.set(round);
        self.reading.set(true);
        self.refused.borrow_mut().clear();
        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        // A thread of its own: a dead network drive may keep it waiting for ever.
        std::thread::spawn(move || {
            ops::trashed(&ops::TrashCfg::for_user(), |part| {
                tx.unbounded_send(part).is_ok()
            });
        });
        let mut kept: HashSet<PathBuf> = self.chosen().into_iter().collect();
        let v = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut first = true;
            loop {
                let part = rx.next().await;
                let Some(v) = v.upgrade().filter(|v| v.round.get() == round) else {
                    return;
                };
                if std::mem::take(&mut first) {
                    v.items.remove_all();
                }
                match part {
                    Some(Ok(new)) => {
                        let new: Vec<_> = new.into_iter().map(glib::BoxedAnyObject::new).collect();
                        v.items.extend_from_slice(&new);
                    }
                    Some(Err(why)) => v.refused.borrow_mut().push(why),
                    None => {
                        v.reading.set(false);
                        for i in 0..v.sel.n_items() {
                            let o = v.sel.item(i);
                            if !kept.is_empty() && o.is_some_and(|o| kept.remove(&item(&o).path)) {
                                v.sel.select_item(i, false);
                            }
                        }
                        v.update();
                        // Rows can take the focus only once they are drawn.
                        pane::next_frame(&v.list).await;
                        v.focus();
                        return;
                    }
                }
                v.update();
            }
        });
    }

    /// The keys work on the inner list, not on the widget around it.
    fn focus(&self) {
        let rows = self.list.last_child();
        if let Some(rows) = rows.filter(|r| !pane::has_focus_inside(r)) {
            rows.grab_focus();
        }
    }

    fn chosen(&self) -> Vec<PathBuf> {
        let s = self.sel.selection();
        let rows = (0..s.size() as u32).filter_map(|n| self.sel.item(s.nth(n)));
        rows.map(|o| item(&o).path.clone()).collect()
    }

    fn update(&self) {
        let (all, some) = (self.items.n_items(), self.sel.selection().size());
        self.restore.set_sensitive(some > 0);
        self.delete.set_sensitive(some > 0);
        self.empty.set_sensitive(all > 0 && !self.reading.get());
        let mut s = match (all, self.reading.get()) {
            (0, false) => "The trash is empty".into(),
            _ => format!("{all} items"),
        };
        if some > 0 {
            s += &format!(", {some} selected");
        }
        if self.reading.get() {
            s += ", still looking";
        }
        for r in self.refused.borrow().iter() {
            s += &format!("\nNot shown: {r}");
        }
        self.foot.set_text(&s);
    }

    /// Asks, then deletes these for good.
    fn purge(&self, app: &Rc<App>, items: Vec<PathBuf>) {
        if !items.is_empty() {
            let title = match items.as_slice() {
                [_] => "Delete this item permanently?".into(),
                all => format!("Delete {} items permanently?", all.len()),
            };
            app.ask_delete(&self.win, &title, "It can't be undone.", Kind::Purge, items);
        }
    }
}

pub fn open(app: &Rc<App>) {
    let open = app.trash.0.borrow().clone();
    if let Some(v) = open {
        v.fill();
        return v.win.present();
    }
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Trash")
        .default_width(860)
        .default_height(520)
        .build();
    let items = gio::ListStore::new::<glib::BoxedAnyObject>();
    let sorted = gtk::SortListModel::new(Some(items.clone()), None::<gtk::Sorter>);
    let sel = gtk::MultiSelection::new(Some(sorted.clone()));
    let list = gtk::ColumnView::builder()
        .model(&sel)
        .css_classes(["files"])
        .build();
    look::spoken(&list, "Items in the trash");
    let deleted = column(
        "Deleted",
        150,
        |t| t.deleted.get(..16).unwrap_or(&t.deleted).replace('T', " "),
        |a, b| a.deleted.cmp(&b.deleted),
    );
    for c in [
        &column(
            "Name",
            0,
            |t| name(t).to_string_lossy().into_owned(),
            |a, b| listing::natural_cmp(name(a).as_encoded_bytes(), name(b).as_encoded_bytes()),
        ),
        &column("Was in", 270, folder, |a, b| folder(a).cmp(&folder(b))),
        &deleted,
        &column(
            "Size",
            90,
            |t| {
                if t.is_dir {
                    String::new()
                } else {
                    glib::format_size(t.size).into()
                }
            },
            |a, b| {
                let size = |t: &Trashed| (!t.is_dir).then_some(t.size);
                size(a).cmp(&size(b))
            },
        ),
    ] {
        list.append_column(c);
    }
    sorted.set_sorter(list.sorter().as_ref());

    let button = |text: &str| gtk::Button::builder().label(text).build();
    let foot = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .css_classes(["foot"])
        .build();
    let v = Rc::new(View {
        win: win.clone(),
        list: list.clone(),
        items,
        sel,
        foot,
        restore: button("Restore"),
        delete: button("Delete permanently…"),
        empty: button("Empty trash…"),
        round: Cell::new(0),
        reading: Cell::new(false),
        refused: RefCell::default(),
    });
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    tools.set_margin_top(8);
    tools.set_margin_bottom(8);
    tools.set_margin_start(12);
    tools.set_margin_end(12);
    v.empty.set_hexpand(true);
    v.empty.set_halign(gtk::Align::End);
    for b in [&v.restore, &v.delete, &v.empty] {
        tools.append(b);
    }
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.append(&tools);
    page.append(
        &gtk::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .build(),
    );
    page.append(&v.foot);
    win.set_child(Some(&page));

    let w = Rc::downgrade(&v);
    v.sel.connect_selection_changed(move |_, _, _| {
        if let Some(v) = w.upgrade() {
            v.update();
        }
    });
    let on = |b: &gtk::Button, f: fn(&Rc<View>, &Rc<App>)| {
        let (v, app) = (Rc::downgrade(&v), Rc::downgrade(app));
        b.connect_clicked(move |_| {
            if let (Some(v), Some(a)) = (v.upgrade(), app.upgrade()) {
                f(&v, &a);
            }
        });
    };
    on(&v.restore, |v, a| {
        a.enqueue(Kind::Restore, plain(v.chosen()), PathBuf::new());
    });
    on(&v.delete, |v, a| v.purge(a, v.chosen()));
    on(&v.empty, |v, a| {
        // What the window shows, not what may have been added since.
        let all = v.items.iter::<glib::Object>().flatten();
        v.purge(a, all.map(|o| item(&o).path.clone()).collect());
    });
    let keys = gtk::EventControllerKey::new();
    let (w, a) = (Rc::downgrade(&v), Rc::downgrade(app));
    keys.connect_key_pressed(move |_, key, _, _| {
        let (Some(v), Some(a)) = (w.upgrade(), a.upgrade()) else {
            return glib::Propagation::Proceed;
        };
        match key {
            gtk::gdk::Key::Escape => v.win.close(),
            gtk::gdk::Key::Delete => v.purge(&a, v.chosen()),
            gtk::gdk::Key::F5 => v.fill(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
    let a = Rc::downgrade(app);
    win.connect_close_request(move |_| {
        if let Some(a) = a.upgrade() {
            a.trash.0.take();
        }
        glib::Propagation::Proceed
    });
    list.sort_by_column(Some(&deleted), gtk::SortType::Descending);
    v.update();
    v.fill();
    *app.trash.0.borrow_mut() = Some(v);
    win.present();
}
