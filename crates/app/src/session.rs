//! What was open when the program was last used: tabs, panes, and the place in each list.
use crate::pane::Place;
use std::{
    ffi::OsString,
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

#[derive(Default, Debug, PartialEq)]
pub struct Session {
    /// The right pane was used last.
    pub right: bool,
    pub tabs: Vec<Tab>,
}

#[derive(Debug, PartialEq)]
pub struct Tab {
    /// 0 left, 1 right.
    pub half: usize,
    /// The one in front in its pane.
    pub front: bool,
    pub place: Place,
}

/// Fields end with a zero byte, because paths can hold anything else. After the version and the
/// pane used last come three fields for each tab: numbers, path, name of the row.
pub fn encode(s: &Session) -> Vec<u8> {
    let mut out = format!("2\0{}\0", u8::from(s.right)).into_bytes();
    for t in &s.tabs {
        let p = &t.place;
        let (front, select) = (u8::from(t.front), u8::from(p.select));
        let y = p.scroll.unwrap_or(0.0);
        out.extend(format!("{} {front} {select} {y}\0", t.half).bytes());
        out.extend(p.dir.as_os_str().as_bytes());
        out.push(0);
        out.extend(p.item.iter().flatten());
        out.push(0);
    }
    out
}

/// Leaves out what makes no sense: the file may be damaged.
pub fn decode(all: &[u8]) -> Session {
    let mut fields = all.split(|b| *b == 0);
    if fields.next() != Some(b"2") {
        return decode_first(all);
    }
    let mut s = Session {
        right: fields.next() == Some(b"1"),
        tabs: vec![],
    };
    while let (Some(numbers), Some(dir), Some(item)) = (fields.next(), fields.next(), fields.next())
    {
        let numbers = String::from_utf8_lossy(numbers);
        let n: Vec<&str> = numbers.split(' ').collect();
        let [half, front, select, y] = n[..] else {
            continue;
        };
        if !dir.starts_with(b"/") {
            continue;
        }
        s.tabs.push(Tab {
            half: usize::from(half == "1"),
            front: front == "1",
            place: Place {
                dir: OsString::from_vec(dir.to_vec()).into(),
                item: Some(item.to_vec()).filter(|i| !i.is_empty()),
                select: select == "1",
                scroll: y.parse().ok().filter(|y: &f64| y.is_finite() && *y > 0.0),
                search: None,
            },
        });
    }
    s
}

/// Version 1: only paths; an empty one starts the right pane.
fn decode_first(all: &[u8]) -> Session {
    let mut s = Session::default();
    let mut half = 0;
    for dir in all.split(|b| *b == 0) {
        if dir.is_empty() {
            half = 1;
        } else if dir.starts_with(b"/") {
            s.tabs.push(Tab {
                half,
                front: false,
                place: Place {
                    dir: OsString::from_vec(dir.to_vec()).into(),
                    ..Place::default()
                },
            });
        }
    }
    s
}

/// Never leaves half a file.
pub fn write(file: &Path, all: &[u8]) -> io::Result<()> {
    let tmp = file.with_extension(std::process::id().to_string());
    std::fs::write(&tmp, all)?;
    std::fs::rename(&tmp, file)
}

#[test]
fn a_session_survives_a_round_trip_and_damage() {
    let tab = |half, front, dir: &[u8], item: Option<&[u8]>, scroll| Tab {
        half,
        front,
        place: Place {
            dir: OsString::from_vec(dir.to_vec()).into(),
            item: item.map(<[u8]>::to_vec),
            select: item.is_some(),
            scroll,
            search: None,
        },
    };
    let s = Session {
        right: true,
        tabs: vec![
            tab(0, false, b"/", None, None),
            tab(0, true, b"/a b/\xff\nx", Some(b"n\xfe 1"), Some(1234.5)),
            tab(1, true, b"/c", None, Some(3.0)),
        ],
    };
    let all = encode(&s);
    assert_eq!(decode(&all), s);
    for cut in 0..all.len() {
        assert!(decode(&all[..cut]).tabs.len() <= 3);
    }
    let old = decode(b"/a\0/b\0\0/c\0");
    let halves: Vec<_> = old
        .tabs
        .iter()
        .map(|t| (t.half, t.place.dir.as_path()))
        .collect();
    assert_eq!(
        halves,
        [
            (0, Path::new("/a")),
            (0, Path::new("/b")),
            (1, Path::new("/c"))
        ]
    );
    assert_eq!(decode(b"").tabs.len(), 0);
}
