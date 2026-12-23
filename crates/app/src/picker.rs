//! A small window with a search box and a list: Ctrl+K and the command palette use it.
use crate::look;
use gtk::{glib, prelude::*};
use std::rc::Rc;

/// `find` gives the rows for a query (text, and a note at the right); `go` gets the chosen row
/// of the last `find`.
pub fn open(
    parent: &gtk::ApplicationWindow,
    title: &str,
    hint: &str,
    cut: gtk::pango::EllipsizeMode,
    find: impl Fn(&str) -> Vec<(String, String)> + 'static,
    go: impl Fn(usize) + 'static,
) {
    let win = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(title)
        .default_width(560)
        .default_height(380)
        .build();
    let entry = gtk::SearchEntry::new();
    look::name(&entry, hint);
    let list = gtk::ListBox::new();
    list.add_css_class("picker");
    look::spoken(&list, "Results");
    let boxed = gtk::Box::new(gtk::Orientation::Vertical, 6);
    boxed.set_margin_top(8);
    boxed.set_margin_bottom(8);
    boxed.set_margin_start(8);
    boxed.set_margin_end(8);
    boxed.append(&entry);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .build();
    boxed.append(&scroll);
    win.set_child(Some(&boxed));

    // The cursor stays in the entry, so its name says which result Enter would take.
    let (e, hint) = (entry.clone(), hint.to_owned());
    list.connect_row_selected(move |_, r| {
        let words = r.and_then(|r| r.child()?.first_child().and_downcast::<gtk::Label>());
        look::spoken(
            &e,
            &words.map_or_else(|| format!("{hint}. Nothing found"), |w| w.text().into()),
        );
    });

    let l = list.clone();
    let fill = move |q: &str| {
        while let Some(c) = l.first_child() {
            l.remove(&c);
        }
        for (text, note) in find(q) {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            // set_text, never markup: these can be file names.
            let main = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(cut)
                .build();
            main.set_text(&text);
            let side = gtk::Label::new(Some(&note));
            side.add_css_class("small");
            row.append(&main);
            row.append(&side);
            l.append(&row);
        }
        l.select_row(l.row_at_index(0).as_ref());
    };
    fill("");
    // Not search_changed: that one is delayed, so a fast Enter would open the old top row.
    entry.connect_changed(move |e| fill(&e.text()));

    let w = win.clone();
    let go = Rc::new(move |i: i32| {
        w.close();
        go(i as usize);
    });
    let (g, l) = (go.clone(), list.clone());
    entry.connect_activate(move |_| {
        if let Some(r) = l.selected_row() {
            g(r.index());
        }
    });
    list.connect_row_activated(move |_, r| go(r.index()));
    let w = win.clone();
    entry.connect_stop_search(move |_| w.close());
    // Up and Down move through the results while the cursor stays in the entry.
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        let step = match key {
            gtk::gdk::Key::Down => 1,
            gtk::gdk::Key::Up => -1,
            _ => return glib::Propagation::Proceed,
        };
        let i = list.selected_row().map_or(0, |r| r.index());
        if let Some(r) = list.row_at_index((i + step).max(0)) {
            list.select_row(Some(&r));
            // The cursor stays in the entry, so the list does not scroll by itself.
            if let Some((_, y)) = r.translate_coordinates(&list, 0.0, 0.0) {
                scroll
                    .vadjustment()
                    .clamp_page(y, y + f64::from(r.height()));
            }
        }
        glib::Propagation::Stop
    });
    entry.add_controller(keys);
    win.present();
    entry.grab_focus();
}
