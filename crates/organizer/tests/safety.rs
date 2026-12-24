use organizer::{Category, Drive, Outcome, Place};
use std::{
    fs::{self, File},
    os::unix::{ffi::OsStrExt, fs::symlink},
    path::{Path, PathBuf},
};

struct Tmp(PathBuf);
impl Tmp {
    fn new(n: &str) -> Self {
        let p = std::env::temp_dir().join(format!("org-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cats(f: &str) -> Vec<Category> {
    vec![Category::new(f)]
}
fn pick(f: impl AsRef<Path>) -> Vec<(PathBuf, Option<Place>)> {
    vec![(f.as_ref().into(), Some(0.into()))]
}

#[test]
fn moves_and_undoes_even_odd_names() {
    let (t, j) = (Tmp::new("ok"), Tmp::new("okj"));
    let mut odd = Path::new(std::ffi::OsStr::from_bytes(b"in\nv\xff.pdf"));
    // NTFS cannot store invalid UTF-8.
    if fs::write(t.0.join(odd), "x").is_err() {
        odd = Path::new("in v.pdf");
        fs::write(t.0.join(odd), "x").unwrap();
    }
    let d = Drive::open(&t.0).unwrap();
    let m = d.plan(&pick(odd), &cats("Documents/Invoices")).unwrap();
    assert!(t.0.join(odd).exists(), "planning must not touch files");
    let jp = j.0.join("j");
    assert!(matches!(
        d.apply(&m, &mut File::create(&jp).unwrap()).unwrap()[0],
        Outcome::Moved
    ));
    assert!(t.0.join("Documents/Invoices").join(odd).exists());
    assert!(matches!(d.undo(&jp).unwrap()[0], Outcome::Moved));
    assert!(t.0.join(odd).exists());
}

#[test]
fn never_overwrites() {
    let (t, j) = (Tmp::new("clash"), Tmp::new("clashj"));
    fs::create_dir(t.0.join("D")).unwrap();
    fs::write(t.0.join("a"), "new").unwrap();
    fs::write(t.0.join("D/a"), "old").unwrap();
    let d = Drive::open(&t.0).unwrap();
    let m = d.plan(&pick("a"), &cats("D")).unwrap();
    assert!(matches!(
        d.apply(&m, &mut File::create(j.0.join("j")).unwrap())
            .unwrap()[0],
        Outcome::Skipped(_)
    ));
    assert_eq!(fs::read_to_string(t.0.join("D/a")).unwrap(), "old");
    assert!(t.0.join("a").exists());
}

#[test]
fn refuses_escape_symlink_and_bad_category() {
    let (t, out, j) = (Tmp::new("esc"), Tmp::new("out"), Tmp::new("escj"));
    fs::write(t.0.join("a"), "x").unwrap();
    let d = Drive::open(&t.0).unwrap();
    assert!(d.plan(&pick("a"), &cats("../x")).is_err());
    assert!(d.plan(&pick("a"), &cats("/etc")).is_err());
    assert!(d.plan(&pick("../a"), &cats("D")).is_err());
    assert!(
        d.plan(&[("a".into(), Some(9.into()))], &cats("D"))
            .unwrap()
            .is_empty(),
        "unknown category is ignored"
    );
    symlink(&out.0, t.0.join("Link")).unwrap();
    let m = d.plan(&pick("a"), &cats("Link")).unwrap();
    assert!(matches!(
        d.apply(&m, &mut File::create(j.0.join("j")).unwrap())
            .unwrap()[0],
        Outcome::Skipped(_)
    ));
    assert!(fs::read_dir(&out.0).unwrap().next().is_none());
}

#[test]
fn refuses_file_changed_after_review() {
    let (t, j) = (Tmp::new("chg"), Tmp::new("chgj"));
    fs::write(t.0.join("a"), "x").unwrap();
    let d = Drive::open(&t.0).unwrap();
    let m = d.plan(&pick("a"), &cats("D")).unwrap();
    fs::write(t.0.join("a"), "longer").unwrap();
    assert!(matches!(
        d.apply(&m, &mut File::create(j.0.join("j")).unwrap())
            .unwrap()[0],
        Outcome::Skipped(_)
    ));
    assert!(t.0.join("a").exists());
}

#[test]
fn undo_leaves_edited_files_and_repairs_half_done_moves() {
    let (t, j) = (Tmp::new("half"), Tmp::new("halfj"));
    fs::write(t.0.join("a"), "x").unwrap();
    let d = Drive::open(&t.0).unwrap();
    let m = d.plan(&pick("a"), &cats("D")).unwrap();
    let jp = j.0.join("j");
    d.apply(&m, &mut File::create(&jp).unwrap()).unwrap();
    fs::write(t.0.join("D/a"), "edited").unwrap();
    assert!(matches!(d.undo(&jp).unwrap()[0], Outcome::Skipped(_)));
    assert_eq!(fs::read_to_string(t.0.join("D/a")).unwrap(), "edited");

    // As if the link fallback was killed before it removed the old name.
    fs::write(t.0.join("b"), "keep").unwrap();
    let m = d.plan(&pick("b"), &cats("D")).unwrap();
    d.apply(&m, &mut File::create(&jp).unwrap()).unwrap();
    fs::hard_link(t.0.join("D/b"), t.0.join("b")).unwrap();
    d.undo(&jp).unwrap();
    assert_eq!(fs::read_to_string(t.0.join("b")).unwrap(), "keep");
}

/// Needs a second filesystem mounted at $CROSS_MOUNT/other; see testing.md.
#[test]
#[ignore]
fn refuses_other_drive() {
    let base = PathBuf::from(std::env::var("CROSS_MOUNT").unwrap());
    let j = Tmp::new("xj");
    fs::write(base.join("a"), "x").unwrap();
    let d = Drive::open(&base).unwrap();
    let m = d.plan(&pick("a"), &cats("other/D")).unwrap();
    assert!(matches!(
        d.apply(&m, &mut File::create(j.0.join("j")).unwrap())
            .unwrap()[0],
        Outcome::Skipped(_)
    ));
    assert!(base.join("a").exists() && !base.join("other/D").exists());
}
