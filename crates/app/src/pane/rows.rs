//! How one file looks: the cells of the list and the tiles of the grid.
use super::*;

pub(super) fn text_column(
    title: &str,
    width: i32,
    model: &FileModel,
    text: Text,
) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    let number = title == "Size";
    let m = model.downgrade();
    let fill: Fill = Rc::new(move |it| {
        if let (Some(m), Some(label)) = (m.upgrade(), it.child().and_downcast::<gtk::Label>()) {
            // Not the index in the row object: it is that of the time the row was made.
            label.set_text(&text(&m.list(), it.position() as usize));
        }
    });
    filled_by(&f, model, &fill);
    f.connect_setup(move |_, it| {
        let l = gtk::Label::builder()
            .xalign(if number { 1.0 } else { 0.0 })
            .css_classes(["number", "note"])
            .build();
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        it.set_child(Some(&l));
        // The row takes the click. A cell that took it too would undo it, with Ctrl held.
        it.set_selectable(false);
    });
    let c = gtk::ColumnViewColumn::new(Some(title), Some(f));
    c.set_fixed_width(width);
    c
}

/// A cell is filled when it gets its row, and again when another file takes that place.
fn filled_by(f: &gtk::SignalListItemFactory, model: &FileModel, fill: &Fill) {
    let (model, again) = (model.downgrade(), fill.clone());
    f.connect_setup(move |_, it| {
        if let (Some(m), Some(it)) = (model.upgrade(), it.downcast_ref()) {
            m.has_cell(it, &again);
        }
    });
    let fill = fill.clone();
    f.connect_bind(move |_, it| {
        if let Some(it) = it.downcast_ref() {
            fill(it);
        }
    });
}

/// Every other row, for its tint: `row:visited` in the style. Not a class, for which GTK works out
/// the style of all that is in the row again: 5 ms for the 200 rows of a jump. Rows are no links,
/// so nothing else uses this state.
const ODD: gtk::StateFlags = gtk::StateFlags::VISITED;

/// Picture and name in one line, for the list and the columns.
pub fn name_cells(model: &FileModel) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let m = model.downgrade();
    // Only what every file has: GTK makes 200 rows in one go. The rest comes with search results.
    f.connect_setup(move |_, it| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.append(&look::icon(""));
        b.append(
            &gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build(),
        );
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        it.set_child(Some(&b));
        it.set_selectable(false); // as in `text_column`
        let m = m.clone();
        // Every other row is tinted. The position changes when rows come and go above.
        it.connect_position_notify(move |it| {
            let (Some(cell), Some(m)) = (it.child(), m.upgrade()) else {
                return;
            };
            // Another file: the cell is about to be filled, which marks the row too.
            let item = it.item().and_downcast::<RowObject>();
            if item.is_none_or(|r| r.shown().get()) {
                mark_row(&cell, &m, it.position());
            }
            if let Some(row) = row_of(&cell) {
                if it.position() % 2 == 1 {
                    row.set_state_flags(ODD, false);
                } else {
                    row.unset_state_flags(ODD);
                }
            }
        });
    });
    let weak = model.downgrade();
    let fill: Fill = Rc::new(move |it| {
        if let (Some(m), Some((b, img, label))) = (weak.upgrade(), parts(it)) {
            if let Some(row) = it.item().and_downcast::<RowObject>() {
                row.shown().set(true);
            }
            let i = it.position() as usize;
            let l = m.list();
            let icon = listing::kind(l.name(i), l.row(i).is_dir).1;
            // Most rows get a file of the same kind. Setting the classes makes GTK style it again.
            if img.icon_name().as_deref() != Some(icon) {
                img.set_icon_name(Some(icon));
                img.set_css_classes(&["kind", icon]);
            }
            // set_text, never set_markup: file names are untrusted.
            let (mut dir, mut name) = split(l.name(i));
            if let Some(branch) = l.branch(i) {
                (dir, name) = (&[], &l.name(i)[branch.from..]);
            }
            label.set_text(&seen(name));
            // Where a search found it.
            let mut at = label
                .next_sibling()
                .and_downcast::<gtk::Label>()
                .filter(|at| !at.has_css_class("holds"));
            if at.is_none() && !dir.is_empty() {
                let new = gtk::Label::builder()
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes(["small"])
                    .build();
                new.insert_after(&b, Some(&label));
                at = Some(new);
            }
            if let Some(at) = at {
                at.set_text(&seen(dir));
                at.set_visible(!dir.is_empty());
            }
            drop(l);
            mark_row(&b, &m, it.position());
        }
    });
    filled_by(&f, model, &fill);
    f
}

/// Opens and closes a folder of the tree. The keys for it are Left and Right.
fn arrow(model: &FileModel) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name("fm-chevron-right-symbolic")
        .css_classes(["flat", "arrow"])
        .valign(gtk::Align::Center)
        .can_focus(false)
        .build();
    let model = model.downgrade();
    b.connect_clicked(move |b| {
        let at = b.parent().and_then(|c| c.widget_name().parse().ok());
        if let (Some(m), Some(i)) = (model.upgrade(), at) {
            m.toggle(i);
        }
    });
    b
}

/// Indents a name cell as deep as it is in the tree, and sets its arrow and its number.
fn show_branch(cell: &gtk::Widget, model: &FileModel, branch: Option<listing::Branch>) {
    let arrow = match cell.first_child().and_downcast::<gtk::Button>() {
        Some(arrow) => arrow,
        None if branch.is_none() => return,
        None => {
            let arrow = arrow(model);
            arrow.insert_after(cell, None::<&gtk::Widget>);
            // How many finds a folder holds.
            gtk::Label::builder()
                .css_classes(["small", "holds"])
                .build()
                .insert_before(cell, None::<&gtk::Widget>);
            arrow
        }
    };
    let holds = branch.map_or(0, |b| b.below);
    cell.set_margin_start(branch.map_or(0, |b| 20 * b.depth.min(20) as i32));
    arrow.set_visible(branch.is_some());
    // Unseen it still takes its room, so that names line up.
    arrow.set_opacity(if holds > 0 { 1.0 } else { 0.0 });
    arrow.set_sensitive(holds > 0);
    if branch.is_some_and(|b| b.open) {
        arrow.add_css_class("open");
    } else {
        arrow.remove_css_class("open");
    }
    if let Some(number) = cell
        .last_child()
        .filter(|n| n.has_css_class("holds"))
        .and_downcast::<gtk::Label>()
    {
        number.set_visible(holds > 0);
        number.set_text(&crate::find::number(holds as u64));
    }
}

/// The box, picture and name of a bound cell.
pub(super) fn parts(it: &gtk::ListItem) -> Option<(gtk::Widget, gtk::Image, gtk::Label)> {
    let b = it.child()?;
    let mut img = b.first_child()?;
    if !img.is::<gtk::Image>() {
        img = img.next_sibling()?; // after the arrow
    }
    let label = img.next_sibling()?;
    Some((b, img.downcast().ok()?, label.downcast().ok()?))
}

/// The side of the square a picture has in the grid, without scaling.
pub(super) const TILE: i32 = 96;
/// By name: the time of change and the picture.
pub(super) type Pictures = Rc<RefCell<HashMap<Vec<u8>, (i64, gtk::gdk::Texture)>>>;

pub(super) fn show_picture(img: &gtk::Image, t: &gtk::gdk::Texture) {
    use gtk::gdk::prelude::TextureExt;
    img.set_css_classes(&["picture"]);
    img.set_paintable(Some(t));
    // Small ones keep their size instead of being blown up.
    img.set_pixel_size((t.width().max(t.height()) / img.scale_factor()).min(TILE));
}

/// Picture above name, for the grid.
pub(super) fn tiles(model: &FileModel, pictures: &Pictures) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let m = model.downgrade();
    f.connect_setup(move |_, it| {
        let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let img = look::icon("");
        img.set_size_request(TILE, TILE);
        img.set_halign(gtk::Align::Center);
        b.append(&img);
        b.append(
            &gtk::Label::builder()
                .justify(gtk::Justification::Center)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .lines(2)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .width_chars(13)
                .max_width_chars(13)
                .valign(gtk::Align::Start)
                .build(),
        );
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        it.set_child(Some(&b));
        let m = m.clone();
        it.connect_position_notify(move |it| {
            if let (Some(cell), Some(m)) = (it.child(), m.upgrade()) {
                mark_row(&cell, &m, it.position());
            }
        });
    });
    let (weak, pictures) = (model.downgrade(), pictures.clone());
    let fill: Fill = Rc::new(move |it| {
        if let (Some(m), Some((b, img, label))) = (weak.upgrade(), parts(it)) {
            let i = it.position() as usize;
            let l = m.list();
            let (name, row) = (l.name(i), l.row(i));
            let known = pictures.borrow();
            match known.get(name).filter(|p| p.0 == row.mtime && !row.is_dir) {
                Some((_, t)) => show_picture(&img, t),
                None => {
                    let icon = listing::kind(name, row.is_dir).1;
                    img.set_icon_name(Some(icon));
                    img.set_css_classes(&["kind", icon]);
                    img.set_pixel_size(if row.is_dir { 72 } else { 40 });
                }
            }
            // Also: a line break in a name would make its tile, and so its whole line, taller.
            label.set_text(&seen(split(name).1));
            drop((known, l));
            mark_row(&b, &m, it.position());
        }
    });
    filled_by(&f, model, &fill);
    f
}

type Day = Option<(i32, i32, i32)>;

/// Today and yesterday, worked out once a second and not for each row.
fn days() -> (Day, Day) {
    thread_local!(static KNOWN: Cell<(i64, (Day, Day))> = const { Cell::new((-1, (None, None))) });
    let second = glib::real_time() / 1_000_000;
    let (at, known) = KNOWN.get();
    if at == second {
        return known;
    }
    let now = glib::DateTime::now_local().ok();
    let before = now.as_ref().and_then(|n| n.add_days(-1).ok());
    let new = (now.map(|d| d.ymd()), before.map(|d| d.ymd()));
    KNOWN.set((second, new));
    new
}

/// "notes.md, Text, 2 kB, changed yesterday 14:05, 2 of 214": a row for a screen reader.
pub(super) fn row_words(l: &listing::Listing, i: usize) -> String {
    let (row, name) = (l.row(i), seen(l.name(i)));
    let mut s = format!("{name}, {}", listing::kind(l.name(i), row.is_dir).0);
    if let Some(b) = l.branch(i).filter(|b| b.below > 0) {
        let state = if b.open { "open" } else { "closed" };
        s += &format!(", {state}, {} found in it", b.below);
    }
    if row.added {
        return s + &format!(", {} of {}", i + 1, l.len());
    }
    if !row.is_dir {
        s += &format!(", {}", glib::format_size(row.size));
    }
    if let Ok(at) = glib::DateTime::from_unix_local(row.mtime) {
        let (today, yesterday) = days();
        let day = match Some(at.ymd()) {
            d if d == today => "today %H:%M",
            d if d == yesterday => "yesterday %H:%M",
            _ => "%e %B %Y",
        };
        s += &format!(", changed {}", at.format(day).unwrap_or_default().trim());
    }
    s + &format!(", {} of {}", i + 1, l.len())
}

/// Tells the row around a name cell which file it stands for. The position is kept as the
/// name of the cell: a row widget does not know its own.
pub(super) fn mark_row(cell: &gtk::Widget, model: &FileModel, i: u32) {
    cell.set_widget_name(&i.to_string());
    let l = model.list();
    if (i as usize) < l.len() {
        show_branch(cell, model, l.branch(i as usize));
    }
    if let Some(row) = row_of(cell).filter(|_| (i as usize) < l.len()) {
        look::spoken(&row, &row_words(&l, i as usize));
    }
}

/// The row, or the tile of a grid, around a name cell.
pub(super) fn row_of(cell: &gtk::Widget) -> Option<gtk::Widget> {
    let around = cell.parent()?;
    match around.css_name().as_str() {
        "cell" => around.parent(),
        _ => Some(around),
    }
}

/// The name cell of a row, and the position `mark_row` left there.
pub(super) fn cell_of(row: &gtk::Widget) -> Option<(gtk::Widget, u32)> {
    let mut cell = row.first_child()?;
    loop {
        if let Ok(i) = cell.widget_name().parse() {
            return Some((cell, i));
        }
        cell = cell.first_child()?;
    }
}

/// The row at a point of the widget that holds the rows.
pub fn row_under(rows: &gtk::Widget, x: f64, y: f64) -> Option<(u32, gtk::Widget)> {
    if y < 0.0 {
        return None; // the column titles
    }
    // The space beside a row belongs to it. That beside a tile does not.
    let tiles = rows.is::<gtk::GridView>();
    let mut child = rows.first_child();
    while let Some(c) = child {
        let (left, top) = c.translate_coordinates(rows, 0.0, 0.0)?;
        // Not worked out from the height: a name with a line break makes a taller row.
        if c.is_mapped()
            && (top..top + f64::from(c.height())).contains(&y)
            && (!tiles || (left..left + f64::from(c.width())).contains(&x))
        {
            return cell_of(&c).map(|(_, i)| (i, c));
        }
        child = c.next_sibling();
    }
    None
}

fn seen(name: &[u8]) -> String {
    use std::os::unix::ffi::OsStrExt;
    listing::visible(std::ffi::OsStr::from_bytes(name))
}
