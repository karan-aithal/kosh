//! Searches kept under a name. Only the question is kept, never what was found: opening one
//! searches again.
use crate::{data_dir, session, App};
use gtk::{glib, prelude::*};
use search::Query;
use std::{
    io,
    path::{Path, PathBuf},
    rc::Rc,
};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table};

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub title: String,
    pub dir: PathBuf,
    pub query: Query,
}

/// In the file by these names.
fn switches(q: &mut Query) -> [(&'static str, &mut bool); 7] {
    [
        ("inside_files", &mut q.inside),
        ("regex", &mut q.regex),
        ("case", &mut q.case),
        ("accents", &mut q.accents),
        ("subfolders", &mut q.subfolders),
        ("hidden", &mut q.hidden),
        ("other_drives", &mut q.other_drives),
    ]
}
fn words(q: &mut Query) -> [(&'static str, &mut String); 7] {
    [
        ("text", &mut q.text),
        ("kind", &mut q.kind),
        ("endings", &mut q.endings),
        ("smallest", &mut q.least),
        ("largest", &mut q.most),
        ("since", &mut q.since),
        ("until", &mut q.until),
    ]
}

impl Saved {
    /// What it could be called. The folder stands below it in the sidebar.
    fn suggestion(q: &Query) -> String {
        let all = [&q.text, &q.endings, &q.kind];
        let what = all.into_iter().find(|t| !t.is_empty());
        what.map_or("Files", |t| t).chars().take(40).collect()
    }

    fn table(&self) -> Result<Table, glib::Error> {
        let mut t = Table::new();
        t["title"] = toml_edit::value(&self.title);
        // An address, because names of folders need not be valid text.
        let uri = glib::filename_to_uri(&self.dir, None)?;
        t["folder"] = toml_edit::value(uri.as_str());
        let mut q = self.query.clone();
        for (key, v) in words(&mut q).into_iter().filter(|(_, v)| !v.is_empty()) {
            t[key] = toml_edit::value(&*v);
        }
        for (key, v) in switches(&mut q) {
            t[key] = toml_edit::value(*v);
        }
        t["excluded"] = toml_edit::value(q.excluded.iter().collect::<Array>());
        Ok(t)
    }

    /// `None` if it could not be the search that was saved.
    fn from(t: &Table) -> Option<Saved> {
        let (dir, _) = glib::filename_from_uri(t.get("folder")?.as_str()?).ok()?;
        let mut query = Query::default();
        for (key, v) in words(&mut query) {
            if let Some(i) = t.get(key) {
                *v = i.as_str()?.into();
            }
        }
        for (key, v) in switches(&mut query) {
            if let Some(i) = t.get(key) {
                *v = i.as_bool()?;
            }
        }
        if let Some(i) = t.get("excluded") {
            let names = i.as_array()?.iter().map(|n| n.as_str().map(Into::into));
            query.excluded = names.collect::<Option<_>>()?;
        }
        Some(Saved {
            title: t.get("title")?.as_str()?.into(),
            dir,
            query,
        })
    }
}

pub fn file() -> PathBuf {
    data_dir().join("searches.toml")
}

fn read(file: &Path) -> io::Result<DocumentMut> {
    let text = match std::fs::read_to_string(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        r => r?,
    };
    let doc: DocumentMut = text.parse().map_err(|_| {
        io::Error::other(format!(
            "{} is damaged. It was left as it is",
            file.display()
        ))
    })?;
    match doc.get("search") {
        Some(s) if !s.is_array_of_tables() => Err(io::Error::other("\"search\" is not a list")),
        _ => Ok(doc),
    }
}

fn tables(doc: &DocumentMut) -> impl Iterator<Item = &Table> {
    let all = doc.get("search").and_then(Item::as_array_of_tables);
    all.into_iter().flat_map(ArrayOfTables::iter)
}

/// All that can be used.
pub fn all(file: &Path) -> io::Result<Vec<Saved>> {
    Ok(tables(&read(file)?).filter_map(Saved::from).collect())
}

fn is(t: &Table, title: &str) -> bool {
    t.get("title").and_then(Item::as_str) == Some(title)
}

/// The file is read again before each change, and what is not understood in it stays.
fn add(file: &Path, s: &Saved) -> io::Result<()> {
    let mut doc = read(file)?;
    if tables(&doc).any(|t| is(t, &s.title)) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let new = s.table().map_err(io::Error::other)?;
    let list = doc.entry("search");
    let list = list.or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    if let Some(l) = list.as_array_of_tables_mut() {
        l.push(new);
    }
    session::write(file, doc.to_string().as_bytes())
}

fn remove(file: &Path, title: &str) -> io::Result<()> {
    let mut doc = read(file)?;
    let list = doc.get_mut("search").and_then(Item::as_array_of_tables_mut);
    if let Some(l) = list {
        l.retain(|t| !is(t, title));
    }
    session::write(file, doc.to_string().as_bytes())
}

fn problem(title: &str) -> &'static str {
    match title.trim() {
        "" => "Type a name",
        t if t.chars().count() > 100 => "That name is too long",
        _ => "",
    }
}

/// Asks what to call the search that is open, and keeps it.
pub fn save(app: &Rc<App>) {
    let Some((dir, query)) = app.current().and_then(|p| p.asked()) else {
        return app.say("Search for something first");
    };
    let first = Saved::suggestion(&query);
    let a = app.clone();
    app.ask(
        "Save this search",
        "Save",
        &first,
        problem,
        move |title| {
            let title = title.trim().to_owned();
            let (dir, query) = (dir.clone(), query.clone());
            add(&file(), &Saved { title, dir, query })
        },
        move |()| {
            a.side.fill(&a);
            a.sync();
            a.side_box.set_visible(true);
            a.say("Saved. It searches again each time you open it");
        },
    );
}

pub fn ask_remove(app: &Rc<App>, title: &str) {
    let d = gtk::MessageDialog::builder()
        .transient_for(&app.win)
        .modal(true)
        .message_type(gtk::MessageType::Question)
        .text(format!("Remove the saved search “{title}”?"))
        .secondary_text("The files it finds stay as they are.")
        .build();
    d.add_button("Cancel", gtk::ResponseType::Cancel);
    d.add_button("Remove", gtk::ResponseType::Accept);
    d.set_default_response(gtk::ResponseType::Cancel);
    let (app, title) = (app.clone(), title.to_owned());
    d.connect_response(move |d, r| {
        d.close();
        if r == gtk::ResponseType::Accept {
            match remove(&file(), &title) {
                Ok(()) => app.say("Saved search removed"),
                Err(e) => app.say(&format!("Couldn't remove the saved search: {e}")),
            }
            app.side.fill(&app);
            app.sync();
        }
    });
    d.present();
}

#[test]
fn kept_as_they_were_and_nothing_else_is_lost() {
    use std::{ffi::OsString, fs, os::unix::ffi::OsStringExt};
    let d = std::env::temp_dir().join(format!("fm-saved-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    let f = d.join("searches.toml");
    assert_eq!(all(&f).unwrap(), []);
    let plain = Saved {
        title: "a \"b\"\n[x]".into(),
        dir: "/".into(),
        query: Query::default(),
    };
    let mut q = Query::default();
    for (key, v) in words(&mut q) {
        *v = format!("{key} 'é' \" \\ # ");
    }
    for (_, v) in switches(&mut q) {
        *v = !*v;
    }
    q.excluded = vec!["a b".into(), "ü".into()];
    let full = Saved {
        title: "full".into(),
        dir: OsString::from_vec(b"/a b/\xff%20\n#x".to_vec()).into(),
        query: q,
    };
    add(&f, &plain).unwrap();
    add(&f, &full).unwrap();
    assert_eq!(all(&f).unwrap(), [plain.clone(), full.clone()]);
    let twice = add(&f, &full).unwrap_err();
    assert_eq!(twice.kind(), io::ErrorKind::AlreadyExists);

    // From a later version, or changed by hand.
    let more = "\n[[search]]\ntitle = \"odd\"\nregex = 3 # why\n[later]\nx = 1\n";
    fs::write(&f, fs::read_to_string(&f).unwrap() + more).unwrap();
    assert_eq!(all(&f).unwrap().len(), 2);
    remove(&f, "full").unwrap();
    assert_eq!(all(&f).unwrap(), [plain]);
    let now = fs::read_to_string(&f).unwrap();
    assert!(
        now.contains("regex = 3 # why") && now.contains("[later]\nx = 1"),
        "{now}"
    );

    for broken in ["[[search]\n", "search = 3\n"] {
        fs::write(&f, broken).unwrap();
        assert!(all(&f).is_err() && add(&f, &full).is_err() && remove(&f, "full").is_err());
        assert_eq!(fs::read_to_string(&f).unwrap(), broken);
    }
    fs::remove_dir_all(d).unwrap();
}
