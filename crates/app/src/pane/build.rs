//! Puts a pane together: its widgets, and what happens when they are used.
use super::*;

impl Pane {
    pub fn new(start: &Path, orders: Rc<Orders>) -> Pane {
        let model = FileModel::new();
        let sel = gtk::MultiSelection::new(Some(model.clone()));
        let (view, clicked) = list(&model, &sel);
        let pictures = Pictures::default();
        let grid = gtk::GridView::builder()
            .factory(&tiles(&model, &pictures))
            .css_classes(["tiles"])
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .focusable(true)
            .build();

        let back_btn = look::button("fm-arrow-left-symbolic", "Back", "");
        let fwd_btn = look::button("fm-arrow-right-symbolic", "Forward", "");
        let up_btn = look::button("fm-arrow-up-symbolic", "Parent folder", "");
        let star = look::button("fm-star-symbolic", "Bookmark this folder", "win.bookmark");
        star.add_css_class("star");
        let addr = gtk::Entry::builder().hexpand(true).build();
        look::name(&addr, "Address");
        let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let crumb_scroll = gtk::ScrolledWindow::builder()
            .child(&crumbs)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .build();
        crumb_scroll.set_tooltip_text(Some("Click the empty part to type an address"));
        // A long path shows its end, which is where you are.
        crumb_scroll
            .hadjustment()
            .connect_changed(|a| a.set_value(a.upper()));
        let place = gtk::Stack::new();
        let path_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        path_box.add_css_class("crumbs");
        path_box.append(&crumb_scroll);
        path_box.append(&star);
        place.add_named(&path_box, Some("crumbs"));
        place.add_named(&addr, Some("entry"));
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.set_hexpand(true);
        for w in [
            back_btn.upcast_ref::<gtk::Widget>(),
            fwd_btn.upcast_ref(),
            up_btn.upcast_ref(),
            place.upcast_ref(),
        ] {
            bar.append(w);
        }
        let search = gtk::SearchEntry::new();
        look::name(&search, "Filter this folder");
        let search_bar = gtk::SearchBar::new();
        search_bar.set_child(Some(&search));
        search_bar.connect_entry(&search);
        search_bar.set_key_capture_widget(Some(&view));

        let state_title = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["state-title"])
            .build();
        let state_button = gtk::Button::builder().halign(gtk::Align::Center).build();
        let state_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        state_box.append(&state_title);
        state_box.append(&state_button);
        let over = gtk::Overlay::new();
        over.set_child(Some(&scroll));
        over.add_overlay(&state_box);
        over.set_hexpand(true);
        let (above, below) = (gtk::Box::default(), gtk::Box::default());
        below.add_css_class("below");
        // Now, not later: GTK does not notice a new width of something hidden.
        below.set_size_request(sides::WIDTH, -1);
        let across = gtk::Box::default();
        across.append(&above);
        across.append(&over);
        across.append(&below);
        let frame = gtk::ScrolledWindow::builder()
            .child(&across)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("pane");
        // Scrolls where there is no room, or two panes would push the preview out of the window.
        let tools = gtk::ScrolledWindow::builder()
            .child(&toolbar())
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        root.append(&tools);
        root.append(&search_bar);
        let old = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let reconnect = gtk::Button::with_label("Reconnect");
        let old_bar = gtk::Box::builder()
            .spacing(12)
            .css_classes(["old"])
            .visible(false)
            .build();
        old_bar.append(&old);
        old_bar.append(&reconnect);
        root.append(&old_bar);
        root.append(&frame);
        let foot = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        let not_live = gtk::Label::builder()
            .label("Not updating by itself, F5 refreshes")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .visible(false)
            .build();
        let foot_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        foot_box.add_css_class("foot");
        foot_box.append(&foot);
        foot_box.append(&not_live);
        root.append(&foot_box);

        let pane = Pane(Rc::new(Inner {
            root,
            bar,
            tab: gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .width_chars(8)
                .max_width_chars(20)
                .build(),
            place,
            crumbs,
            star,
            foot,
            not_live,
            old_bar,
            old,
            read_at: RefCell::default(),
            free: Cell::new(None),
            pressed: RefCell::default(),
            pressed_at: Cell::new(None),
            adding: Cell::new(false),
            dropping: glib::WeakRef::new(),
            state_box,
            state_title,
            state_button: state_button.clone(),
            trouble: RefCell::default(),
            counting: Cell::new(false),
            slow: Cell::new(false),
            view: view.clone(),
            grid: grid.clone(),
            shown_as: Cell::default(),
            usual_view: Cell::default(),
            pictures,
            pictures_due: Cell::new(None),
            pictures_stop: RefCell::default(),
            frame,
            above,
            below,
            sides: RefCell::default(),
            arrival: RefCell::default(),
            scroll,
            model,
            sel,
            addr: addr.clone(),
            typing: std::cell::OnceCell::new(),
            as_tree: Arc::default(),
            find: std::cell::OnceCell::new(),
            lines: std::cell::OnceCell::new(),
            search_bar,
            back_btn: back_btn.clone(),
            fwd_btn: fwd_btn.clone(),
            orders,
            setting_arrow: Cell::new(false),
            state: RefCell::new(State {
                path: start.to_owned(),
                visited: vec![Place {
                    dir: start.to_owned(),
                    ..Place::default()
                }],
                at: 0,
                going: None,
                hidden: false,
                mixed: false,
                query: String::new(),
                search: None,
                results: None,
                order: Order::default(),
                cancel: Arc::new(AtomicBool::new(false)),
                generation: 0,
                shown_addr: String::new(),
            }),
            on_change: RefCell::new(None),
            on_message: RefCell::new(None),
            on_select: RefCell::new(None),
            on_offline: RefCell::default(),
            on_far: RefCell::default(),
            busy: Cell::new(false),
            first_rows: Cell::new(None),
            first_painted: Cell::new(None),
            watch: RefCell::new(None),
            live: Cell::new(false),
        }));

        pane.add_find();

        pane.connect_size();
        pane.connect_keys();
        pane.connect_list(&clicked);
        pane.connect_address(&crumb_scroll);
        let p = pane.clone();
        reconnect.connect_clicked(move |_| p.offline(&p.path()));
        let p = pane.clone();
        up_btn.connect_clicked(move |_| p.up());
        let p = pane.clone();
        // Not `search_changed`: that waits for 150 ms after each key.
        search.connect_changed(move |s| p.set_query(&s.text()));
        let p = pane.clone();
        search.connect_stop_search(move |_| {
            p.0.search_bar.set_search_mode(false);
            p.focus_list();
        });
        pane.update_buttons();
        pane
    }

    /// What depends on the size and on how far it is scrolled.
    fn connect_size(&self) {
        // Later, because this runs in the middle of laying out.
        let weak = Rc::downgrade(&self.0);
        let fit = move || {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(p) = weak.upgrade() {
                    Pane(p).fit();
                }
            });
        };
        let f = fit.clone();
        let across = self.0.scroll.hadjustment();
        across.connect_page_size_notify(move |_| f());
        let f = fit.clone();
        let across = self.0.frame.hadjustment();
        across.connect_page_size_notify(move |_| f());
        if let Some(s) = gtk::Settings::default() {
            let f = fit.clone();
            s.connect_gtk_xft_dpi_notify(move |_| f());
            s.connect_gtk_font_name_notify(move |_| fit());
        }
        let weak = Rc::downgrade(&self.0);
        self.0.scroll.vadjustment().connect_changed({
            let weak = weak.clone();
            move |_| {
                if let Some(p) = weak.upgrade() {
                    Pane(p).pictures_soon();
                }
            }
        });
        self.0.scroll.vadjustment().connect_value_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                Pane(p).pictures_soon();
            }
        });
        let weak = Rc::downgrade(&self.0);
        self.0.scroll.connect_map(move |_| {
            if let Some(p) = weak
                .upgrade()
                .map(Pane)
                .filter(|p| !p.0.busy.get() && p.0.model.n_items() > 0)
            {
                p.arrive(true);
            }
        });
    }

    fn connect_keys(&self) {
        // In the columns view Left goes to the folder above, Right into the selected one.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&self.0);
        keys.connect_key_pressed(move |_, key, _, mods| {
            use gtk::gdk::{Key, ModifierType as Mods};
            let held = Mods::CONTROL_MASK | Mods::ALT_MASK | Mods::SHIFT_MASK | Mods::SUPER_MASK;
            let p = weak.upgrade().map(Pane);
            let p = p.filter(|_| !mods.intersects(held));
            let right = matches!(key, Key::Right | Key::KP_Right);
            if right || matches!(key, Key::Left | Key::KP_Left) {
                if let Some(p) = p.as_ref().filter(|p| p.0.model.list().is_tree()) {
                    p.step_tree(right);
                    return glib::Propagation::Stop;
                }
            }
            let p = p.filter(|p| p.0.shown_as.get() == View::Columns);
            match (key, p) {
                (Key::Left | Key::KP_Left, Some(p)) => p.up(),
                (Key::Right | Key::KP_Right, Some(p)) => {
                    if let Some(dir) = p.selected_folder() {
                        p.expect(&dir, vec![]);
                        p.navigate(dir);
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.0.scroll.add_controller(keys);
        let esc = gtk::EventControllerKey::new();
        esc.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&self.0);
        esc.connect_key_pressed(move |_, key, _, _| {
            let p = weak.upgrade().map(Pane);
            // The filter closes first.
            let p = p.filter(|p| key == gtk::gdk::Key::Escape && !p.0.search_bar.is_search_mode());
            match p.filter(|p| p.0.state.borrow().search.is_some()) {
                Some(p) => {
                    p.close_search();
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        self.0.scroll.add_controller(esc);
    }

    fn connect_list(&self, clicked: &Rc<Cell<SortBy>>) {
        if let Some(sorter) = self.0.view.sorter() {
            let (p, clicked) = (self.clone(), clicked.clone());
            sorter.connect_changed(move |s, _| {
                if p.0.setting_arrow.get() {
                    return;
                }
                // The main column's probe is asked first, and GTK turns its
                // answer around when the arrow points down.
                let (a, b) = (RowObject::new(), RowObject::new());
                let answer = s.compare(&a, &b);
                if answer != gtk::Ordering::Equal {
                    p.set_order(Order {
                        by: clicked.get(),
                        descending: answer == gtk::Ordering::Larger,
                    });
                }
            });
        }
        let p = self.clone();
        self.0.back_btn.connect_clicked(move |_| p.back());
        let p = self.clone();
        self.0.fwd_btn.connect_clicked(move |_| p.forward());
        let p = self.clone();
        self.0
            .state_button
            .connect_clicked(move |_| p.state_action());
        let p = self.clone();
        self.0
            .model
            .connect_items_changed(move |_, _, _, _| p.count_soon());
        let p = self.clone();
        self.0
            .sel
            .connect_selection_changed(move |_, _, _| p.count_soon());
        // A click below the rows must reach the list too, so paste works there.
        let click = gtk::GestureClick::new();
        let p = self.clone();
        click.connect_released(move |_, _, _, _| {
            if !has_focus_inside(&p.0.scroll) {
                p.focus_list();
            }
        });
        self.0.scroll.add_controller(click);
        let p = self.clone();
        let activate = move |pos: u32| {
            // GTK names one row, but Enter means all that are selected. A double click has
            // already reduced the selection to its row.
            let added = p.0.model.list().row(pos as usize).added;
            let items = if p.0.sel.is_selected(pos) && !added {
                p.selected()
            } else {
                vec![p.path_at(pos as usize)]
            };
            crate::open::open(&p, items);
        };
        let a = activate.clone();
        self.0.view.connect_activate(move |_, pos| a(pos));
        self.0.grid.connect_activate(move |_, pos| activate(pos));
    }

    fn connect_address(&self, crumbs: &gtk::ScrolledWindow) {
        let click = gtk::GestureClick::new();
        let p = self.clone();
        click.connect_released(move |_, _, _, _| p.focus_address());
        crumbs.add_controller(click);
        // Escape or going elsewhere brings the clickable path back.
        let keys = gtk::EventControllerKey::new();
        let p = self.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gtk::gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            p.focus_list();
            glib::Propagation::Stop
        });
        self.0.addr.add_controller(keys);
        let left = gtk::EventControllerFocus::new();
        let p = self.clone();
        // The focus also "leaves" when something else borrows the keyboard for a moment: GNOME
        // does at each press of Ctrl when it is set to show where the pointer is. So look
        // afterwards whether it went to another part of the window.
        left.connect_leave(move |_| {
            let p = p.clone();
            glib::idle_add_local_once(move || {
                let at = p.0.addr.root().and_then(|r| r.focus());
                if at.is_some_and(|w| w.is_ancestor(&p.0.addr)) {
                    return;
                }
                let shown = p.0.state.borrow().shown_addr.clone();
                p.0.addr.set_text(&shown);
                p.show_place();
                if let Some(t) = p.0.typing.get() {
                    t.left();
                }
            });
        });
        self.0.addr.add_controller(left);
        let (p, q) = (self.clone(), self.clone());
        let typing = Address::new(
            &self.0.addr,
            move || {
                let st = p.0.state.borrow();
                (st.shown_addr.clone(), st.path.clone())
            },
            move |to| match to {
                Some(to) => q.navigate(to),
                None => q.focus_list(),
            },
        );
        let _ = self.0.typing.set(typing);
    }
}

/// The list with its columns, and which of them was clicked last.
fn list(model: &FileModel, sel: &gtk::MultiSelection) -> (gtk::ColumnView, Rc<Cell<SortBy>>) {
    let view = gtk::ColumnView::new(Some(sel.clone()));
    let names = gtk::ColumnViewColumn::new(Some("Name"), Some(name_cells(model)));
    names.set_expand(true);
    view.append_column(&names);
    view.append_column(&text_column("Size", 100, model, |l, i| {
        if l.row(i).is_dir {
            "—".into()
        } else {
            glib::format_size(l.row(i).size).into()
        }
    }));
    view.append_column(&text_column("Type", 120, model, |l, i| {
        listing::kind(l.name(i), l.row(i).is_dir).0.into()
    }));
    view.append_column(&text_column("Modified", 160, model, |l, i| {
        if l.row(i).added {
            return String::new();
        }
        glib::DateTime::from_unix_local(l.row(i).mtime)
            .and_then(|d| d.format("%Y-%m-%d %H:%M"))
            .map(Into::into)
            .unwrap_or_default()
    }));
    // GTK sorts nothing here: the listing does. The sorters only make the
    // headers clickable and tell which column was clicked.
    let clicked = Rc::new(Cell::new(SortBy::Name));
    let columns = view.columns();
    view.add_css_class("files");
    for (i, by) in COLUMNS.into_iter().enumerate() {
        let clicked = clicked.clone();
        let probe = gtk::CustomSorter::new(move |_, _| {
            clicked.set(by);
            gtk::Ordering::Smaller
        });
        if let Some(c) = columns
            .item(i as u32)
            .and_downcast::<gtk::ColumnViewColumn>()
        {
            c.set_sorter(Some(&probe));
            if by == SortBy::Name {
                view.sort_by_column(Some(&c), gtk::SortType::Ascending);
            }
        }
    }
    (view, clicked)
}

/// The buttons above a list. They act on the pane they are in, because pressing one makes it
/// the active pane.
fn toolbar() -> gtk::Box {
    let menu = |items: &[(&str, &str)]| {
        let m = gio::Menu::new();
        for (what, action) in items {
            m.append(Some(what), Some(action));
        }
        m
    };
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    b.add_css_class("tools");
    let gap = |width: i32| gtk::Box::builder().width_request(width).build();
    let new = [
        ("New folder", "win.new-folder"),
        ("New file", "win.new-file"),
        ("New tab", "win.new-tab"),
    ];
    b.append(&look::menu_button("fm-plus-symbolic", "New", &menu(&new)));
    b.append(&look::button(
        "fm-clipboard-paste-symbolic",
        "Paste",
        "win.paste",
    ));
    b.append(&gap(10));
    for (icon, tip, action) in [
        ("fm-scissors-symbolic", "Cut", "win.cut"),
        ("fm-copy-symbolic", "Copy", "win.copy"),
        ("fm-pencil-symbolic", "Rename", "win.rename"),
        ("fm-trash-2-symbolic", "Move to trash", "win.trash"),
    ] {
        b.append(&look::button(icon, tip, action));
    }
    b.append(&gap(10));
    for (icon, tip, action) in [
        ("fm-eye-symbolic", "Show or hide hidden files", "win.hidden"),
        (
            "fm-file-output-symbolic",
            "Copy to the other pane",
            "win.send-copy",
        ),
        (
            "fm-file-input-symbolic",
            "Move to the other pane",
            "win.send-move",
        ),
    ] {
        b.append(&look::button(icon, tip, action));
    }
    let more = [
        ("Open in new tab", "win.open-tab"),
        ("Open with…", "win.open-with"),
        ("Open a terminal here", "win.terminal"),
        ("Copy path", "win.copy-path"),
        ("Undo", "win.undo"),
        ("Refresh", "win.refresh"),
        ("Delete permanently", "win.delete"),
        ("Properties", "win.properties"),
    ];
    b.append(&look::menu_button(
        "fm-ellipsis-symbolic",
        "More",
        &menu(&more),
    ));
    b.append(&gtk::Box::builder().hexpand(true).build());
    let sort = [
        ("Name", "win.by-name"),
        ("Size", "win.by-size"),
        ("Type", "win.by-type"),
        ("Modified", "win.by-date"),
    ];
    b.append(&look::menu_button(
        "fm-arrow-up-down-symbolic",
        "Sort by",
        &menu(&sort),
    ));
    let views = [
        ("List", "win.view-list"),
        ("Grid", "win.view-grid"),
        ("Columns", "win.view-columns"),
    ];
    b.append(&look::menu_button(
        "fm-stretch-horizontal-symbolic",
        "Show as",
        &menu(&views),
    ));
    b
}
