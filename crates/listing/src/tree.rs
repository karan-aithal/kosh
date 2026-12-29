//! What a search found, whose names are paths, as a tree: folders are added as rows that hold
//! the others.
use crate::{name_of, Listing, Row};
use std::collections::{HashMap, HashSet};

const NONE: u32 = u32::MAX;

#[derive(Clone, Default, Debug)]
pub(crate) struct Tree {
    /// For each row, the row of its folder.
    parent: Vec<u32>,
    /// For each row, how many shown finds are anywhere below it.
    below: Vec<u32>,
    /// For each display row.
    places: Vec<(u16, u16)>,
    closed: HashSet<Vec<u8>>,
    finds: usize,
}

/// How a row stands in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Branch {
    pub depth: usize,
    /// Where in its name begins what the rows above do not say already.
    pub from: usize,
    /// Finds anywhere below it.
    pub below: usize,
    pub open: bool,
}

fn folder_of(path: &[u8]) -> Option<&[u8]> {
    let cut = path.iter().rposition(|b| *b == b'/')?;
    Some(&path[..cut])
}

impl Listing {
    /// Adds the folders, or takes them out again. Slow: not for the UI thread. Sorting anew,
    /// and live changes, are not possible afterwards; order and view are.
    pub fn set_tree(&mut self, on: bool) {
        if self.tree.is_some() == on {
            return;
        }
        if !on {
            self.tree = None;
            self.rows.retain(|r| !r.added);
            return self.rebuild_view();
        }
        let mut known: HashSet<Vec<u8>> = HashSet::new();
        for r in self.rows.iter().filter(|r| r.is_dir) {
            known.insert(name_of(&self.names, r).to_vec());
        }
        let mut new = vec![];
        for r in &self.rows {
            let mut at = name_of(&self.names, r);
            while let Some(dir) = folder_of(at).filter(|d| !known.contains(*d)) {
                known.insert(dir.to_vec());
                new.push(dir.to_vec());
                at = dir;
            }
        }
        for dir in new {
            if self.push(&dir, true, 0, i64::MIN) {
                self.rows.last_mut().expect("just added").added = true;
            }
        }
        self.sort_by_name();
        let dirs: HashMap<&[u8], u32> = (0..)
            .zip(&self.rows)
            .filter(|(_, r)| r.is_dir)
            .map(|(i, r)| (name_of(&self.names, r), i))
            .collect();
        let parent = |r: &Row| {
            let dir = folder_of(name_of(&self.names, r));
            dir.and_then(|d| dirs.get(d).copied()).unwrap_or(NONE)
        };
        let parent: Vec<u32> = self.rows.iter().map(parent).collect();
        // Sorted by date, a folder counts as new as the newest find in it.
        for i in 0..self.rows.len() {
            let (time, mut p) = (self.rows[i].mtime, parent[i]);
            while p != NONE {
                let up = &mut self.rows[p as usize];
                if up.added {
                    up.mtime = up.mtime.max(time);
                }
                p = parent[p as usize];
            }
        }
        self.tree = Some(Tree {
            parent,
            ..Tree::default()
        });
        self.rebuild_view();
    }

    pub fn is_tree(&self) -> bool {
        self.tree.is_some()
    }

    /// Closes the folders that are closed in the other one.
    pub fn close_as(&mut self, other: &Listing) {
        if let (Some(t), Some(o)) = (&mut self.tree, &other.tree) {
            t.closed.clone_from(&o.closed);
            self.rebuild_view();
        }
    }

    /// Where display row `i` stands, in a tree.
    pub fn branch(&self, i: usize) -> Option<Branch> {
        let (t, at) = (self.tree.as_ref()?, self.at(i));
        let (depth, from) = t.places[i];
        Some(Branch {
            depth: depth.into(),
            from: from.into(),
            below: t.below[at] as usize,
            open: t.below[at] > 0 && !t.closed.contains(self.name(i)),
        })
    }

    /// The display row that holds this one.
    pub fn holder(&self, i: usize) -> Option<usize> {
        let places = &self.tree.as_ref()?.places;
        (0..i).rfind(|k| places[*k].0 < places[i].0)
    }

    /// Opens or closes a folder of the tree. False if there is nothing in it.
    pub fn toggle(&mut self, i: usize) -> bool {
        let name = self.name(i).to_vec();
        let Some(open) = self.branch(i).filter(|b| b.below > 0).map(|b| b.open) else {
            return false;
        };
        if let Some(t) = &mut self.tree {
            match open {
                true => t.closed.insert(name),
                false => t.closed.remove(&name),
            };
        }
        self.rebuild_view();
        true
    }

    /// The rows that pass the filter, without folders that only hold them.
    pub fn finds(&self) -> usize {
        self.tree.as_ref().map_or(self.len(), |t| t.finds)
    }

    pub(crate) fn rebuild_tree(&mut self, mut t: Tree) {
        let n = self.rows.len();
        t.below = vec![0; n];
        t.finds = 0;
        let (mut shown, mut buf) = (vec![false; n], String::new());
        for (i, r) in self.rows.iter().enumerate() {
            if r.added || !self.passes(name_of(&self.names, r), &mut buf) {
                continue;
            }
            t.finds += 1;
            shown[i] = true;
            let mut p = t.parent[i];
            while p != NONE {
                t.below[p as usize] += 1;
                shown[p as usize] = true;
                p = t.parent[p as usize];
            }
        }
        let mut keys: Vec<_> = (0..n as u32)
            .filter(|i| shown[*i as usize])
            .map(|i| self.key(i))
            .collect();
        // Backwards, because what is put on the stack last comes first.
        keys.sort_unstable_by(|a, b| b.cmp(a));
        let mut top = vec![];
        let mut inside: Vec<Vec<u32>> = vec![vec![]; n];
        for (_, _, i) in keys {
            match t.parent[i as usize] {
                NONE => top.push((i, 0, 0)),
                p => inside[p as usize].push(i),
            }
        }
        let mut visible = vec![];
        t.places.clear();
        while let Some((i, depth, from)) = top.pop() {
            let row = &self.rows[i as usize];
            let kids = &inside[i as usize];
            // Folders with nothing but one folder in them share its row: "web/src/parts".
            if let (true, [one]) = (row.added, kids.as_slice()) {
                if self.rows[*one as usize].added {
                    top.push((*one, depth, from));
                    continue;
                }
            }
            visible.push(i);
            t.places.push((depth, from));
            if !t.closed.contains(name_of(&self.names, row)) {
                let from = row.name_len.saturating_add(1);
                top.extend(kids.iter().map(|k| (*k, depth + 1, from)));
            }
        }
        self.visible = Some(visible);
        self.tree = Some(t);
    }
}

#[test]
fn folders_hold_what_was_found() {
    use crate::{Order, SortBy};
    let mut l = Listing::default();
    for (name, is_dir, size, time) in [
        ("web/src/parts/a1.txt", false, 5, 50),
        ("web/src/parts/a10.txt", false, 9, 20),
        ("web/src/parts/a2.txt", false, 1, 30),
        ("src/a.rs", false, 3, 10),
        ("src/api", true, 0, 5),
        ("src/api/a.rs", false, 4, 11),
        ("a.txt", false, 2, 40),
    ] {
        assert!(l.push(name.as_bytes(), is_dir, size, time));
    }
    l.sort_by_name();
    let flat = l.clone();
    let look = |l: &Listing| -> Vec<String> {
        let row = |i| {
            let b = l.branch(i).unwrap();
            assert_eq!(l.position_of(l.name(i)), Some(i));
            let name = std::str::from_utf8(&l.name(i)[b.from..]).unwrap();
            let sign = match (b.below, b.open) {
                (0, _) => String::new(),
                (n, true) => format!(" {n}"),
                (n, false) => format!(" {n} closed"),
            };
            let added = if l.row(i).added { "+" } else { "" };
            format!("{}{added}{name}{sign}", ".".repeat(b.depth))
        };
        (0..l.len()).map(row).collect()
    };
    l.set_tree(true);
    let web = ["+web/src/parts 3", ".a1.txt", ".a2.txt", ".a10.txt"];
    let src = ["+src 3", ".api 1", "..a.rs", ".a.rs"];
    assert_eq!(look(&l), [&src[..], &web, &["a.txt"]].concat());
    assert_eq!((l.finds(), l.total()), (7, 7));
    assert_eq!([2, 3, 0].map(|i| l.holder(i)), [Some(1), Some(0), None]);

    // Closed, also in the next listing and with another order.
    assert!(l.toggle(0) && !l.toggle(2));
    assert_eq!(look(&l)[..2], ["+src 3 closed", web[0]]);
    assert_eq!((l.finds(), l.position_of(b"src/a.rs")), (7, None));
    let mut next = flat.clone();
    next.set_tree(true);
    next.close_as(&l);
    assert_eq!(look(&next), look(&l));
    assert!(l.toggle(0));
    let by = |by, descending| Order { by, descending };
    l.set_order(by(SortBy::Size, true));
    assert_eq!(look(&l)[5..], [".a10.txt", ".a1.txt", ".a2.txt", "a.txt"]);
    l.set_order(by(SortBy::Modified, false));
    assert_eq!(look(&l)[..2], ["+src 3", ".api 1"]);

    // Filtered, and back to a plain list.
    l.set_order(Order::default());
    l.set_view(true, "a10");
    assert_eq!(look(&l), ["+web/src/parts 1", ".a10.txt"]);
    l.set_view(true, "");
    l.set_tree(false);
    let names = |l: &Listing| (0..l.len()).map(|i| l.name(i).to_vec()).collect::<Vec<_>>();
    assert_eq!(names(&l), names(&flat));
}
