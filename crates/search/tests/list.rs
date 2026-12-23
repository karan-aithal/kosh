//! The list of names on a drive. Alone in its program, because where lists are kept holds for all
//! of it.
use search::{everything, find, Drive, End, Progress, Query, Report, State, TEST_DRIVE};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
type Names = BTreeSet<Vec<u8>>;

/// What was shown from the list, if anything was; what was shown in the end; and the report.
/// `stop`: as soon as something from the list was shown.
fn run(root: &Path, q: &Query, stop: bool) -> (Option<Names>, Names, Report) {
    let (cancel, progress) = (AtomicBool::new(false), Progress::default());
    let (mut early, mut last) = (None, Names::new());
    let r = find(root, q, &cancel, &progress, |mut l| {
        l.set_view(true, "");
        last = (0..l.len()).map(|i| l.name(i).to_vec()).collect();
        if progress.list_made.load(Relaxed) != 0 {
            early = Some(last.clone());
            cancel.store(stop, Relaxed);
        }
        true
    });
    (early, last, r.unwrap())
}

fn names(all: &[&[u8]]) -> Names {
    all.iter().map(|n| n.to_vec()).collect()
}

#[test]
fn shown_at_once_but_never_the_last_word() {
    let t = Tmp(std::env::temp_dir().join(format!("list-{}", std::process::id())));
    let t = Tmp(fs::create_dir_all(&t.0)
        .and_then(|()| fs::canonicalize(&t.0))
        .unwrap());
    let (root, lists) = (t.0.join("drive"), t.0.join("lists"));
    for i in 0..3000 {
        fs::create_dir_all(root.join(format!("many/{i}/deep"))).unwrap();
    }
    let odd: &[u8] = b"a/b\xff\n/needle 1";
    for f in [
        odd,
        b"a/needle.old",
        b"ab/needle",
        b".hid/needle",
        b"a/.git/needle",
        b"needle.txt",
    ] {
        let f = root.join(OsStr::from_bytes(f));
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, "x").unwrap();
    }
    fs::create_dir(root.join("a/needles")).unwrap();
    TEST_DRIVE.set(root.clone()).unwrap();
    let q = Query {
        text: "needle".into(),
        ..Query::default()
    };
    let all = names(&[
        odd,
        b"a/needle.old",
        b"a/needles",
        b"ab/needle",
        b"needle.txt",
    ]);

    // Off unless asked for.
    let drive = Drive::of(&root.join("a")).unwrap();
    assert_eq!(drive.root, root);
    assert!(drive.make_list().is_err());
    let (early, last, r) = run(&root, &q, false);
    assert_eq!((early, &last, r.made), (None, &all, None));

    search::keep_lists(lists.clone());
    assert_eq!(drive.state(), State::default());
    drive.make_list().unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&lists), mode(&lists.join("test"))), (0o700, 0o600));
    let (made, bytes) = drive.state().made.unwrap();
    assert!(made > 1_700_000_000 && bytes > 3000);

    // The list is behind now.
    fs::remove_file(root.join("a/needle.old")).unwrap();
    fs::write(root.join("a/needle.new"), "x").unwrap();
    let was = names(&[odd, b"a/needles", b"ab/needle", b"needle.txt"]);
    let is = names(&[
        odd,
        b"a/needle.new",
        b"a/needles",
        b"ab/needle",
        b"needle.txt",
    ]);
    // Whichever is read first; the drive may win now and then.
    let mut seen = [0, 0];
    for i in 0..60 {
        let stop = i % 2 == 1;
        let (early, last, r) = run(&root, &q, stop);
        assert_eq!(r.made, Some(made));
        if let Some(e) = &early {
            assert!(e.is_subset(&was), "{e:?}");
            seen[i % 2] += 1;
        }
        if r.end == End::Complete {
            assert_eq!((&last, r.from_list, r.hits), (&is, false, 5));
        } else {
            assert_eq!((r.end, r.hits), (End::Stopped, last.len()));
            assert!(!r.from_list || Some(last) == early);
        }
    }
    assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");

    // One folder, with what the list knows of others left out; and what is not searched.
    let (early, last, _) = run(&root.join("a"), &q, false);
    let here = names(&[b"b\xff\n/needle 1", b"needle.new", b"needles"]);
    assert_eq!(last, here);
    assert!(early.is_none_or(|e| e.is_subset(&here)));
    let every = Query {
        hidden: true,
        excluded: vec![],
        ..q.clone()
    };
    assert_eq!(run(&root, &every, false).1.len(), 7);
    let go = AtomicBool::new(false);
    let mut n = 0;
    let r = everything(100_000, &root, false, &go, &Progress::default(), |l| {
        n = l.total();
        true
    });
    assert_eq!((n, r.unwrap().from_list), (6009, false));

    // Damaged, it is of less use and does no harm.
    let file = lists.join("test");
    let bytes = fs::read(&file).unwrap();
    for cut in (0..200).chain([bytes.len() / 2, bytes.len() - 1]) {
        fs::write(&file, &bytes[..cut]).unwrap();
        assert_eq!(run(&root, &q, false).1, is);
    }
    drive.remove_list().unwrap();
    drive.remove_list().unwrap();
    assert_eq!(fs::read_dir(&lists).unwrap().count(), 0);
    assert_eq!(run(&root, &q, false).2.made, None);
}
