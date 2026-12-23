//! Opening files with other programs, and a terminal in a folder.
//! Names go to the programs as they are on the drive: GLib quotes them, no shell line is
//! built here, and the terminal gets its folder as working directory, not as text.
use crate::{look, pane::Pane, App};
use gtk::{gio, glib, prelude::*};
use std::{ffi::OsStr, path::PathBuf, rc::Rc};

/// Beyond this it is more likely a slip than a wish.
const MOST: usize = 20;

/// The content type, or `None` for a folder. Links are followed.
fn kind_of(p: &PathBuf) -> Result<Option<String>, String> {
    let what = "standard::type,standard::content-type";
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    let info = gio::File::for_path(p)
        .query_info(what, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
        .map_err(|e| format!("Couldn't open “{name}”: {e}"))?;
    if info.file_type() == gio::FileType::SymbolicLink {
        // Links are followed, so seeing one means that it leads nowhere.
        return Err(format!("“{name}” is a link to something that is not there"));
    }
    Ok((info.file_type() != gio::FileType::Directory).then(|| {
        info.content_type()
            .map_or("application/octet-stream".into(), Into::into)
    }))
}

/// Looks at the files off the UI thread: on a sleeping drive this can take seconds.
async fn kinds(items: Vec<PathBuf>) -> Result<Vec<(PathBuf, Option<String>)>, String> {
    let look = move || {
        let all = items.into_iter().map(|p| Ok((kind_of(&p)?, p)));
        all.map(|r| r.map(|(k, p)| (p, k))).collect()
    };
    gio::spawn_blocking(look)
        .await
        .unwrap_or_else(|_| Err("Couldn't look at the files".into()))
}

fn launch(pane: &Pane, with: &gio::AppInfo, files: &[PathBuf]) {
    let files: Vec<_> = files.iter().map(gio::File::for_path).collect();
    let context = pane.0.root.display().app_launch_context();
    if let Err(e) = with.launch(&files, Some(&context)) {
        pane.message(&format!("Couldn't start {}: {e}", with.name()));
    }
}

/// Enter: goes into one folder, or opens files with their usual programs.
pub fn open(pane: &Pane, items: Vec<PathBuf>) {
    if items.is_empty() {
        return pane.message("Nothing is selected");
    }
    if items.len() > MOST {
        return pane.message(&format!("Select at most {MOST} files to open"));
    }
    let (pane, from) = (pane.clone(), pane.path());
    if pane.is_remote() {
        let [one] = items.as_slice() else {
            return pane.message("Select one folder to open");
        };
        let one = one.clone();
        glib::spawn_future_local(async move {
            let path = one.clone();
            let dir = gio::spawn_blocking(move || remote::is_dir(&path)).await;
            match dir {
                _ if pane.path() != from => {}
                Ok(Ok(true)) => pane.navigate(one),
                Ok(Ok(false)) => pane.message("Opening files of a server isn't built yet"),
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotConnected => pane.navigate(one),
                Ok(Err(e)) => pane.message(&format!("Couldn't open this: {e}")),
                Err(_) => {}
            }
        });
        return;
    }
    glib::spawn_future_local(async move {
        let found = match kinds(items).await {
            Ok(f) => f,
            Err(e) => return pane.message(&e),
        };
        if let [(dir, None)] = found.as_slice() {
            // Unless the user has gone elsewhere while a slow drive was waking up.
            if pane.path() == from {
                pane.navigate(dir.clone());
            }
            return;
        }
        // Files of one program are handed over together.
        let mut jobs: Vec<(gio::AppInfo, Vec<PathBuf>)> = Vec::new();
        let mut unknown = Vec::new();
        for (p, kind) in found {
            let Some(kind) = kind else {
                return pane.message("Select one folder, or only files, to open");
            };
            match gio::AppInfo::default_for_type(&kind, false) {
                None => unknown.push((p, kind)),
                Some(a) => match jobs.iter_mut().find(|j| j.0.equal(&a)) {
                    Some(j) => j.1.push(p),
                    None => jobs.push((a, vec![p])),
                },
            }
        }
        for (with, files) in &jobs {
            launch(&pane, with, files);
        }
        if let Some((_, kind)) = unknown.first().cloned() {
            // One question for one type; the others can be opened after it.
            let same = unknown.into_iter().filter(|u| u.1 == kind);
            choose(&pane, same.map(|u| u.0).collect(), &kind);
        }
    });
}

/// Lets the user pick a program for the selected files.
pub fn open_with(app: &Rc<App>) {
    let Some(pane) = app.current() else { return };
    let items = pane.selected();
    if items.is_empty() || items.len() > MOST {
        return pane.message(&format!("Select 1 to {MOST} files first"));
    }
    glib::spawn_future_local(async move {
        match kinds(items).await {
            Err(e) => pane.message(&e),
            Ok(found) => {
                let first = found.first().and_then(|f| f.1.clone());
                let kind = first.unwrap_or_else(|| "inode/directory".into());
                choose(&pane, found.into_iter().map(|f| f.0).collect(), &kind);
            }
        }
    });
}

fn choose(pane: &Pane, files: Vec<PathBuf>, kind: &str) {
    let parent = pane.0.root.root().and_downcast::<gtk::Window>();
    let d = gtk::AppChooserDialog::for_content_type(parent.as_ref(), gtk::DialogFlags::MODAL, kind);
    let what = gio::content_type_get_description(kind);
    let title = match files.as_slice() {
        [one] => format!(
            "Open “{}” with",
            one.file_name().unwrap_or_default().to_string_lossy()
        ),
        all => format!("Open {} files with", all.len()),
    };
    d.set_title(Some(&title));
    d.set_heading(&glib::markup_escape_text(&title.replace('\n', " ")));
    d.set_default_size(420, 480);
    let list = d.widget().downcast::<gtk::AppChooserWidget>();
    if let Ok(list) = &list {
        list.set_show_default(true);
        list.set_show_recommended(true);
        list.set_show_other(true);
        list.set_default_text("No program is set for this type");
    }
    let always = gtk::CheckButton::with_label(&format!("Always use it for this type: {what}"));
    always.set_margin_start(12);
    always.set_margin_bottom(8);
    look::spoken(&always, &format!("Always use it for this type: {what}"));
    d.content_area().append(&always);
    let (pane, kind) = (pane.clone(), kind.to_owned());
    d.connect_response(move |d, r| {
        let with = d.app_info();
        d.close();
        let (gtk::ResponseType::Ok, Some(with)) = (r, with) else {
            return;
        };
        if always.is_active() {
            if let Err(e) = with.set_as_default_for_type(&kind) {
                pane.message(&format!("Couldn't remember the choice: {e}"));
            }
        }
        launch(&pane, &with, &files);
    });
    d.present();
}

/// The first is what Debian and Ubuntu call the user's choice of terminal.
const TERMINALS: [&str; 10] = [
    "x-terminal-emulator",
    "xdg-terminal-exec",
    "gnome-terminal",
    "kgx",
    "konsole",
    "xfce4-terminal",
    "kitty",
    "alacritty",
    "foot",
    "xterm",
];

/// Opens the terminal program in the one selected folder, or else in this one.
pub fn terminal(app: &Rc<App>) {
    let Some(pane) = app.current() else { return };
    let items = pane.aimed();
    glib::spawn_future_local(async move {
        let mut dir = pane.path();
        if let [one] = items.as_slice() {
            if let Ok(all) = kinds(vec![one.clone()]).await {
                if all[0].1.is_none() {
                    dir.clone_from(one);
                }
            }
        }
        let Some(program) = TERMINALS.iter().find_map(glib::find_program_in_path) else {
            return pane.message("No terminal program was found");
        };
        let l = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
        l.set_cwd(&dir);
        l.setenv("PWD", &dir, true);
        // In a session of its own, or closing the terminal this was started from ends it too.
        if let Err(e) = l.spawn(&[OsStr::new("setsid"), program.as_os_str()]) {
            pane.message(&format!("Couldn't open a terminal here: {e}"));
        }
    });
}
