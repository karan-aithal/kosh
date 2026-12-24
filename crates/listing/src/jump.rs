//! Folder history for Ctrl+K: ranked by frequency and recency, tolerant of typos.
//! Stored as NUL-separated records `path 0 count 0 last-seconds 0`, so any file name is safe.
use std::{
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

const KEEP: usize = 2000;
/// The same folder seen again inside this many seconds (reload, live refresh) is not a new visit.
const SAME_VISIT: u64 = 30;

/// (path bytes, visits, last visit in unix seconds)
type Row = (Vec<u8>, u32, u64);

#[derive(Default)]
pub struct Jump {
    rows: Vec<Row>,
}

impl Jump {
    pub fn load(file: &Path) -> Jump {
        let data = std::fs::read(file).unwrap_or_default();
        let mut f = data.split(|&b| b == 0);
        let mut rows = Vec::new();
        while let (Some(p), Some(c), Some(t)) = (f.next(), f.next(), f.next()) {
            let text = |b: &[u8]| std::str::from_utf8(b).ok().map(str::to_owned);
            let c = text(c).and_then(|c| c.parse::<u32>().ok());
            let t = text(t).and_then(|t| t.parse::<u64>().ok());
            if let (false, Some(c), Some(t)) = (p.is_empty(), c, t) {
                rows.push((p.to_vec(), c, t));
            }
        }
        Jump { rows }
    }

    pub fn save(&self, file: &Path) {
        let mut out = Vec::new();
        for (p, c, t) in &self.rows {
            out.extend_from_slice(p);
            out.extend_from_slice(format!("\0{c}\0{t}\0").as_bytes());
        }
        // Write then rename, so a crash never leaves half a history.
        let tmp = file.with_extension("tmp");
        if std::fs::write(&tmp, out).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }

    /// Returns false when the visit was too soon after the last one to count.
    pub fn visit(&mut self, dir: &Path, now: u64) -> bool {
        let key = dir.as_os_str().as_bytes();
        match self.rows.iter_mut().find(|r| r.0 == key) {
            Some(r) if now.saturating_sub(r.2) < SAME_VISIT => return false,
            Some(r) => (r.1, r.2) = (r.1 + 1, now),
            None => self.rows.push((key.to_vec(), 1, now)),
        }
        if self.rows.len() > KEEP {
            self.rows
                .sort_by(|a, b| weight(b, now).total_cmp(&weight(a, now)));
            self.rows.truncate(KEEP);
        }
        true
    }

    pub fn forget(&mut self, dir: &Path) {
        self.rows.retain(|r| r.0 != dir.as_os_str().as_bytes());
    }

    /// Best matches first. An empty query lists the most used folders.
    pub fn find(&self, query: &str, now: u64, max: usize) -> Vec<PathBuf> {
        let q = crate::fold(query.as_bytes());
        let mut hits: Vec<(f64, &Vec<u8>)> = self
            .rows
            .iter()
            .filter_map(|r| Some((weight(r, now) * quality(&q, &crate::fold(&r.0))?, &r.0)))
            .collect();
        hits.sort_by(|a, b| b.0.total_cmp(&a.0));
        hits.into_iter()
            .take(max)
            .map(|(_, p)| PathBuf::from(OsString::from_vec(p.clone())))
            .collect()
    }
}

/// Visits, weighted down as they get old (the "frecency" idea).
fn weight(r: &Row, now: u64) -> f64 {
    let k = match now.saturating_sub(r.2) {
        0..=3_599 => 4.0,
        3_600..=86_399 => 2.0,
        86_400..=604_799 => 0.5,
        _ => 0.25,
    };
    f64::from(r.1) * k
}

/// How well `q` fits `path`: None = no match. A hit in the last folder name
/// counts more than one elsewhere; a typo costs a bit, not the whole match.
fn quality(q: &str, path: &str) -> Option<f64> {
    if q.is_empty() {
        return Some(1.0);
    }
    let base = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    if base.contains(q) {
        return Some(if base.starts_with(q) { 4.0 } else { 3.0 });
    }
    if path.contains(q) {
        return Some(2.0);
    }
    if is_subsequence(q, base) {
        return Some(1.5);
    }
    // Typos: compare with the folder name, or with its first letters (half-typed).
    let n = q.chars().count();
    let allowed = if n < 4 { 0 } else { 1 + n / 6 };
    let head: String = base.chars().take(n).collect();
    let d = distance(q, base).min(distance(q, &head));
    (d <= allowed).then_some(1.0 / (1.0 + d as f64))
}

fn is_subsequence(q: &str, s: &str) -> bool {
    let mut it = s.chars();
    q.chars().all(|c| it.any(|x| x == c))
}

/// Edit distance where swapping two neighbours counts as one edit.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let sub = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + sub);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_by_use_and_age_and_forgives_typos() {
        let now = 10_000_000;
        let mut j = Jump::default();
        for i in 0..5 {
            j.visit(Path::new("/home/me/Documents"), now - 100_000 + i * 100);
        }
        j.visit(Path::new("/home/me/Downloads"), now - 10);
        j.visit(Path::new("/home/me/Downloads"), now - 5); // inside 30 s: not counted
        j.visit(Path::new("/srv/Photos 2024"), now - 3_000_000);
        let top = |q: &str| j.find(q, now, 5).first().cloned();
        assert_eq!(top("doc"), Some("/home/me/Documents".into()));
        assert_eq!(top("do"), Some("/home/me/Downloads".into())); // recent beats old
        assert_eq!(top("docuemnts"), Some("/home/me/Documents".into())); // swapped letters
        assert_eq!(top("phtos"), Some("/srv/Photos 2024".into())); // missing letter
        assert_eq!(top("zzzz"), None);
        // Round trip, including a name with a newline.
        let weird = Path::new("/tmp/a\nb");
        j.visit(weird, now);
        let f = std::env::temp_dir().join(format!("jump-test-{}", std::process::id()));
        j.save(&f);
        let mut back = Jump::load(&f);
        std::fs::remove_file(&f).unwrap();
        assert!(back.find("a", now, 9).contains(&weird.to_path_buf()));
        back.forget(weird);
        assert!(!back.find("", now, 99).contains(&weird.to_path_buf()));
    }
}
