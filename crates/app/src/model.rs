//! A `gio::ListModel` over a `listing::Listing`. Row objects are created on demand
//! and hold nothing, so half a million files cost no half a million objects. Which file one stands
//! for is told by the position of its list item: that is right also after rows came or went.
use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use std::cell::{Ref, RefCell};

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
    /// Applies one live change and tells GTK exactly which row appeared,
    /// vanished or changed, so selection and scroll position stay put.
    pub fn apply(&self, d: &listing::Delta) {
        use listing::Change::{Changed, Inserted, Removed};
        let old = self.n_items();
        let changes = self.imp().list.borrow_mut().apply(d);
        match changes.as_slice() {
            [] => {}
            [Inserted(p)] => self.items_changed(*p as u32, 0, 1),
            [Removed(p)] => self.items_changed(*p as u32, 1, 0),
            [Changed(p)] => self.items_changed(*p as u32, 1, 1),
            // One row moved: GTK must not see a half state, so report the stretch between.
            [Removed(a), Inserted(b)] => {
                let (lo, n) = (*a.min(b) as u32, a.abs_diff(*b) as u32 + 1);
                self.items_changed(lo, n, n);
            }
            _ => self.items_changed(0, old, self.n_items()),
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
