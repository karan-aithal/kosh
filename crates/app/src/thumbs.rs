//! Small pictures of files, only from the desktop's own cache (`~/.cache/thumbnails`).
//! The files themselves are never opened here: strangers' pictures are for the sandboxed worker, as
//! in the preview. A file no other program made a picture of has none.
use futures_util::StreamExt;
use gtk::{gdk, gdk_pixbuf::prelude::*, gdk_pixbuf::PixbufLoader, gio, glib};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, atomic::Ordering, Arc},
};

/// The largest size of the cache. A picture that claims more is not one of its own.
const MOST_PIXELS: u32 = 1024;
const MOST_BYTES: u64 = 8 << 20;

/// Looks for a picture of each file and hands over those found, with the position in `files`.
/// Each file comes with its time of change: an outdated picture does not count.
pub async fn load(
    files: Vec<(PathBuf, i64)>,
    px: i32,
    cancel: Arc<AtomicBool>,
    got: impl Fn(usize, gdk::Texture),
) {
    let (tx, mut rx) = futures_channel::mpsc::unbounded();
    let root = glib::user_cache_dir().join("thumbnails");
    let work = gio::spawn_blocking(move || {
        for (i, (path, mtime)) in files.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            if let Some(t) = find(&root, path, *mtime, px) {
                let _ = tx.unbounded_send((i, t));
            }
        }
    });
    while let Some((i, t)) = rx.next().await {
        got(i, t);
    }
    let _ = work.await;
}

/// The one of a single file. Blocks.
pub fn one(path: &Path, mtime: i64) -> Option<gdk::Texture> {
    let root = glib::user_cache_dir().join("thumbnails");
    find(&root, path, mtime, MOST_PIXELS as i32)
}

fn find(root: &Path, path: &Path, mtime: i64, px: i32) -> Option<gdk::Texture> {
    let uri = gio::File::for_path(path).uri();
    let sum = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &uri)?;
    let sizes = if px <= 128 {
        ["normal", "large", "x-large", "xx-large"]
    } else {
        ["large", "x-large", "xx-large", "normal"]
    };
    sizes
        .iter()
        .find_map(|s| read(&root.join(s).join(format!("{sum}.png")), &uri, mtime, px))
}

fn read(png: &Path, uri: &str, mtime: i64, px: i32) -> Option<gdk::Texture> {
    let m = png.metadata().ok()?;
    if !m.is_file() || m.len() > MOST_BYTES {
        return None;
    }
    let bytes = std::fs::read(png).ok()?;
    if !plausible(&bytes) {
        return None;
    }
    let loader = PixbufLoader::with_type("png").ok()?;
    let written = loader.write(&bytes);
    let closed = loader.close(); // needed after an error too
    written.and(closed).ok()?;
    let pic = loader.pixbuf()?;
    // The name of a cache file is only a checksum; the picture itself says what it shows.
    if pic.option("tEXt::Thumb::URI")? != uri
        || pic.option("tEXt::Thumb::MTime")?.parse() != Ok(mtime)
    {
        return None;
    }
    let (w, h) = (pic.width(), pic.height());
    let most = w.max(h);
    let pic = if most > px {
        let to = |v: i32| (v * px / most).max(1);
        pic.scale_simple(to(w), to(h), gtk::gdk_pixbuf::InterpType::Bilinear)?
    } else {
        pic
    };
    Some(gdk::Texture::for_pixbuf(&pic))
}

/// A PNG of a sensible size, going by its header, before any of it is unpacked.
fn plausible(b: &[u8]) -> bool {
    let side = |at: usize| {
        b.get(at..at + 4)
            .and_then(|s| Some(u32::from_be_bytes(s.try_into().ok()?)))
            .is_some_and(|n| (1..=MOST_PIXELS).contains(&n))
    };
    b.starts_with(b"\x89PNG\r\n\x1a\n") && side(16) && side(20)
}

#[test]
fn only_a_fresh_picture_of_the_same_file_counts() {
    let d = std::env::temp_dir().join(format!("fm-thumbs-{}", std::process::id()));
    std::fs::create_dir_all(d.join("normal")).unwrap();
    let file = Path::new("/x/a b é.png");
    let uri = gio::File::for_path(file).uri();
    let sum = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &uri).unwrap();
    let at = d.join("normal").join(format!("{sum}.png"));
    let space = gtk::gdk_pixbuf::Colorspace::Rgb;
    let write = |uri: &str, w: i32| {
        let p = gtk::gdk_pixbuf::Pixbuf::new(space, false, 8, w, 64).unwrap();
        p.fill(0);
        let meta = [("tEXt::Thumb::URI", uri), ("tEXt::Thumb::MTime", "77")];
        p.savev(&at, "png", &meta).unwrap();
    };
    let look = |mtime| find(&d, file, mtime, 96);
    assert!(look(77).is_none(), "no picture");
    write(&uri, 128);
    let t = look(77).unwrap();
    assert_eq!(
        (gdk::prelude::TextureExt::width(&t), look(78).is_none()),
        (96, true)
    );
    write("file:///x/other.png", 128);
    assert!(look(77).is_none(), "of another file");
    write(&uri, 1025);
    assert!(look(77).is_none(), "too large");
    std::fs::write(&at, b"\x89PNG\r\n\x1a\nxxxxxxxx\0\0\0\x10\0\0\0\x10").unwrap();
    assert!(look(77).is_none(), "broken");
    std::fs::remove_dir_all(d).unwrap();
}
