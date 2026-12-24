//! The built-in rules of sorting, row by row, with the real sandbox.
use organizer::{
    starters, Category, Drive, Fate, How, Item, Note, Own, Pick, Reason, Rule, Rules, Takes,
};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize},
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
/// 2026-01-01
const NOW: i64 = 1_767_225_600;

impl Tmp {
    fn new(n: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("sorting-{n}-{}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn put(&self, name: &str, what: impl AsRef<[u8]>) {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, what).unwrap();
    }
    fn picks(&self, cats: &[Category]) -> Vec<(String, Pick)> {
        self.picks_with(cats, &Own::default())
    }
    fn picks_with(&self, cats: &[Category], own: &Own) -> Vec<(String, Pick)> {
        let d = Drive::open(&self.0).unwrap();
        let how = How {
            inside: true,
            home: None,
            // All files are finished by then.
            now: i64::MAX / 2,
            in_use: &HashSet::new(),
        };
        let go = AtomicBool::new(false);
        let found = d.scan(Path::new(""), &how, &go).unwrap();
        assert_eq!(found.skipped, []);
        let r = Rules {
            cats,
            own,
            worker: Path::new(env!("CARGO_BIN_EXE_worker")),
            now: NOW,
            seen: &AtomicUsize::new(0),
        };
        let picks = r.picks(&d, &found.groups, &go).unwrap();
        let name = |g: &Vec<Item>| g[0].path.display().to_string();
        found.groups.iter().map(name).zip(picks).collect()
    }
}

/// `Folder/below: reason`, or a question mark and the note.
fn say(cats: &[Category], p: &Pick) -> String {
    match p {
        Pick::To(place, why) => {
            let mut to = cats[place.category].folder.clone();
            to.extend(place.below());
            format!("{}: {}", to.display(), why.text())
        }
        Pick::NotSure(n) => format!("? {}", n.text()),
    }
}

fn check(t: &Tmp, cats: &[Category], want: &[(&str, &str)]) {
    let got = t.picks(cats);
    let mut got: Vec<_> = got.iter().map(|(n, p)| (&n[..], say(cats, p))).collect();
    got.sort();
    let mut want: Vec<_> = want.iter().map(|(n, w)| (*n, w.to_string())).collect();
    want.sort();
    assert_eq!(got, want);
}

/// One entry of a TIFF directory. A long value is given as its place.
fn entry(tag: u16, kind: u16, count: usize, value: u32) -> Vec<u8> {
    let mut e = [tag.to_le_bytes(), kind.to_le_bytes()].concat();
    e.extend((count as u32).to_le_bytes());
    e.extend(value.to_le_bytes());
    e
}

fn camera_data(make: &str, date: &str) -> Vec<u8> {
    let (make, date) = (format!("{make}\0"), format!("{date}\0"));
    // 8 bytes, two entries (30 bytes), one entry (18 bytes), then the texts.
    let texts = 8 + 30 + 18;
    let mut t = b"II*\0\x08\0\0\0\x02\0".to_vec();
    t.extend(entry(0x010f, 2, make.len(), texts));
    t.extend(entry(0x8769, 4, 1, 38));
    t.extend([0; 4]);
    t.extend([1, 0]);
    t.extend(entry(0x9003, 2, date.len(), texts + make.len() as u32));
    t.extend([0; 4]);
    t.extend(make.bytes().chain(date.bytes()));
    t
}

fn jpeg(data: Option<Vec<u8>>, (w, h): (u16, u16)) -> Vec<u8> {
    let mut f = b"\xff\xd8".to_vec();
    if let Some(d) = data {
        f.extend(b"\xff\xe1");
        f.extend((d.len() as u16 + 8).to_be_bytes());
        f.extend(b"Exif\0\0");
        f.extend(d);
    }
    f.extend(b"\xff\xc0\0\x0b\x08");
    f.extend([h.to_be_bytes(), w.to_be_bytes()].concat());
    f.extend(b"\x01\x01\x11\0\xff\xd9");
    f
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut f = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    f.extend([w.to_be_bytes(), h.to_be_bytes()].concat());
    f.extend(b"\x08\x02\0\0\0\0\0\0\0\0\0\0\0IEND\xae\x42\x60\x82");
    f
}

fn mp3(tags: &[(&str, &str)]) -> Vec<u8> {
    let mut all = vec![];
    for (id, text) in tags {
        all.extend(id.as_bytes());
        all.extend((text.len() as u32 + 1).to_be_bytes());
        all.extend(b"\0\0\x03"); // UTF-8
        all.extend(text.bytes());
    }
    let n = all.len() as u32;
    let mut f = b"ID3\x03\0\0".to_vec();
    f.extend([n >> 21, n >> 14, n >> 7, n].map(|b| (b & 127) as u8));
    f.extend(all);
    // One frame of silence, so that it is an MP3 file.
    let mut sound = b"\xff\xfb\x90\x00".to_vec();
    sound.resize(417, 0);
    f.extend(sound.repeat(3));
    f
}

fn flac(tags: &[&str]) -> Vec<u8> {
    let mut c = 0u32.to_le_bytes().to_vec();
    c.extend((tags.len() as u32).to_le_bytes());
    for t in tags {
        c.extend((t.len() as u32).to_le_bytes());
        c.extend(t.bytes());
    }
    let mut f = b"fLaC\0\0\0\x22".to_vec();
    f.extend(b"\x10\0\x10\0\0\0\0\0\0\0\x0a\xc4\x42\xf0\0\0\0\0");
    f.extend([0; 16]);
    f.push(0x84);
    f.extend(&(c.len() as u32).to_be_bytes()[1..]);
    f.extend(c);
    f
}

fn all() -> Vec<Category> {
    let mut c = starters(Path::new(""), &[]);
    c.extend(["Fonts", "3D", "Books"].map(Category::new));
    c
}

#[test]
fn pictures() {
    let t = Tmp::new("pictures");
    let taken = |y: &str| jpeg(Some(camera_data("ACME", y)), (4000, 3000));
    t.put("a.jpg", taken("2023:05:06 07:08:09"));
    t.put("wrong clock.jpg", taken("2061:01:01 00:00:00"));
    t.put("no clock.jpg", taken("0000:00:00 00:00:00"));
    t.put("raw.dng", camera_data("ACME", "2019:12:31 23:59:59"));
    // Of a screen's size, but from a camera.
    let small = jpeg(
        Some(camera_data("ACME", "2020:01:01 00:00:00")),
        (1920, 1080),
    );
    t.put("small.jpg", small);
    t.put("Screenshot from 2024-01-01.png", png(17, 11));
    t.put("Bildschirmfoto 2024.png", png(17, 11));
    t.put("wall.png", png(1920, 1080));
    t.put("phone.jpg", jpeg(None, (1080, 2400)));
    t.put("web.jpg", jpeg(None, (640, 481)));
    // Dates alone don't make it a photo.
    t.put(
        "edited.jpg",
        jpeg(Some(camera_data("        ", "2020:01:01 00:00:00")), (9, 9)),
    );
    t.put("anim.gif", "GIF89a.....");
    t.put("cut.jpg", &taken("2023:05:06 07:08:09")[..40]);
    // A photo with its notes.
    t.put("b.jpg", taken("2022:05:06 07:08:09"));
    t.put("b.xmp", "<x/>");
    let shots = "Pictures/Screenshots: Named like a screenshot";
    let screen = "Pictures/Screenshots: As large as a screen, and not from a camera";
    let want = [
        ("a.jpg", "Pictures/2023: Taken with a camera in 2023"),
        ("wrong clock.jpg", "Pictures: Taken with a camera"),
        ("no clock.jpg", "Pictures: Taken with a camera"),
        ("raw.dng", "Pictures/2019: Taken with a camera in 2019"),
        ("small.jpg", "Pictures/2020: Taken with a camera in 2020"),
        ("Screenshot from 2024-01-01.png", shots),
        ("Bildschirmfoto 2024.png", shots),
        ("wall.png", screen),
        ("phone.jpg", screen),
        ("web.jpg", "Pictures: Is a picture"),
        ("edited.jpg", "Pictures: Is a picture"),
        ("anim.gif", "Pictures: Is a picture"),
        ("cut.jpg", "Pictures: Is a picture"),
        ("b.jpg", "Pictures/2022: Taken with a camera in 2022"),
    ];
    check(&t, &all(), &want);
}

#[test]
fn music() {
    let t = Tmp::new("music");
    t.put(
        "a.mp3",
        mp3(&[("TPE1", "Guest & Band"), ("TPE2", "Band"), ("TALB", "One")]),
    );
    t.put(
        "b.flac",
        flac(&["ARTIST=AC/DC", "ALBUM=../../../etc: \u{202e}x"]),
    );
    t.put("c.mp3", mp3(&[("TPE1", "Band")]));
    t.put("d.mp3", mp3(&[("TPE1", ".."), ("TALB", "x")]));
    t.put("lines.flac", flac(&["ARTIST=a\ncamera yes", "ALBUM=con"]));
    let one = "Music: Is music or a recording";
    let names = ["a.mp3", "b.flac", "c.mp3", "d.mp3", "lines.flac"];
    check(&t, &all(), &names.map(|n| (n, one)));
    // Only if the user wants folders by album.
    let mut cats = all();
    let music = cats.iter_mut().find(|c| c.takes == Some(Takes::Music));
    music.unwrap().takes = Some(Takes::Albums);
    let want = [
        ("a.mp3", "Music/Band/One: Artist and album in the file"),
        (
            "b.flac",
            "Music/AC-DC/-..-..-etc x: Artist and album in the file",
        ),
        ("c.mp3", one),
        ("d.mp3", one),
        (
            "lines.flac",
            "Music/a camera yes/_con: Artist and album in the file",
        ),
    ];
    check(&t, &cats, &want);
}

#[test]
fn kinds() {
    let t = Tmp::new("kinds");
    let zip = "PK\x03\x04..........................";
    let epub = format!("{zip}mimetypeapplication/epub+zip");
    let program = b"MZ\0\0............................................................";
    t.put("film.mkv", b"\x1a\x45\xdf\xa3....");
    t.put("film.srt", "1");
    t.put("clip.mp4", b"\0\0\0\x18ftypisom....");
    t.put("p.deb", "!<arch>\ndebian-binary   ");
    t.put("P.AppImage", b"\x7fELF\x02\x01\x01\0AI\x02");
    t.put("setup.exe", program);
    t.put("setup.msi", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1..");
    t.put("mac.dmg", b"BZh91AY&SY....");
    t.put("linux.iso", [0; 100]);
    t.put("a.zip", zip);
    t.put("b.tar.gz", b"\x1f\x8b\x08....");
    t.put("c.7z.001", b"7z\xbc\xaf\x27\x1c..");
    t.put("c.7z.002", "whatever comes next");
    t.put("d.zip", "the end of it, begins anywhere");
    t.put("d.z01", zip);
    t.put("f.ttf", b"\0\x01\0\0\0\x0a");
    t.put("m.stl", "solid x");
    t.put("m.3mf", zip);
    t.put("b.epub", &epub);
    // Without an ending.
    t.put("photo", jpeg(None, (5, 5)));
    t.put("unclear", zip);
    t.put("letter.pdf", "%PDF-1.4");
    t.put("letter.docx", zip);
    t.put("notes.txt", "MZ is a text, BM too");
    t.put("main.rs", "fn main() {}");
    let installer = "Installers: Is an installer";
    let archive = "Archives: Is an archive";
    let document = "Documents: Is a document";
    let none = "? matches no rule";
    let want = [
        ("film.mkv", "Videos: Is a video"),
        ("clip.mp4", "Videos: Is a video"),
        ("p.deb", installer),
        ("P.AppImage", installer),
        ("setup.exe", installer),
        ("setup.msi", installer),
        ("mac.dmg", installer),
        ("linux.iso", installer),
        ("a.zip", archive),
        ("b.tar.gz", archive),
        ("c.7z.001", archive),
        ("d.z01", archive),
        ("f.ttf", "Fonts: Is a font"),
        ("m.stl", "3D: Is a 3D model"),
        ("m.3mf", "3D: Is a 3D model"),
        ("b.epub", "Books: Is an e-book"),
        ("photo", "Pictures: Is a picture"),
        ("unclear", none),
        ("letter.pdf", document),
        ("letter.docx", document),
        ("notes.txt", document),
        ("main.rs", none),
    ];
    check(&t, &all(), &want);
    // Nothing is made up when no category is for it.
    let few = [Category::new("Videos")];
    let got = t.picks(&few);
    let of = |n: &str| say(&few, &got.iter().find(|g| g.0 == n).unwrap().1);
    assert_eq!(of("b.epub"), "? is an e-book, and no folder is for that");
    assert_eq!(of("photo"), "? is a picture, and no folder is for that");
    assert_eq!(of("film.mkv"), "Videos: Is a video");
}

#[test]
fn name_and_contents_disagree() {
    let t = Tmp::new("odd");
    let program = b"MZ\0\0............................................................";
    t.put("invoice.pdf", program);
    t.put("photo.jpg", "<!DOCTYPE HTML><p>404");
    t.put("empty.png", "");
    t.put("archive.zip", "text");
    t.put("song.mp3", png(1, 1));
    t.put("notes.txt", b"\x7fELF....");
    // One kind in another's clothes is still a picture.
    t.put("really.jpg", png(5, 5));
    // One of them is fine, but they belong together.
    t.put("x.jpg", program);
    t.put("x.png", png(5, 5));
    t.put("x.xmp", "<x/>");
    let want = [
        (
            "invoice.pdf",
            "? is named like a document, but it is a program",
        ),
        (
            "photo.jpg",
            "? is named like a picture, but it is a web page",
        ),
        ("empty.png", "? is empty"),
        (
            "archive.zip",
            "? is named like an archive, but it isn't one",
        ),
        (
            "song.mp3",
            "? is named like music or a recording, but it is a picture",
        ),
        (
            "notes.txt",
            "? is named like a document, but it is a program",
        ),
        ("really.jpg", "Pictures: Is a picture"),
        ("x.jpg", "? is named like a picture, but it is a program"),
    ];
    check(&t, &all(), &want);
}

#[test]
fn already_there_changed_and_no_sandbox() {
    let t = Tmp::new("there");
    let photo = jpeg(Some(camera_data("ACME", "2021:01:01 00:00:00")), (9, 9));
    t.put("Pictures/Holiday/a.jpg", &photo);
    t.put("Pictures/b.jpg", &photo);
    t.put("Pictures/c.gif", "GIF89a.....");
    let there = "? is in its folder already";
    let want = [
        ("Pictures/Holiday/a.jpg", there),
        (
            "Pictures/b.jpg",
            "Pictures/2021: Taken with a camera in 2021",
        ),
        ("Pictures/c.gif", there),
    ];
    check(&t, &all(), &want);

    let d = Drive::open(&t.0).unwrap();
    let cats = all();
    let mut r = Rules {
        cats: &cats,
        own: &Own::default(),
        worker: Path::new("/none"),
        now: NOW,
        seen: &AtomicUsize::new(0),
    };
    let mut item = Item {
        path: "Pictures/b.jpg".into(),
        size: photo.len() as u64,
        mtime: 0,
    };
    let go = AtomicBool::new(false);
    let one = |r: &Rules, i: &Item| r.picks(&d, &[vec![i.clone()]], &go).unwrap().remove(0);
    assert_eq!(one(&r, &item), Pick::NotSure(Note::Changed));
    let time = fs::metadata(t.0.join(&item.path))
        .unwrap()
        .modified()
        .unwrap();
    item.mtime = time
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    // Never read without the sandbox, and nothing is guessed instead.
    let Pick::NotSure(Note::Unread(why)) = one(&r, &item) else {
        panic!("it was read")
    };
    assert!(why.contains("sandbox"), "{why}");
    r.worker = Path::new(env!("CARGO_BIN_EXE_worker"));
    assert!(matches!(one(&r, &item), Pick::To(_, Reason::Taken(2021))));
    // A link in its place is not followed.
    fs::rename(t.0.join("Pictures/b.jpg"), t.0.join("Pictures/real.jpg")).unwrap();
    std::os::unix::fs::symlink("real.jpg", t.0.join("Pictures/b.jpg")).unwrap();
    assert_eq!(one(&r, &item), Pick::NotSure(Note::Changed));
    let stopped = r.picks(&d, &[vec![item]], &AtomicBool::new(true));
    assert!(stopped.is_err());
}

#[test]
fn own_rules_come_first() {
    let t = Tmp::new("own");
    let photo = jpeg(Some(camera_data("ACME", "2021:01:01 00:00:00")), (9, 9));
    t.put("acme plan.jpg", &photo);
    t.put("other.jpg", &photo);
    t.put("Pictures/Old/acme.jpg", &photo);
    t.put("odd acme.unknown", "x");
    let mut cats = all();
    cats.push(Category::new("Work"));
    let rule = |text: &str, folder: &str| Rule {
        folder: folder.into(),
        from: PathBuf::new(),
        query: search::Query {
            text: text.into(),
            ..Default::default()
        },
    };
    let rules = [rule("acme", "Work"), rule("acme", "Videos")];
    let got = t.picks_with(&cats, &Own::new(&rules, &cats));
    let mut got: Vec<_> = got.iter().map(|(n, p)| (&n[..], say(&cats, p))).collect();
    got.sort();
    let mine = "Work: Your rule: acme".to_owned();
    let want = [
        ("Pictures/Old/acme.jpg", mine.clone()),
        ("acme plan.jpg", mine.clone()),
        ("odd acme.unknown", mine),
        (
            "other.jpg",
            "Pictures/2021: Taken with a camera in 2021".into(),
        ),
    ];
    assert_eq!(got, want);
    // Where a rule wants them they stay, and no other rule gets them.
    let rules = [rule("acme", "Pictures"), rule("acme", "Work")];
    let got = t.picks_with(&cats, &Own::new(&rules, &cats));
    let old = got.iter().find(|g| g.0.starts_with("Pictures")).unwrap();
    assert_eq!(old.1, Pick::NotSure(Note::InPlace));
    // With a rule that can't be used nothing is suggested at all.
    let own = Own::new(&[rule("acme", "Gone")], &cats);
    let r = Rules {
        cats: &cats,
        own: &own,
        worker: Path::new("/none"),
        now: NOW,
        seen: &AtomicUsize::new(0),
    };
    let d = Drive::open(&t.0).unwrap();
    let e = r.picks(&d, &[], &AtomicBool::new(false)).unwrap_err();
    assert!(e.to_string().starts_with("Rule 1: "), "{e}");
}

#[test]
fn folders_keep_their_spelling() {
    let t = Tmp::new("spelling");
    t.put("Music/ABBA/x", "");
    for (n, artist) in [("a.mp3", "Abba"), ("b.mp3", "Queen"), ("c.mp3", "QUEEN")] {
        t.put(n, mp3(&[("TPE1", artist), ("TALB", "Gold")]));
    }
    let mut cats = all();
    cats[3].takes = Some(Takes::Albums);
    let place = |p: Pick| match p {
        Pick::To(place, _) => Some(place),
        Pick::NotSure(_) => None,
    };
    let picks = t.picks(&cats).into_iter().filter_map(|(n, p)| {
        let place = place(p)?;
        let m = fs::metadata(t.0.join(&n)).unwrap();
        let (size, mtime) = (m.len(), std::os::unix::fs::MetadataExt::mtime(&m));
        let path = n.into();
        Some(([Item { path, size, mtime }], place))
    });
    let picks: Vec<_> = picks.collect();
    let groups: Vec<_> = picks.iter().map(|p| (&p.0[..], p.1.clone())).collect();
    let d = Drive::open(&t.0).unwrap();
    let plan = d.arrange(&groups, &cats, &AtomicBool::new(false)).unwrap();
    let to = |f: &Fate| match f {
        Fate::Moves(m) => m[0].to.display().to_string(),
        f => panic!("{f:?}"),
    };
    let mut to: Vec<_> = plan.iter().map(|p| to(&p.1)).collect();
    to.sort();
    let queen = to[1].split('/').nth(1).unwrap().to_owned();
    assert_eq!(
        to,
        [
            "Music/ABBA/Gold/a.mp3".to_owned(),
            format!("Music/{queen}/Gold/b.mp3"),
            format!("Music/{queen}/Gold/c.mp3")
        ]
    );
}
