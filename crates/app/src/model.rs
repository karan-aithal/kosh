//! A `gio::ListModel` over a `listing::Listing`. Row objects are created on demand
//! and hold nothing, so half a million files cost no half a million objects. Which file one stands
//! for is told by the position of its list item: that is right also after rows came or went.
use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use std::{
    cell::{Ref, RefCell},
    rc::Rc,
};

/// Writes into a cell what belongs to its position.
pub type Fill = Rc<dyn Fn(&gtk::ListItem)>;

/// Up to so many live changes GTK is told of each by itself.
pub const ONE_BY_ONE: usize = 20;

mod imp {
    use super::*;
    #[derive(Default)]
    pub struct RowObject;
    #[glib::object_subclass]
    impl ObjectSubclass for RowObject {
        const NAME: &'static str = "FmRow";
        type Type = super::RowObject;
    }
    impl ObjectImpl for RowObject {}

    #[derive(Default)]
    pub struct FileModel {
        pub list: RefCell<listing::Listing>,
        /// The cells that show these rows, also some that are gone.
        pub cells: RefCell<Vec<(glib::WeakRef<gtk::ListItem>, Fill)>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for FileModel {
        const NAME: &'static str = "FmModel";
        type Type = super::FileModel;
        type Interfaces = (gio::ListModel,);
    }
    impl ObjectImpl for FileModel {}
    impl ListModelImpl for FileModel {
        fn item_type(&self) -> glib::Type {
            super::RowObject::static_type()
        }
        fn n_items(&self) -> u32 {
            self.list.borrow().len() as u32
        }
        fn item(&self, i: u32) -> Option<glib::Object> {
            (i < self.n_items()).then(|| super::RowObject::new().upcast())
        }
    }
}
glib::wrapper! { pub struct RowObject(ObjectSubclass<imp::RowObject>); }
glib::wrapper! { pub struct FileModel(ObjectSubclass<imp::FileModel>) @implements gio::ListModel; }

impl RowObject {
    pub fn new() -> Self {
        glib::Object::new()
    }
}

impl FileModel {
    pub fn new() -> Self {
        glib::Object::new()
    }
    pub fn list(&self) -> Ref<'_, listing::Listing> {
        self.imp().list.borrow()
    }
    /// Swaps the whole listing. The borrow ends before GTK is told, because
    /// GTK reads the model straight away.
    pub fn replace(&self, l: listing::Listing) {
        let old = self.n_items();
        *self.imp().list.borrow_mut() = l;
        self.items_changed(0, old, self.n_items());
    }
    /// Applies live changes and tells GTK which rows appeared, vanished or changed, so selection
    /// and scroll position stay put. GTK draws every row on the screen again each time it is told
    /// something, so of many changes it hears at once, as the stretch from the first to the last.
    pub fn apply(&self, all: &[listing::Delta]) {
        use listing::Change::{Changed, Inserted, Removed};
        let at_once = if all.len() > ONE_BY_ONE { all.len() } else { 1 };
        for part in all.chunks(at_once) {
            let old = self.n_items();
            // So many rows at the start and at the end are as before.
            let (mut now, mut start, mut end) = (old, old, old);
            let mut any = false;
            for change in part
                .iter()
                .flat_map(|d| self.imp().list.borrow_mut().apply(d))
            {
                let (p, after) = match change {
                    Inserted(p) => {
                        now += 1;
                        (p as u32, now - 1 - p as u32)
                    }
                    Removed(p) => {
                        now -= 1;
                        (p as u32, now - p as u32)
                    }
                    Changed(p) => (p as u32, now - 1 - p as u32),
                };
                (start, end) = (start.min(p), end.min(after));
                any = true;
            }
            if any {
                self.items_changed(start, old - start - end, now - start - end);
            }
        }
    }
    /// Opens or closes a folder of a tree. Its own row stays, so it keeps focus and selection.
    pub fn toggle(&self, i: u32) {
        let old = self.n_items();
        if !self.imp().list.borrow_mut().toggle(i as usize) {
            return;
        }
        let new = self.n_items();
        self.items_changed(i + 1, old.saturating_sub(new), new.saturating_sub(old));
    }
    pub fn set_order(&self, order: listing::Order) {
        let n = self.n_items();
        self.imp().list.borrow_mut().set_order(order);
        self.items_changed(0, n, n);
    }
    pub fn set_view(&self, show_hidden: bool, query: &str) {
        let old = self.n_items();
        self.imp().list.borrow_mut().set_view(show_hidden, query);
        self.items_changed(0, old, self.n_items());
    }
    /// Each cell is made known here, for `refill`.
    pub fn has_cell(&self, it: &gtk::ListItem, fill: &Fill) {
        let mut cells = self.imp().cells.borrow_mut();
        // Now and then those that are gone are left out.
        if cells.len() == cells.capacity() {
            cells.retain(|c| c.0.upgrade().is_some());
            let n = cells.len().max(256);
            cells.reserve_exact(n);
        }
        cells.push((it.downgrade(), fill.clone()));
    }
    /// As `set_view`, for each letter of a filter. To make all rows on the screen anew takes GTK
    /// long. So it is only told how many there are now, and those that stay are filled again.
    /// Whoever calls this looks after the selection, which goes by position.
    pub fn refill(&self, show_hidden: bool, query: &str) {
        let old = self.n_items();
        self.imp().list.borrow_mut().set_view(show_hidden, query);
        let new = self.n_items();
        let stay = old.min(new);
        let cells: Vec<_> = {
            let cells = self.imp().cells.borrow();
            let alive = cells
                .iter()
                .filter_map(|c| Some((c.0.upgrade()?, c.1.clone())));
            alive.collect()
        };
        for (it, fill) in cells {
            if it.item().is_some() && it.position() < stay {
                fill(&it);
            }
        }
        self.items_changed(stay, old - stay, new - stay);
    }
}

mod count {
    use super::*;
    #[derive(Default)]
    pub struct Rows(pub std::cell::Cell<u32>);
    #[glib::object_subclass]
    impl ObjectSubclass for Rows {
        const NAME: &'static str = "FmRows";
        type Type = super::Rows;
        type Interfaces = (gio::ListModel,);
    }
    impl ObjectImpl for Rows {}
    impl ListModelImpl for Rows {
        fn item_type(&self) -> glib::Type {
            RowObject::static_type()
        }
        fn n_items(&self) -> u32 {
            self.0.get()
        }
        fn item(&self, i: u32) -> Option<glib::Object> {
            (i < self.0.get()).then(|| RowObject::new().upcast())
        }
    }
}
glib::wrapper! {
    /// So many rows, without saying what is in them.
    pub struct Rows(ObjectSubclass<count::Rows>) @implements gio::ListModel;
}

impl Rows {
    pub fn new() -> Self {
        glib::Object::new()
    }
    /// Rows come and go at the end, so the list stays where it was.
    pub fn set(&self, n: u32) {
        let old = self.imp().0.replace(n);
        self.items_changed(n.min(old), old.saturating_sub(n), n.saturating_sub(old));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use listing::{Delta, Listing, Order, SortBy};
    use std::rc::Rc;

    /// Somebody who only hears what GTK hears has the same list in the end, and is told once.
    #[test]
    fn what_gtk_hears_is_what_changed() {
        let mut seed = 9u64;
        let mut any = move |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for round in 0..300 {
            let model = FileModel::new();
            let mut l = Listing::default();
            for i in 0..any(80) {
                l.push(format!("n{i}").as_bytes(), any(5) == 0, any(9) as u64, 0);
            }
            l.sort_by_name();
            let by = [SortBy::Name, SortBy::Size][any(2)];
            l.set_order(Order {
                by,
                descending: any(2) == 0,
            });
            l.set_view(true, ["", "1"][any(2)]);
            model.replace(l);
            let look = |m: &FileModel| -> Vec<_> {
                let l = m.list();
                let row = |i| (l.name(i).to_vec(), l.row(i).is_dir, l.row(i).size);
                (0..l.len()).map(row).collect()
            };
            let heard = Rc::new(RefCell::new((look(&model), 0)));
            let h = heard.clone();
            // With one change at a time the rows are right at every step.
            model.connect_items_changed(move |m, at, gone, new| {
                let now = look(m);
                let (at, gone, new) = (at as usize, gone as usize, new as usize);
                let mut h = h.borrow_mut();
                let rows = now[at..at + new].to_vec();
                h.0.splice(at..at + gone, rows);
                h.1 += 1;
                assert!(h.0 == now, "round {round}");
            });
            for _ in 0..4 {
                let n = [1, 5, ONE_BY_ONE, ONE_BY_ONE + 1, 60][any(5)];
                let batch: Vec<Delta> = (0..n)
                    .map(|_| match (format!("n{}", any(120)).into_bytes(), any(2)) {
                        (name, 0) => Delta::Remove(name),
                        (name, _) => Delta::Upsert {
                            name,
                            is_dir: any(5) == 0,
                            size: any(9) as u64,
                            mtime: 0,
                        },
                    })
                    .collect();
                heard.borrow_mut().1 = 0;
                model.apply(&batch);
                assert!(heard.borrow().0 == look(&model));
                let most = if n > ONE_BY_ONE { 1 } else { n };
                assert!(heard.borrow().1 <= most);
            }
        }
    }

    /// What `refill` tells GTK adds up to the right number of rows, and the first ones stay.
    #[test]
    fn a_filter_keeps_the_rows_there_are() {
        let model = FileModel::new();
        let mut l = Listing::default();
        for i in 0..200 {
            l.push(format!("n{i}").as_bytes(), false, 0, 0);
        }
        l.sort_by_name();
        model.replace(l);
        let heard = Rc::new(RefCell::new(vec![]));
        let h = heard.clone();
        model.connect_items_changed(move |_, at, gone, new| h.borrow_mut().push((at, gone, new)));
        for (query, change) in [
            ("n1", (111, 89, 0)),
            ("n19", (11, 100, 0)),
            ("nothing", (0, 11, 0)),
            ("", (0, 0, 200)),
        ] {
            model.refill(true, query);
            assert_eq!(heard.take(), [change], "{query}");
            assert_eq!(model.n_items() as usize, model.list().len());
        }
    }
}
