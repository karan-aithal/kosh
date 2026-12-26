//! The window with everything a one-way sync would do. What it lists is what is done, and right
//! before each item is touched the job looks whether both sides are still as they were here.
use crate::{
    batch::{items, Choice},
    compare::{table, write, Bound},
    copies::size,
    look,
    model::Rows,
    App,
};
use gtk::{gio, glib, prelude::*};
use ops::SyncItem;
use organizer::visible;
use search::{Compared, How, Plan, Step};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::{Rc, Weak},
};

struct View {
    win: gtk::Window,
    found: Rc<Compared>,
    plan: RefCell<Plan>,
    own: RefCell<Vec<PathBuf>>,
    rows: Rows,
    bound: Bound,
    way: Choice,
    mirror: gtk::CheckButton,
    newer: gtk::CheckButton,
    big: gtk::Label,
    place: gtk::Label,
    about: gtk::Label,
    problem: gtk::Label,
    go: gtk::Button,
}

/// What stays as it is, and why.
fn left(p: &Plan) -> String {
    let all = [
        (p.newer, "newer there"),
        (p.extra, "only there"),
        (p.special, "pipes or devices"),
        (p.own, "of this program or the trash"),
    ];
    let all = all.iter().filter(|a| a.0 > 0);
    let all: Vec<_> = all.map(|(n, why)| format!("{} {why}", items(*n))).collect();
    match all.is_empty() {
        true => String::new(),
        false => format!("Left alone: {}", all.join(", ")),
    }
}

/// "Copy 3 items, replace 1 item, remove 2 items"
fn sum(p: &Plan) -> String {
    let count = |s| p.steps.iter().filter(|x| x.1 == s).count();
    let all = [
        ("copy", Step::Copy),
        ("replace", Step::Replace),
        ("remove", Step::Remove),
    ];
    let all = all.map(|(word, s)| (word, count(s)));
    let all = all.iter().filter(|a| a.1 > 0);
    let all: Vec<_> = all.map(|(w, n)| format!("{w} {}", items(*n))).collect();
    let text = all.join(", ");
    match text.chars().next() {
        None => "Nothing to do".into(),
        Some(c) => c.to_uppercase().chain(text.chars().skip(1)).collect(),
    }
}

fn list(c: &Compared, p: &Plan, to: usize) -> Vec<SyncItem> {
    let one = |(i, _): &(u32, Step)| {
        let e = &c.entries[*i as usize];
        let (from, to) = match to {
            0 => (&e.right, &e.left),
            _ => (&e.left, &e.right),
        };
        SyncItem {
            path: e.path.clone(),
            from: from.as_ref().map(|s| s.sign()),
            to: to.as_ref().map(|s| s.sign()),
        }
    };
    p.steps.iter().map(one).collect()
}

impl View {
    /// Which side is changed.
    fn to(&self) -> usize {
        1 - self.way.get()
    }

    fn fill(&self, item: &gtk::ListItem) {
        let plan = self.plan.borrow();
        let Some((i, step)) = plan.steps.get(item.position() as usize) else {
            return;
        };
        let e = &self.found.entries[*i as usize];
        let there = if self.to() == 0 { &e.left } else { &e.right };
        let folder = there.as_ref().is_some_and(|s| s.items > 0);
        let (what, more) = match step {
            Step::Copy => ("Copy", ""),
            Step::Replace if folder => ("Replace folder", "All in it goes to the trash"),
            Step::Replace => ("Replace", "The old one goes to the trash"),
            Step::Remove => ("Remove", "Goes to the trash"),
        };
        write(item, e, what, more);
    }

    fn show(&self) {
        let to = self.to();
        let plan = self.found.plan(&How {
            to,
            mirror: self.mirror.is_active(),
            newer: self.newer.is_active(),
            own: &self.own.borrow(),
        });
        self.big.set_text(&sum(&plan));
        let side = ["left", "right"];
        let root = |i: usize| visible(self.found.roots[i].as_os_str());
        self.place.set_text(&format!(
            "Changes only the {} side, {}\nMakes it like {}",
            side[to],
            root(to),
            root(1 - to)
        ));
        let mut about = vec![];
        if plan.size > 0 {
            about.push(format!("{} to copy", size(plan.size)));
        }
        about.push(left(&plan));
        about.retain(|a| !a.is_empty());
        self.about.set_text(&about.join(". "));
        self.about.set_visible(!about.is_empty());
        self.problem.set_text(plan.stop.as_deref().unwrap_or(""));
        self.problem.set_visible(plan.stop.is_some());
        self.go
            .set_sensitive(plan.stop.is_none() && !plan.steps.is_empty());
        let n = plan.steps.len() as u32;
        self.plan.replace(plan);
        self.rows.set(n);
        for item in &*self.bound.borrow() {
            self.fill(item);
        }
    }

    fn start(&self, app: &Rc<App>) {
        let (plan, to) = (self.plan.borrow(), self.to());
        if plan.stop.is_some() || plan.steps.is_empty() {
            return;
        }
        let all = list(&self.found, &plan, to);
        app.tell_added(all.len());
        let roots = self.found.roots.clone();
        app.with_queue(move |q| q.add_sync(&roots[1 - to], &roots[to], &all));
        // What was compared is no longer true.
        let behind = self.win.transient_for();
        self.win.close();
        if let Some(w) = behind {
            w.close();
        }
    }
}

/// Over the window that compared them.
pub fn open(app: &Rc<App>, behind: &gtk::Window, found: Rc<Compared>) {
    let win = gtk::Window::builder()
        .transient_for(behind)
        .modal(true)
        .title("One-way sync")
        .default_width(980)
        .default_height(620)
        .build();
    look::escape_closes(&win);
    let label = |class: &str| {
        let l = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(80)
            .build();
        l.add_css_class(class);
        l
    };
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    for c in ["props", "batch"] {
        page.add_css_class(c);
    }
    let (big, place, about) = (label("big"), label("dim-label"), label("dim-label"));
    let problem = label("problem");
    let way = Choice::new("Direction", &["Left to right", "Right to left"], 0);
    way.0.set_hexpand(false);
    let mirror = gtk::CheckButton::with_mnemonic("_Remove what the other side does not have");
    let newer = gtk::CheckButton::with_mnemonic("Replace files that are _newer there");
    let options = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    options.append(&way.0);
    options.append(&mirror);
    options.append(&newer);

    let rows = Rows::new();
    let own: Rc<RefCell<Weak<View>>> = Rc::default();
    let view = own.clone();
    let (_, scroll, bound) = table(&rows, "What would be done", move |item| {
        if let Some(v) = view.borrow().upgrade() {
            v.fill(item);
        }
    });
    let hint = label("small");
    hint.set_text(
        "This list is all that is done, and Undo takes it back. What changes until then is \
         left alone. If something can't be copied, nothing is removed.",
    );
    hint.set_hexpand(true);
    let cancel = gtk::Button::with_mnemonic("_Cancel");
    let go = gtk::Button::with_mnemonic("_Sync");
    go.add_css_class("suggested-action");
    let last = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    last.append(&hint);
    last.append(&cancel);
    last.append(&go);
    for w in [
        big.upcast_ref::<gtk::Widget>(),
        place.upcast_ref(),
        about.upcast_ref(),
        options.upcast_ref(),
        problem.upcast_ref(),
        scroll.upcast_ref(),
        last.upcast_ref(),
    ] {
        page.append(w);
    }
    win.set_child(Some(&page));

    let v = Rc::new(View {
        win,
        found,
        plan: RefCell::default(),
        own: RefCell::default(),
        rows,
        bound,
        way,
        mirror,
        newer,
        big,
        place,
        about,
        problem,
        go,
    });
    own.replace(Rc::downgrade(&v));
    let f: Rc<dyn Fn()> = Rc::new({
        let v = Rc::downgrade(&v);
        move || v.upgrade().iter().for_each(|v| v.show())
    });
    v.way.changed(&f);
    for b in [&v.mirror, &v.newer] {
        let f = f.clone();
        b.connect_toggled(move |_| f());
    }
    let w = v.win.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    let (own, a) = (Rc::downgrade(&v), Rc::downgrade(app));
    v.go.connect_clicked(move |_| {
        if let (Some(v), Some(a)) = (own.upgrade(), a.upgrade()) {
            v.start(&a);
        }
    });
    // Shown once it is known which folders belong to this program.
    let own = Rc::downgrade(&v);
    glib::spawn_future_local(async move {
        let real = |p: PathBuf| p.canonicalize().unwrap_or(p);
        let find = move || {
            vec![
                real(ops::TrashCfg::for_user().home),
                real(crate::data_dir()),
            ]
        };
        let all = gio::spawn_blocking(find).await;
        if let (Some(v), Ok(all)) = (own.upgrade(), all) {
            v.own.replace(all);
            v.show();
            v.win.present();
        }
    });
    // Kept until the window closes.
    let own = RefCell::new(Some(v.clone()));
    v.win.connect_close_request(move |_| {
        own.take();
        glib::Propagation::Proceed
    });
}

#[test]
fn says_what_it_would_do() {
    let p = Plan {
        steps: vec![(0, Step::Copy), (1, Step::Copy), (2, Step::Remove)],
        extra: 1,
        ..Plan::default()
    };
    assert_eq!(sum(&p), "Copy 2 items, remove 1 item");
    assert_eq!(left(&p), "Left alone: 1 item only there");
    assert_eq!(sum(&Plan::default()), "Nothing to do");
    assert_eq!(left(&Plan::default()), "");
}
