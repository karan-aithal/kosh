//! The user's own rules: what a file has to be like, and the folder for it. They are in an order,
//! and the first one that fits decides.
use crate::{plain, Category, Item};
use search::{Filter, Query};
use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Names of files given with a count.
const EXAMPLES: usize = 10;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    /// The category, by its folder.
    pub folder: PathBuf,
    /// Only files in this folder of the drive or below it. Empty for all.
    pub from: PathBuf,
    /// Name, kind, endings, sizes and dates count.
    pub query: Query,
}

impl Rule {
    /// In a few words, for the list of suggestions.
    pub fn text(&self) -> String {
        let q = &self.query;
        let mut all = vec![];
        let mut add = |before: &str, what: &str| {
            if !what.trim().is_empty() {
                all.push(format!("{before}{}", what.trim()));
            }
        };
        add("", &q.text);
        add("", &q.endings);
        add("", &q.kind);
        add("from ", &q.least);
        add("up to ", &q.most);
        add("since ", &q.since);
        add("until ", &q.until);
        let from = self.from.file_name().unwrap_or_default();
        add("in ", &from.to_string_lossy());
        all.join(", ")
    }

    fn ready(&self, cats: &[Category]) -> Result<Ready, String> {
        let bare = Query {
            text: self.query.text.trim().into(),
            ..self.query.clone()
        };
        if self.from.as_os_str().is_empty() && !bare.asks() {
            return Err("Say what the files are like, such as a part of their name".into());
        }
        if !self.from.as_os_str().is_empty() && plain(&self.from).is_err() {
            return Err("The folder the files come from has to be on this drive".into());
        }
        let filter = Filter::new(&self.query)?;
        let category = cats.iter().position(|c| c.folder == self.folder);
        Ok(Ready {
            category: category.ok_or("Choose a folder for these files")?,
            from: low(&self.from),
            filter,
            text: self.text(),
        })
    }
}

/// Windows does not tell capital letters in the names of folders apart, nor do people.
fn low(p: &Path) -> PathBuf {
    match p.to_str() {
        Some(t) => t.to_lowercase().into(),
        None => p.into(),
    }
}

struct Ready {
    category: usize,
    from: PathBuf,
    filter: Filter,
    text: String,
}

impl Ready {
    /// Files that belong together go together, so one that fits is enough.
    fn fits(&self, group: &[Item]) -> bool {
        group.iter().any(|i| {
            let name = i.path.file_name().unwrap_or_default().as_bytes();
            let dir = i.path.parent().unwrap_or(Path::new(""));
            let here = self.from.as_os_str().is_empty() || low(dir).starts_with(&self.from);
            here && self.filter.fits(name, i.size, i.mtime)
        })
    }
}

/// All rules of a drive, understood once. Dates such as "7 days" count from then.
#[derive(Default)]
pub struct Own(Vec<Result<Ready, String>>);

/// What one rule does to a list of files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Count {
    /// Files it decides about.
    pub files: usize,
    /// Files that fit too, but a rule before it takes them.
    pub before: usize,
    /// Names of some of its files.
    pub examples: Vec<String>,
}

impl Own {
    pub fn new(rules: &[Rule], cats: &[Category]) -> Own {
        Own(rules.iter().map(|r| r.ready(cats)).collect())
    }

    /// Rules that can't be used, by their number from 0, and why.
    pub fn problems(&self) -> impl Iterator<Item = (usize, &str)> {
        let all = self.0.iter().enumerate();
        all.filter_map(|(i, r)| Some((i, &r.as_ref().err()?[..])))
    }

    fn fitting<'a>(&'a self, group: &'a [Item]) -> impl Iterator<Item = (usize, &'a Ready)> {
        let all = self.0.iter().enumerate();
        let good = all.filter_map(|(i, r)| Some((i, r.as_ref().ok()?)));
        good.filter(|(_, r)| r.fits(group))
    }

    /// The category for these files, and the rule in words.
    pub(crate) fn first(&self, group: &[Item]) -> Option<(usize, String)> {
        let (_, r) = self.fitting(group).next()?;
        Some((r.category, r.text.clone()))
    }

    /// One for each rule. Asks no drive, so it is quick.
    pub fn count(&self, groups: &[Vec<Item>]) -> Vec<Count> {
        let mut all = vec![Count::default(); self.0.len()];
        for group in groups {
            for (n, (i, _)) in self.fitting(group).enumerate() {
                let c = &mut all[i];
                if n > 0 {
                    c.before += group.len();
                    continue;
                }
                c.files += group.len();
                let names = group.iter().filter_map(|i| i.path.file_name());
                let room = EXAMPLES - c.examples.len();
                let names = names.map(|n| n.to_string_lossy().into_owned());
                c.examples.extend(names.take(room));
            }
        }
        all
    }
}

#[test]
fn the_first_that_fits_decides() {
    let cats = ["Bills", "Work", "Old"].map(Category::new);
    let q = Query::default;
    let rule = |folder: &str, from: &str, query| Rule {
        folder: folder.into(),
        from: from.into(),
        query,
    };
    let text = |t: &str| Query {
        text: t.into(),
        ..q()
    };
    let endings = |e: &str| Query {
        endings: e.into(),
        ..q()
    };
    let item = |path: &str, size, mtime| Item {
        path: path.into(),
        size,
        mtime,
    };
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() as i64;
    let groups = [
        vec![item("Downloads/Invoice acme.pdf", 10, now)],
        vec![item("Downloads/sub/acme.txt", 10, now)],
        vec![item("downloads2/plan.txt", 5_000_000, now - 90 * 86400)],
        // Together, because one of them fits.
        vec![item("film.mkv", 10, now), item("film.srt", 10, now)],
        vec![item("rest", 10, now)],
    ];
    let mut rules = vec![
        rule("Bills", "", text("invoice")),
        rule("Work", "", text("acme")),
        rule("Work", "DOWNLOADS", q()),
        rule("Old", "", endings("srt")),
        rule(
            "Old",
            "",
            Query {
                least: "1 MB".into(),
                until: "30 days".into(),
                kind: "Plain text".into(),
                ..q()
            },
        ),
    ];
    let own = Own::new(&rules, &cats);
    assert_eq!(own.problems().count(), 0);
    let first =
        |own: &Own| -> Vec<_> { groups.iter().map(|g| own.first(g).map(|f| f.0)).collect() };
    assert_eq!(first(&own), [Some(0), Some(1), Some(2), Some(2), None]);
    let counts = own.count(&groups);
    let short: Vec<_> = counts.iter().map(|c| (c.files, c.before)).collect();
    assert_eq!(short, [(1, 0), (1, 1), (0, 2), (2, 0), (1, 0)]);
    assert_eq!(counts[3].examples, ["film.mkv", "film.srt"]);
    // Another order, another result.
    rules.swap(0, 1);
    let own = Own::new(&rules, &cats);
    assert_eq!(first(&own)[0], Some(1));
    assert_eq!(own.count(&groups)[1].before, 1);
    assert_eq!(rules[4].text(), "Plain text, from 1 MB, until 30 days");
    assert_eq!(rules[2].text(), "in DOWNLOADS");

    let size = Query {
        least: "ten".into(),
        ..q()
    };
    let regex = Query {
        regex: true,
        ..text("(")
    };
    for (bad, why) in [
        (rule("Bills", "", q()), "Say what"),
        (rule("Bills", "", text("  ")), "Say what"),
        (rule("Bills", "../x", q()), "on this drive"),
        (rule("Bills", "/etc", q()), "on this drive"),
        (rule("Gone", "", text("a")), "Choose a folder"),
        (rule("Bills", "", size), "not a size"),
        (rule("Bills", "", regex), "not valid"),
    ] {
        // It takes nothing, and the one after it still counts.
        let own = Own::new(&[bad.clone(), rule("Work", "", text("acme"))], &cats);
        let (i, said) = own.problems().next().unwrap();
        assert!(i == 0 && said.contains(why), "{bad:?}: {said}");
        assert_eq!(own.count(&groups)[1].files, 2);
    }
}
