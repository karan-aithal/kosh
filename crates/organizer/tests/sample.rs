//! The labelled sample: nothing gets lost or mixed up, and the counts are right.
use organizer::{
    sample::{draw, labels, truth, Label, Score},
    Category, Item, Note, Pick, Reason, Takes,
};
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::Path,
};

fn item(name: &[u8]) -> Item {
    Item {
        path: Path::new(OsStr::from_bytes(name)).into(),
        size: 7,
        mtime: -3,
    }
}
fn label(drive: &str, name: &[u8], to: Option<&str>) -> Label {
    Label {
        drive: drive.into(),
        item: item(name),
        belongs: to.map(Into::into),
    }
}

#[test]
fn answers_survive_odd_names_half_lines_and_second_thoughts() {
    let file = std::env::temp_dir().join(format!("sample-{}", std::process::id()));
    let _ = fs::remove_file(&file);
    assert_eq!(labels(&file).unwrap(), []);
    let odd = label(
        "A",
        b"in/tab\tline\nbad\xff %41 ?.pdf",
        Some("Bills & more/\u{e4}"),
    );
    let mut all = vec![
        odd.clone(),
        label("A", b"in/b", Some("Docs")),
        label("B", b"in/b", None),
    ];
    all[1].keep(&file).unwrap();
    // The computer went off in the middle of a line. What comes after it counts.
    let mut f = OpenOptions::new().append(true).open(&file).unwrap();
    f.write_all(b"\nA\t7\t-3\tin/half\tDo").unwrap();
    all[0].keep(&file).unwrap();
    all[2].keep(&file).unwrap();
    // Another answer for the same file, on this drive only.
    all[1].belongs = None;
    all[1].keep(&file).unwrap();
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    let mut got = labels(&file).unwrap();
    fs::remove_file(&file).unwrap();
    // NTFS by `ntfs-3g` keeps no permissions and shows all of them. The real file is in the home.
    if mode & 0o777 != 0o777 {
        assert_eq!(mode & 0o777, 0o600);
    }
    got.sort_by_key(|l| (l.drive.clone(), l.item.path != odd.item.path));
    assert_eq!(got, all);
}

#[test]
fn asks_half_about_files_that_have_to_be_read_and_none_twice() {
    let docs = || Pick::To(0.into(), Reason::Kind(Takes::Documents));
    let mut groups = vec![];
    let mut picks = vec![];
    for i in 0..500 {
        groups.push(vec![item(format!("photo{i}").as_bytes())]);
        picks.push(Pick::To(1.into(), Reason::Camera));
    }
    for i in 0..20 {
        groups.push(vec![item(format!("doc{i}").as_bytes())]);
        picks.push(docs());
    }
    groups.extend([
        vec![item(b"known")],
        vec![item(b"there")],
        vec![item(b"film"), item(b"film.srt")],
    ]);
    picks.extend([docs(), Pick::NotSure(Note::InPlace), docs()]);
    let known = ["known".into()].into();
    let mut order = draw(&groups, &picks, &known);
    assert_eq!(order.iter().take(40).filter(|i| **i >= 500).count(), 20);
    assert_ne!(order, draw(&groups, &picks, &known), "not by chance");
    order.sort_unstable();
    assert_eq!(order, (0..520).collect::<Vec<_>>());
}

#[test]
fn counts_what_is_right() {
    let cats = ["Docs", "Pictures"].map(Category::new);
    let to = |c: usize| Pick::To(c.into(), Reason::Camera);
    let mut s = Score::default();
    for (belongs, pick) in [
        (Some("Docs"), to(0)),
        (Some("Docs"), to(1)),
        (None, to(0)),
        (None, Pick::NotSure(Note::NoRule)),
    ] {
        s.count(truth(&label("A", b"x", belongs), &cats).unwrap(), &pick);
    }
    assert_eq!((s.files, s.suggested, s.right), (4, 3, 1));
    assert_eq!(
        s.text(),
        "4 files, 3 suggested (75%), 1 of these right (33%)"
    );
    assert_eq!(truth(&label("A", b"x", Some("Gone")), &cats), None);
    // The same third each time, whatever the version: these are fixed.
    let held = (0..3000).filter(|i| label("A", format!("in/{i}.pdf").as_bytes(), None).held_back());
    let held: Vec<_> = held.collect();
    assert!((900..1100).contains(&held.len()), "{}", held.len());
    assert_eq!(held[..5], [1, 3, 4, 6, 10]);
}
