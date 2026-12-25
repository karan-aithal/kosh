//! What is in an archive, and getting it out. The worker unpacks, piece by piece, and never
//! writes a file: whoever asked does that, and trusts neither the names nor the sizes.
use crate::{ask, Talk, Trouble, MOST_TIME};
use std::{collections::HashSet, fmt::Write, fs::File, path::Path};

/// Of computing. What takes longer is given up.
#[doc(hidden)]
pub const MOST_SECONDS: u64 = 3600;
/// Bytes of a list.
const MOST_LIST: u32 = 24 << 20;
/// Bytes of a file in one piece, and of a name with all that belongs to it.
#[doc(hidden)]
pub const MOST_PIECE: usize = 64 << 10;
/// Longer names no system here can store.
#[doc(hidden)]
pub const MOST_NAME: usize = 4096;
/// Bytes of names given to the worker. With more it sends everything.
const MOST_WANTED: usize = 60_000;

/// Archives are known by how their names end.
const ENDINGS: [&str; 13] = [
    ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tgz", ".txz", ".tbz2", ".tbz", ".tzst", ".tar",
    ".zip", ".7z", ".jar",
];

/// The name without its ending, if it is the name of an archive that can be read here.
pub fn stem(name: &[u8]) -> Option<&[u8]> {
    ENDINGS.iter().find_map(|end| {
        let (stem, last) = name.split_at_checked(name.len().checked_sub(end.len())?)?;
        (!stem.is_empty() && last.eq_ignore_ascii_case(end.as_bytes())).then_some(stem)
    })
}

/// Why something in an archive is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Out {
    Link,
    Special,
    Locked,
    Damaged,
    Method,
    LongName,
}
const OUT: [Out; 6] = [
    Out::Link,
    Out::Special,
    Out::Locked,
    Out::Damaged,
    Out::Method,
    Out::LongName,
];

impl Out {
    /// To be read after its name.
    pub fn text(self) -> &'static str {
        match self {
            Out::Link => "is a link",
            Out::Special => "is not a file or a folder",
            Out::Locked => "is protected with a password",
            Out::Damaged => "is damaged",
            Out::Method => "is packed in a way that is not known here",
            Out::LongName => "has a name that is too long",
        }
    }
    #[doc(hidden)]
    pub fn code(self) -> u8 {
        self as u8
    }
}

/// One line of the list. All of it was written by strangers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// With the folders it is in, as it is in the archive.
    pub name: Vec<u8>,
    pub is_dir: bool,
    pub size: u64,
}

/// What is in the archive, and whether there is more. Gives up looking for more after so many
/// seconds, as packed TAR files have to be unpacked for it. Blocks.
pub fn list(
    worker: &Path,
    file: File,
    seconds: u32,
    cancel: &dyn Fn() -> bool,
) -> Result<(Vec<Entry>, bool), Trouble> {
    let job = ["list".into(), MOST_LIST.to_string(), seconds.to_string()];
    let (answer, more) = ask(worker, &[], &job, file, MOST_LIST, MOST_TIME, cancel)?;
    let (mut rest, mut all) = (answer.as_slice(), vec![]);
    while !rest.is_empty() {
        let (head, after) = rest.split_at_checked(11).ok_or(Trouble::Nonsense)?;
        let number = |r: std::ops::Range<usize>| {
            let low = head[r].iter().rev();
            low.fold(0, |n, b| n << 8 | u64::from(*b))
        };
        let len = number(9..11) as usize;
        let (name, after) = after.split_at_checked(len).ok_or(Trouble::Nonsense)?;
        all.push(Entry {
            name: name.into(),
            is_dir: head[0] == 1,
            size: number(1..9),
        });
        rest = after;
    }
    Ok((all, more))
}

/// When something was changed. ZIP files keep the time that the clock on the wall showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Time {
    Unknown,
    Unix(i64),
    /// Seconds, as if the clock had shown the time of UTC.
    Wall(i64),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Folder {
        name: &'a [u8],
        mode: Option<u32>,
    },
    File {
        name: &'a [u8],
        mode: Option<u32>,
        time: Time,
    },
    /// Of the file that came last.
    Bytes(&'a [u8]),
    /// The file is whole, and its checksum was right if it has one.
    Whole,
    /// It is not there, or what came of it is worth nothing.
    Left {
        name: &'a [u8],
        why: Out,
    },
    /// So many bytes of the archive are done with.
    At(u64),
    /// The archive is damaged here. Nothing follows.
    Broken(&'a str),
}

/// Unpacks what is wanted, or all if that is nothing. `each` gets one piece after the other and
/// says whether to go on. More than what is wanted can come. Blocks.
pub fn unpack(
    worker: &Path,
    file: File,
    wanted: &Wanted,
    cancel: &dyn Fn() -> bool,
    each: &mut dyn FnMut(Piece) -> bool,
) -> Result<(), Trouble> {
    let job = ["unpack".to_owned(), wanted.write()];
    let mut talk = Talk::start(worker, &[], &job, file, None, cancel)?;
    let mut open = false;
    loop {
        let (kind, all) = talk.next(MOST_PIECE as u32)?;
        let head = |len: usize| all.split_at_checked(len).ok_or(Trouble::Nonsense);
        let mode = |h: &[u8]| {
            let mode = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
            Some(mode).filter(|m| *m != u32::MAX)
        };
        let piece = match (kind, open) {
            (b'D', false) => {
                let (h, name) = head(4)?;
                let mode = mode(h);
                Piece::Folder { name, mode }
            }
            (b'F', false) => {
                let (h, name) = head(13)?;
                let mut at = [0; 8];
                at.copy_from_slice(&h[5..]);
                let at = i64::from_le_bytes(at);
                let time = match h[4] {
                    0 => Time::Unknown,
                    1 => Time::Unix(at),
                    2 => Time::Wall(at),
                    _ => return Err(Trouble::Nonsense),
                };
                let mode = mode(h);
                Piece::File { name, mode, time }
            }
            (b'B', true) => Piece::Bytes(&all),
            (b'E', true) => Piece::Whole,
            (b'S', _) => {
                let (h, name) = head(1)?;
                let why = *OUT.get(usize::from(h[0])).ok_or(Trouble::Nonsense)?;
                Piece::Left { name, why }
            }
            (b'P', _) => {
                let mut at = [0; 8];
                at.copy_from_slice(all.get(..8).ok_or(Trouble::Nonsense)?);
                Piece::At(u64::from_le_bytes(at))
            }
            (0, false) => return Ok(()),
            (2, false) => {
                let why = str::from_utf8(&all).map_err(|_| Trouble::Nonsense)?;
                each(Piece::Broken(why));
                return Ok(());
            }
            _ => return Err(Trouble::Nonsense),
        };
        open = match kind {
            b'F' => true,
            b'E' | b'S' => false,
            _ => open,
        };
        if !each(piece) {
            return Err(Trouble::Stopped);
        }
    }
}

/// The name without "./" and the like. What leads elsewhere stays in it.
pub fn plain(name: &[u8]) -> Vec<u8> {
    let parts = name.split(|b| *b == b'/');
    let parts: Vec<_> = parts.filter(|p| !matches!(*p, b"" | b".")).collect();
    parts.join(&b'/')
}

/// The chosen names, as `plain` gives them. A folder brings all that is in it.
#[derive(Clone, Debug, Default)]
pub struct Wanted(HashSet<Vec<u8>>);

impl Wanted {
    pub fn new(names: impl IntoIterator<Item = Vec<u8>>) -> Wanted {
        Wanted(names.into_iter().collect())
    }

    pub fn is_all(&self) -> bool {
        self.0.is_empty()
    }

    pub fn has(&self, name: &[u8]) -> bool {
        if self.is_all() {
            return true;
        }
        let name = plain(name);
        let ends = (0..name.len()).filter(|i| name[*i] == b'/');
        let mut ends = ends.chain([name.len()]);
        ends.any(|end| self.0.contains(&name[..end]))
    }

    /// Two digits for each byte: an argument has to be text.
    fn write(&self) -> String {
        let mut text = String::new();
        if self.0.iter().map(|n| n.len() + 1).sum::<usize>() > MOST_WANTED {
            return text; // the other side leaves out the rest
        }
        for b in self.0.iter().flat_map(|n| n.iter().chain(&[0])) {
            let _ = write!(text, "{b:02x}");
        }
        text
    }

    #[doc(hidden)]
    pub fn read(text: &str) -> Option<Wanted> {
        let bytes = text.as_bytes().chunks(2).map(|two| {
            let two = str::from_utf8(two).ok()?;
            u8::from_str_radix(two, 16).ok()
        });
        let bytes = bytes.collect::<Option<Vec<u8>>>()?;
        let names = bytes.split(|b| *b == 0).filter(|n| !n.is_empty());
        Some(Wanted::new(names.map(Vec::from)))
    }
}

#[test]
fn names() {
    assert_eq!(stem(b"a.b.TAR.gz"), Some(&b"a.b"[..]));
    assert_eq!((stem(b".zip"), stem(b"a.gz")), (None, None));
    let w = Wanted::new([b"a/b".to_vec(), b"c".to_vec()]);
    let w = Wanted::read(&w.write()).unwrap();
    for (name, is) in [
        ("a/b", true),
        ("./a//b/c", true),
        ("a/bc", false),
        ("a", false),
    ] {
        assert_eq!(w.has(name.as_bytes()), is, "{name}");
    }
    assert!(Wanted::read("").unwrap().has(b"x"));
}
