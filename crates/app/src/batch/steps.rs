//! What renaming many items at once would do: the names go through the steps in order. Only looks
//! at names, never at the drive.
use gtk::glib;
use regex::{escape, NoExpand, Regex, RegexBuilder};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
};

/// What of a name a step works on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    Name,
    Ending,
    Both,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    Start,
    End,
    /// After so many letters.
    After(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Case {
    Lower,
    Upper,
    Title,
    Sentence,
}

#[derive(Clone, PartialEq, Debug)]
pub enum How {
    Set(String),
    /// After the one that is there.
    Add(String),
    Remove,
    Lower,
    Upper,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Step {
    Replace {
        find: String,
        with: String,
        pattern: bool,
        case: bool,
        first: bool,
        part: Part,
    },
    Insert {
        text: String,
        place: Place,
    },
    /// Without a place it replaces the name. 0 digits: as many as the largest needs, at least 2.
    Number {
        place: Option<Place>,
        start: i64,
        step: i64,
        digits: usize,
        between: String,
    },
    /// The day the item was changed.
    Date {
        format: String,
        place: Place,
        between: String,
    },
    Case(Case),
    /// Of files only. `only` names the endings it is for, all if it is empty.
    Ending {
        only: String,
        how: How,
    },
}

pub struct Old {
    pub name: OsString,
    pub folder: bool,
    pub mtime: i64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    /// None if it stays as it is.
    pub new: Option<String>,
    pub problem: Option<&'static str>,
}

#[derive(Default)]
pub struct Plan {
    pub rows: Vec<Row>,
    /// Which step can't be used, and why.
    pub wrong: Vec<(usize, String)>,
}

/// In front of the ending and the ending without its dot. "a.tar.gz" ends in "tar.gz", and
/// neither ".profile" nor "No. 5 of all" have one.
fn split(name: &str, folder: bool) -> (String, String) {
    let whole = || (name.to_owned(), String::new());
    let Some((mut stem, mut end)) = name.rsplit_once('.').filter(|_| !folder) else {
        return whole();
    };
    if stem.trim_matches('.').is_empty() || end.is_empty() || end.contains(char::is_whitespace) {
        return whole();
    }
    if let Some((s, tar)) = stem.rsplit_once('.') {
        if tar.eq_ignore_ascii_case("tar") && !s.is_empty() {
            (stem, end) = (s, &name[s.len() + 1..]);
        }
    }
    (stem.to_owned(), end.to_owned())
}

fn join(stem: &str, end: &str) -> String {
    match end {
        "" => stem.to_owned(),
        _ => format!("{stem}.{end}"),
    }
}

/// `$1a` means the first group and an a, not a group called "1a".
fn groups(with: &str) -> String {
    let (mut out, mut rest) = (String::new(), with);
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 {
            out.push_str(&format!("${{{}}}", &rest[..digits]));
            rest = &rest[digits..];
        } else {
            // The library reads "$$" as one, and leaves a single one that names nothing.
            let twice = rest.starts_with('$');
            out.push_str(if twice { "$$" } else { "$" });
            rest = &rest[usize::from(twice)..];
        }
    }
    out + rest
}

fn cased(text: &str, case: Case) -> String {
    match case {
        Case::Lower => text.to_lowercase(),
        Case::Upper => text.to_uppercase(),
        Case::Title | Case::Sentence => {
            let (mut out, mut inside) = (String::new(), false);
            for c in text.chars() {
                match inside {
                    true => out.extend(c.to_lowercase()),
                    false => out.extend(c.to_uppercase()),
                }
                let letter = c.is_alphanumeric() || inside && matches!(c, '\'' | '’');
                inside = letter || inside && case == Case::Sentence;
            }
            out
        }
    }
}

fn put(stem: &mut String, text: &str, between: &str, place: Place) {
    if text.is_empty() {
        return;
    }
    let at = match place {
        Place::Start => 0,
        Place::End => stem.len(),
        Place::After(n) => stem.char_indices().nth(n).map_or(stem.len(), |c| c.0),
    };
    let before = if at > 0 { between } else { "" };
    let after = if at < stem.len() { between } else { "" };
    stem.insert_str(at, &format!("{before}{text}{after}"));
}

/// A step with what is worked out once for all names.
struct Ready<'a> {
    step: &'a Step,
    regex: Option<Regex>,
    with: String,
    only: Vec<String>,
    digits: usize,
}

fn dotless(e: &str) -> &str {
    e.trim().trim_start_matches('*').trim_start_matches('.')
}

impl Ready<'_> {
    fn new(step: &Step, count: usize) -> Result<Ready<'_>, String> {
        let mut r = Ready {
            step,
            regex: None,
            with: String::new(),
            only: vec![],
            digits: 0,
        };
        match step {
            Step::Replace {
                find,
                with,
                pattern,
                case,
                ..
            } if !find.is_empty() => {
                let text = if *pattern { find.clone() } else { escape(find) };
                let regex = RegexBuilder::new(&text).case_insensitive(!case).build();
                r.regex = Some(regex.map_err(|e| {
                    let e = e.to_string();
                    let last = e.lines().last().unwrap_or_default();
                    format!("Not a pattern: {}", last.trim_start_matches("error: "))
                })?);
                r.with = groups(with);
            }
            Step::Number {
                start,
                step,
                digits,
                ..
            } => {
                let last = start + step * (count as i64 - 1).max(0);
                let most = last.max(*start).to_string().len();
                r.digits = if *digits == 0 { most.max(2) } else { *digits };
            }
            Step::Ending { only, .. } => {
                let each = only.split([',', ';', ' ']).map(dotless);
                let each = each.filter(|e| !e.is_empty());
                r.only = each.map(str::to_lowercase).collect();
            }
            _ => {}
        }
        Ok(r)
    }

    fn apply(&self, i: usize, old: &Old, stem: &mut String, end: &mut String) {
        match self.step {
            Step::Replace {
                with,
                pattern,
                first,
                part,
                ..
            } => {
                let Some(r) = &self.regex else { return };
                let n = usize::from(*first);
                let new = |t: &str| match pattern {
                    true => r.replacen(t, n, &*self.with).into_owned(),
                    false => r.replacen(t, n, NoExpand(with)).into_owned(),
                };
                match part {
                    Part::Name => *stem = new(stem),
                    Part::Ending => *end = new(end),
                    Part::Both => (*stem, *end) = split(&new(&join(stem, end)), old.folder),
                }
            }
            Step::Insert { text, place } => put(stem, text, "", *place),
            Step::Number {
                place,
                start,
                step,
                between,
                ..
            } => {
                let n = start + step * i as i64;
                let n = format!("{n:0w$}", w = self.digits);
                match place {
                    Some(p) => put(stem, &n, between, *p),
                    None => *stem = n,
                }
            }
            Step::Date {
                format,
                place,
                between,
            } => {
                let at = glib::DateTime::from_unix_local(old.mtime);
                if let Ok(t) = at.and_then(|t| t.format(format)) {
                    put(stem, &t, between, *place);
                }
            }
            Step::Case(c) => *stem = cased(stem, *c),
            Step::Ending { how, .. } => {
                let fits = self.only.is_empty() || self.only.contains(&end.to_lowercase());
                if old.folder || !fits {
                    return;
                }
                match how {
                    How::Set(e) if !dotless(e).is_empty() => *end = dotless(e).into(),
                    How::Add(e) if !dotless(e).is_empty() && !end.is_empty() => {
                        *end = join(end, dotless(e))
                    }
                    How::Add(e) => *end = dotless(e).into(),
                    How::Set(_) => {}
                    How::Remove => end.clear(),
                    How::Lower => *end = end.to_lowercase(),
                    How::Upper => *end = end.to_uppercase(),
                }
            }
        }
    }
}

/// What is wrong with the name by itself. `windows`: the drive is one that Windows uses.
fn wrong(name: &str, windows: bool) -> Option<&'static str> {
    if name.is_empty() {
        return Some("The name would be empty");
    }
    if name.contains(['/', '\0']) {
        return Some("“/” can't be in a name");
    }
    if name == "." || name == ".." {
        return Some("This name is not possible");
    }
    if !windows {
        return (name.len() > 255).then_some("The name is too long");
    }
    if name.encode_utf16().count() > 255 {
        return Some("The name is too long");
    }
    if name.contains(|c: char| c.is_control() || r#"\:*?"<>|"#.contains(c)) {
        return Some("On this drive \\ : * ? \" < > | can't be in a name");
    }
    if name.ends_with(['.', ' ']) {
        return Some("On this drive a name can't end with a dot or a blank");
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_uppercase();
    let port = |p: &str| {
        let n = stem.strip_prefix(p);
        n.is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    };
    let kept = ["CON", "PRN", "AUX", "NUL"].contains(&&*stem) || port("COM") || port("LPT");
    kept.then_some("Windows keeps this name for itself")
}

/// `others` are the names in the folder that are not in `olds`.
pub fn plan(steps: &[Step], olds: &[Old], others: &HashSet<OsString>, windows: bool) -> Plan {
    let mut plan = Plan::default();
    let mut ready = vec![];
    for (i, s) in steps.iter().enumerate() {
        match Ready::new(s, olds.len()) {
            Ok(r) => ready.push(r),
            Err(why) => plan.wrong.push((i, why)),
        }
    }
    // Drives that take "A" and "a" for the same name.
    let key = |n: &str| match windows {
        true => n.to_lowercase(),
        false => n.to_owned(),
    };
    let mut names: HashMap<String, usize> = HashMap::new();
    for (i, old) in olds.iter().enumerate() {
        let Some(name) = old.name.to_str() else {
            // Which letters it has is not known, so it is left alone.
            plan.rows.push(Row {
                new: None,
                problem: None,
            });
            continue;
        };
        let (mut stem, mut end) = split(name, old.folder);
        for r in &ready {
            r.apply(i, old, &mut stem, &mut end);
        }
        let new = match stem.is_empty() {
            true => String::new(),
            false => join(&stem, &end),
        };
        *names.entry(key(&new)).or_default() += 1;
        let changed = new != name;
        plan.rows.push(Row {
            problem: changed.then(|| wrong(&new, windows)).flatten(),
            new: changed.then_some(new),
        });
    }
    let taken: HashSet<String> = others.iter().filter_map(|o| o.to_str().map(key)).collect();
    for (row, old) in plan.rows.iter_mut().zip(olds) {
        let Some(name) = row.new.as_deref().or(old.name.to_str()) else {
            continue;
        };
        let name = key(name);
        if row.problem.is_some() {
        } else if names.get(&name).is_some_and(|n| *n > 1) {
            row.problem = Some("Two items would have this name");
        } else if row.new.is_some() && taken.contains(&name) {
            row.problem = Some("Another item here has this name");
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<Old> {
        let one = |n: &&str| Old {
            name: n.trim_end_matches('/').into(),
            folder: n.ends_with('/'),
            mtime: 1_700_000_000,
        };
        names.iter().map(one).collect()
    }

    /// The names afterwards, with "!" in front of those with a problem.
    fn go(steps: &[Step], names: &[&str]) -> String {
        let olds = files(names);
        let plan = plan(steps, &olds, &["taken.txt".into()].into(), false);
        assert_eq!(plan.wrong, []);
        let each = plan.rows.iter().zip(&olds).map(|(r, o)| {
            let name = r.new.as_deref().unwrap_or(o.name.to_str().unwrap());
            format!("{}{name}", if r.problem.is_some() { "!" } else { "" })
        });
        each.collect::<Vec<_>>().join("|")
    }

    fn replace(find: &str, with: &str, pattern: bool, part: Part) -> Step {
        Step::Replace {
            find: find.into(),
            with: with.into(),
            pattern,
            case: false,
            first: false,
            part,
        }
    }

    fn ending(only: &str, how: How) -> Step {
        let only = only.into();
        Step::Ending { only, how }
    }

    #[test]
    fn only_the_ending() {
        let all = [
            "a.JPG",
            "b.jpeg",
            "c.tar.gz",
            ".profile",
            "d",
            "dir.x/",
            "No. 5 of all",
        ];
        let how = |only, how| go(&[ending(only, how)], &all);
        assert_eq!(
            how("*.jpg, jpeg", How::Set(".jpg".into())),
            "a.jpg|b.jpg|c.tar.gz|.profile|d|dir.x|No. 5 of all"
        );
        assert_eq!(
            how("", How::Set("txt".into())),
            "a.txt|b.txt|c.txt|.profile.txt|d.txt|dir.x|No. 5 of all.txt"
        );
        assert_eq!(
            how("", How::Set(" . ".into())),
            all.join("|").replace('/', "")
        );
        assert_eq!(
            how("", How::Remove),
            "a|b|c|.profile|!d|dir.x|No. 5 of all".replace('!', "")
        );
        assert_eq!(
            how("jpg", How::Add("bak".into())),
            "a.JPG.bak|b.jpeg|c.tar.gz|.profile|d|dir.x|No. 5 of all"
        );
        assert_eq!(
            how("tar.gz", How::Upper).split('|').nth(2),
            Some("c.TAR.GZ")
        );
        assert_eq!(how("", How::Lower).split('|').next(), Some("a.jpg"));
        let e = |part| go(&[replace("j", "x", false, part)], &["j.jpg"]);
        assert_eq!(e(Part::Ending), "j.xpg");
        assert_eq!(e(Part::Name), "x.jpg");
        assert_eq!(e(Part::Both), "x.xpg");
    }

    #[test]
    fn steps_in_order() {
        let number = |place| Step::Number {
            place,
            start: 1,
            step: 1,
            digits: 0,
            between: " ".into(),
        };
        // As in the picture this follows.
        let steps = [
            replace(
                r"^IMG_(\d{4})(\d{2})(\d{2})_\d+",
                "$1-$2-$3 studio shoot",
                true,
                Part::Name,
            ),
            number(Some(Place::End)),
            Step::Case(Case::Title),
        ];
        assert_eq!(
            go(
                &steps,
                &["IMG_20261104_091400.JPG", "IMG_20261104_091437.JPG"]
            ),
            "2026-11-04 Studio Shoot 01.JPG|2026-11-04 Studio Shoot 02.JPG"
        );
        assert_eq!(go(&[number(None)], &["x.a", "y", "z/"]), "01.a|02|03");
        let many: Vec<String> = (0..120).map(|i| format!("f{i}")).collect();
        let many: Vec<&str> = many.iter().map(|m| &**m).collect();
        assert!(go(&[number(Some(Place::Start))], &many).starts_with("001 f0|002 f1|"));
        let insert = |place| {
            let text = "é-".into();
            go(&[Step::Insert { text, place }], &["äöü.txt"])
        };
        assert_eq!(insert(Place::After(1)), "äé-öü.txt");
        assert_eq!(insert(Place::After(99)), "äöüé-.txt");
        assert_eq!(insert(Place::Start), "é-äöü.txt");
        let date = Step::Date {
            format: "%Y".into(),
            place: Place::Start,
            between: "_".into(),
        };
        assert_eq!(go(&[date], &["a.b"]), "2023_a.b");
        let case = |c| go(&[Step::Case(c)], &["it's a NEW day.TXT"]);
        assert_eq!(case(Case::Title), "It's A New Day.TXT");
        assert_eq!(case(Case::Sentence), "It's a new day.TXT");
        assert_eq!(case(Case::Upper), "IT'S A NEW DAY.TXT");
        // Without a pattern every sign means itself, and "$1" is text.
        assert_eq!(
            go(&[replace("(1).", "$1", false, Part::Both)], &["a(1).b"]),
            "a$1b"
        );
        assert_eq!(
            go(&[replace("(a)", "$1x$$", true, Part::Name)], &["a"]),
            "ax$"
        );
        assert_eq!(go(&[replace("", "x", true, Part::Name)], &["a"]), "a");
    }

    #[test]
    fn problems() {
        assert_eq!(
            go(&[replace("b", "a", false, Part::Name)], &["a", "b", "c"]),
            "!a|!a|c"
        );
        assert_eq!(
            go(&[replace("x", "taken", false, Part::Name)], &["x.txt"]),
            "!taken.txt"
        );
        assert_eq!(go(&[replace("x", "", false, Part::Name)], &["x.txt"]), "!");
        assert_eq!(
            go(&[replace("x", "a/b", false, Part::Name)], &["x.txt"]),
            "!a/b.txt"
        );
        // Each takes the name of the other.
        let swap = [
            replace("a", "~", false, Part::Name),
            replace("b", "a", false, Part::Name),
            replace("~", "b", false, Part::Name),
        ];
        assert_eq!(go(&swap, &["a", "b"]), "b|a");
        let bad = plan(
            &[replace("(", "", true, Part::Name)],
            &files(&["a"]),
            &[].into(),
            false,
        );
        assert_eq!(bad.wrong.len(), 1);
        assert_eq!(bad.rows[0].new, None);

        for (name, bad) in [
            ("a:b", true),
            ("nul.txt", true),
            ("Com1", true),
            ("com10", false),
            ("a.", true),
            ("ä b", false),
        ] {
            assert_eq!(wrong(name, true).is_some(), bad, "{name}");
            assert_eq!(wrong(name, false), None, "{name}");
        }
        let long = "ä".repeat(128);
        assert!(wrong(&long, false).is_some() && wrong(&long, true).is_none());
        let up = [replace("x", "A", false, Part::Name)];
        let plan = |windows| plan(&up, &files(&["x", "a"]), &[].into(), windows).rows;
        assert!(plan(true)[0].problem.is_some() && plan(false)[0].problem.is_none());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let mut odd = files(&["x"]);
            odd[0].name = OsString::from_vec(b"x\xff".into());
            let rows = super::plan(&up, &odd, &[].into(), false).rows;
            assert_eq!((&rows[0].new, rows[0].problem), (&None, None));
        }
    }
}
