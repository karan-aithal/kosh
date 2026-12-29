//! The window that tidies up one drive: choose folders, check where files may go, and look
//! through the suggestions. Only what is ticked then is moved, by `ops`, and can be put back.
use crate::{
    find::number,
    label, language, look,
    pane::next_frame,
    picker,
    preview::{self, Aim, Preview},
    props,
    rules::{self, files, short},
    sorting::{self, category, usual},
    suggest::{self, Which, With},
    App,
};
use gtk::{gio, glib, prelude::*};
use ops::KeptRule;
use organizer::{
    in_use, sample::needs_reading, visible, Category, Drive, Fate, How, Item, Move, Note, Own,
    Pick, Place, Rules,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    io,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};

/// So many files sent to one folder by hand, and a rule for them is offered.
const ALIKE: usize = 3;
/// How wide the preview is.
const BESIDE: i32 = 300;
/// So long whoever reads for the preview may take to let go of a file.
const LET_GO: Duration = Duration::from_millis(100);

/// What the program found out, at one moment.
struct Found {
    /// Seconds since 1970.
    at: i64,
    cats: Vec<Category>,
    groups: Vec<Vec<Item>>,
    /// One for each group.
    picks: Vec<Pick>,
    /// What stays, and why.
    skipped: Vec<(PathBuf, String)>,
    /// Why the language model could not help, if it should have.
    silent: Option<String>,
}

/// One line: a file with those that belong to it, or something that stays.
#[derive(Clone, Debug)]
struct One {
    path: PathBuf,
    /// Files that belong to it and go with it.
    more: usize,
    /// Its number in `Found`. Nothing for what was left out from the beginning.
    group: Option<usize>,
    goes: Goes,
    place: Option<Place>,
    why: String,
    /// It can move, and it will.
    can: bool,
    on: bool,
    /// Of all files of the group.
    moves: Vec<Move>,
}

/// The parts of the list, in their order.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Goes {
    /// The number of the category first, so that they come in its order.
    To(usize, PathBuf),
    NotSure,
    Stays,
}

#[derive(Default)]
pub struct Draft {
    /// With a tick or without. Empty before the first time.
    places: Vec<(PathBuf, bool)>,
    inside: bool,
    found: Option<Arc<Found>>,
    /// What the user decided, by the first file of the group.
    ticks: HashMap<PathBuf, bool>,
    to: HashMap<PathBuf, (PathBuf, Place)>,
    open: HashSet<Goes>,
    /// Rules that were offered already.
    offered: HashSet<(String, PathBuf)>,
}

/// By the identity of the drive. Kept until the program ends.
pub type Drafts = RefCell<HashMap<String, Rc<RefCell<Draft>>>>;

fn stopped() -> io::Error {
    io::ErrorKind::Interrupted.into()
}

/// Goes through the folders, asks the rules, and then the language models if they are there
/// and `read` is given: ours, and the one in it if the user wants that. Changes nothing, and blocks for long.
fn look_through(
    drive: &organizer::Found,
    places: &[PathBuf],
    inside: bool,
    ops: &ops::Ops,
    home: &Path,
    read: Option<Option<Which>>,
    going: &Going,
) -> io::Result<Found> {
    let kept = ops::Sorting::open(ops)?;
    let cats = kept.categories(&drive.uuid)?;
    let cats: Vec<_> = cats.into_iter().map(category).collect();
    let own: Vec<_> = kept.rules(&drive.uuid)?.iter().map(rules::rule).collect();
    let own = Own::new(&own, &cats);
    let now = crate::unix_now() as i64;
    let how = How {
        inside,
        home: home.strip_prefix(&drive.path).ok(),
        now,
        in_use: &in_use(&drive.path),
    };
    let d = Drive::open(&drive.path)?;
    let (mut groups, mut skipped) = (vec![], vec![]);
    // One of the folders may be inside another.
    let mut seen = HashSet::new();
    for p in places {
        match d.scan(p, &how, &going.stop) {
            Ok(s) => {
                let new = s.groups.into_iter();
                groups.extend(new.filter(|g| seen.insert(g[0].path.clone())));
                let left = s.skipped.into_iter();
                let left = left.filter(|s| seen.insert(s.0.clone()));
                skipped.extend(left.map(|(p, why)| (p, why.text().to_owned())));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
            Err(e) => skipped.push((p.clone(), format!("was not looked through: {e}"))),
        }
    }
    going.all.store(groups.len(), Relaxed);
    let worker = worker::beside().unwrap_or_default();
    let rules = Rules {
        cats: &cats,
        own: &own,
        worker: &worker,
        now,
        seen: &going.seen,
    };
    let mut picks = rules.picks(&d, &groups, &going.stop)?;
    let silent = match read {
        Some(local) => {
            let lessons = &kept.lessons(&drive.uuid)?;
            let with = With { lessons, local };
            suggest::add(&d, &cats, &groups, &mut picks, with, &worker, going)?
        }
        None => None,
    };
    Ok(Found {
        at: now,
        cats,
        groups,
        picks,
        skipped,
        silent,
    })
}

/// The lines of the list, with what the drive says about each move. `to` is the user's choice.
fn lines(
    drive: &Path,
    found: &Found,
    to: &HashMap<PathBuf, (PathBuf, Place)>,
    ticks: &HashMap<PathBuf, bool>,
    stop: &AtomicBool,
) -> io::Result<Vec<One>> {
    let mut all = vec![];
    let mut going = vec![];
    for (i, (group, pick)) in found.groups.iter().zip(&found.picks).enumerate() {
        let path = group[0].path.clone();
        let mut one = One {
            more: group.len() - 1,
            group: Some(i),
            goes: Goes::NotSure,
            place: None,
            why: String::new(),
            can: false,
            on: false,
            moves: vec![],
            path,
        };
        match (to.get(&one.path), pick) {
            (Some((_, place)), _) => {
                one.place = Some(place.clone());
                one.why = "Your choice".into();
            }
            (None, Pick::To(place, why)) => {
                one.place = Some(place.clone());
                one.why = why.text();
            }
            (None, Pick::NotSure(note)) => {
                one.why = capital(&note.text());
                if *note == Note::InPlace {
                    one.goes = Goes::Stays;
                }
            }
        }
        if let Some(place) = &one.place {
            going.push((all.len(), place.clone()));
        }
        all.push(one);
    }
    let groups: Vec<_> = going
        .iter()
        .map(|(i, place)| (&found.groups[*i][..], place.clone()))
        .collect();
    let fates = Drive::open(drive)?.arrange(&groups, &found.cats, stop)?;
    for ((i, place), (folder, fate)) in going.into_iter().zip(fates) {
        let one = &mut all[i];
        one.goes = Goes::To(place.category, folder);
        match fate {
            Fate::Moves(m) => {
                let asks = matches!(&found.picks[i], Pick::To(_, r) if r.asks_first())
                    && !to.contains_key(&one.path);
                (one.can, one.on, one.moves) = (true, !asks, m);
            }
            Fate::Twice(m) => {
                (one.can, one.moves) = (true, m);
                one.why = "Another file in this list has the same name. Only one can go".into();
            }
            Fate::Taken(name) => {
                one.why = format!("The folder has another “{}” already", visible(&name));
            }
            Fate::InPlace => {
                one.goes = Goes::Stays;
                one.why = capital(&Note::InPlace.text());
            }
            Fate::Changed => one.why = capital(&Note::Changed.text()),
            Fate::Not(why) => one.why = capital(&why),
        }
        if let Some(t) = ticks.get(&one.path).filter(|_| one.can) {
            one.on = *t;
        }
    }
    all.extend(found.skipped.iter().map(|(path, why)| One {
        path: path.clone(),
        more: 0,
        group: None,
        goes: Goes::Stays,
        place: None,
        why: capital(why),
        can: false,
        on: false,
        moves: vec![],
    }));
    all.sort_by(|a, b| a.goes.cmp(&b.goes));
    Ok(all)
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    let first = c.next().map(|f| f.to_uppercase().to_string());
    first.unwrap_or_default() + c.as_str()
}

/// The ending of a name, as in the field for a rule. Empty without one.
fn ending(p: &Path) -> String {
    let e = p.extension().unwrap_or_default();
    e.to_str().unwrap_or("").to_lowercase()
}

/// A rule for files like this one, for the user to change.
fn rule_for(path: &Path, folder: PathBuf) -> KeptRule {
    let mut k = KeptRule {
        folder,
        from: path.parent().unwrap_or(Path::new("")).into(),
        ..KeptRule::default()
    };
    match &ending(path)[..] {
        "" => k.words[0] = visible(path.file_name().unwrap_or_default()),
        e => k.words[1] = e.into(),
    }
    k
}

/// A document that goes where the user said, and that folder.
fn lesson(o: &One, d: &Draft) -> Option<(Move, PathBuf)> {
    let (folder, place) = d.to.get(&o.path)?;
    let found = d.found.as_ref()?;
    let pick = &found.picks[o.group?];
    let read = needs_reading(pick) || matches!(pick, Pick::To(_, r) if r.is_guess());
    let fits = found
        .cats
        .get(place.category)
        .is_some_and(suggest::takes_documents);
    let first = o.moves.first().filter(|_| read && fits)?;
    Some((first.clone(), folder.clone()))
}

/// Keeps those that have arrived, and says how many.
fn learn(
    ops: &ops::Ops,
    drive: &organizer::Found,
    by_hand: Vec<(Move, PathBuf)>,
) -> io::Result<usize> {
    if by_hand.is_empty() {
        return Ok(0);
    }
    let on = Drive::open(&drive.path)?;
    let mut new: Vec<ops::Lesson> = vec![];
    for (m, folder) in by_hand {
        if on.is_there(&m.to)? && !on.is_there(&m.from)? {
            new.push((m.to, folder));
        }
    }
    ops::Sorting::open(ops)?.learn(&drive.uuid, &new)?;
    Ok(new.len())
}

/// Shared with the thread that looks through the files.
#[derive(Default)]
pub struct Going {
    pub stop: AtomicBool,
    pub seen: AtomicUsize,
    pub all: AtomicUsize,
}

#[derive(Clone, Copy, PartialEq)]
enum Line {
    /// The number of a part.
    Part(usize),
    One(usize),
}

/// Lines `of` the list `ones` that go to the same folder.
struct Part {
    goes: Goes,
    of: Range<usize>,
}

/// The widgets of one line.
struct Cells {
    arrow: gtk::Image,
    tick: gtk::CheckButton,
    name: gtk::Label,
    from: gtk::Label,
    why: gtk::Label,
}

struct Win {
    app: std::rc::Weak<App>,
    win: gtk::Window,
    known: RefCell<rules::Known>,
    draft: Rc<RefCell<Draft>>,
    pages: gtk::Stack,
    step: gtk::Label,
    /// Why something did not work, or what can be done now.
    note: gtk::Label,
    folders: gtk::Box,
    into: gtk::Box,
    bar: gtk::ProgressBar,
    doing: gtk::Label,
    offer: gtk::Box,
    offer_text: gtk::Label,
    offer_rule: RefCell<Option<KeptRule>>,
    made: gtk::Label,
    list: gtk::ListView,
    store: gio::ListStore,
    chosen: gtk::MultiSelection,
    /// Of the selected file, beside the list.
    preview: Rc<Preview>,
    preview_button: gtk::ToggleButton,
    ones: RefCell<Vec<One>>,
    parts: RefCell<Vec<Part>>,
    /// The lines that are on the screen.
    bound: RefCell<Vec<gtk::ListItem>>,
    /// A tick is being shown, not made by the user.
    filling: Cell<bool>,
    close: gtk::Button,
    back: gtk::Button,
    next: gtk::Button,
    /// Files are being moved, or put back. The window stays open until that is over.
    moving: Cell<bool>,
    /// The last page: how it went, and one line for each file that stayed.
    result: gtk::Label,
    left: gtk::StringList,
    undo: gtk::Button,
    group: Cell<Option<i64>>,
    going: RefCell<Arc<Going>>,
    /// Grows with every change, so that a late answer is not shown.
    round: Cell<u32>,
}

fn cells(li: &gtk::ListItem) -> Option<Cells> {
    let arrow = li.child()?.first_child()?.downcast::<gtk::Image>().ok()?;
    let tick = arrow.next_sibling()?.downcast::<gtk::CheckButton>().ok()?;
    let name = tick.next_sibling()?.downcast::<gtk::Label>().ok()?;
    let from = name.next_sibling()?.downcast::<gtk::Label>().ok()?;
    let why = from.next_sibling()?.downcast::<gtk::Label>().ok()?;
    Some(Cells {
        arrow,
        tick,
        name,
        from,
        why,
    })
}

impl Win {
    fn line(&self, at: u32) -> Option<Line> {
        let o = self.store.item(at)?.downcast::<glib::BoxedAnyObject>().ok();
        o.map(|o| *o.borrow::<Line>())
    }

    /// The numbers of the files a line stands for.
    fn under(&self, line: Line) -> Range<usize> {
        match line {
            Line::One(i) => i..i + 1,
            Line::Part(p) => self.parts.borrow()[p].of.clone(),
        }
    }

    fn title(&self, goes: &Goes) -> String {
        match goes {
            Goes::To(_, folder) => {
                let base = &self.known.borrow().base;
                let p = folder.strip_prefix(base).unwrap_or(folder);
                visible(p.as_os_str())
            }
            Goes::NotSure => "Not sure".into(),
            Goes::Stays => "Skipped".into(),
        }
    }

    fn fill(&self, li: &gtk::ListItem) {
        let (Some(c), Some(line)) = (cells(li), self.line(li.position())) else {
            return;
        };
        self.filling.set(true);
        let ones = self.ones.borrow();
        let mine = &ones[self.under(line)];
        let on = mine.iter().any(|o| o.on);
        c.tick.set_sensitive(mine.iter().any(|o| o.can));
        let off = mine.iter().any(|o| o.can && !o.on);
        c.tick.set_inconsistent(on && off);
        c.tick.set_active(on);
        let (name, from, why);
        match line {
            Line::Part(p) => {
                let goes = &self.parts.borrow()[p].goes;
                let open = self.draft.borrow().open.contains(goes);
                match open {
                    true => c.arrow.add_css_class("open"),
                    false => c.arrow.remove_css_class("open"),
                }
                name = self.title(goes);
                from = files(mine.iter().map(|o| 1 + o.more).sum());
                why = match goes {
                    Goes::To(..) => String::new(),
                    Goes::NotSure => "These stay where they are".into(),
                    Goes::Stays if open => String::new(),
                    Goes::Stays => "Open it to see why".into(),
                };
                c.name.add_css_class("heading");
                let state = if open { "open" } else { "closed" };
                self.speak(li, &c, &[&name, &from, &why, state]);
            }
            Line::One(i) => {
                let o = &ones[i];
                let known = self.known.borrow();
                let file = visible(o.path.file_name().unwrap_or_default());
                name = match o.more {
                    0 => file,
                    1 => format!("{file} and 1 that belongs to it"),
                    n => format!("{file} and {n} that belong to it"),
                };
                let dir = o.path.parent().unwrap_or(Path::new(""));
                from = format!("from {}", short(dir, &known.base));
                why = o.why.clone();
                c.name.remove_css_class("heading");
                self.speak(li, &c, &[&name, &from, &why]);
            }
        }
        let part = matches!(line, Line::Part(_));
        c.arrow.set_opacity(f64::from(u8::from(part)));
        c.tick.set_margin_start(if part { 0 } else { 22 });
        for (l, t) in [(&c.name, &name), (&c.from, &from), (&c.why, &why)] {
            l.set_text(t);
            l.set_tooltip_text(Some(t).filter(|t| !t.is_empty()).map(|t| &t[..]));
        }
        self.filling.set(false);
    }

    fn speak(&self, li: &gtk::ListItem, c: &Cells, words: &[&str]) {
        let state = match (c.tick.is_sensitive(), c.tick.is_inconsistent()) {
            (false, _) => "stays",
            (_, true) => "partly ticked",
            _ if c.tick.is_active() => "ticked",
            _ => "not ticked",
        };
        let words = [&[state], words].concat();
        let words: Vec<_> = words.into_iter().filter(|w| !w.is_empty()).collect();
        // The focus is on what the list has around our widgets.
        if let Some(row) = li.child().and_then(|c| c.parent()) {
            look::spoken(&row, &words.join(", "));
        }
    }

    /// Shows ticks and counts again. The lines stay.
    fn refresh(&self) {
        let bound = self.bound.borrow().clone();
        bound.iter().for_each(|li| self.fill(li));
        let ones = self.ones.borrow();
        let n: usize = ones.iter().filter(|o| o.on).map(|o| 1 + o.more).sum();
        self.next.set_label(&format!("Move {}", files(n)));
        self.next.set_sensitive(n > 0);
    }

    /// What belongs under a part while it is open.
    fn below(&self, p: &Part) -> Vec<Line> {
        match self.draft.borrow().open.contains(&p.goes) {
            true => p.of.clone().map(Line::One).collect(),
            false => vec![],
        }
    }

    /// Shows this list, with the cursor where it was.
    fn put(self: &Rc<Self>, ones: Vec<One>) {
        let mut parts: Vec<Part> = vec![];
        for (i, o) in ones.iter().enumerate() {
            match parts.last_mut().filter(|p| p.goes == o.goes) {
                Some(p) => p.of.end = i + 1,
                None => parts.push(Part {
                    goes: o.goes.clone(),
                    of: i..i + 1,
                }),
            }
        }
        let mut all = vec![];
        for (i, p) in parts.iter().enumerate() {
            all.push(Line::Part(i));
            all.extend(self.below(p));
        }
        let at = self.picked().first().copied().unwrap_or(0);
        // The old lines are gone before what they stand for is.
        self.store.remove_all();
        self.ones.replace(ones);
        self.parts.replace(parts);
        let all: Vec<_> = all.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.extend_from_slice(&all);
        self.refresh();
        self.go(at.min(self.store.n_items().saturating_sub(1)));
    }

    /// The cursor to this line.
    fn go(self: &Rc<Self>, at: u32) {
        self.chosen.select_item(at, true);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(w) = w.upgrade() else { return };
            next_frame(&w.list).await; // new lines have no height yet
            let to = Some(&at.to_variant());
            let _ = w
                .list
                .activate_action("list.scroll-to-item", to.map(|v| v as _));
            next_frame(&w.list).await;
            let bound = w.bound.borrow().clone();
            let li = bound.iter().find(|li| li.position() == at);
            if let Some(row) = li.and_then(|li| li.child()?.parent()) {
                row.grab_focus();
            }
        });
    }

    /// The numbers of the selected lines.
    fn picked(&self) -> Vec<u32> {
        let set = self.chosen.selection();
        (0..set.size())
            .map(|i| set.nth(i as u32))
            .filter(|i| *i < self.store.n_items())
            .collect()
    }

    /// What is under the selected lines, each once.
    fn picked_ones(&self) -> Vec<usize> {
        let lines = self.picked().into_iter().filter_map(|i| self.line(i));
        let mut all: Vec<_> = lines.flat_map(|l| self.under(l)).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    fn say(&self, text: &str) {
        self.note.set_text(text);
        look::spoken(&self.note, text);
    }

    /// All of them on, or all off if they are on.
    fn toggle(&self, mut which: Vec<usize>) {
        {
            let mut ones = self.ones.borrow_mut();
            let first = which.first().map(|i| ones[*i].why.clone());
            which.retain(|i| ones[*i].can);
            if which.is_empty() {
                drop(ones);
                return self.say(&match first {
                    Some(why) => format!("This stays where it is. {why}"),
                    None => String::new(),
                });
            }
            let on = which.iter().any(|i| !ones[*i].on);
            let ticks = &mut self.draft.borrow_mut().ticks;
            for i in which {
                ones[i].on = on;
                ticks.insert(ones[i].path.clone(), on);
            }
        }
        self.say("");
        self.refresh();
    }

    /// Opens or closes a part. On a file, closing goes to the part it is in.
    fn unfold(self: &Rc<Self>, at: u32, open: Option<bool>) {
        let p = match self.line(at) {
            Some(Line::Part(p)) => p,
            Some(Line::One(i)) if open == Some(false) => {
                let parts = self.parts.borrow();
                let p = parts.iter().position(|p| p.of.contains(&i));
                drop(parts);
                let head = (0..at).rev();
                let mut head = head.filter(|a| self.line(*a) == p.map(Line::Part));
                return head.next().into_iter().for_each(|a| self.go(a));
            }
            _ => return,
        };
        let parts = self.parts.borrow();
        let part = &parts[p];
        {
            let set = &mut self.draft.borrow_mut().open;
            let is = set.contains(&part.goes);
            match open.unwrap_or(!is) {
                now if now == is => return,
                true => set.insert(part.goes.clone()),
                false => set.remove(&part.goes),
            };
        }
        let new = self.below(part);
        let old = if new.is_empty() { part.of.len() } else { 0 };
        drop(parts);
        let new: Vec<_> = new.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.splice(at + 1, old as u32, &new);
        self.refresh();
        self.look();
    }

    /// Shows what is in the selected file, if that is wanted.
    fn look(&self) {
        let review = self.pages.visible_child_name().as_deref() == Some("review");
        if !review || !self.preview.root.is_visible() {
            return self.preview.clear();
        }
        let set = self.chosen.selection();
        // Not `picked`: a key held down with Shift may select very many.
        let line = (set.size() == 1)
            .then(|| self.line(set.minimum()))
            .flatten();
        self.preview.show(match line {
            Some(Line::One(i)) => {
                let o = &self.ones.borrow()[i];
                let d = self.draft.borrow();
                let group = d.found.as_ref().zip(o.group).map(|(f, g)| &f.groups[g]);
                let known = group.and_then(|g| g.iter().find(|f| f.path == o.path));
                Aim::One(preview::Item {
                    path: self.known.borrow().drive.path.join(&o.path),
                    is_dir: false,
                    size: known.map_or(0, |f| f.size),
                    mtime: known.map_or(0, |f| f.mtime),
                })
            }
            None if set.size() > 1 => Aim::Many(set.size()),
            _ => Aim::Nothing,
        });
    }

    /// Shows or hides the preview. The window grows by it, so that the list keeps its room.
    fn turn_preview(&self, on: bool) {
        self.preview.root.set_visible(on);
        let by = if on { BESIDE } else { -BESIDE };
        self.win
            .set_default_width(self.win.default_width().saturating_add(by).max(BESIDE));
        if let Some(app) = self.app.upgrade() {
            app.set_review_preview(on);
        }
        self.look();
    }

    /// Asks where the selected files are to go.
    fn choose(self: &Rc<Self>) {
        let which: Vec<_> = {
            let ones = self.ones.borrow();
            let all = self.picked_ones().into_iter();
            all.filter(|i| ones[*i].group.is_some())
                .map(|i| ones[i].path.clone())
                .collect()
        };
        let Some(found) = self.draft.borrow().found.clone() else {
            return;
        };
        if which.is_empty() {
            return self.say("This can't be sorted, so it has no folder to change");
        }
        // The categories, and the folders in them that are in use here.
        let mut to: Vec<(String, PathBuf, Place)> = vec![];
        for (i, c) in found.cats.iter().enumerate() {
            let title = self.title(&Goes::To(i, c.folder.clone()));
            to.push((title, c.folder.clone(), i.into()));
        }
        for p in self.parts.borrow().iter() {
            let place = self.ones.borrow()[p.of.start].place.clone();
            if let (Goes::To(i, _), Some(place)) = (&p.goes, place) {
                if !place.below().is_empty() {
                    to.push((self.title(&p.goes), found.cats[*i].folder.clone(), place));
                }
            }
        }
        to.sort_by_key(|t| t.0.to_lowercase());
        let to = Rc::new(to);
        let shown: Rc<RefCell<Vec<usize>>> = Rc::default();
        let (t, s) = (to.clone(), shown.clone());
        let find = move |q: &str, show: &picker::Show| {
            let q = q.to_lowercase();
            let hits = (0..t.len()).filter(|i| t[*i].0.to_lowercase().contains(&q));
            let hits: Vec<usize> = hits.collect();
            let row = |i: &usize| picker::Row {
                text: t[*i].0.clone(),
                side: String::new(),
                marks: vec![],
            };
            let rows = hits.iter().map(row).collect();
            s.replace(hits);
            show(rows, "", true);
        };
        let w = Rc::downgrade(self);
        let go = move |i: usize| {
            let Some(w) = w.upgrade() else { return };
            let i = shown.borrow().get(i).copied();
            if let Some((_, folder, place)) = i.and_then(|i| to.get(i)) {
                w.send(&which, folder, place);
            }
        };
        let cut = gtk::pango::EllipsizeMode::Start;
        let hint = "Type part of the folder";
        picker::open(&self.win, "Move them to", hint, cut, find, go);
    }

    fn send(self: &Rc<Self>, which: &[PathBuf], folder: &Path, place: &Place) {
        {
            let mut d = self.draft.borrow_mut();
            for p in which {
                d.ticks.remove(p);
                d.to.insert(p.clone(), (folder.into(), place.clone()));
            }
        }
        self.arrange();
        self.offer(which, folder);
    }

    /// A rule, if the same was done by hand several times.
    fn offer(&self, which: &[PathBuf], folder: &Path) {
        let mut d = self.draft.borrow_mut();
        // Each ending once: there can be very many files.
        let mut tried = HashSet::new();
        for p in which {
            let end = ending(p);
            if !tried.insert(end.clone()) {
                continue;
            }
            let like = |(p, to): &(&PathBuf, &(PathBuf, Place))| ending(p) == end && to.0 == folder;
            let like: Vec<_> = d.to.iter().filter(like).map(|l| l.0.clone()).collect();
            if end.is_empty() || like.len() < ALIKE {
                continue;
            }
            if !d.offered.insert((end.clone(), folder.into())) {
                continue;
            }
            let mut rule = rule_for(p, folder.into());
            if like.iter().any(|l| l.parent() != p.parent()) {
                rule.from = PathBuf::new();
            }
            let title = short(folder, &self.known.borrow().base);
            let n = number(like.len() as u64);
            self.offer_text.set_text(&format!(
                "You sent {n} {end} files to {title}. Make a rule for them?"
            ));
            self.offer_rule.replace(Some(rule));
            self.offer.set_visible(true);
            return;
        }
    }

    /// The window with the rules, with one for the selected file.
    fn make_rule(self: &Rc<Self>) {
        let rule = {
            let ones = self.ones.borrow();
            let all = self.picked_ones();
            let one = all.iter().map(|i| &ones[*i]).find(|o| o.group.is_some());
            let Some(one) = one else {
                return self.say("Choose a file first. The rule will be for files like it");
            };
            let found = self.draft.borrow().found.clone();
            let cat = one.place.as_ref().zip(found);
            let cat = cat.and_then(|(p, f)| Some(f.cats.get(p.category)?.folder.clone()));
            rule_for(&one.path, cat.unwrap_or_default())
        };
        self.edit_rules(Some(rule), Win::start);
    }

    /// A path that says which drive is meant.
    fn here(&self) -> PathBuf {
        let k = self.known.borrow();
        k.drive.path.join(&k.base)
    }

    fn edit_rules(self: &Rc<Self>, more: Option<KeptRule>, then: fn(&Rc<Win>)) {
        if let Some(app) = self.app.upgrade() {
            let w = Rc::downgrade(self);
            let done = Rc::new(move || w.upgrade().iter().for_each(then));
            rules::open_for(&app, self.here(), &self.win, more, done);
        }
    }

    fn edit_folders(self: &Rc<Self>) {
        if let Some(app) = self.app.upgrade() {
            let w = Rc::downgrade(self);
            let done = Rc::new(move || w.upgrade().iter().for_each(Win::check));
            sorting::open_for(&app, self.here(), &self.win, done);
        }
    }

    fn page(&self, name: &str) {
        let page = if name == "moving" { "busy" } else { name };
        self.pages.set_visible_child_name(page);
        self.moving.set(name == "moving");
        if name != "review" {
            // Nothing holds a file open while files are looked at or moved.
            self.preview.clear();
        }
        let (step, back, next) = match name {
            "folders" => ("1 of 3: Choose folders", false, "_Next"),
            "into" => ("2 of 3: Where files may go", true, "_Next"),
            "busy" => ("3 of 3: Review", true, "_Next"),
            "moving" => ("Moving", false, "_Stop"),
            "done" => ("Done", false, "_Done"),
            _ => ("3 of 3: Review", true, "Move 0 files"),
        };
        self.step.set_text(step);
        self.back.set_visible(back);
        self.next.set_label(next);
        self.say("");
        self.next.set_sensitive(!matches!(name, "review" | "busy"));
        self.close.set_visible(!matches!(name, "moving" | "done"));
    }

    /// The second page, with what is kept now.
    fn check(self: &Rc<Self>) {
        self.page("into");
        self.next.set_sensitive(false);
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let (here, home, quick) = (self.here(), glib::home_dir(), app.quick.clone());
        let usual: Vec<_> = usual().into_iter().map(|u| u.0).collect();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
                rules::read(&here, &home, &usual, &ops?)
            });
            let done = work.await;
            let Some(w) = w.upgrade() else { return };
            match done {
                Ok(Ok(k)) => {
                    w.known.replace(k);
                    w.show_into();
                }
                Ok(Err(e)) => w.say(&e.to_string()),
                Err(_) => w.say("The folders of this drive could not be read"),
            }
        });
    }

    fn show_into(&self) {
        while let Some(c) = self.into.first_child() {
            self.into.remove(&c);
        }
        let known = self.known.borrow();
        let line = |text: &str, class: &str| {
            let l = props::text(text);
            l.set_selectable(false);
            if !class.is_empty() {
                l.add_css_class(class);
            }
            self.into.append(&l);
        };
        for c in &known.cats {
            line(&short(&c.folder, &known.base), "heading");
            let takes = c.takes.map(|t| format!("Gets by itself: {}", t.text()));
            let none = "Gets only what you or your rules put there";
            line(takes.as_deref().unwrap_or(none), "dim-label");
        }
        if known.cats.is_empty() {
            line("No folders are chosen yet. Press “Change the folders”.", "");
        }
        let rules = match known.rules.len() {
            0 => "You have no rules of your own".into(),
            1 => "1 rule of your own is asked first".into(),
            n => format!("{n} rules of your own are asked first"),
        };
        line(&rules, "");
        let ready = !known.cats.is_empty();
        if self.pages.visible_child_name().as_deref() == Some("into") {
            self.next.set_sensitive(ready);
        }
    }

    fn turn(&self) -> u32 {
        self.round.set(self.round.get().wrapping_add(1));
        self.round.get()
    }

    /// Ends what is under way. What comes next has this.
    fn renew(&self) -> Arc<Going> {
        let new = Arc::new(Going::default());
        let old = self.going.replace(new.clone());
        old.stop.store(true, Relaxed);
        new
    }

    /// Looks for suggestions. What the user decided about a file stays.
    fn start(self: &Rc<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let (places, inside) = {
            let d = self.draft.borrow();
            let on = d.places.iter().filter(|p| p.1);
            (on.map(|p| p.0.clone()).collect::<Vec<_>>(), d.inside)
        };
        self.offer.set_visible(false);
        self.page("busy");
        let (going, round) = (self.renew(), self.turn());
        self.doing.set_text("Looking at the files…");
        self.bar.set_fraction(0.0);
        self.watch(going.clone(), round, "Looked at");
        let (drive, home) = (self.known.borrow().drive.clone(), glib::home_dir());
        let (quick, w) = (app.quick.clone(), Rc::downgrade(self));
        let looked = self.preview.root.is_visible();
        // Labels are there to judge it by, so it has no say in which files are asked about.
        let read = (!label::on()).then(|| app.prefs.borrow().local());
        glib::spawn_future_local(async move {
            let read = match read {
                Some(Some(which)) => Some(Some(language::with_key(which, true).await)),
                Some(None) => Some(None),
                None => None,
            };
            if looked {
                // Or the file that was shown would count as open in a program.
                glib::timeout_future(LET_GO).await;
            }
            let work = gio::spawn_blocking(move || {
                let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
                look_through(&drive, &places, inside, &ops?, &home, read, &going)
            });
            let done = work.await;
            let Some(w) = w.upgrade().filter(|w| w.round.get() == round) else {
                return;
            };
            match done {
                Ok(Ok(found)) if label::on() => {
                    w.page("into");
                    w.show_into();
                    let known = w.known.borrow();
                    let (drive, base) = (known.drive.clone(), known.base.clone());
                    let (cats, groups, picks) = (found.cats, found.groups, found.picks);
                    label::open(&app, &w.win, drive, base, cats, groups, picks);
                }
                Ok(Ok(found)) => {
                    let mut d = w.draft.borrow_mut();
                    // The categories may be others by now, and in another order.
                    d.to.retain(|_, (folder, place)| {
                        let at = found.cats.iter().position(|c| c.folder == *folder);
                        place.category = at.unwrap_or(0);
                        at.is_some()
                    });
                    d.found = Some(Arc::new(found));
                    drop(d);
                    w.arrange();
                }
                r => {
                    w.turn();
                    w.page("into");
                    w.show_into();
                    w.say(&match r {
                        Ok(Err(e)) => e.to_string(),
                        _ => "The files could not be looked at".into(),
                    });
                }
            }
        });
    }

    /// Asks the drive what would happen, and shows it.
    fn arrange(self: &Rc<Self>) {
        let (found, to, ticks) = {
            let d = self.draft.borrow();
            let Some(found) = d.found.clone() else {
                return;
            };
            (found, d.to.clone(), d.ticks.clone())
        };
        let (going, round) = (self.renew(), self.turn());
        let path = self.known.borrow().drive.path.clone();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let f = found.clone();
            let work = gio::spawn_blocking(move || lines(&path, &f, &to, &ticks, &going.stop));
            let done = work.await;
            let Some(w) = w.upgrade().filter(|w| w.round.get() == round) else {
                return;
            };
            let why = match done {
                Ok(Ok(ones)) => return w.show(&found, ones),
                Ok(Err(e)) if e.kind() == stopped().kind() => return,
                Ok(Err(e)) => e.to_string(),
                Err(_) => "The files could not be looked at".into(),
            };
            w.page("into");
            w.show_into();
            w.say(&why);
        });
    }

    fn show(self: &Rc<Self>, found: &Found, ones: Vec<One>) {
        let time = glib::DateTime::from_unix_local(found.at);
        let time = time.and_then(|t| t.format("%H:%M")).unwrap_or_default();
        let mut made = match ones.is_empty() {
            true => "There is nothing to sort in these folders".into(),
            false => format!("As the files were at {time}. Nothing has been moved yet."),
        };
        let by_text = |p: &Pick| matches!(p, Pick::To(_, r) if r.is_guess());
        if found.picks.iter().any(by_text) {
            made += "\nWhat a language model suggests is marked “experimental” and has no tick.";
        }
        let archive = |p: &Pick| {
            matches!(
                p,
                Pick::To(_, organizer::Reason::Kind(organizer::Takes::Archives))
            )
        };
        if found.picks.iter().any(archive) {
            made += "\nArchives have no tick, because many belong with what is packed in them.";
        }
        if let Some(why) = &found.silent {
            made += &format!("\n{why}");
        }
        self.made.set_text(&made);
        if self.pages.visible_child_name().as_deref() != Some("review") {
            self.page("review");
        }
        // The first part shows what this is about.
        let mut d = self.draft.borrow_mut();
        if d.open.is_empty() {
            d.open.extend(ones.first().map(|o| o.goes.clone()));
        }
        drop(d);
        self.put(ones);
    }

    fn key(self: &Rc<Self>, key: gtk::gdk::Key, held: gtk::gdk::ModifierType) -> bool {
        use gtk::gdk::{Key, ModifierType as M};
        if held.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK) {
            return false;
        }
        let at = self.picked().first().copied();
        match key {
            Key::space => self.toggle(self.picked_ones()),
            Key::m | Key::M => self.choose(),
            Key::r | Key::R => self.make_rule(),
            Key::p | Key::P => self
                .preview_button
                .set_active(!self.preview_button.is_active()),
            Key::Left => at.into_iter().for_each(|a| self.unfold(a, Some(false))),
            Key::Right => at.into_iter().for_each(|a| self.unfold(a, Some(true))),
            _ => return false,
        }
        true
    }

    fn set_up_list(self: &Rc<Self>) {
        let make = gtk::SignalListItemFactory::new();
        let w = Rc::downgrade(self);
        make.connect_setup(move |_, li| {
            let Some(li) = li.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let label = |class: &str, width: i32| {
                let l = gtk::Label::builder()
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .single_line_mode(true)
                    .build();
                if width > 0 {
                    l.set_width_request(width);
                    l.set_max_width_chars(1);
                    l.add_css_class(class);
                }
                l
            };
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let arrow = look::icon("fm-chevron-right-symbolic");
            arrow.add_css_class("arrow");
            // The list has the focus and the keys.
            let tick = gtk::CheckButton::builder()
                .focusable(false)
                .focus_on_click(false)
                .build();
            let name = label("", 0);
            name.set_hexpand(true);
            b.append(&arrow);
            b.append(&tick);
            b.append(&name);
            b.append(&label("dim-label", 170));
            b.append(&label("dim-label", 250));
            li.set_child(Some(&b));
            let (own, item) = (w.clone(), li.downgrade());
            tick.connect_toggled(move |_| {
                let (Some(w), Some(li)) = (own.upgrade(), item.upgrade()) else {
                    return;
                };
                if !w.filling.get() {
                    if let Some(l) = w.line(li.position()) {
                        w.toggle(w.under(l).collect());
                    }
                    w.fill(&li);
                }
            });
            let (w, item) = (w.clone(), li.downgrade());
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                if let (Some(w), Some(li)) = (w.upgrade(), item.upgrade()) {
                    w.unfold(li.position(), None);
                }
            });
            arrow.add_controller(click);
        });
        let w = Rc::downgrade(self);
        make.connect_bind(move |_, li| {
            let li = li.downcast_ref::<gtk::ListItem>();
            if let Some((w, li)) = w.upgrade().zip(li) {
                w.bound.borrow_mut().push(li.clone());
                w.fill(li);
            }
        });
        let w = Rc::downgrade(self);
        make.connect_unbind(move |_, li| {
            if let Some(w) = w.upgrade() {
                w.bound.borrow_mut().retain(|b| b != li);
            }
        });
        self.list.set_factory(Some(&make));
        let w = Rc::downgrade(self);
        self.chosen.connect_selection_changed(move |_, _, _| {
            if let Some(w) = w.upgrade() {
                w.look();
            }
        });
        let w = Rc::downgrade(self);
        self.list.connect_activate(move |_, at| {
            if let Some(w) = w.upgrade() {
                w.unfold(at, None);
            }
        });
        let keys = gtk::EventControllerKey::new();
        // Before the list, for which Space selects.
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, held| {
            match w.upgrade().is_some_and(|w| w.key(key, held)) {
                true => glib::Propagation::Stop,
                false => glib::Propagation::Proceed,
            }
        });
        self.list.add_controller(keys);
    }

    /// The first page: a tick for each folder.
    fn set_up_folders(self: &Rc<Self>) {
        let known = self.known.borrow();
        {
            let mut d = self.draft.borrow_mut();
            let old = std::mem::take(&mut d.places);
            let downloads = glib::user_special_dir(glib::UserDirectory::Downloads);
            let usual = |p: &Path| downloads.as_deref() == Some(&known.drive.path.join(p));
            // The first time: the folder that is shown, which comes first, or else the downloads.
            let here = known.places.first() != Some(&known.base);
            for (i, p) in known.places.iter().enumerate() {
                let was = old.iter().find(|o| o.0 == *p).map(|o| o.1);
                let first = old.is_empty() && if here { i == 0 } else { usual(p) };
                d.places.push((p.clone(), was.unwrap_or(first)));
            }
            // Folders that were added before and are still wanted.
            for o in old.into_iter().filter(|o| o.1) {
                if d.places.iter().all(|p| p.0 != o.0) {
                    d.places.push(o);
                }
            }
        }
        let places = self.draft.borrow().places.clone();
        for (i, (p, on)) in places.iter().enumerate() {
            let text = short(p, &known.base);
            let c = gtk::CheckButton::with_label(&visible(&text));
            c.set_active(*on);
            if let Some(l) = c.last_child().and_downcast::<gtk::Label>() {
                l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            }
            look::spoken(&c, &text);
            let w = Rc::downgrade(self);
            c.connect_toggled(move |c| {
                if let Some(w) = w.upgrade() {
                    w.draft.borrow_mut().places[i].1 = c.is_active();
                    w.can_go_on();
                }
            });
            self.folders.append(&c);
        }
        let inside = gtk::CheckButton::with_label("Also the folders inside them");
        inside.set_margin_top(12);
        inside.set_active(self.draft.borrow().inside);
        let w = Rc::downgrade(self);
        inside.connect_toggled(move |c| {
            if let Some(w) = w.upgrade() {
                w.draft.borrow_mut().inside = c.is_active();
            }
        });
        self.folders.append(&inside);
    }

    fn can_go_on(&self) {
        let any = self.draft.borrow().places.iter().any(|p| p.1);
        self.next.set_sensitive(any);
    }

    /// Moves what is ticked. This is the one place where the review leads to a change.
    fn go_ahead(self: &Rc<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let (groups, by_hand) = {
            let (ones, d) = (self.ones.borrow(), self.draft.borrow());
            let on: Vec<_> = ones.iter().filter(|o| o.on && o.can).collect();
            let groups: Vec<Vec<Move>> = on.iter().map(|o| o.moves.clone()).collect();
            let by_hand = on.iter().filter_map(|o| lesson(o, &d));
            (groups, by_hand.collect::<Vec<_>>())
        };
        let n: usize = groups.iter().map(Vec::len).sum();
        if n == 0 {
            return;
        }
        self.offer.set_visible(false);
        self.page("moving");
        self.doing.set_text("Moving…");
        self.bar.set_fraction(0.0);
        let (going, round) = (self.renew(), self.turn());
        going.all.store(n, Relaxed);
        self.watch(going.clone(), round, "Moved");
        let (drive, quick) = (self.known.borrow().drive.clone(), app.quick.clone());
        let w = self.clone(); // stays until it is over, whatever happens to the window
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
                let (stop, seen) = (&going.stop, &going.seen);
                let mut ops = ops?;
                let t = ops.tidy(&drive.uuid, &drive.path, &groups, stop, seen)?;
                Ok((t, learn(&ops, &drive, by_hand)))
            });
            let done = work.await;
            w.turn();
            // The suggestions are of before.
            w.draft.replace_with(|d| Draft {
                places: std::mem::take(&mut d.places),
                inside: d.inside,
                ..Draft::default()
            });
            app.reload_all();
            let base = w.known.borrow().base.clone();
            let (text, left, group) = match done {
                Ok(Ok((t, learned))) => {
                    let mut text = format!("Moved {}.", files(t.moved));
                    match t.left.len() {
                        0 => {}
                        1 => text += " 1 stayed where it was.",
                        n => text += &format!(" {} stayed where they were.", number(n as u64)),
                    }
                    if t.stopped {
                        text += " Stopped before the rest.";
                    }
                    if let Some(p) = &t.problem {
                        text += &format!(" It could not go on: {p}.");
                    }
                    match learned {
                        Ok(0) => {}
                        Ok(n) => {
                            let what = match n {
                                1 => "The document you sorted by hand is an example".into(),
                                n => format!("The {n} documents you sorted by hand are examples"),
                            };
                            text += &format!(
                                "\n{what} from now on. See “What sorting has learned from you” \
                                 in the menu."
                            );
                        }
                        Err(e) => text += &format!("\nYour choice was not remembered: {e}."),
                    }
                    let line = |(p, why): (PathBuf, String)| {
                        let p = p.strip_prefix(&base).unwrap_or(&p);
                        format!("{}: {why}", visible(p.as_os_str()))
                    };
                    (text, t.left.into_iter().map(line).collect(), t.group)
                }
                Ok(Err(e)) => (format!("Nothing was moved: {}", ops::why(&e)), vec![], None),
                Err(_) => {
                    let text = "This was interrupted by a fault in the program. Start it again: \
                                it then finds out where each file is";
                    (text.into(), vec![], None)
                }
            };
            w.finished(&text, left, group);
        });
    }

    /// Shows how far it is, until the round is over.
    fn watch(self: &Rc<Self>, going: Arc<Going>, round: u32, word: &'static str) {
        let w = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let Some(w) = w.upgrade().filter(|w| w.round.get() == round) else {
                return glib::ControlFlow::Break;
            };
            let (seen, all) = (going.seen.load(Relaxed), going.all.load(Relaxed));
            if all == 0 {
                w.bar.pulse();
            } else {
                w.bar.set_fraction(seen as f64 / all as f64);
                let (seen, all) = (number(seen as u64), number(all as u64));
                if !going.stop.load(Relaxed) {
                    w.doing.set_text(&format!("{word} {seen} of {all}"));
                }
            }
            glib::ControlFlow::Continue
        });
    }

    fn stop_moving(&self) {
        self.going.borrow().stop.store(true, Relaxed);
        self.doing.set_text("Stopping after this file…");
        self.next.set_sensitive(false);
    }

    fn finished(&self, text: &str, left: Vec<String>, group: Option<i64>) {
        self.page("done");
        self.result.set_text(text);
        look::spoken(&self.result, text);
        let left: Vec<&str> = left.iter().map(|l| &l[..]).collect();
        self.left.splice(0, self.left.n_items(), &left);
        self.group.set(group);
        self.undo.set_visible(group.is_some());
        // The list, and the line about undoing.
        if let Some(list) = self.undo.parent().and_then(|p| p.next_sibling()) {
            list.set_visible(!left.is_empty());
            if let Some(hint) = list.next_sibling() {
                hint.set_visible(group.is_some());
            }
        }
        self.next.grab_focus();
    }

    fn put_back(self: &Rc<Self>) {
        let (Some(app), Some(group)) = (self.app.upgrade(), self.group.get()) else {
            return;
        };
        self.page("moving");
        // Putting back has no stop: half of it would be a third state.
        self.next.set_sensitive(false);
        self.doing.set_text("Putting the files back…");
        let round = self.turn();
        self.watch(self.renew(), round, "");
        let (w, quick) = (self.clone(), app.quick.clone());
        glib::spawn_future_local(async move {
            let work = gio::spawn_blocking(move || {
                let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
                let mut ops = ops.map_err(|e| (e.to_string(), vec![]))?;
                let r = ops.undo_group(group);
                r.map_err(|e| (ops::why(&e), ops.trouble().to_vec()))
            });
            let done = work.await;
            w.turn();
            app.reload_all();
            match done {
                Ok(Ok(_)) => w.finished("All files are back where they were.", vec![], None),
                Ok(Err((why, left))) if left.is_empty() => w.finished(&why, left, Some(group)),
                Ok(Err((_, left))) => {
                    let n = files(left.len());
                    let text =
                        format!("{n} could not be put back. All others are where they were.");
                    w.finished(&text, left, Some(group));
                }
                Err(_) => w.finished("Putting the files back failed", vec![], Some(group)),
            }
        });
    }

    fn first(&self) {
        self.page("folders");
        self.can_go_on();
    }

    fn forward(self: &Rc<Self>) {
        match self.pages.visible_child_name().as_deref() {
            Some("folders") => self.check(),
            Some("into") => self.start(),
            Some("review") => self.go_ahead(),
            Some("busy") if self.moving.get() => self.stop_moving(),
            Some("done") => self.win.close(),
            _ => {}
        }
    }

    fn backward(self: &Rc<Self>) {
        match self.pages.visible_child_name().as_deref() {
            Some("into") => self.first(),
            _ => {
                self.renew();
                self.turn();
                self.check();
            }
        }
    }
}

/// For the drive that the folder being shown is on.
pub fn open(app: &Rc<App>) {
    let Some(folder) = app.current().map(|p| p.path()) else {
        return;
    };
    if remote::split(&folder).is_some() {
        return app.say("Files on a server can't be sorted");
    }
    let usual: Vec<_> = usual().into_iter().map(|u| u.0).collect();
    let (home, quick, app) = (glib::home_dir(), app.quick.clone(), app.clone());
    glib::spawn_future_local(async move {
        let work = gio::spawn_blocking(move || {
            let ops = quick.lock().unwrap_or_else(|e| e.into_inner()).sibling();
            rules::read(&folder, &home, &usual, &ops?)
        });
        match work.await {
            Ok(Ok(known)) => show(&app, known),
            Ok(Err(e)) => app.say(&e.to_string()),
            Err(_) => app.say("The folders of this drive could not be read"),
        }
    });
}

fn show(app: &Rc<App>, known: rules::Known) {
    let beside = app.prefs.borrow().review_preview();
    let drive = match (known.drive.path.file_name(), known.base.file_name()) {
        // The home folder is what people know.
        (_, Some(_)) => "your home folder".to_owned(),
        (Some(n), None) => visible(n),
        (None, None) => "this drive".to_owned(),
    };
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .modal(true)
        .title("Tidy up")
        .default_width(860 + if beside { BESIDE } else { 0 })
        .default_height(600)
        .build();
    look::escape_closes(&win);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.add_css_class("props");
    let words = |t: &str, class: &str| {
        let l = props::text(t);
        l.set_selectable(false);
        l.add_css_class(class);
        l
    };
    let line = |all: &[&gtk::Widget]| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        all.iter().for_each(|w| b.append(*w));
        b
    };
    let step = gtk::Label::new(None);
    step.add_css_class("dim-label");
    let head = words(&format!("Tidy up {drive}"), "state-title");
    page.append(&line(&[head.upcast_ref(), step.upcast_ref()]));
    let stay = match label::on() {
        true => "Nothing is moved. You will be asked where some of the files belong.",
        false => "Files stay on this drive. Nothing is moved before you have looked at it.",
    };
    page.append(&words(stay, "dim-label"));

    let pages = gtk::Stack::builder().vexpand(true).build();
    let column = || gtk::Box::new(gtk::Orientation::Vertical, 6);
    let scrolled = |w: &gtk::Widget| {
        gtk::ScrolledWindow::builder()
            .child(w)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build()
    };
    let (one, folders) = (column(), column());
    one.append(&words("Which folders are to be tidied up?", "heading"));
    one.append(&scrolled(folders.upcast_ref()));
    pages.add_named(&one, Some("folders"));

    let (two, into) = (column(), column());
    two.append(&words("Files may go into these folders", "heading"));
    two.append(&scrolled(into.upcast_ref()));
    let edit_folders = gtk::Button::with_mnemonic("Change the _folders");
    let edit_rules = gtk::Button::with_mnemonic("Change the _rules");
    two.append(&line(&[edit_folders.upcast_ref(), edit_rules.upcast_ref()]));
    pages.add_named(&two, Some("into"));

    let busy = column();
    busy.set_valign(gtk::Align::Center);
    let (doing, bar) = (gtk::Label::new(None), gtk::ProgressBar::new());
    look::spoken(&bar, "Looking at the files");
    busy.append(&doing);
    busy.append(&bar);
    pages.add_named(&busy, Some("busy"));

    let three = column();
    let made = words("", "dim-label");
    let again = gtk::Button::with_mnemonic("Look _again");
    let preview_button = gtk::ToggleButton::with_label("Preview");
    preview_button.set_tooltip_text(Some("Show what is in the selected file (P)"));
    // The list keeps the keys.
    preview_button.set_focus_on_click(false);
    preview_button.set_active(beside);
    three.append(&line(&[
        made.upcast_ref(),
        preview_button.upcast_ref(),
        again.upcast_ref(),
    ]));
    let offer_text = props::text("");
    offer_text.set_selectable(false);
    let make = gtk::Button::with_mnemonic("Make a r_ule");
    let no = look::button("fm-x-symbolic", "No rule", "");
    let offer = line(&[offer_text.upcast_ref(), make.upcast_ref(), no.upcast_ref()]);
    offer.add_css_class("old");
    offer.set_visible(false);
    three.append(&offer);
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let chosen = gtk::MultiSelection::new(Some(store.clone()));
    let list = gtk::ListView::builder().model(&chosen).build();
    list.add_css_class("review");
    look::spoken(&list, "Suggestions");
    let preview = Preview::new(None, 800);
    preview.root.set_width_request(BESIDE);
    preview.root.set_visible(beside);
    // The list keeps its width, whatever the preview shows.
    let both = gtk::Paned::builder()
        .start_child(&scrolled(list.upcast_ref()))
        .end_child(&preview.root)
        .resize_end_child(false)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .build();
    three.append(&both);
    let keys = "Space ticks. M changes the folder. R makes a rule. P shows what is in the file. \
                Left and Right close and open.";
    three.append(&words(keys, "small"));
    pages.add_named(&three, Some("review"));
    let four = column();
    let result = words("", "heading");
    let left = gtk::StringList::new(&[]);
    let make_line = gtk::SignalListItemFactory::new();
    make_line.connect_setup(|_, li| {
        let l = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        if let Some(li) = li.downcast_ref::<gtk::ListItem>() {
            li.set_child(Some(&l));
        }
    });
    make_line.connect_bind(|_, li| {
        let li = li.downcast_ref::<gtk::ListItem>();
        let text = li.and_then(|li| li.item().and_downcast::<gtk::StringObject>());
        let label = li.and_then(|li| li.child().and_downcast::<gtk::Label>());
        if let Some((l, t)) = label.zip(text) {
            l.set_text(&t.string());
            l.set_tooltip_text(Some(&t.string()));
            if let Some(row) = l.parent() {
                look::spoken(&row, &t.string());
            }
        }
    });
    let stayed = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(left.clone())))
        .factory(&make_line)
        .css_classes(["review"])
        .build();
    look::spoken(&stayed, "Files that stayed");
    let undo = gtk::Button::with_mnemonic("_Undo all");
    let hint = words(
        "Undo is also in the history, later and after a restart.",
        "small",
    );
    four.append(&line(&[result.upcast_ref(), undo.upcast_ref()]));
    four.append(&scrolled(stayed.upcast_ref()));
    four.append(&hint);
    pages.add_named(&four, Some("done"));
    page.append(&pages);

    let note = props::text("");
    note.set_selectable(false);
    page.append(&note);
    let button = |t: &str| gtk::Button::with_mnemonic(t);
    let (close, back, next) = (button("_Close"), button("_Back"), button("_Next"));
    next.add_css_class("suggested-action");
    // Stays when a button goes away.
    let room = gtk::Box::builder().hexpand(true).build();
    page.append(&line(&[
        close.upcast_ref(),
        room.upcast_ref(),
        back.upcast_ref(),
        next.upcast_ref(),
    ]));
    win.set_child(Some(&page));

    let draft = app.drafts.borrow_mut();
    let draft = { draft }
        .entry(known.drive.uuid.clone())
        .or_default()
        .clone();
    let w = Rc::new(Win {
        app: Rc::downgrade(app),
        win,
        known: RefCell::new(known),
        draft,
        pages,
        step,
        note,
        folders,
        into,
        bar,
        doing,
        offer,
        offer_text,
        offer_rule: RefCell::default(),
        made,
        list,
        store,
        chosen,
        preview,
        preview_button,
        ones: RefCell::default(),
        parts: RefCell::default(),
        bound: RefCell::default(),
        filling: Cell::default(),
        close,
        back,
        next,
        moving: Cell::default(),
        result,
        left,
        undo,
        group: Cell::default(),
        going: RefCell::default(),
        round: Cell::default(),
    });
    w.set_up_list();
    w.set_up_folders();
    let on = |b: &gtk::Button, f: fn(&Rc<Win>)| {
        let w = Rc::downgrade(&w);
        b.connect_clicked(move |_| w.upgrade().iter().for_each(f));
    };
    on(&w.close, |w| w.win.close());
    on(&w.undo, Win::put_back);
    on(&w.back, Win::backward);
    on(&w.next, Win::forward);
    on(&edit_folders, Win::edit_folders);
    on(&edit_rules, |w| w.edit_rules(None, Win::check));
    on(&again, Win::start);
    let own = Rc::downgrade(&w);
    w.preview_button.connect_toggled(move |b| {
        if let Some(w) = own.upgrade() {
            w.turn_preview(b.is_active());
        }
    });
    on(&no, |w| w.offer.set_visible(false));
    on(&make, |w| {
        w.offer.set_visible(false);
        let rule = w.offer_rule.take();
        w.edit_rules(rule, Win::start);
    });
    w.first();
    w.win.present();
    w.next.grab_focus();
    // What was looked through before is still there.
    w.arrange();
    // Kept until the window closes. The choices stay in `App::drafts`.
    let own = RefCell::new(Some(w.clone()));
    w.win.connect_close_request(move |_| {
        if own.borrow().as_ref().is_some_and(|w| w.moving.get()) {
            // Escape too: the result would be missed.
            return glib::Propagation::Stop;
        }
        if let Some(w) = own.take() {
            w.turn();
            w.renew().stop.store(true, Relaxed);
            w.preview.clear();
        }
        glib::Propagation::Proceed
    });
}

#[test]
fn choices_of_the_user_count_more() {
    let t = std::env::temp_dir().join(format!("app-review-{}", std::process::id()));
    std::fs::create_dir_all(t.join("in")).unwrap();
    std::fs::create_dir_all(t.join("Docs")).unwrap();
    let mut groups = vec![];
    for n in ["a.pdf", "b.pdf", "c.pdf", "odd", "taken", "y.zip", "z.zip"] {
        std::fs::write(t.join("in").join(n), "x").unwrap();
        let m = std::fs::metadata(t.join("in").join(n)).unwrap();
        groups.push(vec![Item {
            path: Path::new("in").join(n),
            size: m.len(),
            mtime: std::os::unix::fs::MetadataExt::mtime(&m),
        }]);
    }
    std::fs::write(t.join("Docs/taken"), "").unwrap();
    let docs = || Pick::To(0.into(), organizer::Reason::Camera);
    let found = Found {
        at: 0,
        cats: ["Docs", "Work"].map(Category::new).into(),
        groups,
        picks: vec![
            docs(),
            docs(),
            docs(),
            Pick::NotSure(Note::NoRule),
            docs(),
            Pick::To(
                0.into(),
                organizer::Reason::Kind(organizer::Takes::Archives),
            ),
            Pick::To(0.into(), organizer::Reason::Own("*.zip".into())),
        ],
        skipped: vec![("in/x.part".into(), "is not finished".into())],
        silent: None,
    };
    let see = |to: &[(&str, usize)], ticks: &[(&str, bool)]| {
        let to = to.iter().map(|(p, c)| {
            let folder = found.cats[*c].folder.clone();
            (PathBuf::from(p), (folder, Place::from(*c)))
        });
        let ticks = ticks.iter().map(|(p, t)| (p.into(), *t)).collect();
        let all = lines(&t, &found, &to.collect(), &ticks, &AtomicBool::new(false)).unwrap();
        let line = |o: &One| {
            let goes = match &o.goes {
                Goes::To(_, f) => f.display().to_string(),
                g => format!("{g:?}"),
            };
            let name = o.path.file_name().unwrap().to_string_lossy();
            format!("{goes} {name} {}", if o.on { "yes" } else { "no" })
        };
        all.iter().map(line).collect::<Vec<_>>()
    };
    let plain = see(&[], &[]);
    // A tick from before does not make a move possible that isn't.
    let ticks = [
        ("in/a.pdf", false),
        ("in/taken", true),
        ("in/odd", true),
        ("in/y.zip", true),
    ];
    let chosen = see(&[("in/b.pdf", 1), ("in/odd", 1)], &ticks);
    std::fs::remove_dir_all(&t).unwrap();
    let want = [
        "Docs a.pdf yes",
        "Docs b.pdf yes",
        "Docs c.pdf yes",
        "Docs taken no",
        "Docs y.zip no",
        "Docs z.zip yes",
        "NotSure odd no",
        "Stays x.part no",
    ];
    assert_eq!(plain, want);
    let want = [
        "Docs a.pdf no",
        "Docs c.pdf yes",
        "Docs taken no",
        "Docs y.zip yes",
        "Docs z.zip yes",
        "Work b.pdf yes",
        "Work odd yes",
        "Stays x.part no",
    ];
    assert_eq!(chosen, want);
    let rule = rule_for(Path::new("in/Bill.PDF"), "Docs".into());
    assert_eq!((&rule.words[0][..], &rule.words[1][..]), ("", "pdf"));
    assert_eq!(rule.from, Path::new("in"));
    assert_eq!(rule_for(Path::new("README"), "".into()).words[0], "README");
}
