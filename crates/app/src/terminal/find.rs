//! The line below a terminal that searches in it.
use super::View;
use crate::look;
use gtk::{gdk, glib, prelude::*};
use term::Find;

/// Made with the terminal, shown by `open`.
pub fn bar(view: &View) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.add_css_class("find");
    bar.set_visible(false);
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Find in the terminal")
        .width_chars(28)
        .build();
    look::spoken(&entry, "Find in the terminal");
    let older = look::button("fm-arrow-up-symbolic", "Older (Enter)", "");
    let newer = look::button("fm-arrow-down-symbolic", "Newer (Shift+Enter)", "");
    let none = gtk::Label::new(None);
    none.add_css_class("dim-label");
    none.set_hexpand(true);
    none.set_xalign(0.0);
    let close = look::button("fm-x-symbolic", "Close the search (Escape)", "");
    for w in [
        entry.upcast_ref::<gtk::Widget>(),
        older.upcast_ref(),
        newer.upcast_ref(),
        none.upcast_ref(),
        close.upcast_ref(),
    ] {
        bar.append(w);
    }

    let (v, e) = (view.downgrade(), entry.downgrade());
    let find = move |how: Find| {
        let (Some(v), Some(e), none) = (v.upgrade(), e.upgrade(), none.clone()) else {
            return;
        };
        glib::spawn_future_local(async move {
            let found = v.find(e.text().into(), how).await;
            none.set_text(if found { "" } else { "Not found" });
        });
    };
    let f = find.clone();
    entry.connect_search_changed(move |_| f(Find::Here));
    let f = find.clone();
    older.connect_clicked(move |_| f(Find::Older));
    let f = find.clone();
    newer.connect_clicked(move |_| f(Find::Newer));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, state| {
        if !matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
            return glib::Propagation::Proceed;
        }
        find(match state.contains(gdk::ModifierType::SHIFT_MASK) {
            true => Find::Newer,
            false => Find::Older,
        });
        glib::Propagation::Stop
    });
    entry.add_controller(keys);

    // What was found stays marked, to be copied.
    let (v, b) = (view.downgrade(), bar.downgrade());
    let shut = move || {
        if let (Some(v), Some(b)) = (v.upgrade(), b.upgrade()) {
            v.grab_focus();
            b.set_visible(false);
        }
    };
    let s = shut.clone();
    close.connect_clicked(move |_| s());
    entry.connect_stop_search(move |_| shut());
    bar
}

pub fn open(view: &View) {
    if let Some(bar) = view.parent().and_then(|p| p.next_sibling()) {
        bar.set_visible(true);
        bar.child_focus(gtk::DirectionType::TabForward);
    }
}
