//! A `gio::ListModel` over a `listing::Listing`. Row objects are created on demand
//! and hold only an index, so half a million files cost no half a million objects.
use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use std::cell::{Cell, Ref, RefCell};

mod imp {
    use super::*;
    #[derive(Default)]
    pub struct RowObject {
        pub index: Cell<u32>,
    }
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
            (i < self.n_items()).then(|| {
                let o: super::RowObject = glib::Object::new();
                o.imp().index.set(i);
                o.upcast()
            })
        }
    }
}
glib::wrapper! { pub struct RowObject(ObjectSubclass<imp::RowObject>); }
glib::wrapper! { pub struct FileModel(ObjectSubclass<imp::FileModel>) @implements gio::ListModel; }

impl RowObject {
    pub fn new() -> Self {
        glib::Object::new()
    }
    pub fn index(&self) -> usize {
        self.imp().index.get() as usize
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
    /// Merges a sorted batch of a folder that is still being read.
    pub fn merge(&self, b: listing::Listing) {
        let old = self.n_items();
        self.imp().list.borrow_mut().merge(b);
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
