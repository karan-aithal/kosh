//! Changing the text of a small file, in a window of its own. What would come out of it as
//! something else than it went in is refused, not guessed at. How it is saved: `ops::save`.
use crate::{edits, look, preview, preview::text, props, App};
use encoding_rs::{Encoding, UTF_16BE, UTF_16LE, UTF_8};
use gtk::{glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
};

/// Bytes. More is no small text, and GTK becomes slow.
pub const MOST: u64 = 1 << 20;
/// Characters. GTK stops for seconds on longer lines.
const LINE: usize = 10_000;

/// How a text is stored in its file.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kept {
    encoding: &'static Encoding,
    /// A mark at the start that says which one it is.
    mark: &'static [u8],
    /// Every line ends as Windows has it.
    returns: bool,
}

fn decode(b: &[u8]) -> Result<(String, Kept), String> {
    let encoding = text::guess(b, true).ok_or("it is not a text")?;
    let mark: &[u8] = match Encoding::for_bom(b) {
        Some((e, _)) if e == UTF_16LE => b"\xff\xfe",
        Some((e, _)) if e == UTF_16BE => b"\xfe\xff",
        Some(_) => b"\xef\xbb\xbf",
        None => b"",
    };
    let broken = "it has bytes in it that are no letters";
    let text = encoding.decode_without_bom_handling_and_without_replacement(&b[mark.len()..]);
    let text = text.ok_or(broken)?.into_owned();
    let unseen =
        |c: &char| c.is_control() && !matches!(c, '\t' | '\n' | '\r') || organizer::hides(*c);
    if let Some(c) = text.chars().find(unseen) {
        let c = u32::from(c);
        return Err(format!(
            "it has characters in it that can't be seen, such as U+{c:04X}"
        ));
    }
    if text.split(['\n', '\r']).any(|l| l.chars().count() > LINE) {
        return Err(format!("a line in it is longer than {LINE} letters"));
    }
    let pairs = text.matches("\r\n").count();
    let returns =
        pairs > 0 && pairs == text.matches('\n').count() && pairs == text.matches('\r').count();
    let kept = Kept {
        encoding,
        mark,
        returns,
    };
    let text = match returns {
        true => text.replace("\r\n", "\n"),
        false => text,
    };
    // The last word has the way back.
    match encode(&text, kept) {
        Ok(again) if again == b => Ok((text, kept)),
        _ => Err(broken.into()),
    }
}

fn encode(text: &str, how: Kept) -> Result<Vec<u8>, String> {
    let lines;
    let text = match how.returns {
        true => {
            // Pasted lines can have them already.
            lines = text.replace("\r\n", "\n").replace('\n', "\r\n");
            &lines
        }
        false => text,
    };
    let mut b = how.mark.to_vec();
    match how.encoding {
        e if e == UTF_16LE => b.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
        e if e == UTF_16BE => b.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
        e if e == UTF_8 => b.extend(text.as_bytes()),
        e => {
            let lost = |c: &char| e.encode(c.encode_utf8(&mut [0; 4])).2;
            if let Some(c) = text.chars().find(lost) {
                let name = e.name();
                return Err(format!(
                    "“{c}” does not exist in the old way this file is stored ({name})"
                ));
            }
            b.extend(&*e.encode(text).0);
        }
    }
    Ok(b)
}

struct Editor {
    app: Rc<App>,
    win: gtk::Window,
    view: gtk::TextView,
    note: gtk::Label,
    save: gtk::Button,
    /// Reads the file again. Only there when that is what is left to do.
    again: gtk::Button,
    file: PathBuf,
    /// What is in the file, as far as this window knows.
    old: RefCell<Rc<Vec<u8>>>,
    kept: Cell<Kept>,
    busy: Cell<bool>,
    /// Closes without another question.
    leaving: Cell<bool>,
}

/// The open ones.
#[derive(Default)]
pub struct Open(RefCell<Vec<Weak<Editor>>>, Cell<bool>);

impl Open {
    fn all(&self) -> Vec<Rc<Editor>> {
        let mut all = self.0.borrow_mut();
        all.retain(|e| e.upgrade().is_some());
        all.iter().filter_map(Weak::upgrade).collect()
    }
}

/// Follows links, so that the file is changed and the link stays.
fn read(path: &Path) -> io::Result<(PathBuf, Vec<u8>, String, Kept)> {
    let path = fs::canonicalize(path)?;
    let file = preview::open(&path)?;
    ops::may_edit(&file)?;
    let mut b = vec![];
    file.take(MOST + 1).read_to_end(&mut b)?;
    if b.len() as u64 > MOST {
        return Err(io::Error::other("it is larger than 1 MB"));
    }
    let (text, kept) = decode(&b).map_err(io::Error::other)?;
    Ok((path, b, text, kept))
}

pub fn open(app: &Rc<App>) {
    let item = match app.current().map(|p| p.aim()) {
        Some(preview::Aim::One(i)) if !i.is_dir => i,
        _ => return app.say("Select one file to edit"),
    };
    if remote::split(&item.path).is_some() {
        return app.say("To edit a file of a server, open it. It is uploaded when you save it");
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let path = item.path.clone();
        match edits::away(move || read(&path)).await {
            Ok((path, b, text, kept)) => show(&app, path, b, &text, kept),
            Err(e) => {
                let name = item.path.file_name().unwrap_or_default();
                let name = organizer::visible(name);
                let why = ops::why(&e);
                app.say(&format!("“{name}” can't be edited here: {why}"));
            }
        }
    });
}

fn show(app: &Rc<App>, file: PathBuf, b: Vec<u8>, text: &str, kept: Kept) {
    if let Some(e) = app.editors.all().iter().find(|e| e.file == file) {
        return e.win.present();
    }
    let name = organizer::visible(file.file_name().unwrap_or_default());
    let win = gtk::Window::builder()
        .transient_for(&app.win)
        .destroy_with_parent(true)
        .title(&name)
        .default_width(760)
        .default_height(560)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("preview");
    root.add_css_class("editor");
    let view = gtk::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(10)
        .top_margin(8)
        .bottom_margin(8)
        .build();
    look::spoken(&view, &format!("Text of {name}"));
    let scroll = gtk::ScrolledWindow::builder()
        .child(&view)
        .vexpand(true)
        .css_classes(["content"])
        .build();
    root.append(&scroll);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("about");
    let note = props::text("");
    note.set_hexpand(true);
    note.set_xalign(0.0);
    let again = gtk::Button::with_label("Read it again");
    let save = gtk::Button::with_label("Save");
    save.add_css_class("suggested-action");
    save.set_tooltip_text(Some("Ctrl+S"));
    row.append(&note);
    row.append(&again);
    row.append(&save);
    root.append(&row);
    win.set_child(Some(&root));
    let e = Rc::new(Editor {
        app: app.clone(),
        win,
        view,
        note,
        save,
        again,
        file,
        old: RefCell::default(),
        kept: Cell::new(kept),
        busy: Cell::default(),
        leaving: Cell::default(),
    });
    app.editors.0.borrow_mut().push(Rc::downgrade(&e));
    let w = Rc::downgrade(&e);
    e.save.connect_clicked(move |_| {
        if let Some(e) = w.upgrade() {
            e.save();
        }
    });
    let w = Rc::downgrade(&e);
    e.again.connect_clicked(move |_| {
        if let Some(e) = w.upgrade() {
            e.read_again();
        }
    });
    let w = Rc::downgrade(&e);
    e.view.buffer().connect_modified_changed(move |_| {
        if let Some(e) = w.upgrade() {
            e.mark();
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let w = Rc::downgrade(&e);
    keys.connect_key_pressed(move |_, key, _, held| {
        use gtk::gdk::{Key, ModifierType as M};
        let Some(e) = w.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let held = held & (M::CONTROL_MASK | M::ALT_MASK | M::SHIFT_MASK | M::SUPER_MASK);
        match key {
            Key::s if held == M::CONTROL_MASK => e.save(),
            Key::w if held == M::CONTROL_MASK => e.win.close(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    e.win.add_controller(keys);
    e.fill(b, text, kept);
    // The window keeps its editor, until it is closed.
    let own = RefCell::new(Some(e.clone()));
    e.win.connect_close_request(move |_| {
        let Some(e) = own.borrow().clone() else {
            return glib::Propagation::Proceed;
        };
        if e.busy.get() || e.is_changed() && !e.leaving.get() {
            e.ask_to_close();
            return glib::Propagation::Stop;
        }
        own.take();
        // GTK would leave the keys nowhere.
        e.app.with_pane(|p| p.focus_list());
        glib::Propagation::Proceed
    });
    e.win.present();
    e.view.grab_focus();
}

impl Editor {
    fn is_changed(&self) -> bool {
        self.view.buffer().is_modified()
    }

    fn fill(&self, b: Vec<u8>, text: &str, kept: Kept) {
        *self.old.borrow_mut() = Rc::new(b);
        self.kept.set(kept);
        let buffer = self.view.buffer();
        // Undo goes back to what is in the file, not to an empty window.
        buffer.begin_irreversible_action();
        buffer.set_text(text);
        buffer.end_irreversible_action();
        buffer.set_modified(false);
        buffer.place_cursor(&buffer.start_iter());
        self.again.set_visible(false);
        let folder = self.file.parent().unwrap_or(&self.file);
        self.note.set_text(&remote::shown(folder));
        self.mark();
    }

    /// Shows whether there is something to save.
    fn mark(&self) {
        let changed = self.is_changed();
        self.save.set_sensitive(changed && !self.busy.get());
        let name = organizer::visible(self.file.file_name().unwrap_or_default());
        self.win.set_title(Some(&match changed {
            true => format!("{name} (not saved)"),
            false => name,
        }));
    }

    /// While it works nothing can be typed, or that would count as saved.
    fn work(&self, on: bool) {
        self.busy.set(on);
        self.view.set_editable(!on);
        self.mark();
    }

    fn save(self: &Rc<Self>) {
        if self.busy.get() || !self.is_changed() {
            return;
        }
        let b = self.view.buffer();
        let text = b.text(&b.start_iter(), &b.end_iter(), true);
        let new = match encode(&text, self.kept.get()) {
            Ok(new) => new,
            Err(why) => return self.note.set_text(&format!("Not saved: {why}")),
        };
        let old = self.old.borrow().to_vec();
        let (e, ops, file) = (self.clone(), self.app.quick.clone(), self.file.clone());
        self.work(true);
        glib::spawn_future_local(async move {
            let r = edits::away(move || {
                let mut o = ops.lock().unwrap_or_else(|e| e.into_inner());
                let r = o.save(&file, &old, &new)?;
                Ok((r, new))
            })
            .await;
            match r {
                Ok((r, new)) => {
                    *e.old.borrow_mut() = Rc::new(new);
                    e.view.buffer().set_modified(false);
                    e.again.set_visible(false);
                    e.note.set_text(&match r.warnings.is_empty() {
                        true => "Saved. The old text is in the trash".into(),
                        false => format!("Saved. {}", r.warnings.join(". ")),
                    });
                    e.app.reload_all();
                }
                Err(why) => {
                    e.again
                        .set_visible(why.kind() == io::ErrorKind::InvalidData);
                    let why = ops::why(&why);
                    e.note.set_text(&format!("Not saved: {why}"));
                }
            }
            look::spoken(&e.note, &e.note.text());
            e.work(false);
        });
    }

    fn read_again(self: &Rc<Self>) {
        let e = self.clone();
        glib::spawn_future_local(async move {
            if e.is_changed() {
                let title = "Read the file again?";
                let more =
                    "What you have changed in this window is lost. To keep it, copy it first.";
                let d = edits::question(&e.app, title, more, &["Cancel", "Read it again"]);
                d.set_transient_for(Some(&e.win));
                if edits::chosen(d).await != 1 {
                    return;
                }
            }
            let file = e.file.clone();
            e.work(true);
            match edits::away(move || read(&file)).await {
                Ok((_, b, text, kept)) => e.fill(b, &text, kept),
                Err(why) => e.note.set_text(&format!("Not read: {}", ops::why(&why))),
            }
            e.work(false);
        });
    }

    fn ask_to_close(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let e = self.clone();
        glib::spawn_future_local(async move {
            let name = organizer::visible(e.file.file_name().unwrap_or_default());
            let title = format!("“{name}” is not saved");
            let more = "What you have changed is lost if you close it now.";
            let d = edits::question(&e.app, &title, more, &["Keep open", "Close without saving"]);
            d.set_transient_for(Some(&e.win));
            if edits::chosen(d).await == 1 {
                e.leaving.set(true);
                e.win.close();
            }
        });
    }
}

/// Before the program ends.
pub fn may_close(app: &Rc<App>) -> glib::Propagation {
    let all = app.editors.all();
    let n = all
        .iter()
        .filter(|e| e.busy.get() || e.is_changed())
        .count();
    if n == 0 || app.editors.1.get() {
        return glib::Propagation::Proceed;
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let title = match n {
            1 => "One text is not saved".to_owned(),
            n => format!("{n} texts are not saved"),
        };
        let more = "What you have changed in them is lost if you close the program now.";
        let d = edits::question(&app, &title, more, &["Keep open", "Close without saving"]);
        if edits::chosen(d).await == 1 {
            app.editors.1.set(true);
            app.win.close();
            // Something else may have kept it open.
            app.editors.1.set(false);
        }
    });
    glib::Propagation::Stop
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_in_comes_out() {
        let wide = |s: &str, mark: &[u8], f: fn(u16) -> [u8; 2]| {
            [mark, &s.encode_utf16().flat_map(f).collect::<Vec<_>>()].concat()
        };
        for (b, want) in [
            (b"".to_vec(), ""),
            (b"a\nb".to_vec(), "a\nb"),
            ("é 😀\r\n\r\nb\r\n".into(), "é 😀\n\nb\n"),
            // Not all lines alike: they stay as they are.
            (b"a\r\nb\nc\rd".to_vec(), "a\r\nb\nc\rd"),
            (b"\xef\xbb\xbfabc\n".to_vec(), "abc\n"),
            (b"caf\xe9 \x80\r\n".to_vec(), "café €\n"),
            (wide("abc é\r\n", b"\xff\xfe", u16::to_le_bytes), "abc é\n"),
            (wide("abc é", b"\xfe\xff", u16::to_be_bytes), "abc é"),
        ] {
            let (text, kept) = decode(&b).unwrap();
            assert_eq!(text, want);
            assert_eq!(encode(&text, kept).unwrap(), b);
        }
    }

    #[test]
    fn changes_keep_the_way_it_is_stored() {
        let (_, kept) = decode(b"caf\xe9\r\n").unwrap();
        assert_eq!(encode("é\nb\r\nc", kept).unwrap(), b"\xe9\r\nb\r\nc");
        assert!(encode("日", kept).unwrap_err().contains('日'));
        let (_, kept) = decode(b"\xef\xbb\xbfa").unwrap();
        assert_eq!(encode("日", kept).unwrap(), "\u{feff}日".as_bytes());
    }

    #[test]
    fn what_would_be_spoiled_is_refused() {
        for (b, why) in [
            (&b"\x7fELF\0\0\0\x01"[..], "not a text"),
            (b"abc abc abc abc abc abc\x1b[1m", "can't be seen"),
            ("a\u{202e}b".as_bytes(), "U+202E"),
            // Half a letter at the end.
            (b"\xff\xfea\0b", "no letters"),
            ("x".repeat(LINE + 1).as_bytes(), "longer than"),
        ] {
            let e = decode(b).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        assert!(decode("x".repeat(LINE).as_bytes()).is_ok());
    }
}
