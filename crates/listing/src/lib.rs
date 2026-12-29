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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    name_at: u32,
    name_len: u16,
    pub is_dir: bool,
    /// Not found by the search: a folder shown because it holds something that was.
    pub added: bool,
    pub size: u64,
    pub mtime: i64,
}

/// One folder entry that changed on disk, already looked up on the watcher thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delta {
    Upsert {
        name: Vec<u8>,
        is_dir: bool,
        size: u64,
        mtime: i64,
    },
    Remove(Vec<u8>),
    /// Too much changed at once (or events were lost): read the folder again.
    Reload,
}

/// What the display has to be told after `Listing::apply`; positions are display rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Inserted(usize),
    Removed(usize),
    Changed(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    #[default]
    Name,
    Size,
    Kind,
    Modified,
}

/// How the display is ordered. Folders come first in every order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Order {
    pub by: SortBy,
    pub descending: bool,
}

/// The names under which orders are saved.
const ORDERS: [(SortBy, bool, &str); 8] = [
    (SortBy::Name, false, "name"),
    (SortBy::Name, true, "name-desc"),
    (SortBy::Size, false, "size"),
    (SortBy::Size, true, "size-desc"),
    (SortBy::Kind, false, "type"),
    (SortBy::Kind, true, "type-desc"),
    (SortBy::Modified, false, "date"),
    (SortBy::Modified, true, "date-desc"),
];

impl Order {
    pub fn as_str(self) -> &'static str {
        ORDERS
            .iter()
            .find(|o| (o.0, o.1) == (self.by, self.descending))
            .map_or("name", |o| o.2)
    }
    pub fn parse(s: &str) -> Option<Order> {
        ORDERS.iter().find(|o| o.2 == s).map(|o| Order {
            by: o.0,
            descending: o.1,
        })
    }
}

mod jump;
mod kind;
mod natural;
mod seen;
mod tree;
mod watch;
pub use jump::Jump;
pub use kind::{kind, kinds};
pub use natural::cmp as natural_cmp;
pub use seen::{hides, plain, visible};
pub use tree::Branch;
pub use watch::{watch, Watch};

#[derive(Clone, Default, Debug)]
pub struct Listing {
    names: Vec<u8>,
    rows: Vec<Row>,
    /// Indexes into `rows` that pass the hidden/filter view, in display order.
    /// `None` means all, by name. `rows` itself always stays sorted by name:
    /// live changes and lookups rely on that.
    visible: Option<Vec<u32>>,
    order: Order,
    /// Folders are sorted among the files instead of before them.
    mixed: bool,
    show_hidden: bool,
    words: Vec<String>,
    /// Then `visible` follows the tree.
    tree: Option<tree::Tree>,
}

/// Lowercase and drop accents, so "Café" matches "cafe".
pub fn fold(name: &[u8]) -> String {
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
    /// Adds a row at the end; `sort_by_name` has to follow. False when there is no room.
    pub fn push(&mut self, name: &[u8], is_dir: bool, size: u64, mtime: i64) -> bool {
        let (Ok(name_at), Ok(name_len)) = (self.names.len().try_into(), name.len().try_into())
        else {
            return false;
        };
        self.names.extend_from_slice(name);
        self.names.push(0);
        self.rows.push(Row {
            name_at,
            name_len,
            is_dir,
            added: false,
            size,
            mtime,
        });
        true
    }
    /// All rows, also those hidden or filtered out.
    pub fn total(&self) -> usize {
        match self.tree {
            Some(_) => self.rows.iter().filter(|r| !r.added).count(),
            None => self.rows.len(),
        }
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

    /// `buf` is only there to be used again for the next name.
    fn passes(&self, name: &[u8], buf: &mut String) -> bool {
        if !self.show_hidden && name.first() == Some(&b'.') {
            return false;
        }
        if self.words.is_empty() {
            return true;
        }
        match std::str::from_utf8(name) {
            Ok(n) if n.is_ascii() => {
                buf.clear();
                buf.push_str(n);
                buf.make_ascii_lowercase();
            }
            _ => *buf = fold(name),
        }
        self.words.iter().all(|w| buf.contains(w.as_str()))
    }

    /// The rows that pass, by name. Many are divided among the processors, because this runs at
    /// each key that is typed and the window waits for it.
    fn passing(&self) -> Vec<u32> {
        const PART: usize = 25_000;
        let look = |rows: std::ops::Range<usize>| -> Vec<u32> {
            let mut buf = String::new();
            rows.filter(|&i| self.passes(name_of(&self.names, &self.rows[i]), &mut buf))
                .map(|i| i as u32)
                .collect()
        };
        let n = self.rows.len();
        let hands = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let hands = hands.min(n / PART);
        if hands < 2 || self.words.is_empty() {
            return look(0..n);
        }
        let part = |k: usize| k * n / hands..(k + 1) * n / hands;
        std::thread::scope(|s| {
            let look = &look;
            let others: Vec<_> = (1..hands)
                .map(|k| {
                    let one = std::thread::Builder::new().spawn_scoped(s, move || look(part(k)));
                    (k, one)
                })
                .collect();
            let mut all = look(part(0));
            for (k, one) in others {
                // Without a thread, or if it failed, it is done here.
                let some = one.ok().and_then(|t| t.join().ok());
                all.extend(some.unwrap_or_else(|| look(part(k))));
            }
            all
        })
    }

    /// Chooses which rows show: hidden files (leading dot) and a typed filter.
    /// Every word must appear in the name, in any order, ignoring case and accents.
    pub fn set_view(&mut self, show_hidden: bool, query: &str) {
        self.show_hidden = show_hidden;
        self.words = fold(query.as_bytes())
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        self.rebuild_view();
    }

    pub fn set_order(&mut self, order: Order) {
        self.order = order;
        self.rebuild_view();
    }

    /// Sort key of base row `i`: folders first, then the column, then the name
    /// (which is the base position). Unique, so it also serves to find a row.
    fn key(&self, i: u32) -> (bool, u64, u32) {
        let r = &self.rows[i as usize];
        let k = match self.order.by {
            SortBy::Name => u64::from(i),
            // A folder shows no size, so folders stay in name order.
            SortBy::Size if r.is_dir => 0,
            SortBy::Size => r.size,
            SortBy::Kind if r.is_dir => 0,
            SortBy::Kind => u64::from(kind::rank(name_of(&self.names, r))),
            // Flipping the sign bit makes dates before 1970 sort first.
            SortBy::Modified => (r.mtime as u64) ^ (1 << 63),
        };
        (
            !r.is_dir && !self.mixed,
            if self.order.descending { !k } else { k },
            i,
        )
    }

    fn rebuild_view(&mut self) {
        if let Some(t) = self.tree.take() {
            return self.rebuild_tree(t);
        }
        let by_name = self.order == Order::default();
        if self.show_hidden && self.words.is_empty() && by_name {
            self.visible = None;
            return;
        }
        let shown = self.passing();
        self.visible = Some(if by_name {
            shown
        } else {
            let mut keys: Vec<_> = shown.into_iter().map(|i| self.key(i)).collect();
            keys.sort_unstable();
            keys.into_iter().map(|k| k.2).collect()
        });
    }

    /// Display position of the row with this name, if it is shown.
    pub fn position_of(&self, name: &[u8]) -> Option<usize> {
        let i = self
            .find(true, name)
            .or_else(|_| self.find(false, name))
            .ok()?;
        self.vis_pos(i)
    }

    /// Position of a name among the sorted rows (folders first unless mixed, then natural order).
    fn find(&self, is_dir: bool, name: &[u8]) -> Result<usize, usize> {
        let i = self.rows.binary_search_by(|r| {
            let by_name = natural::cmp(name_of(&self.names, r), name);
            if self.mixed {
                by_name
            } else {
                is_dir.cmp(&r.is_dir).then(by_name)
            }
        })?;
        if self.rows[i].is_dir == is_dir {
            Ok(i)
        } else {
            Err(i)
        }
    }

    /// Applies one live change, keeping the order and the view. Returns what
    /// the display must be told, in order. Cost is one memmove, not a re-read.
    pub fn apply(&mut self, d: &Delta) -> Vec<Change> {
        let mut out = Vec::new();
        if self.tree.is_some() {
            return out; // results of a search, which are not followed
        }
        match d {
            Delta::Reload => {}
            Delta::Remove(name) => {
                for dir in [true, false] {
                    if let Ok(i) = self.find(dir, name) {
                        out.extend(self.remove_at(i));
                    }
                }
            }
            Delta::Upsert {
                name,
                is_dir,
                size,
                mtime,
            } => {
                // A name that changed between file and folder is a remove plus an insert.
                if let Ok(i) = self.find(!is_dir, name) {
                    out.extend(self.remove_at(i));
                }
                match self.find(*is_dir, name) {
                    Ok(i) => {
                        let old = self.vis_pos(i);
                        self.rows[i].size = *size;
                        self.rows[i].mtime = *mtime;
                        let Some(old) = old else { return out };
                        // A new size or date can move the row to another place.
                        let new = match self.visible.take() {
                            None => old,
                            Some(mut v) => {
                                v.remove(old);
                                let new = self.place_in(&v, i as u32);
                                v.insert(new, i as u32);
                                self.visible = Some(v);
                                new
                            }
                        };
                        if new == old {
                            out.push(Change::Changed(old));
                        } else {
                            out.extend([Change::Removed(old), Change::Inserted(new)]);
                        }
                    }
                    Err(i) => {
                        let Ok(at) = u32::try_from(self.names.len()) else {
                            return out;
                        };
                        self.names.extend_from_slice(name);
                        self.names.push(0);
                        self.rows.insert(
                            i,
                            Row {
                                name_at: at,
                                name_len: name.len() as u16,
                                is_dir: *is_dir,
                                added: false,
                                size: *size,
                                mtime: *mtime,
                            },
                        );
                        let shown = self.passes(name, &mut String::new());
                        if let Some(mut v) = self.visible.take() {
                            for x in v.iter_mut().filter(|x| **x as usize >= i) {
                                *x += 1;
                            }
                            if shown {
                                let p = self.place_in(&v, i as u32);
                                v.insert(p, i as u32);
                                out.push(Change::Inserted(p));
                            }
                            self.visible = Some(v);
                        } else {
                            out.push(Change::Inserted(i));
                        }
                    }
                }
            }
        }
        out
    }

    /// Where base row `i` belongs in the ordered index list `v`.
    fn place_in(&self, v: &[u32], i: u32) -> usize {
        let k = self.key(i);
        v.partition_point(|&x| self.key(x) < k)
    }

    /// Display position of base row `i`, if it is shown.
    fn vis_pos(&self, i: usize) -> Option<usize> {
        match &self.visible {
            None => Some(i),
            Some(v) if self.tree.is_some() => v.iter().position(|x| *x as usize == i),
            Some(v) => {
                let p = self.place_in(v, i as u32);
                (v.get(p) == Some(&(i as u32))).then_some(p)
            }
        }
    }

    fn remove_at(&mut self, i: usize) -> Option<Change> {
        let pos = self.vis_pos(i);
        self.rows.remove(i);
        if let Some(v) = &mut self.visible {
            if let Some(p) = pos {
                v.remove(p);
            }
            for x in v.iter_mut().filter(|x| **x as usize > i) {
                *x -= 1;
            }
        }
        pos.map(Change::Removed)
    }

    /// Sorts folders among the files from now on. Slow: call it where the folder is read.
    pub fn mix_folders(&mut self) {
        self.mixed = true;
        self.sort_by_name();
        self.rebuild_view();
    }

    /// Folders first unless mixed, then by name in natural order.
    pub fn sort_by_name(&mut self) {
        self.visible = None;
        let (names, mixed) = (&self.names, self.mixed);
        if names.is_ascii() {
            self.rows
                .sort_unstable_by(|a, b| row_cmp(names, mixed, a, b));
        } else {
            // Folding accents is slow, so do it once per name, not once per comparison.
            self.rows.sort_by_cached_key(|r| {
                let n = name_of(names, r);
                (!r.is_dir && !mixed, natural::key(n), n)
            });
        }
    }
}

fn row_cmp(names: &[u8], mixed: bool, a: &Row, b: &Row) -> std::cmp::Ordering {
    (b.is_dir && !mixed)
        .cmp(&(a.is_dir && !mixed))
        .then_with(|| natural::cmp(name_of(names, a), name_of(names, b)))
}

fn name_of<'a>(names: &'a [u8], r: &Row) -> &'a [u8] {
    &names[r.name_at as usize..r.name_at as usize + r.name_len as usize]
}

/// Enough rows to fill a screen.
pub const FIRST: usize = 100;

/// Hands over the first rows at once, then the whole folder, which replaces
/// them. There are `first` of them to be seen, with or without hidden ones: a home folder may begin
/// with a hundred of those. `between` runs in the middle; it is the place to start a watch.
///
/// Starting a watch before anything is shown would be simpler, but it makes the
/// kernel visit every cached name: 50 ms for half a million files. So the first
/// rows may be out of date by the time the watch runs, and are read once more.
/// If the second look is no different, `emit` is called only once.
///
/// `Ok(false)` means stopped (`emit` returned false) or cancelled.
pub fn read_streaming(
    path: &Path,
    cancel: &AtomicBool,
    first: usize,
    show_hidden: bool,
    between: impl FnOnce(),
    mut emit: impl FnMut(Listing) -> bool,
) -> io::Result<bool> {
    let Some(first) = read_up_to(path, cancel, first, show_hidden)? else {
        return Ok(false);
    };
    let (names, rows) = (first.names.clone(), first.rows.clone());
    if !emit(first) {
        return Ok(false);
    }
    between();
    let Some(all) = read_up_to(path, cancel, usize::MAX, true)? else {
        return Ok(false);
    };
    Ok((all.names == names && all.rows == rows) || emit(all))
}

/// Reads a folder in one go. Returns `Ok(None)` if `cancel` was set, e.g. the user moved on.
pub fn read(path: &Path, cancel: &AtomicBool) -> io::Result<Option<Listing>> {
    read_up_to(path, cancel, usize::MAX, true)
}

/// Stops after so many rows. Without `show_hidden`, hidden ones do not count.
fn read_up_to(
    path: &Path,
    cancel: &AtomicBool,
    limit: usize,
    show_hidden: bool,
) -> io::Result<Option<Listing>> {
    let dir = fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let mut l = Listing::default();
    let mut buf = vec![MaybeUninit::<u8>::uninit(); 256 * 1024];
    let mut it = RawDir::new(&dir, &mut buf);
    let mut count = 0;
    while count < limit {
        let Some(entry) = it.next() else { break };
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        count += usize::from(show_hidden || name[0] != b'.');
        let at = u32::try_from(l.names.len()).map_err(|_| io::Error::other("folder too large"))?;
        l.names.extend_from_slice(name);
        l.names.push(0);
        l.rows.push(Row {
            name_at: at,
            name_len: name.len() as u16,
            is_dir: entry.file_type() == FileType::Directory,
            added: false,
            size: 0,
            mtime: 0,
        });
    }
    stat_rows(&mut l, &dir, cancel);
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    l.sort_by_name();
    Ok(Some(l))
}

/// Fills in size, time and type with `statx`, on several threads for big batches.
fn stat_rows(l: &mut Listing, dir: &impl rustix::fd::AsFd, cancel: &AtomicBool) {
    let threads = if l.rows.len() < 2048 {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(2, |n| n.get())
            .min(8)
    };
    let chunk = l.rows.len().div_ceil(threads).max(1);
    let (names, dir) = (&l.names, dir.as_fd());
    std::thread::scope(|s| {
        for rows in l.rows.chunks_mut(chunk) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    /// A measurement, not a check:
    /// cargo test --release -p listing sort_speed -- --ignored --nocapture
    #[test]
    #[ignore]
    fn sort_speed() {
        let mut l = Listing::default();
        let mut x = 1u64;
        for i in 0..500_000 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let name = format!("file_{i:06}.txt\0");
            l.rows.push(Row {
                name_at: l.names.len() as u32,
                name_len: name.len() as u16 - 1,
                is_dir: false,
                added: false,
                size: x >> 34,
                mtime: (x >> 33) as i64,
            });
            l.names.extend_from_slice(name.as_bytes());
        }
        // Shuffled, as a folder read from disk is.
        l.rows.sort_unstable_by_key(|r| r.size);
        for accents in [false, true] {
            if accents {
                l.names.extend_from_slice("é\0".as_bytes());
            }
            let mut c = Listing {
                names: l.names.clone(),
                rows: l.rows.clone(),
                ..Listing::default()
            };
            let t = std::time::Instant::now();
            c.sort_by_name();
            eprintln!("full name sort, accents={accents}: {:?}", t.elapsed());
        }
        l.sort_by_name();
        for by in [SortBy::Name, SortBy::Size, SortBy::Kind, SortBy::Modified] {
            for descending in [false, true] {
                let t = std::time::Instant::now();
                l.set_order(Order { by, descending });
                eprintln!("{by:?} descending={descending}: {:?}", t.elapsed());
            }
        }
    }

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
    fn mixed_folders_sort_among_files_and_follow_changes() {
        let mut l = Listing {
            mixed: true,
            ..Listing::default()
        };
        l.set_view(true, "");
        let put = |name: &str, is_dir| Delta::Upsert {
            name: name.into(),
            is_dir,
            size: 1,
            mtime: 0,
        };
        for (n, d) in [("b", true), ("c", false), ("a", false), ("c", true)] {
            l.apply(&put(n, d));
        }
        let all: Vec<_> = (0..l.len()).map(|i| (l.name(i), l.row(i).is_dir)).collect();
        assert_eq!(all, [(&b"a"[..], false), (b"b", true), (b"c", true)]);
        assert_eq!(l.position_of(b"b"), Some(1));
        l.apply(&Delta::Remove(b"b".to_vec()));
        assert_eq!((l.len(), l.position_of(b"c")), (2, Some(1)));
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

    /// Many rows are divided among threads. The answer has to be that of looking at one by one.
    #[test]
    fn many_names_are_filtered_as_few_are() {
        let mut l = Listing::default();
        for i in 0..130_007u32 {
            let name = match i % 5 {
                0 => format!("Caf\u{e9} {i}").into_bytes(),
                1 => format!(".hidden {i}").into_bytes(),
                2 => [&b"caf\xff"[..], i.to_string().as_bytes()].concat(),
                _ => format!("CAFE {i}.TXT").into_bytes(),
            };
            l.push(&name, i % 7 == 0, 0, 0);
        }
        l.sort_by_name();
        for (hidden, query) in [
            (false, "cafe 12"),
            (true, "12"),
            (false, "txt"),
            (true, "nothing"),
        ] {
            l.set_view(true, "");
            let folded = query.split(' ').collect::<Vec<_>>();
            let want: Vec<Vec<u8>> = (0..l.len())
                .map(|i| l.name(i).to_vec())
                .filter(|n| hidden || n[0] != b'.')
                .filter(|n| folded.iter().all(|w| fold(n).contains(w)))
                .collect();
            l.set_view(hidden, query);
            let got: Vec<Vec<u8>> = (0..l.len()).map(|i| l.name(i).to_vec()).collect();
            assert!(got == want, "{query}: {} not {}", got.len(), want.len());
        }
    }
}
