//! What kind of file a name suggests. Only the extension is used, so a listing never opens files.
use std::{collections::HashMap, sync::OnceLock};

/// Sorted by label, so the position is also the order when sorting by type.
/// Label, icon name in `crates/app/icons`, extensions.
#[rustfmt::skip]
const KINDS: &[(&str, &str, &str)] = &[
    ("Archive", "fm-archive-symbolic", "zip tar gz tgz bz2 xz zst 7z rar deb rpm jar"),
    ("Audio", "fm-music-symbolic", "mp3 flac ogg oga opus wav m4a aac wma mid aiff aif ape wv mka"),
    ("Data", "fm-database-symbolic", "json yaml yml toml xml csv tsv ini conf cfg env lock db sqlite sqlite3 parquet"),
    ("Disk image", "fm-disc-symbolic", "iso img qcow2 vdi vmdk"),
    ("Document", "fm-file-text-symbolic", "doc docx odt rtf epub pages tex"),
    ("File", "fm-file-symbolic", ""),
    ("Font", "fm-type-symbolic", "ttf otf woff woff2"),
    ("Image", "fm-image-symbolic", "jpg jpeg png gif webp svg svgz ppm pgm pbm bmp tif tiff heic heif avif ico raw cr2 nef arw dng psd xcf"),
    ("PDF", "fm-file-text-symbolic", "pdf"),
    ("Plain text", "fm-file-text-symbolic", "txt md markdown rst log diff patch"),
    ("Presentation", "fm-presentation-symbolic", "ppt pptx odp key"),
    ("Program", "fm-app-window-symbolic", "exe msi appimage bin so dll"),
    ("Source code", "fm-file-code-symbolic", "rs c h cc cpp hpp py js mjs ts tsx jsx go java kt rb php sh bash zsh pl lua swift cs sql css scss vue zig hs ex dart r"),
    ("Spreadsheet", "fm-sheet-symbolic", "xls xlsx ods numbers"),
    ("Video", "fm-film-symbolic", "mp4 mkv webm avi mov m4v mpg mpeg wmv flv ogv 3gp mts m2ts vob"),
    ("Web page", "fm-globe-symbolic", "html htm xhtml mhtml"),
];
const FILE: u8 = 5;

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

/// Every word `kind` can answer.
pub fn kinds() -> impl Iterator<Item = &'static str> {
    std::iter::once("Folder").chain(KINDS.iter().map(|k| k.0))
}

/// The words and the icon name for a row.
pub fn kind(name: &[u8], is_dir: bool) -> (&'static str, &'static str) {
    if is_dir {
        return ("Folder", "fm-folder-full-symbolic");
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
        ("main.rs", "Source code"),
        (".zip", "File"),
        ("zip", "File"),
        ("a.", "File"),
        ("a.superlongextension", "File"),
    ] {
        assert_eq!(kind(name.as_bytes(), false).0, want, "{name}");
    }
    assert_eq!(kind(b"a.zip", true).0, "Folder");
}
