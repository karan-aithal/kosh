//! Files to and from other programs: the clipboard, and drag and drop.
//! GNOME Files understands `x-special/gnome-copied-files`; most others `text/uri-list`.
//! Only addresses are exchanged. The copying is always done by our own engine.
use crate::App;
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
};

const GNOME: &str = "x-special/gnome-copied-files";
const URIS: &str = "text/uri-list";
/// More than half a million long paths. Beyond that something is wrong with the sender.
const MOST: usize = 256 << 20;

/// The address of a file. Those of servers are in the form that GNOME Files uses.
fn uri(p: &Path) -> Option<String> {
    let Some((server, path)) = remote::split(p) else {
        return glib::filename_to_uri(p, None).ok().map(Into::into);
    };
    let path = glib::Uri::escape_bytes(path.as_os_str().as_bytes(), Some("/"));
    if server.is_web() {
        return Some(format!("{server}{path}"));
    }
    let server = glib::Uri::escape_string(&server.to_string(), Some("@:[]"), false);
    Some(format!("sftp://{server}{path}"))
}

/// Back from `uri`. `None` for an address that is not of a server.
fn on_server(uri: &str) -> Option<PathBuf> {
    if uri.starts_with("davs://") || uri.starts_with("dav://") {
        // Without a connection it is not known which part is the server's. That gives its root.
        let p = remote::typed(uri)?;
        return Some(p).filter(|p| remote::split(p).is_some_and(|s| s.1.file_name().is_some()));
    }
    let (server, path) = uri.strip_prefix("sftp://")?.split_once('/')?;
    let server = glib::Uri::unescape_string(server, None::<&str>)?;
    let path = glib::Uri::unescape_bytes(path, None::<&str>).ok()?;
    if path.contains(&0) {
        return None;
    }
    let path = Path::new(OsStr::from_bytes(&path));
    remote::on(&server, path).filter(|_| path.file_name().is_some())
}

/// The same files in every form other programs may ask for.
pub fn encode(paths: &[PathBuf], cut: bool) -> [(&'static str, Vec<u8>); 3] {
    let uris: Vec<_> = paths.iter().filter_map(|p| uri(p)).collect();
    let gnome = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n"));
    let list: String = uris.iter().map(|u| format!("{u}\r\n")).collect();
    let text = paths.iter().filter(|p| p.to_str().is_some());
    let text: Vec<_> = text.map(|p| remote::shown(p)).collect();
    [
        (GNOME, gnome.into_bytes()),
        (URIS, list.into_bytes()),
        ("text/plain;charset=utf-8", text.join("\n").into_bytes()),
    ]
}

pub fn provider(forms: [(&'static str, Vec<u8>); 3]) -> gdk::ContentProvider {
    let all = forms.map(|(m, b)| gdk::ContentProvider::for_bytes(m, &glib::Bytes::from_owned(b)));
    gdk::ContentProvider::new_union(&all)
}

/// What another program offered.
#[derive(Debug, Default, PartialEq)]
pub struct Offer {
    pub cut: bool,
    pub files: Vec<PathBuf>,
    /// Addresses that are not files, such as web links.
    pub other: usize,
}

/// The text comes from another program: anything but the address of a file, here
/// or on a server, is only counted.
fn parse(text: &str, gnome: bool) -> Offer {
    let mut lines = text.lines().map(|l| l.trim_end_matches(['\r', '\0']));
    let mut out = Offer::default();
    if gnome {
        out.cut = match lines.next() {
            Some("cut") => true,
            Some("copy") => false,
            _ => return out,
        };
    }
    for l in lines.filter(|l| !l.is_empty() && !l.starts_with('#')) {
        match glib::filename_from_uri(l) {
            Ok((p, host)) if p.is_absolute() && host.as_ref().is_none_or(|h| h == "localhost") => {
                out.files.push(p)
            }
            _ => match on_server(l) {
                Some(p) => out.files.push(p),
                None => out.other += 1,
            },
        }
    }
    out
}

/// `None` when the clipboard holds no files.
pub async fn read(clip: &gdk::Clipboard) -> Result<Option<Offer>, glib::Error> {
    let formats = clip.formats();
    let Some(mime) = [GNOME, URIS]
        .into_iter()
        .find(|m| formats.contain_mime_type(m))
    else {
        return Ok(None);
    };
    let (stream, _) = clip.read_future(&[mime], glib::Priority::DEFAULT).await?;
    let mut all = Vec::new();
    loop {
        let part = stream
            .read_bytes_future(1 << 16, glib::Priority::DEFAULT)
            .await?;
        if part.is_empty() {
            break;
        }
        all.extend_from_slice(&part);
        if all.len() > MOST {
            return Err(glib::Error::new(
                gio::IOErrorEnum::MessageTooLarge,
                "the list is too long",
            ));
        }
    }
    Ok(Some(parse(&String::from_utf8_lossy(&all), mime == GNOME)))
}

/// Lets files be dragged out of `w`. `pick` says which, for a drag starting at a point.
pub fn drag_from(
    w: &impl IsA<gtk::Widget>,
    pick: impl Fn(f64, f64) -> Vec<PathBuf> + 'static,
    done: impl Fn(gdk::DragAction) + 'static,
) {
    let src = gtk::DragSource::new();
    src.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE);
    let label = Rc::new(RefCell::new(String::new()));
    let l = label.clone();
    src.connect_prepare(move |_, x, y| {
        let files = pick(x, y);
        *l.borrow_mut() = match files.as_slice() {
            [] => return None,
            [one] => one
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            all => format!("{} items", all.len()),
        };
        Some(provider(encode(&files, false)))
    });
    src.connect_drag_begin(move |_, drag| {
        let text = gtk::Label::new(None);
        text.set_text(&label.borrow());
        text.add_css_class("toast");
        if let Ok(icon) = gtk::DragIcon::for_drag(drag).downcast::<gtk::DragIcon>() {
            icon.set_child(Some(&text));
        }
    });
    // The receiver moves files itself, so there is never anything to delete here.
    src.connect_drag_end(move |_, drag, _| done(drag.selected_action()));
    w.add_controller(src);
}

pub fn files_of(v: &glib::Value) -> Vec<PathBuf> {
    let Ok(list) = v.get::<gdk::FileList>() else {
        return vec![];
    };
    let place = |f: &gio::File| match f.is_native() {
        true => f.path(),
        false => on_server(&f.uri()),
    };
    list.files().iter().filter_map(place).collect()
}

/// A plain drop moves on the same drive and copies to another, or to and from a server. The
/// desktop leaves only one
/// action over when Ctrl (copy) or Shift (move) is held.
fn choose(t: &gtk::DropTarget, same_drive: Option<bool>) -> gdk::DragAction {
    let (copy, mv) = (gdk::DragAction::COPY, gdk::DragAction::MOVE);
    let offered = t.current_drop().map_or(copy, |d| d.actions());
    let both = offered.contains(copy | mv);
    // Not known yet: copying is the one that cannot lose anything.
    if (both && same_drive == Some(true)) || (!both && offered.contains(mv)) {
        mv
    } else {
        copy
    }
}

fn same_drive(files: &[PathBuf], dst: &Path) -> bool {
    let dev = |p: &Path| p.symlink_metadata().ok().map(|m| m.dev());
    let to = std::fs::metadata(dst).ok().map(|m| m.dev());
    to.is_some() && files.iter().take(100).all(|f| dev(f) == to)
}

/// Lets files be dropped on `w`. `place` says into which folder, and may highlight it;
/// it is called with `None` when the pointer leaves.
pub fn drop_into(
    app: &Rc<App>,
    w: &impl IsA<gtk::Widget>,
    place: impl Fn(Option<(f64, f64)>) -> Option<PathBuf> + 'static,
) {
    let both = gdk::DragAction::COPY | gdk::DragAction::MOVE;
    let t = gtk::DropTarget::new(gdk::FileList::static_type(), both);
    t.set_preload(true); // so the pointer can already show move or copy
    let place = Rc::new(place);
    let known: Rc<Cell<Option<bool>>> = Rc::default();
    let asked: Rc<RefCell<Option<PathBuf>>> = Rc::default();
    let (p, k, last) = (place.clone(), known.clone(), asked.clone());
    t.connect_motion(move |t, x, y| {
        let Some(dst) = p(Some((x, y))) else {
            return gdk::DragAction::empty();
        };
        if last.borrow().as_ref() != Some(&dst) {
            k.set(None);
            if let Some(v) = t.value() {
                *last.borrow_mut() = Some(dst.clone());
                let (files, k, last) = (files_of(&v), k.clone(), last.clone());
                glib::spawn_future_local(async move {
                    let to = dst.clone();
                    let same = gio::spawn_blocking(move || same_drive(&files, &to)).await;
                    if last.borrow().as_ref() == Some(&dst) {
                        k.set(same.ok());
                    }
                });
            }
        }
        choose(t, k.get())
    });
    let (p, last) = (place.clone(), asked.clone());
    t.connect_leave(move |_| {
        last.take();
        p(None);
    });
    let app = Rc::downgrade(app);
    t.connect_drop(move |t, v, x, y| {
        let dst = place(Some((x, y)));
        let same = known.get().filter(|_| *asked.borrow() == dst);
        let action = choose(t, same);
        place(None);
        asked.take();
        let (Some(app), Some(dst)) = (app.upgrade(), dst) else {
            return false;
        };
        let files = files_of(v);
        if files.is_empty() {
            app.say("Only files can be dropped here");
            return false;
        }
        if files.iter().any(|f| dst.starts_with(f)) {
            app.say("A folder cannot go into itself");
            return false;
        }
        // Let go where the files already are: nothing to do. Without this a Ctrl+click that
        // slips would make copies of everything selected.
        if files.iter().all(|f| f.parent() == Some(&dst)) {
            return false;
        }
        app.paste_into(files, action == gdk::DragAction::MOVE, dst);
        true
    });
    w.add_controller(t);
}

#[test]
fn addresses_of_files() {
    let web = remote::Address::parse("me@web:22").unwrap();
    let odd = Path::new(OsStr::from_bytes(b"/a b/%41#?\n\xff"));
    let files = vec![remote::at(&web, odd), "/tmp/a b".into()];
    for (form, gnome) in [(0, true), (1, false)] {
        let text = String::from_utf8(encode(&files, false)[form].1.clone()).unwrap();
        assert!(
            text.contains("sftp://me@web:22/a%20b/%2541%23%3F%0A%FF"),
            "{text}"
        );
        assert_eq!(parse(&text, gnome).files, files);
    }
    // One with WebDAV, whose own folder is part of the address.
    let dav = remote::Address::parse("davs://J%20D@nas:81/d%C3%A4v/me").unwrap();
    let file = remote::at(&dav, odd);
    let text = String::from_utf8(encode(std::slice::from_ref(&file), false)[1].1.clone()).unwrap();
    assert!(text.ends_with("/me/a%20b/%2541%23%3F%0A%FF\r\n"), "{text}");
    assert_eq!(parse(&text, false).other, 1, "not connected");
    let files = remote::Sftp::over(|| std::process::Command::new("/usr/lib/openssh/sftp-server"));
    remote::set_open(&dav, Some(std::sync::Arc::new(files.unwrap())));
    assert_eq!(parse(&text, false).files, [file]);
    assert_eq!(parse("https://nas:81/d%C3%A4v/me/x\n", false).other, 1);
    remote::set_open(&dav, None);
    let bad =
        "sftp://web\nsftp:///etc/x\nsftp://-x/etc/y\nsftp://web/\nhttp://web/x\nsftp://web/a%00b\n";
    let bad = parse(bad, false);
    assert_eq!((bad.files.len(), bad.other), (0, 6));
    let up = parse("sftp://web/../../etc/x\n", false).files;
    assert_eq!(remote::shown(&up[0]), "ssh://web/etc/x");
}
