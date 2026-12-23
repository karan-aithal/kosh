//! Folder listing with compact storage. No GTK here, so it can be tested alone.
//! Names live in one shared buffer: half a million `String`s would cost several
//! times more memory and be slower to sort.
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags, RawDir, StatxFlags};
use std::{
    io,
    mem::MaybeUninit,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug)]
pub struct Row {
    name_at: u32,
    name_len: u16,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Default, Debug)]
pub struct Listing {
    names: Vec<u8>,
    rows: Vec<Row>,
    /// Indexes into `rows` that pass the hidden/filter view. `None` means all.
    /// The base listing is never touched, so clearing a filter is free.
    visible: Option<Vec<u32>>,
}

/// Lowercase and drop accents, so "Café" matches "cafe".
fn fold(name: &[u8]) -> String {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    String::from_utf8_lossy(name)
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

impl Listing {
    fn at(&self, i: usize) -> usize {
        self.visible.as_ref().map_or(i, |v| v[i] as usize)
    }
    pub fn len(&self) -> usize {
        self.visible.as_ref().map_or(self.rows.len(), Vec::len)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn row(&self, i: usize) -> &Row {
        &self.rows[self.at(i)]
    }
    /// Raw bytes: Linux names need not be UTF-8. Convert lossily for display only.
    pub fn name(&self, i: usize) -> &[u8] {
        name_of(&self.names, &self.rows[self.at(i)])
    }

    /// Chooses which rows show: hidden files (leading dot) and a typed filter.
    /// Every word must appear in the name, in any order, ignoring case and accents.
    pub fn set_view(&mut self, show_hidden: bool, query: &str) {
        let words: Vec<String> = fold(query.as_bytes())
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        if show_hidden && words.is_empty() {
            self.visible = None;
            return;
        }
        let names = &self.names;
        let v = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                let n = name_of(names, r);
                if !show_hidden && n.first() == Some(&b'.') {
                    return false;
                }
                if words.is_empty() {
                    return true;
                }
                let f = if n.is_ascii() {
                    String::from_utf8_lossy(n).to_ascii_lowercase()
                } else {
                    fold(n)
                };
                words.iter().all(|w| f.contains(w.as_str()))
            })
            .map(|(i, _)| i as u32)
            .collect();
        self.visible = Some(v);
    }

    /// Folders first, then by name bytes. Swap in precomputed locale keys later.
    pub fn sort_by_name(&mut self) {
        self.visible = None;
        let names = &self.names;
        self.rows.sort_unstable_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| name_of(names, a).cmp(name_of(names, b)))
        });
    }
}

fn name_of<'a>(names: &'a [u8], r: &Row) -> &'a [u8] {
    &names[r.name_at as usize..r.name_at as usize + r.name_len as usize]
}

/// Reads a folder. Returns `Ok(None)` if `cancel` was set, e.g. the user moved on.
pub fn read(path: &Path, cancel: &AtomicBool) -> io::Result<Option<Listing>> {
    let dir = fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let mut out = Listing::default();
    let mut buf = vec![MaybeUninit::<u8>::uninit(); 256 * 1024];
    let mut it = RawDir::new(&dir, &mut buf);
    while let Some(entry) = it.next() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        let at =
            u32::try_from(out.names.len()).map_err(|_| io::Error::other("folder too large"))?;
        out.names.extend_from_slice(name);
        out.names.push(0);
        out.rows.push(Row {
            name_at: at,
            name_len: name.len() as u16,
            is_dir: entry.file_type() == FileType::Directory,
            size: 0,
            mtime: 0,
        });
    }
    let threads = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .min(8);
    let chunk = out.rows.len().div_ceil(threads).max(1);
    let (names, dir) = (&out.names, &dir);
    std::thread::scope(|s| {
        for rows in out.rows.chunks_mut(chunk) {
            s.spawn(move || {
                for r in rows {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let end = r.name_at as usize + r.name_len as usize + 1;
                    let Ok(name) =
                        std::ffi::CStr::from_bytes_with_nul(&names[r.name_at as usize..end])
                    else {
                        continue;
                    };
                    // A file deleted meanwhile just keeps empty details.
                    if let Ok(st) = fs::statx(
                        dir,
                        name,
                        AtFlags::SYMLINK_NOFOLLOW,
                        StatxFlags::SIZE | StatxFlags::MTIME | StatxFlags::TYPE,
                    ) {
                        r.size = st.stx_size;
                        r.mtime = st.stx_mtime.tv_sec;
                        r.is_dir =
                            FileType::from_raw_mode(st.stx_mode.into()) == FileType::Directory;
                    }
                }
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn lists_sorts_and_keeps_non_utf8_names() {
        let d = std::env::temp_dir().join(format!("listing-{}", std::process::id()));
        std::fs::create_dir_all(d.join("zdir")).unwrap();
        std::fs::write(d.join("b"), "123").unwrap();
        std::fs::write(d.join(std::ffi::OsStr::from_bytes(b"a\xff")), "").unwrap();
        let mut l = read(&d, &AtomicBool::new(false)).unwrap().unwrap();
        l.sort_by_name();
        assert_eq!(
            (l.name(0), l.name(1), l.name(2)),
            (&b"zdir"[..], &b"a\xff"[..], &b"b"[..])
        );
        assert_eq!(l.row(2).size, 3);
        assert!(read(&d, &AtomicBool::new(true)).unwrap().is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn view_hides_dotfiles_and_filters_words_ignoring_case_and_accents() {
        let d = std::env::temp_dir().join(format!("listing-view-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in [".hidden", "Café Menu.txt", "menu-notes.md", "photo.jpg"] {
            std::fs::write(d.join(n), "").unwrap();
        }
        let mut l = read(&d, &AtomicBool::new(false)).unwrap().unwrap();
        l.sort_by_name();
        l.set_view(false, "");
        assert_eq!(l.len(), 3);
        l.set_view(true, "");
        assert_eq!(l.len(), 4);
        l.set_view(false, "MENU cafe");
        assert_eq!((l.len(), l.name(0)), (1, "Café Menu.txt".as_bytes()));
        l.set_view(false, "txt menu");
        assert_eq!(l.len(), 1);
        l.set_view(true, "zzz");
        assert!(l.is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }
}
