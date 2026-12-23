//! A small window with a search box and a list: Ctrl+K, Ctrl+P and the command palette use it.
use crate::{lines, look};
use gtk::{glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

pub struct Row {
    pub text: String,
    /// At the right.
    pub side: String,
    /// The bytes of `text` that were typed.
    pub marks: Vec<Range<usize>>,
}

/// Puts rows on the screen, and a line above them. False: better ones may still come.
pub type Show = Rc<dyn Fn(Vec<Row>, &str, bool)>;

/// `find` is told what was typed and shows the rows for it, at once or later, also repeatedly;
/// `go` gets the chosen one of the rows shown last.
pub fn open(
    parent: &gtk::ApplicationWindow,
    title: &str,
    hint: &str,
    cut: gtk::pango::EllipsizeMode,
    find: impl Fn(&str, &Show) + 'static,
    go: impl Fn(usize) + 'static,
) -> gtk::Window {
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
    let note = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["small", "count"])
        .visible(false)
        .build();
    boxed.append(&note);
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

    let w = win.clone();
    let go = Rc::new(move |i: i32| {
        w.close();
        go(i as usize);
    });
    // The rows for what was typed last are not there yet; Enter was pressed before there were
    // any, and takes the first when all are there; another row than the first was chosen.
    let state = Rc::new((Cell::new(false), Cell::new(false), Cell::new(false)));
    let now = Rc::new(RefCell::new(Vec::<String>::new()));
    let (l, g, st) = (list.clone(), go.clone(), state.clone());
    let show: Show = Rc::new(move |rows, words, done| {
        note.set_text(words);
        note.set_visible(!words.is_empty());
        let (late, enter, moved) = &*st;
        late.set(false);
        let old = l.selected_row().filter(|_| moved.get());
        let old = old.and_then(|r| now.borrow().get(r.index() as usize).cloned());
        let same = rows.iter().position(|r| Some(&r.text) == old.as_ref());
        while let Some(c) = l.first_child() {
            l.remove(&c);
        }
        *now.borrow_mut() = rows.iter().map(|r| r.text.clone()).collect();
        for Row { text, side, marks } in rows {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            // set_text, never markup: these can be file names.
            let main = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(cut)
                .single_line_mode(true)
                .attributes(&lines::marked(&marks))
                .build();
            main.set_text(&text);
            let side = gtk::Label::new(Some(&side));
            side.add_css_class("small");
            row.append(&main);
            row.append(&side);
            l.append(&row);
        }
        l.select_row(l.row_at_index(same.unwrap_or(0) as i32).as_ref());
        if done && enter.take() && l.selected_row().is_some() {
            g(0);
        }
    });
    let st = state.clone();
    let fill = move |q: &str| {
        st.0.set(true);
        st.1.set(false);
        st.2.set(false);
        find(q, &show);
    };
    fill("");
    // Not search_changed: that one is delayed, so a fast Enter would open the old top row.
    entry.connect_changed(move |e| fill(&e.text()));

    let (g, l, st) = (go.clone(), list.clone(), state.clone());
    entry.connect_activate(move |_| {
        // Not the row that fitted what was typed before.
        match l.selected_row().filter(|_| !st.0.get()) {
            Some(r) => g(r.index()),
            None => st.1.set(true),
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
            state.1.set(false);
            state.2.set(true);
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
    win
}
