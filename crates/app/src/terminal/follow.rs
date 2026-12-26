//! Ctrl+click in a terminal: opens the file, the folder or the link under the pointer.
//! The text there can come from anyone, so it only picks something. Programs are asked about in
//! `open`, unusual links here.
use super::view::View;
use crate::{edits, open, pane::Pane, App};
use gtk::{gio, glib, prelude::*};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
};
use term::{At, Line};

pub async fn open(app: Rc<App>, pane: Pane, view: View, at: At) {
    let line = view.line(at).await;
    if line.word().is_empty() {
        return;
    }
    if let Some(link) = line.link() {
        return open_link(&app, &pane, link).await;
    }
    if view.is_far() {
        return app.say("Paths can be opened only in terminals on this computer");
    }
    let word: String = line.word().chars().take(80).collect();
    let word = organizer::visible(word.as_ref());
    match gio::spawn_blocking(move || find(&line)).await {
        Ok(Some(path)) => open::start(pane, vec![path]).await,
        _ => app.say(&format!("There is no “{word}” in the terminal's folder")),
    }
}

/// Asks the drive, so not on the UI thread.
fn find(line: &Line) -> Option<PathBuf> {
    let there = |p: &Path| p.symlink_metadata().is_ok();
    let path = line.path(&glib::home_dir(), there)?;
    // `..` after a link is not the folder before it, so only the system can take it out.
    match path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        true => path.canonicalize().ok(),
        false => Some(path.components().collect()),
    }
}

async fn open_link(app: &Rc<App>, pane: &Pane, link: &str) {
    let kind = link.split(':').next().unwrap_or_default().to_lowercase();
    if kind == "file" {
        return match glib::filename_from_uri(link) {
            Ok((path, host)) if host.as_ref().is_none_or(|h| here(h)) => {
                open::start(pane.clone(), vec![path]).await;
            }
            Ok(_) => app.say("This file is on another computer"),
            Err(_) => app.say("This link can't be read"),
        };
    }
    if kind != "https" && kind != "http" {
        let some: String = link.chars().take(300).collect();
        let some = organizer::visible(some.as_ref());
        let title = format!("Open this “{kind}” link?");
        let more = format!(
            "{some}\n\nIt is not a web page. Another program gets it, and it may do something \
             at once. Open it only if you know where the text in the terminal comes from."
        );
        let d = edits::question(app, &title, &more, &["Cancel", "Open it"]);
        if edits::chosen(d).await != 1 {
            return;
        }
    }
    let context = pane.0.root.display().app_launch_context();
    let done = gio::AppInfo::launch_default_for_uri_future(link, Some(&context)).await;
    if let Err(e) = done {
        app.say(&format!("Couldn't open the link: {e}"));
    }
}

fn here(host: &str) -> bool {
    host.is_empty() || host == "localhost" || host == glib::host_name()
}
