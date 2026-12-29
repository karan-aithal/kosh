//! What is in the selected file: a panel at the right, and a window of its own with Space.
//! Text is read here, a piece at a time. PDF and Office files are turned into text by the worker
//! in its sandbox, never here, and so are pictures unpacked and videos looked at.
mod colour;
mod pages;
pub mod text;

use crate::{look, props, thumbs, App};
use gtk::{gdk, gio, glib, pango, prelude::*};
use std::{
    cell::{Cell, RefCell},
    fs,
    io::{self, Cursor},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc, Mutex, PoisonError,
    },
    time::Duration,
};
use text::{Piece, Reader, MOST};

/// So long the selection has to rest before anything is read.
const REST: Duration = Duration::from_millis(80);
/// After so long it says that it is reading.
const LONG: Duration = Duration::from_millis(400);
/// Of a folder.
const MOST_ROWS: usize = 100;
const MOST_NAMES: usize = 20_000;

/// One item of a list, as the list knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Aim {
    #[default]
    Nothing,
    One(Item),
    Many(u64),
}

enum Body {
    /// The first page of a PDF file, and how many there are.
    Pages(gdk::Texture, u32),
    Picture(Shot),
    /// Music or a video: what it says about itself, and its picture or why there is none.
    Media(Box<worker::Media>, Box<Body>),
    Text(Box<Reader>, Piece),
    /// The text of a document, and whether some is missing.
    Document(Box<Reader>, Piece, bool),
    /// Names, and whether each is a folder; how many there are, and whether there are even more.
    Folder(Vec<(Vec<u8>, bool)>, usize, bool),
    /// The same of an archive, and the size of all its files when unpacked.
    Archive(Vec<(Vec<u8>, bool)>, usize, bool, u64),
    Not(String),
}

struct Shot {
    look: gdk::Texture,
    /// Width and height in the file.
    full: Option<(u32, u32)>,
    /// One can see through parts of it.
    clear: bool,
    /// What is missing.
    note: &'static str,
}

struct Seen {
    rows: Vec<(&'static str, String)>,
    body: Body,
}

/// Reads what is to be shown. Blocks.
#[derive(Clone, Copy)]
struct How {
    /// Pictures come with no side longer than this.
    side: u16,
    /// The text of a PDF file, not its pages.
    as_text: bool,
}

fn look_at(i: &Item, how: How, stop: &AtomicBool) -> Seen {
    let name = i.path.file_name().unwrap_or_default();
    let mut rows = vec![];
    let far = remote::split(&i.path).is_some();
    let meta = if far {
        None
    } else {
        fs::metadata(&i.path).ok()
    };
    let is_dir = i.is_dir || meta.as_ref().is_some_and(fs::Metadata::is_dir);
    if !is_dir {
        let size = meta.as_ref().map_or(i.size, fs::Metadata::len);
        rows.push(("Size", glib::format_size(size).into()));
    }
    // Not every list knows it.
    let mtime = match i.mtime {
        0 => meta.as_ref().map_or(0, MetadataExt::mtime),
        t => t,
    };
    let when = props::when(mtime).filter(|_| mtime > 0);
    rows.extend(when.map(|t| ("Modified", t)));
    if let Some(m) = &meta {
        rows.push(("Permissions", props::mode_text(m.mode())));
    }
    let above = if far {
        remote::above(&i.path)
    } else {
        i.path.parent()
    };
    rows.push(("Where", remote::shown(above.unwrap_or(&i.path))));
    let mut body = match (far, meta) {
        (true, _) => Body::Not("Files on a server have no preview yet".into()),
        // A link that leads nowhere has no facts of its own.
        (_, None) => Body::Not("This can't be read: it is gone, or a broken link".into()),
        (_, Some(m)) if m.is_dir() => folder(&i.path).unwrap_or_else(no),
        // Opening one of these could set something off, or never end.
        (_, Some(m)) if !m.is_file() => Body::Not("This is not an ordinary file".into()),
        _ => file(&i.path, &name.to_string_lossy(), how, stop).unwrap_or_else(no),
    };
    if let Body::Media(m, inside) = body {
        rows.splice(1..1, about_media(&m));
        body = *inside;
    }
    if let Body::Picture(Shot { full, .. }) = &body {
        let full = full.map(|(w, h)| ("Dimensions", format!("{w} × {h}")));
        rows.splice(1..1, full);
    }
    if let Body::Pages(_, count) = &body {
        rows.insert(1, ("Pages", crate::find::number((*count).into())));
    }
    if let Body::Archive(.., more, size) = &body {
        let than = if *more { "More than " } else { "" };
        let size = glib::format_size(*size);
        rows.insert(1, ("Unpacked", format!("{than}{size}")));
    }
    if let Body::Text(r, _) = &body {
        if r.encoding != encoding_rs::UTF_8 {
            rows.push(("Encoding", r.encoding.name().into()));
        }
    }
    Seen { rows, body }
}

fn no(e: io::Error) -> Body {
    Body::Not(match e.kind() {
        io::ErrorKind::PermissionDenied => "You don't have permission to read this".into(),
        _ => format!("This can't be read: {e}"),
    })
}

fn folder(path: &Path) -> io::Result<Body> {
    use std::os::unix::ffi::OsStringExt;
    let mut all = vec![];
    let mut names = fs::read_dir(path)?;
    for e in names.by_ref().take(MOST_NAMES) {
        let e = e?;
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        all.push((e.file_name().into_vec(), is_dir));
    }
    let more = names.next().is_some();
    let count = all.len();
    all.sort_by_cached_key(|(name, is_dir)| {
        (!is_dir, String::from_utf8_lossy(name).to_lowercase())
    });
    all.truncate(MOST_ROWS);
    Ok(Body::Folder(all, count, more))
}

/// By its name, or by how it starts.
fn is_picture(path: &Path, file: &fs::File) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let name = path.file_name().unwrap_or_default().as_bytes();
    let mut head = [0; 12];
    let n = file.read_at(&mut head, 0).unwrap_or(0);
    let starts = |s: &[u8]| head[..n].starts_with(s);
    listing::kind(name, false).0 == "Image"
        || starts(b"\x89PNG\r\n\x1a\n")
        || starts(b"\xff\xd8\xff")
        || starts(b"GIF8")
        || starts(b"RIFF") && head[8..] == *b"WEBP"
}

fn picture(path: &Path, name: &str, file: fs::File, side: u16, stop: &AtomicBool) -> Body {
    let mtime = file.metadata().map_or(0, |m| m.mtime());
    let worker = worker::beside().unwrap_or_default();
    match worker::picture(&worker, file, side, &|| stop.load(Relaxed)) {
        Ok(p) => {
            let clear = p.points.iter().skip(3).step_by(4).any(|a| *a < 255);
            Body::Picture(Shot {
                full: Some(p.full),
                clear,
                note: match p.more > 0 {
                    true => "Only the first picture of an animation",
                    false => "",
                },
                look: texture(p),
            })
        }
        Err(worker::Trouble::Stopped) => Body::Not(String::new()),
        Err(worker::Trouble::NoSandbox(why)) => no_sandbox(&why),
        // Perhaps the desktop knows this kind.
        Err(why) => match thumbs::one(path, mtime) {
            Some(look) => Body::Picture(Shot {
                look,
                full: None,
                clear: false,
                note: "Only the small copy that the desktop keeps",
            }),
            None => Body::Not(format!("“{name}” {why}")),
        },
    }
}

fn about_media(m: &worker::Media) -> Vec<(&'static str, String)> {
    let mut rows = vec![];
    let mut add = |what, is: String| {
        if !is.is_empty() {
            rows.push((what, is));
        }
    };
    add("Length", m.length.map(length).unwrap_or_default());
    let size = m.size.map(|(w, h)| format!("{w} × {h}"));
    add("Dimensions", size.unwrap_or_default());
    // Usual are 23.976 and 25; more than one digit helps nobody.
    let rate = m.rate.filter(|r| (1000..1_000_000).contains(r));
    let rate = rate.map(|r| (f64::from(r) / 100.0).round() / 10.0);
    let rate = rate.map(|r| format!("{r} frames/s"));
    let some = |s: &str| Some(s.to_owned()).filter(|s| !s.is_empty());
    let all = |parts: &[Option<String>]| {
        let parts: Vec<_> = parts.iter().flatten().map(String::as_str).collect();
        parts.join(", ")
    };
    add("Video", all(&[some(&m.video), rate]));
    let channels = m.channels.map(|n| match n {
        1 => "mono".into(),
        2 => "stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n} channels"),
    });
    let hertz = m.hertz.map(|h| format!("{} kHz", f64::from(h) / 1000.0));
    let bits = m.bits.map(|b| format!("{b} kbit/s"));
    add("Sound", all(&[some(&m.sound), channels]));
    // A line of its own: the panel is narrow.
    add("Quality", all(&[hertz, bits]));
    add("Title", m.title.clone());
    add("Artist", m.artist.clone());
    add("Album", m.album.clone());
    add("Year", m.year.map(|y| y.to_string()).unwrap_or_default());
    rows
}

/// As players show it: 4:05, or 1:02:03.
fn length(ms: u64) -> String {
    let s = ms.saturating_add(500) / 1000;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    }
}

#[test]
fn media_in_words() {
    let of = [(0, "0:00"), (245_400, "4:05"), (3_723_000, "1:02:03")];
    for (ms, want) in of {
        assert_eq!(length(ms), want);
    }
    let m = worker::Media {
        rate: Some(23_976),
        video: "H.264".into(),
        channels: Some(2),
        hertz: Some(44_100),
        ..Default::default()
    };
    let rows = about_media(&m);
    let want = [
        ("Video", "H.264, 24 frames/s"),
        ("Sound", "stereo"),
        ("Quality", "44.1 kHz"),
    ];
    assert_eq!(rows, want.map(|(a, b)| (a, b.to_owned())));
}

/// Music with the picture of its album, videos with one of their own. Nothing is played.
fn media(name: &str, file: fs::File, film: bool, side: u16, stop: &AtomicBool) -> Body {
    let stopped = || stop.load(Relaxed);
    let worker = worker::beside().unwrap_or_default();
    let read = match file.try_clone() {
        Ok(f) => worker::media(&worker, f, side, &stopped),
        Err(e) => return no(e),
    };
    // Without details there can still be a picture.
    let (mut m, mut look) = match read {
        Ok(read) => read,
        Err(worker::Trouble::Stopped) => return Body::Not(String::new()),
        Err(worker::Trouble::NoSandbox(why)) => return no_sandbox(&why),
        Err(_) => Default::default(),
    };
    let mut why = "There is no picture of the album in this file".to_owned();
    if film || m.size.is_some() {
        // Not the very first: that is often black.
        let at = (m.length.unwrap_or(0) / 10).min(60_000);
        match worker::still::still(&worker, &file, at, side, &stopped) {
            Ok(p) => {
                // Telephones write that the picture has to be turned.
                m.size = m.size.map(|(w, h)| match (w > h) == (p.size.0 > p.size.1) {
                    true => (w, h),
                    false => (h, w),
                });
                look = Some(p);
            }
            Err(worker::Trouble::Stopped) => return Body::Not(String::new()),
            Err(_) if !worker::still::possible() => {
                why = "To see a picture of videos, install “ffmpeg”".into();
            }
            Err(_) => why = format!("No picture could be made of “{name}”"),
        }
    } else if m == worker::Media::default() {
        why = format!("“{name}” says nothing about itself, or is damaged");
    }
    let body = match look {
        Some(p) => Body::Picture(Shot {
            full: None,
            clear: false,
            note: match film {
                true => "One picture of the video. Open it to play it",
                false => "The picture of the album",
            },
            look: texture(p),
        }),
        None => Body::Not(why),
    };
    Body::Media(Box::new(m), Box::new(body))
}

fn no_sandbox(why: &str) -> Body {
    Body::Not(format!(
        "Preview unavailable: the safety sandbox isn't working ({why})"
    ))
}

fn texture(p: worker::Picture) -> gdk::Texture {
    let (w, h) = p.size;
    let kind = gdk::MemoryFormat::R8g8b8a8;
    let points = glib::Bytes::from_owned(p.points);
    // The worker's answer was checked: the points are as many as the size says.
    gdk::MemoryTexture::new(w as i32, h as i32, kind, &points, w as usize * 4).upcast()
}

/// Names of what is in an archive. Nothing is unpacked but the lists.
fn archive(name: &str, file: fs::File, stop: &AtomicBool) -> Body {
    let worker = worker::beside().unwrap_or_default();
    let read = worker::archive::list(&worker, file, 5, &|| stop.load(Relaxed));
    let (all, more) = match read {
        Ok(read) => read,
        Err(worker::Trouble::Stopped) => return Body::Not(String::new()),
        Err(worker::Trouble::NoSandbox(why)) => return no_sandbox(&why),
        Err(why) => return Body::Not(format!("“{name}” {why}")),
    };
    let size = all.iter().fold(0u64, |n, e| n.saturating_add(e.size));
    let all = crate::archives::tidy(all);
    let first = all.iter().take(MOST_ROWS);
    let first = first.map(|e| (e.name.clone(), e.is_dir)).collect();
    Body::Archive(first, all.len(), more, size)
}

/// Only ordinary files.
pub fn open(path: &Path) -> io::Result<fs::File> {
    // Never waits, as opening a pipe would that was put there in this moment.
    let wait_not = rustix::fs::OFlags::NONBLOCK.bits() as i32;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(wait_not)
        .open(path)?;
    match file.metadata()?.is_file() {
        true => Ok(file),
        false => Err(io::Error::other("it is not an ordinary file")),
    }
}

/// By its name, or by how it starts.
fn is_pdf(path: &Path, file: &fs::File) -> bool {
    let mut head = [0; 5];
    let named = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    named || file.read_exact_at(&mut head, 0).is_ok() && head == *b"%PDF-"
}

fn file(path: &Path, name: &str, how: How, stop: &AtomicBool) -> io::Result<Body> {
    let mut file = open(path)?;
    let m = file.metadata()?;
    if m.len() == 0 {
        return Ok(Body::Not("This file is empty".into()));
    }
    if is_picture(path, &file) {
        return Ok(picture(path, name, file, how.side, stop));
    }
    let kind = {
        use std::os::unix::ffi::OsStrExt;
        listing::kind(path.file_name().unwrap_or_default().as_bytes(), false).0
    };
    if matches!(kind, "Audio" | "Video") {
        return Ok(media(name, file, kind == "Video", how.side, stop));
    }
    if !how.as_text && is_pdf(path, &file) {
        let worker = worker::beside().unwrap_or_default();
        match worker::page(&worker, file, 0, how.side, &|| stop.load(Relaxed)) {
            Ok((first, count)) => return Ok(Body::Pages(texture(first), count)),
            Err(worker::Trouble::Stopped) => return Ok(Body::Not(String::new())),
            Err(worker::Trouble::NoSandbox(why)) => return Ok(no_sandbox(&why)),
            // Perhaps its text can be read, or what reads that knows better what is wrong.
            Err(_) => file = open(path)?,
        }
    }
    if crate::archives::is_archive(path) {
        return Ok(archive(name, file, stop));
    }
    if search::is_document(path) {
        let worker = worker::beside().unwrap_or_default();
        let read = match search::document(&worker, file, &|| stop.load(Relaxed)) {
            Ok(Some(read)) => read,
            Ok(None) => return Ok(Body::Not(String::new())),
            Err(why) => return Ok(Body::Not(format!("“{name}” {why}"))),
        };
        if read.0.trim().is_empty() {
            return Ok(Body::Not("There is no text in this document".into()));
        }
        let size = read.0.len() as u64;
        let from = Box::new(Cursor::new(read.0.into_bytes()));
        let Some(mut r) = Reader::new(from, size, "")? else {
            return Ok(Body::Not("There is no text in this document".into()));
        };
        let first = r.next()?;
        return Ok(Body::Document(Box::new(r), first, read.1));
    }
    let Some(mut r) = Reader::new(Box::new(file), m.len(), name)? else {
        return Ok(Body::Not("No preview for this kind of file yet".into()));
    };
    let first = r.next()?;
    Ok(Body::Text(Box::new(r), first))
}

pub struct Preview {
    pub root: gtk::Box,
    stack: gtk::Stack,
    view: gtk::TextView,
    scroll: gtk::ScrolledWindow,
    gutter: gtk::DrawingArea,
    /// Of the lines in the view.
    numbers: RefCell<Vec<u32>>,
    list: gtk::ListBox,
    picture: gtk::Picture,
    pages: Rc<pages::Pages>,
    /// The text of a PDF file is wanted, not its pages.
    as_text: Cell<bool>,
    /// It is one, so that the button changes between the two.
    pdf: Cell<bool>,
    /// The longest side a picture may have here.
    side: u16,
    icon: gtk::Image,
    note: gtk::Label,
    part: gtk::Label,
    /// To the end of a long file, or back to its start.
    other: gtk::Button,
    fresh: gtk::Button,
    /// For what the panel shows. The window of its own has another way to the action: F4.
    edit: gtk::Button,
    name: gtk::Label,
    kind: gtk::Label,
    facts: gtk::Grid,
    aim: RefCell<Aim>,
    round: Cell<u64>,
    stop: RefCell<Arc<AtomicBool>>,
    reader: RefCell<Option<Arc<Mutex<Reader>>>>,
    reading: Cell<bool>,
    at_end: Cell<bool>,
    /// The text is new, and its height not known yet.
    settling: Cell<bool>,
}

impl Preview {
    /// `close`: with a title and a button for that. `side`: the longest side of a picture.
    pub fn new(close: Option<&str>, side: u16) -> Rc<Preview> {
        let column = || gtk::Box::new(gtk::Orientation::Vertical, 0);
        let root = column();
        root.add_css_class("preview");
        if let Some(action) = close {
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let title = gtk::Label::builder()
                .label("Preview")
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["section"])
                .build();
            head.append(&title);
            head.append(&look::button("fm-x-symbolic", "Close the preview", action));
            root.append(&head);
        }
        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .accepts_tab(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(8)
            .right_margin(8)
            .top_margin(6)
            .bottom_margin(6)
            .build();
        look::spoken(&view, "Text of the file");
        let gutter = gtk::DrawingArea::builder()
            .css_classes(["line-numbers"])
            .build();
        view.set_gutter(gtk::TextWindowType::Left, Some(&gutter));
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .build();
        look::spoken(&list, "In this folder");
        let names = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        // In the middle: a small picture is not made larger.
        let picture = gtk::Picture::builder()
            .can_shrink(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .alternative_text("Picture in the file")
            .build();
        // Only so that a large picture does not ask for a large panel.
        let frame = gtk::ScrolledWindow::builder()
            .child(&picture)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::External)
            .vexpand(true)
            .css_classes(["frame-of-picture"])
            .build();
        let icon = look::icon("fm-file-symbolic");
        icon.set_pixel_size(48);
        icon.set_halign(gtk::Align::Center);
        let label = |x: f32| {
            let l = props::text("");
            l.set_width_chars(20);
            l.set_xalign(x);
            l
        };
        let note = label(0.5);
        note.set_justify(gtk::Justification::Center);
        let empty = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(14)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .css_classes(["nothing"])
            .build();
        empty.append(&icon);
        empty.append(&note);
        // Only as large as what it shows, or a long name in the hidden list would widen it.
        let stack = gtk::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .css_classes(["content"])
            .build();
        stack.add_named(&empty, Some("note"));
        stack.add_named(&scroll, Some("text"));
        stack.add_named(&names, Some("folder"));
        stack.add_named(&frame, Some("picture"));
        let pages = pages::Pages::new();
        stack.add_named(&pages.root, Some("pages"));
        root.append(&stack);
        let about = column();
        about.add_css_class("about");
        let part = label(0.0);
        part.add_css_class("small");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let (other, fresh) = (
            gtk::Button::default(),
            gtk::Button::with_label("Read again"),
        );
        row.append(&other);
        row.append(&fresh);
        let edit = gtk::Button::with_label("Edit");
        edit.set_action_name(Some("win.edit"));
        row.append(&edit);
        let (name, kind) = (label(0.0), label(0.0));
        name.add_css_class("card-title");
        kind.add_css_class("small");
        let title = gtk::Label::builder()
            .label("Information")
            .xalign(0.0)
            .css_classes(["section"])
            .build();
        let facts = gtk::Grid::builder()
            .row_spacing(4)
            .column_spacing(12)
            .build();
        for w in [
            part.upcast_ref::<gtk::Widget>(),
            row.upcast_ref(),
            name.upcast_ref(),
            kind.upcast_ref(),
            title.upcast_ref(),
            facts.upcast_ref(),
        ] {
            about.append(w);
        }
        root.append(&about);
        let p = Rc::new(Preview {
            root,
            stack,
            view,
            scroll,
            gutter,
            numbers: RefCell::default(),
            list,
            picture,
            pages,
            as_text: Cell::default(),
            pdf: Cell::default(),
            side,
            icon,
            note,
            part,
            other,
            fresh,
            edit,
            name,
            kind,
            facts,
            aim: RefCell::new(Aim::Many(0)),
            round: Cell::default(),
            stop: RefCell::default(),
            reader: RefCell::default(),
            reading: Cell::default(),
            at_end: Cell::default(),
            settling: Cell::default(),
        });
        p.connect();
        p.show(Aim::Nothing);
        p
    }

    fn connect(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.gutter.set_draw_func(move |_, cr, width, _| {
            if let Some(p) = w.upgrade() {
                p.draw_numbers(cr, width);
            }
        });
        let adj = self.scroll.vadjustment();
        let w = Rc::downgrade(self);
        let moved = move |_: &gtk::Adjustment| {
            if let Some(p) = w.upgrade() {
                p.gutter.queue_draw();
                p.more_soon();
            }
        };
        adj.connect_value_changed(moved.clone());
        adj.connect_changed(moved);
        let w = Rc::downgrade(self);
        self.fresh.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.load(Duration::ZERO);
            }
        });
        let w = Rc::downgrade(self);
        self.other.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                if p.pdf.get() {
                    p.as_text.set(!p.as_text.get());
                    return p.load(Duration::ZERO);
                }
                match p.at_end.get() {
                    true => p.load(Duration::ZERO),
                    false => p.show_end(),
                }
            }
        });
    }

    /// Follows the selection. Does nothing if this is what it shows.
    pub fn show(self: &Rc<Self>, aim: Aim) {
        let same = match (&*self.aim.borrow(), &aim) {
            (a, b) if a == b => return,
            (Aim::One(a), Aim::One(b)) => a.path == b.path,
            _ => false,
        };
        *self.aim.borrow_mut() = aim;
        // It has changed on the drive. Whoever is reading further down is not thrown back.
        if !same {
            self.as_text.set(false);
        }
        let down = |s: &gtk::ScrolledWindow| s.vadjustment().value() > 0.0;
        if same && (down(&self.scroll) || down(&self.pages.root)) {
            return self.fresh.set_visible(true);
        }
        self.load(REST);
    }

    /// Forgets all, also what is being read.
    pub fn clear(self: &Rc<Self>) {
        self.show(Aim::Nothing);
    }

    fn turn(&self) -> (u64, Arc<AtomicBool>) {
        self.round.set(self.round.get() + 1);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(stop.clone()).store(true, Relaxed);
        self.reading.set(false);
        (self.round.get(), stop)
    }

    fn load(self: &Rc<Self>, rest: Duration) {
        let (round, stop) = self.turn();
        let item = match &*self.aim.borrow() {
            Aim::One(i) => i.clone(),
            other => {
                self.icon.set_icon_name(Some("fm-file-symbolic"));
                self.heading("", "", &[]);
                self.fresh.set_visible(false);
                return self.say(match other {
                    Aim::Many(n) => format!("{n} items are selected"),
                    _ => "Select a file to see what is in it".into(),
                });
            }
        };
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let now = || w.upgrade().filter(|p| p.round.get() == round);
            glib::timeout_future(rest).await;
            if now().is_none() {
                return;
            }
            let slow = w.clone();
            let slow = glib::timeout_add_local_once(LONG, move || {
                if let Some(p) = slow.upgrade().filter(|p| p.round.get() == round) {
                    p.say("Reading…".into());
                }
            });
            let (i, stopped) = (item.clone(), stop.clone());
            let how = now().map(|p| How {
                side: p.side,
                as_text: p.as_text.get(),
            });
            let Some(how) = how else { return };
            let seen = gio::spawn_blocking(move || look_at(&i, how, &stopped)).await;
            // It is gone when it has run, and may only be taken away before.
            if glib::MainContext::default()
                .find_source_by_id(&slow)
                .is_some()
            {
                slow.remove();
            }
            let Some(p) = now() else { return };
            match seen {
                Ok(seen) => p.fill(&item, seen),
                Err(_) => p.say("This could not be read".into()),
            }
        });
    }

    fn heading(&self, name: &str, kind: &str, rows: &[(&'static str, String)]) {
        self.name.set_text(name);
        self.kind.set_text(kind);
        while let Some(c) = self.facts.first_child() {
            self.facts.remove(&c);
        }
        for (y, (what, value)) in rows.iter().enumerate() {
            let v = props::text(value);
            v.set_width_chars(14);
            // One line each: the grid gives lines that wrap too little room.
            v.set_wrap(false);
            v.set_ellipsize(pango::EllipsizeMode::Middle);
            v.set_tooltip_text(Some(value));
            props::row(&self.facts, y as i32, what, &v);
        }
        if let Some(about) = self.name.parent() {
            about.set_visible(!name.is_empty());
        }
    }

    /// Words in the place of the file.
    fn say(&self, text: String) {
        self.reader.take();
        self.empty_text();
        self.picture.set_paintable(None::<&gdk::Texture>);
        self.pages.close();
        self.part.set_visible(false);
        self.other.set_visible(false);
        self.edit.set_visible(false);
        self.note.set_text(&text);
        self.stack.set_visible_child_name("note");
    }

    fn empty_text(&self) {
        // Not `None`: GTK asks a view without a buffer for its lines.
        self.view.set_buffer(Some(&gtk::TextBuffer::new(None)));
        self.numbers.borrow_mut().clear();
    }

    fn fill(self: &Rc<Self>, i: &Item, seen: Seen) {
        let raw = i.path.file_name().unwrap_or(i.path.as_os_str());
        let (kind, icon) = {
            use std::os::unix::ffi::OsStrExt;
            listing::kind(raw.as_bytes(), i.is_dir)
        };
        let folder = matches!(seen.body, Body::Folder(..));
        let kind = if folder { "Folder" } else { kind };
        self.icon.set_icon_name(Some(icon));
        self.fresh.set_visible(false);
        self.heading(&organizer::visible(raw), kind, &seen.rows);
        self.at_end.set(false);
        self.pdf.set(false);
        let (reader, first, document) = match seen.body {
            Body::Not(why) => return self.say(why),
            Body::Pages(first, count) => return self.fill_pages(i, &first, count as usize),
            Body::Picture(shot) => return self.fill_picture(&shot),
            // Taken apart where it was read.
            Body::Media(..) => return self.say(String::new()),
            Body::Archive(_, 0, ..) => return self.say("This archive is empty".into()),
            Body::Folder(names, count, more) | Body::Archive(names, count, more, _) => {
                return self.fill_folder(&names, count, more);
            }
            Body::Text(r, p) => (r, p, None),
            Body::Document(r, p, cut) => (r, p, Some(cut)),
        };
        self.picture.set_paintable(None::<&gdk::Texture>);
        self.pages.close();
        self.new_text(document.is_none(), &first);
        self.tell_part(&reader, document);
        let small = reader.size <= crate::editor::MOST;
        let here = self.root.root().and_downcast::<gtk::ApplicationWindow>();
        let can = document.is_none() && small && here.is_some();
        self.edit.set_visible(can);
        if document.is_some() && self.as_text.get() {
            self.pdf.set(true);
            self.other.set_label("Show the pages");
            self.other.set_visible(true);
        }
        *self.reader.borrow_mut() = Some(Arc::new(Mutex::new(*reader)));
        self.stack.set_visible_child_name("text");
        self.stay(false);
    }

    fn fill_pages(self: &Rc<Self>, i: &Item, first: &gdk::Texture, count: usize) {
        self.say(String::new());
        let w = Rc::downgrade(self);
        self.pages.on_page.replace(Some(Box::new(move |n| {
            let Some(p) = w.upgrade() else { return };
            let number = crate::find::number;
            let (n, all) = (number(n as u64), number(count as u64));
            p.part.set_text(&match count > pages::MOST {
                true => format!(
                    "Page {n} of {all}. Only {} are shown",
                    number(pages::MOST as u64)
                ),
                false => format!("Page {n} of {all}"),
            });
        })));
        self.pages.open(i.path.clone(), self.side, first, count);
        self.pdf.set(true);
        self.part.set_visible(true);
        self.other.set_label("Show the text");
        self.other.set_visible(true);
        self.stack.set_visible_child_name("pages");
    }

    fn fill_picture(&self, shot: &Shot) {
        self.say(String::new());
        self.picture.set_paintable(Some(&shot.look));
        // Black or white letters on nothing would not be seen on every page.
        match shot.clear {
            true => self.picture.add_css_class("clear"),
            false => self.picture.remove_css_class("clear"),
        }
        self.part.set_text(shot.note);
        self.part.set_visible(!shot.note.is_empty());
        self.stack.set_visible_child_name("picture");
    }

    fn fill_folder(&self, names: &[(Vec<u8>, bool)], count: usize, more: bool) {
        if count == 0 {
            return self.say("This folder is empty".into());
        }
        self.say(String::new());
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        for (name, is_dir) in names {
            use std::os::unix::ffi::OsStrExt;
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let icon = listing::kind(name, *is_dir).1;
            let image = look::icon(icon);
            image.set_css_classes(&["kind", icon]);
            let l = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::Middle)
                .single_line_mode(true)
                .build();
            l.set_text(&organizer::visible(std::ffi::OsStr::from_bytes(name)));
            row.append(&image);
            row.append(&l);
            self.list.append(&row);
        }
        let number = crate::find::number(count as u64);
        self.part.set_text(&match (more, count > names.len()) {
            (true, _) => format!("The first {} of more than {number} items", names.len()),
            (_, true) => format!("The first {} of {number} items", names.len()),
            _ if count == 1 => "1 item".into(),
            _ => format!("{number} items"),
        });
        self.part.set_visible(true);
        self.stack.set_visible_child_name("folder");
    }

    fn new_text(&self, numbers: bool, first: &Piece) {
        self.empty_text();
        let buffer = gtk::TextBuffer::new(None);
        // In the order of `Kind`.
        for (name, italic) in [
            ("dim", true),
            ("teal", false),
            ("orange", false),
            ("violet", false),
        ] {
            let tag = gtk::TextTag::new(Some(name));
            #[allow(deprecated)]
            tag.set_foreground_rgba(self.view.style_context().lookup_color(name).as_ref());
            if italic {
                tag.set_style(pango::Style::Italic);
            }
            // Not by the colour alone.
            if name == "violet" {
                tag.set_weight(700);
            }
            buffer.tag_table().add(&tag);
        }
        self.view.set_buffer(Some(&buffer));
        self.gutter.set_visible(numbers);
        self.add(first);
    }

    /// At the start or the end of a new text, while GTK is still finding out how high it is and
    /// moves the view about.
    fn stay(self: &Rc<Self>, end: bool) {
        let (p, round, left) = (Rc::downgrade(self), self.round.get(), Cell::new(20));
        self.settling.set(true);
        self.view.add_tick_callback(move |_, _| {
            let Some(p) = p.upgrade().filter(|p| p.round.get() == round) else {
                return glib::ControlFlow::Break;
            };
            let adj = p.scroll.vadjustment();
            adj.set_value(if end {
                adj.upper() - adj.page_size()
            } else {
                0.0
            });
            left.set(left.get() - 1);
            match left.get() {
                0 => {
                    p.settling.set(false);
                    p.more_soon();
                    glib::ControlFlow::Break
                }
                _ => glib::ControlFlow::Continue,
            }
        });
    }

    fn add(&self, p: &Piece) {
        let b = self.view.buffer();
        let start = b.end_iter().offset();
        b.insert(&mut b.end_iter(), &p.text);
        let table = b.tag_table();
        let tags: Vec<_> = ["dim", "teal", "orange", "violet"]
            .map(|n| table.lookup(n))
            .into();
        for (r, kind) in &p.colours {
            if let Some(Some(tag)) = tags.get(*kind as usize) {
                let at = |n: u32| b.iter_at_offset(start + n as i32);
                b.apply_tag(tag, &at(r.start), &at(r.end));
            }
        }
        let mut numbers = self.numbers.borrow_mut();
        numbers.extend(&p.numbers);
        let last = numbers.iter().rev().find(|n| **n > 0);
        // Room for a few more digits than now, so that the text does not move while scrolling.
        let digits = last.map_or(0, |n| n.to_string().len().max(3));
        let sample = self.number(&"0".repeat(digits));
        let width = if digits == 0 {
            0
        } else {
            sample.pixel_size().0 + 14
        };
        self.gutter.set_content_width(width);
        self.gutter.queue_draw();
    }

    fn number(&self, text: &str) -> pango::Layout {
        self.view.create_pango_layout(Some(text))
    }

    fn draw_numbers(&self, cr: &gtk::cairo::Context, width: i32) {
        let seen = self.view.visible_rect();
        let numbers = self.numbers.borrow();
        #[allow(deprecated)]
        let style = self.gutter.style_context();
        let (mut line, _) = self.view.line_at_y(seen.y());
        loop {
            let (y, _) = self.view.line_yrange(&line);
            if y > seen.y() + seen.height() {
                return;
            }
            let n = numbers.get(line.line() as usize).copied().unwrap_or(0);
            if n > 0 {
                let l = self.number(&n.to_string());
                let x = width - 6 - l.pixel_size().0;
                let kind = gtk::TextWindowType::Left;
                let (_, y) = self.view.buffer_to_window_coords(kind, 0, y);
                #[allow(deprecated)]
                gtk::render_layout(&style, cr, x.into(), y.into(), &l);
            }
            if !line.forward_line() {
                return;
            }
        }
    }

    /// A preview that is not whole says so.
    fn tell_part(&self, r: &Reader, document: Option<bool>) {
        let size = |n: u64| glib::format_size(n);
        let whole = r.done && r.read >= r.size;
        let text = match (document, whole) {
            (Some(true), _) => "Only the text, and not all of it".into(),
            (Some(false), _) => "Only the text, without pictures and layout".into(),
            (_, true) if !self.at_end.get() => String::new(),
            _ if self.at_end.get() => format!("The end of {}", size(r.size)),
            _ if r.done => format!("Only the first {} of {}", size(MOST), size(r.size)),
            _ => format!(
                "The first {} of {}. More follows below",
                size(r.read),
                size(r.size)
            ),
        };
        self.part.set_text(&text);
        self.part.set_visible(!text.is_empty());
        self.other
            .set_visible(document.is_none() && !text.is_empty());
        self.other.set_label(match self.at_end.get() {
            true => "Show the start",
            false => "Show the end",
        });
    }

    /// Reads on when the end of what is there comes near.
    fn more_soon(self: &Rc<Self>) {
        // Lines that GTK has not looked at yet have no height, so the end always seems near.
        if self.settling.get() {
            return;
        }
        let adj = self.scroll.vadjustment();
        let far = adj.upper() - adj.value() > 3.0 * adj.page_size();
        if far || adj.page_size() < 1.0 || self.reading.get() || self.at_end.get() {
            return;
        }
        let reader = self.reader.borrow().clone();
        if let Some(r) = reader {
            self.read(r, false);
        }
    }

    fn show_end(self: &Rc<Self>) {
        let reader = self.reader.borrow().clone();
        if let Some(r) = reader {
            self.turn();
            self.at_end.set(true);
            self.read(r, true);
        }
    }

    fn read(self: &Rc<Self>, reader: Arc<Mutex<Reader>>, end: bool) {
        // Never waits: nobody else has it while `reading` is off, but for the last moment of a
        // reading that nobody wants any more.
        let done = reader.try_lock().is_ok_and(|r| r.done);
        if !end && done {
            return;
        }
        self.reading.set(true);
        let (round, w) = (self.round.get(), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            let r = reader.clone();
            let work = move || {
                let mut r = r.lock().unwrap_or_else(PoisonError::into_inner);
                if end {
                    r.go_to_end()?;
                }
                r.next()
            };
            let piece = gio::spawn_blocking(work).await;
            let Some(p) = w.upgrade().filter(|p| p.round.get() == round) else {
                return;
            };
            let piece = match piece {
                Ok(Ok(piece)) => piece,
                Ok(Err(e)) => return p.say(format!("This can't be read to its end: {e}")),
                Err(_) => return p.say("This could not be read".into()),
            };
            if end {
                p.new_text(false, &piece);
                p.stay(true);
            } else {
                p.add(&piece);
            }
            p.reading.set(false);
            // What a document says about itself stays as it is.
            let plain = p.gutter.is_visible() || end;
            if let (true, Ok(r)) = (plain, reader.try_lock()) {
                p.tell_part(&r, None);
            }
            p.more_soon();
        });
    }
}

/// Space: the selected file in a window of its own. The arrow keys go on to the next.
pub struct Quick {
    win: gtk::Window,
    preview: Rc<Preview>,
}

impl App {
    /// Shows what is selected in the open panel and window.
    pub fn show_preview(&self) {
        let quick = self.quick_view.borrow();
        let panel = Some(&self.preview).filter(|p| p.root.is_visible());
        let all = panel.into_iter().chain(quick.iter().map(|q| &q.preview));
        let mut aim = None;
        for p in all {
            let aim = aim.get_or_insert_with(|| self.current().map(|p| p.aim()));
            p.show(aim.clone().unwrap_or_default());
        }
        if let (Some(q), Some(Some(Aim::One(i)))) = (&*quick, &aim) {
            let name = i.path.file_name().unwrap_or(i.path.as_os_str());
            q.win.set_title(Some(&organizer::visible(name)));
        }
    }
}

pub fn quick(app: &Rc<App>) {
    let open = app.quick_view.take();
    if let Some(q) = open {
        return q.win.close();
    }
    if app.current().is_none_or(|p| p.aim() == Aim::Nothing) {
        return app.say("Select a file first");
    }
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .title("Preview")
        .default_width(760)
        .default_height(620)
        .build();
    let preview = Preview::new(None, 2000);
    win.set_child(Some(&preview.root));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (a, w, p) = (Rc::downgrade(app), win.downgrade(), Rc::downgrade(&preview));
    keys.connect_key_pressed(move |_, key, _, held| {
        use gtk::gdk::{Key, ModifierType as M};
        let (Some(a), Some(w), Some(p)) = (a.upgrade(), w.upgrade(), p.upgrade()) else {
            return glib::Propagation::Proceed;
        };
        if held.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SHIFT_MASK | M::SUPER_MASK) {
            return glib::Propagation::Proceed;
        }
        let page = |by: f64| {
            let shown = p
                .stack
                .visible_child()
                .and_downcast::<gtk::ScrolledWindow>();
            if let Some(adj) = shown.map(|s| s.vadjustment()) {
                adj.set_value(adj.value() + by * 0.9 * adj.page_size());
            }
        };
        match key {
            Key::space | Key::Escape => w.close(),
            Key::Down | Key::Right => a.with_pane(|p| p.select_next(1)),
            Key::Up | Key::Left => a.with_pane(|p| p.select_next(-1)),
            Key::Page_Down | Key::KP_Page_Down => page(1.0),
            Key::Page_Up | Key::KP_Page_Up => page(-1.0),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
    let a = Rc::downgrade(app);
    win.connect_close_request(move |_| {
        if let Some(a) = a.upgrade() {
            a.quick_view.take();
            a.with_pane(|p| p.focus_list());
        }
        look::return_memory();
        glib::Propagation::Proceed
    });
    *app.quick_view.borrow_mut() = Some(Quick {
        win: win.clone(),
        preview: preview.clone(),
    });
    app.show_preview();
    win.present();
    preview.view.grab_focus();
}
