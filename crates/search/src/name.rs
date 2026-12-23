//! Does a file name fit what was typed?
use crate::Query;
use regex::{Regex, RegexBuilder};
use std::borrow::Cow;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// Longer than any sensible pattern.
const MOST_PATTERN: usize = 1000;

enum Test {
    /// In the name, anywhere.
    Has(String),
    Fits(Regex),
}

pub struct Matcher {
    tests: Vec<Test>,
    lower: bool,
    plain: bool,
}

/// The same letters written in the same way. Bytes that are not text become "�", which `?`,
/// `*` and `.` match like any other letter.
fn even(name: &[u8], lower: bool, plain: bool) -> Cow<'_, str> {
    let text = String::from_utf8_lossy(name);
    if text.is_ascii() {
        return match lower && text.bytes().any(|b| b.is_ascii_uppercase()) {
            true => text.to_ascii_lowercase().into(),
            false => text,
        };
    }
    // Put together again at the end, so that one letter is one character.
    let one: String = if plain {
        let bare = text.nfd().filter(|c| !is_combining_mark(*c));
        bare.nfc().collect()
    } else {
        text.nfc().collect()
    };
    if lower { one.to_lowercase() } else { one }.into()
}

pub(crate) fn not_too_long(q: &Query) -> Result<(), String> {
    match q.text.len() > MOST_PATTERN {
        true => Err("This is too long to search for".into()),
        false => Ok(()),
    }
}

/// The last line of the library's message; the ones before draw the place of the mistake.
pub(crate) fn not_valid(e: &str) -> String {
    let last = e.lines().last().unwrap_or_default();
    let why = last.trim_start_matches("error: ");
    format!("This regular expression is not valid: {why}")
}

impl Matcher {
    /// Words are searched for anywhere in the name, in any order. One with `*` or `?` has to fit
    /// the whole name. A regular expression can stand between slashes.
    pub fn new(q: &Query) -> Result<Matcher, String> {
        not_too_long(q)?;
        let build = |pattern: &str| {
            // These expressions never take exponential time; the limit is for their size.
            RegexBuilder::new(pattern)
                .case_insensitive(!q.case)
                .size_limit(1 << 20)
                .build()
        };
        let (lower, plain) = (!q.case && !q.regex, !q.accents);
        let text = even(q.text.as_bytes(), lower, plain);
        let mut tests = vec![];
        if q.regex {
            let inner = text.strip_prefix('/').and_then(|t| t.strip_suffix('/'));
            let r = build(inner.unwrap_or(&text)).map_err(|e| not_valid(&e.to_string()))?;
            tests.push(Test::Fits(r));
        } else {
            for word in text.split_whitespace() {
                if !word.contains(['*', '?']) {
                    tests.push(Test::Has(word.into()));
                    continue;
                }
                let inner = regex::escape(word).replace(r"\*", ".*").replace(r"\?", ".");
                let r = build(&format!("(?s)^{inner}$"));
                tests.push(Test::Fits(
                    r.map_err(|_| "This is too long to search for".to_owned())?,
                ));
            }
        }
        Ok(Matcher {
            tests,
            lower,
            plain,
        })
    }

    pub fn matches(&self, name: &[u8]) -> bool {
        let name = even(name, self.lower, self.plain);
        // Nothing asked for finds nothing, not everything.
        !self.tests.is_empty()
            && self.tests.iter().all(|t| match t {
                Test::Has(w) => name.contains(w.as_str()),
                Test::Fits(r) => r.is_match(&name),
            })
    }
}

#[test]
fn names_fit() {
    let fits = |text: &str, opts: &str, name: &[u8]| {
        let q = Query {
            text: text.into(),
            regex: opts.contains('r'),
            case: opts.contains('c'),
            accents: opts.contains('a'),
            ..Query::default()
        };
        Matcher::new(&q).unwrap().matches(name)
    };
    #[rustfmt::skip]
    let table: &[(&str, &str, &[u8], bool)] = &[
        ("report 2025", "", b"2025-Report.pdf", true),
        ("report 2025", "", b"report.pdf", false),
        ("", "", b"a", false),
        ("*.pdf", "", b"A.PDF", true),
        ("*.pdf", "", b"a.pdf.txt", false),
        ("*.pdf", "c", b"A.PDF", false),
        ("a?c", "", "aéc".as_bytes(), true),
        ("a?c", "", b"a\xffc", true),
        ("rep* *2025*", "", b"report 2025.txt", true),
        ("[1]", "", b"a[1].txt", true),
        ("a.c", "", b"abc", false),
        ("cafe", "", "Café".as_bytes(), true),
        ("cafe", "", "Cafe\u{301}".as_bytes(), true),
        ("café", "", b"cafe", true),
        ("cafe", "a", "Café".as_bytes(), false),
        ("café", "a", "Cafe\u{301}".as_bytes(), true),
        ("ÉCOLE", "a", "école".as_bytes(), true),
        ("tail", "", b"\xff\xfe tail", true),
        ("a", "", b"x\nA", true),
        (r"/^IMG_\d+/", "r", b"img_12.jpg", true),
        (r"/^IMG_\d+/", "rc", b"img_12.jpg", false),
        (r"^\D+$", "r", b"abc", true),
        (r"^\D+$", "r", b"ab1", false),
        ("^[가-힣]+$", "r", "나라".as_bytes(), true),
        ("^caf.$", "ra", "Cafe\u{301}".as_bytes(), true),
    ];
    for (text, opts, name, want) in table {
        assert_eq!(fits(text, opts, name), *want, "{text:?} {opts:?} {name:?}");
    }
    let q = |text: &str| Query {
        text: text.into(),
        regex: true,
        ..Query::default()
    };
    for bad in ["(", r"\w{1000}{1000}", &"a".repeat(2000)] {
        assert!(Matcher::new(&q(bad)).is_err());
    }
}
