//! What kind of file a name suggests. Only the extension is used, so a listing never opens files.
use std::{collections::HashMap, sync::OnceLock};

/// Sorted by label, so the position is also the order when sorting by type.
/// Label, icon name from the freedesktop icon set, extensions.
#[rustfmt::skip]
const KINDS: &[(&str, &str, &str)] = &[
    ("Archive", "package-x-generic", "zip tar gz tgz bz2 xz zst 7z rar deb rpm jar"),
    ("Audio", "audio-x-generic", "mp3 flac ogg oga opus wav m4a aac wma mid"),
    ("Code", "text-x-script", "rs c h cc cpp hpp py js mjs ts tsx jsx go java kt rb php sh bash zsh pl lua swift cs sql css scss vue zig hs ex dart r"),
    ("Data", "text-x-generic", "json yaml yml toml xml csv tsv ini conf cfg env lock db sqlite sqlite3 parquet"),
    ("Disk image", "media-optical", "iso img qcow2 vdi vmdk"),
    ("Document", "x-office-document", "doc docx odt rtf epub pages tex"),
    ("File", "text-x-generic", ""),
    ("Font", "font-x-generic", "ttf otf woff woff2"),
    ("Image", "image-x-generic", "jpg jpeg png gif webp svg bmp tif tiff heic heif avif ico raw cr2 nef arw dng psd xcf"),
    ("PDF", "x-office-document", "pdf"),
    ("Presentation", "x-office-presentation", "ppt pptx odp key"),
    ("Program", "application-x-executable", "exe msi appimage bin so dll"),
    ("Spreadsheet", "x-office-spreadsheet", "xls xlsx ods numbers"),
    ("Text", "text-x-generic", "txt md markdown rst log diff patch"),
    ("Video", "video-x-generic", "mp4 mkv webm avi mov m4v mpg mpeg wmv flv"),
    ("Web page", "text-html", "html htm xhtml mhtml"),
];
const FILE: u8 = 6;

/// Position in `KINDS`.
pub(crate) fn rank(name: &[u8]) -> u8 {
    static BY_EXTENSION: OnceLock<HashMap<&[u8], u8>> = OnceLock::new();
    let Some(dot) = name.iter().rposition(|&b| b == b'.').filter(|&d| d > 0) else {
        return FILE;
    };
    let ext = &name[dot + 1..];
    let mut low = [0u8; 8];
    let Some(low) = low.get_mut(..ext.len()) else {
        return FILE;
    };
    low.copy_from_slice(ext);
    low.make_ascii_lowercase();
    let map = BY_EXTENSION.get_or_init(|| {
        let all = KINDS.iter().enumerate();
        all.flat_map(|(i, k)| k.2.split(' ').map(move |e| (e.as_bytes(), i as u8)))
            .collect()
    });
    map.get(&*low).copied().unwrap_or(FILE)
}

/// The words and the icon name for a row.
pub fn kind(name: &[u8], is_dir: bool) -> (&'static str, &'static str) {
    if is_dir {
        return ("Folder", "folder");
    }
    let k = KINDS[usize::from(rank(name))];
    (k.0, k.1)
}

#[test]
fn kinds_by_extension() {
    assert!(KINDS.windows(2).all(|w| w[0].0 < w[1].0));
    assert_eq!(KINDS[usize::from(FILE)].0, "File");
    for (name, want) in [
        ("a.JPG", "Image"),
        ("x.tar.gz", "Archive"),
        ("main.rs", "Code"),
        (".zip", "File"),
        ("zip", "File"),
        ("a.", "File"),
        ("a.superlongextension", "File"),
    ] {
        assert_eq!(kind(name.as_bytes(), false).0, want, "{name}");
    }
    assert_eq!(kind(b"a.zip", true).0, "Folder");
}
