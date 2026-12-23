//! The kept text of documents. Alone in its program, because where it is kept holds for all of it.
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64},
    thread::sleep,
    time::Duration,
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn docx(path: &Path, text: &str) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    let how =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("word/document.xml", how).unwrap();
    write!(zip, "<w:p><w:t>{text}</w:t></w:p>").unwrap();
    zip.finish().unwrap();
}

/// How many files have it, and how many could not be read.
fn find(dir: &Path, text: &str) -> (u64, u64) {
    let q = search::Query {
        text: text.into(),
        inside: true,
        ..Default::default()
    };
    let (go, seen) = (AtomicBool::new(false), AtomicU64::new(0));
    let r = search::find(dir, &q, &go, &seen, |_| true).unwrap();
    (r.hits as u64, r.skipped as u64)
}

#[test]
fn kept_until_changed_cleared_or_too_much() {
    let beside = worker::beside().unwrap();
    let with_worker = |yes: bool| {
        let _ = fs::remove_file(&beside);
        if yes {
            fs::hard_link(env!("CARGO_BIN_EXE_worker"), &beside).unwrap();
        }
    };
    let t = Tmp(std::env::temp_dir().join(format!("memory-{}", std::process::id())));
    let (docs, kept) = (t.0.join("docs"), t.0.join("cache/text"));
    fs::create_dir_all(&docs).unwrap();
    let count = || fs::read_dir(&kept).map_or(0, |d| d.count());
    search::keep_texts(kept.clone(), 200 << 20);
    docx(&docs.join("a.docx"), "a needle");
    docx(&docs.join("b.docx"), "nothing");

    // Just written: it could change again without a new time.
    with_worker(true);
    assert_eq!((find(&docs, "needle"), count()), ((1, 0), 0));
    sleep(Duration::from_millis(3200));
    assert_eq!((find(&docs, "needle"), count()), ((1, 0), 2));
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&kept), 0o700);
    for f in fs::read_dir(&kept).unwrap() {
        assert_eq!(mode(&f.unwrap().path()), 0o600);
    }

    // Without the worker only what is kept can be found, and any text in it.
    with_worker(false);
    assert_eq!(find(&docs, "needle"), (1, 0));
    assert_eq!(find(&docs, "NOTHING"), (1, 0));
    // The same size with the old time put back, and it is still noticed.
    let a = docs.join("a.docx");
    let (time, size) = (
        fs::metadata(&a).unwrap().modified().unwrap(),
        fs::metadata(&a).unwrap().len(),
    );
    docx(&a, "a noodle");
    File::open(&a).unwrap().set_modified(time).unwrap();
    assert_eq!(fs::metadata(&a).unwrap().len(), size);
    assert_eq!(find(&docs, "needle"), (0, 1));
    with_worker(true);
    assert_eq!(find(&docs, "noodle"), (1, 0));

    // Damaged copies are not believed.
    for f in fs::read_dir(&kept).unwrap() {
        let path = f.unwrap().path();
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&path, bytes).unwrap();
    }
    assert_eq!(find(&docs, "nothing"), (1, 0));
    with_worker(false);
    assert_eq!(
        find(&docs, "nothing"),
        (1, 1),
        "b was kept anew, a is too young"
    );

    search::clear_texts().unwrap();
    assert_eq!((count(), search::kept_texts().unwrap()), (0, 0));
    assert_eq!(find(&docs, "nothing"), (0, 2));

    // Room for ten small ones: never more, and the last ones used stay.
    for i in 0..25 {
        docx(&docs.join(format!("{i}.docx")), "many");
    }
    sleep(Duration::from_millis(3200));
    with_worker(true);
    search::keep_texts(kept.clone(), 40960);
    assert_eq!(find(&docs, "many"), (25, 0));
    let size = search::kept_texts().unwrap();
    assert!((4096..=40960).contains(&size), "{size}");
    search::keep_texts(kept.clone(), 0);
    search::tidy_texts().unwrap();
    assert_eq!((find(&docs, "many"), count()), ((25, 0), 0));
}
