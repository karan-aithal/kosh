//! Searching in a pane: its hits take the place of the folder.
use super::*;

impl Pane {
    pub(super) fn add_find(&self) {
        let weak = Rc::downgrade(&self.0);
        let find = Find::new(move || {
            if let Some(p) = weak.upgrade() {
                Pane(p).search_changed();
            }
        });
        self.0.place.add_named(&find.entry, Some("find"));
        self.0
            .root
            .insert_child_after(&find.bar, self.0.root.first_child().as_ref());
        self.0
            .root
            .insert_child_after(&find.hidden, Some(&self.0.frame));
        let weak = Rc::downgrade(&self.0);
        find.entry.connect_stop_search(move |_| {
            if let Some(p) = weak.upgrade() {
                Pane(p).close_search();
            }
        });
        let weak = Rc::downgrade(&self.0);
        find.entry.connect_activate(move |_| {
            if let Some(p) = weak.upgrade().map(Pane) {
                // A fast Enter comes before the box has told about the last letters.
                p.search_changed();
                p.focus_list();
            }
        });
        let weak = Rc::downgrade(&self.0);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
            Some(p) if key == gtk::gdk::Key::Down => {
                if p.sel.selection().is_empty() {
                    p.sel.select_item(0, true);
                }
                Pane(p).focus_list();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        find.entry.add_controller(keys);
        let weak = Rc::downgrade(&self.0);
        find.stop.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.state.borrow().cancel.store(true, Ordering::Relaxed);
            }
        });
        let weak = Rc::downgrade(&self.0);
        find.tree.connect_toggled(move |_| {
            if let Some(p) = weak.upgrade() {
                Pane(p).arrange();
            }
        });
        let _ = self.0.find.set(find);
        let weak = Rc::downgrade(&self.0);
        let lines = Lines::new(move || {
            if let Some(p) = weak.upgrade() {
                Pane(p).open_selected();
            }
        });
        self.0
            .root
            .insert_child_after(&lines.root, Some(&self.0.frame));
        let _ = self.0.lines.set(lines);
    }

    /// Shows what searches find as a tree, or as a flat list.
    pub fn show_tree(&self, on: bool) {
        if let Some(f) = self.0.find.get() {
            f.show_tree(on);
        }
    }

    /// Makes the rows a tree or a flat list, whichever is wanted now. Tiles are always flat.
    pub(super) fn arrange(&self) {
        let grid = self.0.shown_as.get() == View::Grid;
        let on = self.0.find.get().is_some_and(|f| {
            f.tree_possible(!grid);
            f.tree.is_active() && !grid
        });
        self.0.as_tree.store(on, Ordering::Relaxed);
        let mut l = {
            let l = self.0.model.list();
            if !self.has_results() || l.is_tree() == on {
                return;
            }
            l.clone()
        };
        let (p, total) = (self.clone(), l.total());
        let generation = self.0.state.borrow().generation;
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                l.set_tree(on);
                l
            });
            let Ok(mut l) = work.await else { return };
            // When more was found meanwhile, `load` arranges it at its end.
            if p.0.state.borrow().generation != generation
                || p.0.as_tree.load(Ordering::Relaxed) != on
                || p.0.model.list().total() != total
            {
                return;
            }
            {
                let st = p.0.state.borrow();
                l.set_order(st.order);
                l.set_view(st.hidden, &st.query);
            }
            p.keep_selection(|m| m.refill(p.just_clicked(), |old| *old = l));
        });
    }

    /// Right opens a folder of the tree, then goes into it. Left closes it, or goes to the one
    /// around it.
    pub(super) fn step_tree(&self, right: bool) {
        let Some(i) = self.focused_row() else {
            return;
        };
        let to = {
            let l = self.0.model.list();
            let Some(b) = l.branch(i as usize).filter(|_| (i as usize) < l.len()) else {
                return;
            };
            match right {
                _ if b.open != right && b.below > 0 => None,
                true if b.open => Some(i + 1),
                true => return,
                false => match l.holder(i as usize) {
                    Some(up) => Some(up as u32),
                    None => return,
                },
            }
        };
        match to {
            None => self.0.model.toggle(i),
            Some(to) => {
                self.0.sel.select_item(to, true);
                self.reveal(Some(to), None);
            }
        }
    }

    /// Below what was found inside files: the lines of the selected one.
    pub(super) fn show_lines(&self) {
        let Some(lines) = self.0.lines.get() else {
            return;
        };
        let q = self.0.state.borrow().results.clone();
        let q = q.filter(|q| q.inside && self.0.model.n_items() > 0);
        lines.root.set_visible(q.is_some());
        let Some(q) = q else {
            return lines.forget();
        };
        let sel = self.0.sel.selection();
        let one = (sel.size() == 1).then(|| sel.nth(0) as usize);
        let one = one.filter(|i| !self.0.model.list().row(*i).is_dir);
        let one = one.map(|i| self.path_at(i));
        lines.show(one, &q);
    }

    /// Opens the search box, or goes to it, for names or for text inside files.
    pub fn open_search(&self, inside: bool) {
        let Some(find) = self.0.find.get() else {
            return;
        };
        let new = self.0.state.borrow().search.is_none();
        if new {
            find.show(&search::Query {
                inside,
                ..Default::default()
            });
            find.ended(None);
            find.bar.set_visible(true);
            let mut st = self.0.state.borrow_mut();
            st.search = Some(find.query(st.hidden));
        }
        find.set_inside(inside);
        self.show_place();
        find.entry.grab_focus();
        find.entry.select_region(0, -1);
    }

    /// The search that is open, and where, if it can be carried out.
    pub fn asked(&self) -> Option<(PathBuf, search::Query)> {
        let wrong = self.0.find.get().is_none_or(|f| f.is_wrong());
        let q = self.0.state.borrow().search.clone();
        let q = q.filter(|q| !wrong && q.asks())?;
        Some((self.path(), q))
    }

    /// Goes to a folder and searches there.
    pub fn search_again(&self, dir: PathBuf, q: search::Query) {
        // For this tab only, or hidden files would be found and not shown.
        self.0.state.borrow_mut().hidden = q.hidden;
        *self.0.arrival.borrow_mut() = Some(Place {
            dir: dir.clone(),
            search: Some(q),
            ..Place::default()
        });
        self.navigate(dir);
    }

    pub(super) fn close_search(&self) {
        let had = {
            let mut st = self.0.state.borrow_mut();
            // Also when the first hits are still being looked for.
            let running = st.search.take().is_some_and(|q| q.asks());
            running || st.results.is_some()
        };
        self.leave_search();
        self.focus_list();
        if had {
            self.reload();
        }
    }

    pub(super) fn leave_search(&self) {
        if let Some(f) = self.0.find.get() {
            f.bar.set_visible(false);
            f.hidden.set_visible(false);
        }
        self.show_place();
    }

    pub(super) fn search_changed(&self) {
        let Some(find) = self.0.find.get() else {
            return;
        };
        {
            let mut st = self.0.state.borrow_mut();
            let q = find.query(st.hidden);
            let same = |a: &search::Query| *a == q || !a.asks() && !q.asks();
            // Closed meanwhile: the box tells a little late.
            if st.search.is_none() || st.search.as_ref().is_some_and(same) {
                return;
            }
            st.search = Some(q);
        }
        self.reload();
    }

    /// The rows are hits, whose names are paths below the folder.
    pub fn has_results(&self) -> bool {
        self.0.state.borrow().results.is_some()
    }

    /// The folder all these are in, if it is one.
    pub fn folder_of(&self, items: &[PathBuf]) -> Option<PathBuf> {
        let first = items.first()?.parent()?;
        let same = items.iter().all(|i| i.parent() == Some(first));
        same.then(|| first.to_owned())
    }

    /// Leaves any results for the folder this is in, and selects it there.
    pub fn go_to_item(&self, item: &Path) {
        if let (Some(dir), Some(name)) = (item.parent(), item.file_name()) {
            self.0.state.borrow_mut().search = None;
            self.leave_search();
            self.go_to(dir, name.as_bytes().to_vec());
        }
    }

    /// Leaves the results for the folder of the selected one.
    pub fn show_in_folder(&self) {
        match self.aimed().as_slice() {
            [one] => self.go_to_item(one),
            _ => self.message("Select exactly one item"),
        }
    }

    /// Says how far the search is, and whether its hits are from a list. `None` once it is over.
    pub(super) fn tell_progress(&self, generation: u64, progress: &search::Progress) -> Option<()> {
        let find = self.0.find.get()?;
        let st = self.0.state.borrow();
        if !self.0.busy.get() || st.generation != generation {
            return None;
        }
        // Rows of an earlier search do not count.
        let mine = st.results.is_some() && st.results == st.search;
        let found = if mine { self.0.model.list().total() } else { 0 };
        find.searching(found, progress);
        Some(())
    }

    /// Does so five times a second until the search ends.
    pub(super) fn show_progress(&self, generation: u64, progress: Arc<search::Progress>) {
        let weak = Rc::downgrade(&self.0);
        let tell = move || Pane(weak.upgrade()?).tell_progress(generation, &progress);
        glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
            match tell() {
                Some(()) => glib::ControlFlow::Continue,
                None => glib::ControlFlow::Break,
            }
        });
    }
}
