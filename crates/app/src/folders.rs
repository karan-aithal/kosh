//! Kosh as the program that opens folders for the desktop: only when the user asks for it, and
//! back again. The entry in the menu does not claim folders by itself (no `MimeType`), because a
//! system without a choice of its own would then take Kosh without asking.
use crate::ID;
use gtk::{gio, glib, prelude::*};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

const FOLDER: &str = "inode/directory";

/// What the window is started for.
#[derive(Debug, PartialEq)]
pub enum Asked {
    Folder(PathBuf),
    Trash,
    /// An address of this kind can't be reached as a folder.
    Unknown(String),
}

/// The desktop hands over addresses such as `file:///home/a%20b`, a person types paths.
pub fn asked(arg: OsString) -> Asked {
    let Some((scheme, uri)) = arg
        .to_str()
        .and_then(|a| Some((a.split_once(":/")?.0, a)))
        .filter(|(s, _)| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        })
    else {
        let path = PathBuf::from(arg);
        return Asked::Folder(std::path::absolute(&path).unwrap_or(path));
    };
    if scheme.eq_ignore_ascii_case("trash") {
        return Asked::Trash;
    }
    // The desktop shows a phone or a share that it has open as a folder of this computer.
    match gio::File::for_uri(uri).path() {
        Some(p) => Asked::Folder(p),
        None => Asked::Unknown(scheme.to_owned()),
    }
}

/// Holds the ID of the program that opened folders before.
fn before() -> PathBuf {
    crate::home::data().join("folders-before")
}

fn by_id(id: &str) -> Option<gio::AppInfo> {
    let mut all = gio::AppInfo::all().into_iter();
    all.find(|a| a.id().is_some_and(|i| i == id))
}

fn us() -> Option<gio::AppInfo> {
    by_id(&format!("{ID}.desktop"))
}

fn is_us(a: &gio::AppInfo) -> bool {
    a.id()
        .is_some_and(|i| i.strip_suffix(".desktop") == Some(ID))
}

fn current() -> Option<gio::AppInfo> {
    gio::AppInfo::default_for_type(FOLDER, false)
}

fn earlier(kept: &Path) -> Option<gio::AppInfo> {
    let id = fs::read_to_string(kept).ok()?;
    by_id(&id).filter(|a| !is_us(a))
}

/// Whether Kosh opens folders, what the button offers (nothing if it can't), and what to say.
fn state() -> (bool, Option<String>, String) {
    let now = current();
    if now.as_ref().is_some_and(is_us) {
        let offer = match earlier(&before()) {
            Some(a) => format!("Open folders with {} again", a.name()),
            None => "Open folders with the system's own choice".into(),
        };
        return (
            true,
            Some(offer),
            "Other programs open folders with Kosh.".into(),
        );
    }
    let with = match now {
        Some(a) => format!("Other programs open folders with {}.", a.name()),
        None => "No program is set to open folders.".into(),
    };
    if us().is_none() {
        let text = format!("{with} Kosh can only do this when it is in the applications menu.");
        return (false, None, text);
    }
    (false, Some("Open folders with Kosh".into()), with)
}

fn change(to_us: bool) -> Result<(), String> {
    let failed = |e: glib::Error| format!("This could not be changed: {e}");
    if to_us {
        let us = us().ok_or("Kosh is not in the applications menu")?;
        let now = current();
        if now.as_ref().is_some_and(is_us) {
            return Ok(());
        }
        // First, so that there always is a way back.
        let id = now.and_then(|a| a.id()).unwrap_or_default();
        crate::data_dir();
        fs::write(before(), id.as_str())
            .map_err(|e| format!("Nothing was changed, the way back could not be kept: {e}"))?;
        us.set_as_default_for_type(FOLDER).map_err(failed)?;
    } else {
        match earlier(&before()) {
            Some(a) => a.set_as_default_for_type(FOLDER).map_err(failed)?,
            None => gio::AppInfo::reset_type_associations(FOLDER),
        }
    }
    // A list of the desktop itself can come before the one that was changed.
    if current().as_ref().is_some_and(is_us) != to_us {
        return Err("The desktop did not take the change. Choose it in its own settings".into());
    }
    Ok(())
}

/// Looks, after a change if there is one, and shows the result on the button and below it.
fn show(b: &gtk::Button, l: &gtk::Label, to_us: Option<bool>) {
    let (b, l) = (b.clone(), l.clone());
    b.set_sensitive(false);
    glib::spawn_future_local(async move {
        let work = gio::spawn_blocking(move || (to_us.map_or(Ok(()), change), state()));
        let Ok((done, (ours, offer, mut text))) = work.await else {
            return l.set_text("This could not be looked up");
        };
        if let Err(e) = done {
            text = format!("{e}. {text}");
        }
        if ours {
            b.add_css_class("ours");
        } else {
            b.remove_css_class("ours");
        }
        b.set_sensitive(offer.is_some());
        b.set_label(offer.as_deref().unwrap_or("Open folders with Kosh"));
        l.set_text(&format!(
            "{text} “Show in folder” in a web browser may use another file manager."
        ));
    });
}

/// The part of the settings window.
pub fn part() -> gtk::Box {
    let b = gtk::Button::with_label("Open folders with Kosh");
    b.set_halign(gtk::Align::Start);
    let l = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .width_chars(44)
        .max_width_chars(44)
        .css_classes(["dim-label"])
        .build();
    show(&b, &l, None);
    let text = l.clone();
    b.connect_clicked(move |b| show(b, &text, Some(!b.has_css_class("ours"))));
    let part = gtk::Box::new(gtk::Orientation::Vertical, 6);
    part.append(&b);
    part.append(&l);
    part
}

#[test]
fn addresses_and_paths_are_told_apart() {
    use std::os::unix::ffi::OsStringExt;
    let here = std::env::current_dir().unwrap();
    assert_eq!(asked("b".into()), Asked::Folder(here.join("b")));
    let folder = |p: &[u8]| Asked::Folder(OsString::from_vec(p.to_vec()).into());
    for (arg, want) in [
        (&b"/a b"[..], folder(b"/a b")),
        (b"/a:/b", folder(b"/a:/b")),
        (b"/\xff:/b", folder(b"/\xff:/b")),
        (b"file:///a%20b/%FF%23", folder(b"/a b/\xff#")),
        (b"trash:///", Asked::Trash),
        (b"nonsense://u:secret@h/", Asked::Unknown("nonsense".into())),
    ] {
        assert_eq!(asked(OsString::from_vec(arg.to_vec())), want);
    }
}
