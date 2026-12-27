//! Alt+Enter: details, permissions and checksums. Everything slow runs off the UI thread and
//! stops when the window closes, except a permission change, which is finished and reported.
use crate::{look::name as look_name, App};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::Cell,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

/// What the window shows at once, before anything is counted.
#[derive(Default)]
struct Facts {
    /// Label and text, in order.
    rows: Vec<(&'static str, String)>,
    /// Permissions all items have, and those at least one has.
    all: u32,
    any: u32,
    folders: usize,
    files: usize,
    mine: bool,
}

pub fn when(secs: i64) -> Option<String> {
    let t = glib::DateTime::from_unix_local(secs).ok()?;
    t.format("%Y-%m-%d %H:%M:%S").ok().map(Into::into)
}

/// As `look`, on a server.
fn look_far(items: &[PathBuf]) -> io::Result<Facts> {
    use remote::Kind;
    let mut f = Facts {
        all: 0o777,
        mine: true, // only the server knows; it says no if not
        ..Facts::default()
    };
    let no = AtomicBool::new(false);
    let mut silent = false;
    for p in items {
        let (files, there) = remote::find(p)?;
        let a = files.stat(&there, &no)?;
        // WebDAV knows files and folders, no permissions.
        let web = remote::split(p).is_some_and(|s| s.0.is_web());
        if let (Kind::File | Kind::Folder, Some(m)) = (a.kind(), a.mode.filter(|_| !web)) {
            f.all &= m;
            f.any |= m & 0o777;
            match a.kind() {
                Kind::Folder => f.folders += 1,
                _ => f.files += 1,
            }
        }
        silent |= web || a.mode.is_none();
        let [one] = items else { continue };
        let kind = match a.kind() {
            Kind::Folder => "inode/directory".into(),
            Kind::Link => "inode/symlink".into(),
            Kind::Other => "application/octet-stream".into(),
            Kind::File => gio::content_type_guess(there.file_name().map(Path::new), None).0,
        };
        f.rows
            .push(("Type", gio::content_type_get_description(&kind).into()));
        f.rows
            .push(("Location", shown(remote::above(one).unwrap_or(one))));
        if a.kind() == Kind::Link {
            let to = files.read_link(&there, &no)?;
            f.rows.push(("Points to", to.to_string_lossy().into()));
        }
        f.rows.extend(
            when(a.mtime)
                .filter(|_| a.mtime > 0)
                .map(|t| ("Modified", t)),
        );
        if let Some((user, group)) = a.owner {
            let text = format!("user number {user}, group number {group}");
            f.rows.push(("Owner", text));
        }
    }
    if let [one, _, ..] = items {
        f.rows
            .push(("Location", one.parent().map_or(String::new(), shown)));
    }
    if silent {
        (f.files, f.folders) = (0, 0);
        f.rows
            .push(("Permissions", "The server doesn't say".into()));
    }
    Ok(f)
}

fn look(items: &[PathBuf]) -> io::Result<Facts> {
    if items.iter().any(|p| remote::split(p).is_some()) {
        return look_far(items);
    }
    let mut f = Facts {
        all: 0o777,
        mine: true,
        ..Facts::default()
    };
    for p in items {
        let m = p.symlink_metadata()?;
        if !(m.is_dir() || m.is_file()) {
            continue; // a link has no permissions of its own
        }
        f.all &= m.mode();
        f.any |= m.mode() & 0o777;
        f.mine &= m.uid() == ops::my_uid();
        if m.is_dir() {
            f.folders += 1;
        } else {
            f.files += 1;
        }
    }
    let [one] = items else {
        let parent = items.first().and_then(|p| p.parent());
        f.rows
            .push(("Location", parent.map_or(String::new(), shown)));
        return Ok(f);
    };
    let info = gio::File::for_path(one)
        .query_info(
            "standard::*,time::*,owner::*",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            gio::Cancellable::NONE,
        )
        .map_err(io::Error::other)?;
    if let Some(t) = info.content_type() {
        f.rows
            .push(("Type", gio::content_type_get_description(&t).into()));
    }
    f.rows
        .push(("Location", one.parent().map_or("/".into(), shown)));
    if let Some(t) = info.symlink_target() {
        let gone = if one.exists() { "" } else { " (missing)" };
        f.rows.push(("Points to", format!("{}{gone}", shown(&t))));
    }
    for (label, key) in [
        ("Modified", "time::modified"),
        ("Opened", "time::access"),
        ("Created", "time::created"),
    ] {
        let t = info.attribute_uint64(key);
        if let Some(t) = when(t as i64).filter(|_| t > 0) {
            f.rows.push((label, t));
        }
    }
    let name = |k| info.attribute_string(k).map_or(String::new(), Into::into);
    let (user, group) = (name("owner::user"), name("owner::group"));
    f.rows.push(("Owner", format!("{user}, group {group}")));
    Ok(f)
}

fn shown(p: &Path) -> String {
    remote::shown(p)
}

pub fn mode_text(m: u32) -> String {
    let rwx = |i: u32| {
        if m >> (8 - i) & 1 == 1 {
            b"rwx"[i as usize % 3]
        } else {
            b'-'
        }
    };
    let s: String = (0..9).map(|i| char::from(rwx(i))).collect();
    format!("{s} ({:03o})", m & 0o777)
}

fn plural(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn size_text(c: &ops::Count, far: bool, busy: bool) -> String {
    let mut s = glib::format_size(c.bytes).to_string();
    if !far {
        s += &format!(" ({} on the drive)", glib::format_size(c.disk));
    }
    if busy {
        s += ", still counting";
    }
    s
}

fn content_text(c: &ops::Count) -> String {
    let mut s = vec![plural(c.files, "file"), plural(c.folders, "folder")];
    for (n, what) in [
        (c.links, "link"),
        (c.special, "special file"),
        (c.elsewhere, "other drive not counted"),
        (c.unread, "unreadable item"),
    ] {
        match n {
            0 => {}
            _ if what.contains("drive") => s.push(format!("{n} on other drives, not counted")),
            _ => s.push(plural(n, what)),
        }
    }
    s.join(", ")
}

pub fn text(s: &str) -> gtk::Label {
    // set_text, never markup: this can be a file name.
    let l = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        // Or the window asks for the height it would need when very narrow.
        .width_chars(36)
        .max_width_chars(36)
        .hexpand(true)
        .build();
    l.set_text(s);
    // A broken line must not get a hyphen that is not in the name.
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
    l.set_attributes(Some(&attrs));
    l.set_can_focus(false);
    l
}

pub fn row(grid: &gtk::Grid, y: i32, label: &str, value: &gtk::Label) {
    let l = gtk::Label::builder().xalign(1.0).yalign(0.0).build();
    l.set_text(label);
    l.add_css_class("dim-label");
    grid.attach(&l, 0, y, 1, 1);
    grid.attach(value, 1, y, 1, 1);
}

fn title(s: &str) -> gtk::Label {
    let l = gtk::Label::builder().xalign(0.0).margin_top(10).build();
    l.set_text(s);
    l.add_css_class("heading");
    l
}

/// The selection, or this folder when nothing is selected.
pub fn open(app: &Rc<App>) {
    let Some(pane) = app.current() else { return };
    let mut items = pane.aimed();
    if items.is_empty() {
        items.push(pane.path());
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let its = items.clone();
        match gio::spawn_blocking(move || look(&its)).await {
            Ok(Ok(f)) => show(&app, items, f),
            Ok(Err(e)) => app.say(&format!("Couldn't read the properties: {}", ops::why(&e))),
            Err(_) => app.say("Couldn't read the properties"),
        }
    });
}

fn show(app: &Rc<App>, items: Vec<PathBuf>, facts: Facts) {
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Properties")
        .default_width(460)
        .build();
    let items = Arc::new(items);
    let closed = Arc::new(AtomicBool::new(false));
    let c = closed.clone();
    win.connect_close_request(move |_| {
        c.store(true, Ordering::Relaxed);
        glib::Propagation::Proceed
    });
    crate::look::escape_closes(&win);

    let page = gtk::Box::new(gtk::Orientation::Vertical, 8);
    page.add_css_class("props");
    let name = match items.as_slice() {
        [one] => one.file_name().map_or("/".into(), |n| n.to_string_lossy()),
        all => format!("{} items", all.len()).into(),
    };
    let head = text(&name);
    head.add_css_class("state-title");
    page.append(&head);

    let grid = gtk::Grid::builder()
        .row_spacing(5)
        .column_spacing(12)
        .build();
    let (size, content) = (text("Counting"), text(""));
    row(&grid, 0, "Size", &size);
    let mut y = 1;
    if facts.folders > 0 || items.len() > 1 {
        row(&grid, y, "Contents", &content);
        y += 1;
    }
    for (label, value) in &facts.rows {
        row(&grid, y, label, &text(value));
        y += 1;
    }
    page.append(&grid);
    measure(items.clone(), closed.clone(), size, content);

    if facts.files + facts.folders > 0 {
        permissions(app, &win, &page, items.clone(), &facts);
    }
    // ponytail: for a file of a server all of it would have to come here first.
    if items.len() == 1 && facts.files == 1 && remote::split(&items[0]).is_none() {
        checksums(&page, items[0].clone(), closed);
    }
    let scroll = gtk::ScrolledWindow::builder()
        .child(&page)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(640)
        .build();
    win.set_child(Some(&scroll));
    win.present();
}

fn measure(items: Arc<Vec<PathBuf>>, cancel: Arc<AtomicBool>, size: gtk::Label, text: gtk::Label) {
    use futures_util::StreamExt;
    let (tx, mut rx) = futures_channel::mpsc::unbounded();
    let far = items.iter().any(|p| remote::split(p).is_some());
    gio::spawn_blocking(move || {
        let mut last = std::time::Instant::now();
        let all = ops::count(&items, &cancel, &mut |c| {
            if last.elapsed().as_millis() > 200 {
                last = std::time::Instant::now();
                let _ = tx.unbounded_send((c.clone(), true));
            }
        });
        let _ = tx.unbounded_send((all, false));
    });
    glib::spawn_future_local(async move {
        while let Some((c, busy)) = rx.next().await {
            size.set_text(&size_text(&c, far, busy));
            text.set_text(&content_text(&c));
        }
    });
}

fn permissions(
    app: &Rc<App>,
    win: &gtk::Window,
    page: &gtk::Box,
    items: Arc<Vec<PathBuf>>,
    facts: &Facts,
) {
    page.append(&title("Permissions"));
    let grid = gtk::Grid::builder()
        .row_spacing(4)
        .column_spacing(18)
        .build();
    let run = match (facts.files, facts.folders) {
        (_, 0) => "Run",
        (0, _) => "Open",
        _ => "Run or open",
    };
    for (x, t) in ["Read", "Change", run].iter().enumerate() {
        grid.attach(&gtk::Label::new(Some(t)), x as i32 + 1, 0, 1, 1);
    }
    let mut boxes = Vec::new();
    for (y, who) in ["Owner", "Group", "Everyone else"].iter().enumerate() {
        let l = gtk::Label::builder().label(*who).xalign(0.0).build();
        grid.attach(&l, 0, y as i32 + 1, 1, 1);
        for (x, what) in ["Read", "Change", run].iter().enumerate() {
            let bit = 0o400 >> (y * 3 + x);
            let b = gtk::CheckButton::builder()
                .active(facts.all & bit != 0)
                .inconsistent((facts.all ^ facts.any) & bit != 0)
                .halign(gtk::Align::Center)
                .sensitive(facts.mine)
                .build();
            look_name(&b, &format!("{who}: {what}"));
            grid.attach(&b, x as i32 + 1, y as i32 + 1, 1, 1);
            boxes.push((b, bit));
        }
    }
    page.append(&grid);
    let note = text("");
    note.add_css_class("dim-label");
    page.append(&note);
    if !facts.mine {
        note.set_text("Only the owner can change these permissions.");
        return;
    }
    let inside = gtk::CheckButton::with_label("Also change everything inside");
    if facts.folders > 0 {
        page.append(&inside);
    }
    let apply = gtk::Button::with_label("Apply");
    apply.set_halign(gtk::Align::End);
    apply.set_sensitive(false);
    page.append(&apply);

    // What the boxes said at the start; replaced after each change.
    let was = Rc::new(Cell::new((facts.all, facts.any)));
    let boxes = Rc::new(boxes);
    let wanted = {
        let (boxes, was, inside) = (boxes.clone(), was.clone(), inside.clone());
        // Only boxes that were touched. With "everything inside", all that are clear.
        move || {
            let mut c = ops::Change::default();
            let (all, any) = was.get();
            for (b, bit) in boxes.iter().filter(|(b, _)| !b.is_inconsistent()) {
                let before = if b.is_active() { all } else { any };
                let kept = (before & bit != 0) == b.is_active();
                if b.is_active() && (!kept || inside.is_active()) {
                    c.set |= bit;
                } else if !b.is_active() && (!kept || inside.is_active()) {
                    c.clear |= bit;
                }
            }
            c
        }
    };
    let single = items.len() == 1;
    let refresh = {
        let (wanted, apply, was, note) = (wanted.clone(), apply.clone(), was.clone(), note);
        Rc::new(move || {
            let c = wanted();
            apply.set_sensitive(c != ops::Change::default());
            if single {
                let (old, new) = (was.get().0, (was.get().0 | c.set) & !c.clear);
                note.set_text(&match old & 0o777 == new & 0o777 {
                    true => mode_text(old),
                    false => format!("{}, was {}", mode_text(new), mode_text(old)),
                });
            }
        })
    };
    refresh();
    for (b, _) in boxes.iter() {
        let r = refresh.clone();
        b.connect_toggled(move |b| {
            b.set_inconsistent(false);
            r();
        });
    }
    let r = refresh.clone();
    inside.connect_toggled(move |_| r());

    let (app, win) = (app.clone(), win.downgrade());
    apply.connect_clicked(move |apply| {
        let (app, win, items) = (app.clone(), win.clone(), items.clone());
        let (how, deep) = (wanted(), inside.is_active());
        let (was, boxes, refresh) = (was.clone(), boxes.clone(), refresh.clone());
        let apply = apply.clone();
        apply.set_sensitive(false);
        glib::spawn_future_local(async move {
            if deep {
                let its = items.clone();
                let no = AtomicBool::new(false);
                let n = gio::spawn_blocking(move || ops::count(&its, &no, &mut |_| {})).await;
                let (Ok(n), Some(w)) = (n, win.upgrade()) else {
                    return;
                };
                if !confirm(&w, &n, how).await {
                    return refresh();
                }
            }
            let its = items.clone();
            let done = gio::spawn_blocking(move || {
                let r = ops::change(&its, how, deep, &AtomicBool::new(false));
                (r, look(&its))
            });
            let Ok((r, now)) = done.await else {
                return app.say("Changing permissions failed unexpectedly");
            };
            app.say(&outcome(&r));
            if let Ok(f) = now {
                was.set((f.all, f.any));
                for (b, bit) in boxes.iter() {
                    b.set_active(f.all & bit != 0);
                    b.set_inconsistent((f.all ^ f.any) & bit != 0);
                }
            }
            refresh();
        });
    });
}

fn outcome(r: &ops::Changed) -> String {
    let mut s = format!("Permissions changed: {}", plural(r.done, "item"));
    if r.same > 0 {
        s += &format!(", {} already right", r.same);
    }
    if r.ignored > 0 {
        s += &format!(", {} on a drive that does not keep them", r.ignored);
    }
    if r.failed > 0 {
        let why = r.error.as_deref().unwrap_or("unknown reason");
        s += &format!(", {} failed ({why})", r.failed);
    }
    s
}

async fn confirm(win: &gtk::Window, n: &ops::Count, how: ops::Change) -> bool {
    let list = |bits: u32| {
        let who = ["owner", "group", "everyone else"].iter().enumerate();
        let mut out = vec![];
        for (y, w) in who {
            for (x, what) in ["read", "change", "open folders"].iter().enumerate() {
                if bits & (0o400 >> (y * 3 + x)) != 0 {
                    out.push(format!("{w} {what}"));
                }
            }
        }
        if out.is_empty() {
            "nothing".into()
        } else {
            out.join(", ")
        }
    };
    let mut more = format!(
        "Allow: {}.\nForbid: {}.\n\nFiles inside keep their own \"run\" permission.",
        list(how.set),
        list(how.clear)
    );
    for (count, what) in [
        (n.links, "link(s) are skipped"),
        (n.foreign, "belong to someone else and will fail"),
        (n.elsewhere, "on other drives are skipped"),
        (n.unread, "could not be read"),
    ] {
        if count > 0 {
            more += &format!("\n{count} {what}.");
        }
    }
    more += "\n\nThis cannot be undone.";
    let d = gtk::MessageDialog::builder()
        .transient_for(win)
        .modal(true)
        .message_type(gtk::MessageType::Warning)
        .text(format!(
            "Change permissions of {} and {}?",
            plural(n.files, "file"),
            plural(n.folders, "folder")
        ))
        .secondary_text(more)
        .build();
    d.add_button("Cancel", gtk::ResponseType::Cancel);
    d.add_button("Change", gtk::ResponseType::Accept);
    d.set_default_response(gtk::ResponseType::Cancel);
    let r = d.run_future().await;
    d.close();
    r == gtk::ResponseType::Accept
}

const SUMS: [(&str, glib::ChecksumType); 3] = [
    ("SHA-256", glib::ChecksumType::Sha256),
    ("SHA-1", glib::ChecksumType::Sha1),
    ("MD5", glib::ChecksumType::Md5),
];

/// Reads the file once for all three. `None` when the window was closed.
fn sums(p: &Path, cancel: &AtomicBool, tell: impl Fn(f64)) -> io::Result<Option<Vec<String>>> {
    let mut f = ops::open_file(p)?;
    let before = f.metadata()?;
    let mut all: Vec<_> = SUMS
        .iter()
        .filter_map(|s| glib::Checksum::new(s.1))
        .collect();
    let mut buf = vec![0; 1 << 20];
    let mut read = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let n = match f.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            break;
        }
        all.iter_mut().for_each(|c| c.update(&buf[..n]));
        read += n as u64;
        tell(read as f64 / before.len().max(1) as f64);
    }
    let after = f.metadata()?;
    let stamp = |m: &std::fs::Metadata| (m.len(), m.mtime(), m.mtime_nsec());
    if stamp(&before) != stamp(&after) {
        return Err(io::Error::other("the file changed while it was read"));
    }
    let text = all.into_iter().filter_map(|c| c.string());
    Ok(Some(text.collect()))
}

fn checksums(page: &gtk::Box, file: PathBuf, closed: Arc<AtomicBool>) {
    use futures_util::StreamExt;
    page.append(&title("Checksums"));
    let start = gtk::Button::with_label("Calculate");
    start.set_halign(gtk::Align::Start);
    page.append(&start);
    let page = page.clone();
    start.connect_clicked(move |start| {
        start.set_sensitive(false);
        let (file, closed) = (file.clone(), closed.clone());
        let (tx, mut rx) = futures_channel::mpsc::unbounded();
        let work = gio::spawn_blocking(move || {
            let last = Cell::new(0.0);
            sums(&file, &closed, |part| {
                if part - last.get() >= 0.01 {
                    last.set(part);
                    let _ = tx.unbounded_send(part);
                }
            })
        });
        let (start, page) = (start.clone(), page.clone());
        glib::spawn_future_local(async move {
            while let Some(part) = rx.next().await {
                start.set_label(&format!("{:.0}%", (part * 100.0).min(100.0)));
            }
            match work.await {
                Ok(Ok(Some(found))) => {
                    page.remove(&start);
                    show_sums(&page, found);
                }
                Ok(Ok(None)) => {}
                Ok(Err(e)) => {
                    start.set_label(&format!("Try again: {e}"));
                    start.set_sensitive(true);
                }
                Err(_) => start.set_label("Failed unexpectedly"),
            }
        });
    });
}

fn show_sums(page: &gtk::Box, found: Vec<String>) {
    let grid = gtk::Grid::builder()
        .row_spacing(5)
        .column_spacing(12)
        .build();
    for (i, (s, (name, _))) in found.iter().zip(SUMS).enumerate() {
        let l = text(s);
        l.add_css_class("monospace");
        l.set_can_focus(true); // to copy it with the keyboard
        row(&grid, i as i32, name, &l);
    }
    page.append(&grid);
    let entry = gtk::Entry::builder()
        .placeholder_text("Paste a checksum here to compare")
        .build();
    look_name(&entry, "Checksum to compare with");
    let verdict = text("");
    page.append(&entry);
    page.append(&verdict);
    if let Some(w) = page.root().and_downcast::<gtk::Window>() {
        w.set_default_size(w.width(), -1); // grow to show them
    }
    entry.connect_changed(move |e| {
        let want = e.text().trim().to_lowercase();
        let hit = found.iter().position(|s| *s == want);
        verdict.set_text(&match (want.is_empty(), hit) {
            (true, _) => String::new(),
            (_, Some(i)) => format!("Matches the {} checksum", SUMS[i].0),
            _ => "Does not match any of the three".into(),
        });
    });
}
