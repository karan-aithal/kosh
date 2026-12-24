//! What a hit has to be besides having the right name: its kind, ending, size and date.
//! The user's words are kept in the query and understood here.
use crate::{Matcher, Query};
use jiff::{civil::Date, tz::TimeZone, Span, ZonedDateTime};
use std::{fs::Metadata, os::unix::fs::MetadataExt};

#[derive(Default)]
pub(crate) struct Limits {
    kind: String,
    /// In lower case, with the dot.
    endings: Vec<Vec<u8>>,
    least: Option<u64>,
    most: Option<u64>,
    since: Option<i64>,
    until: Option<i64>,
}

impl Limits {
    pub fn new(q: &Query, now: &ZonedDateTime) -> Result<Limits, String> {
        let l = Limits {
            kind: q.kind.clone(),
            endings: endings(&q.endings),
            least: given(&q.least, size)?,
            most: given(&q.most, size)?,
            since: given(&q.since, |t| moment(t, now, false))?,
            until: given(&q.until, |t| moment(t, now, true))?,
        };
        if matches!((l.least, l.most), (Some(a), Some(b)) if a > b) {
            return Err("The smallest size is larger than the largest".into());
        }
        if matches!((l.since, l.until), (Some(a), Some(b)) if a > b) {
            return Err("The first day is after the last".into());
        }
        Ok(l)
    }

    /// As far as can be told without asking the drive.
    pub fn name(&self, name: &[u8], is_dir: bool, is_file: bool) -> bool {
        // Only files have a size and an ending: "photos.jpg" may be a folder.
        if (self.least.is_some() || self.most.is_some()) && !is_file {
            return false;
        }
        let ends = |e: &Vec<u8>| {
            let from = name.len().checked_sub(e.len()).filter(|n| *n > 0);
            from.is_some_and(|n| name[n..].eq_ignore_ascii_case(e))
        };
        (self.endings.is_empty() || !is_dir && self.endings.iter().any(ends))
            && (self.kind.is_empty() || listing::kind(name, is_dir).0 == self.kind)
    }

    pub fn needs_file(&self) -> bool {
        [self.least, self.most].iter().any(Option::is_some)
            || [self.since, self.until].iter().any(Option::is_some)
    }

    pub fn file(&self, m: &Metadata) -> bool {
        self.fits(m.size(), m.mtime())
    }

    pub fn fits(&self, size: u64, time: i64) -> bool {
        self.least.is_none_or(|l| size >= l)
            && self.most.is_none_or(|l| size <= l)
            && self.since.is_none_or(|l| time >= l)
            && self.until.is_none_or(|l| time <= l)
    }
}

/// A whole question about names, for files that are known already. Ignores what a query says
/// about folders and about looking inside.
pub struct Filter {
    /// Nothing if every name will do.
    name: Option<Matcher>,
    limits: Limits,
}

impl Filter {
    pub fn new(q: &Query) -> Result<Filter, String> {
        let any = q.text.trim().is_empty();
        Ok(Filter {
            name: (!any).then(|| Matcher::new(q)).transpose()?,
            limits: Limits::new(q, &ZonedDateTime::now())?,
        })
    }

    /// For a file, not a folder. `time` is when it was changed, in seconds since 1970.
    pub fn fits(&self, name: &[u8], size: u64, time: i64) -> bool {
        self.limits.name(name, false, true)
            && self.limits.fits(size, time)
            && self.name.as_ref().is_none_or(|n| n.matches(name))
    }
}

fn given<T>(text: &str, read: impl Fn(&str) -> Result<T, String>) -> Result<Option<T>, String> {
    match text.trim() {
        "" => Ok(None),
        t => read(t).map(Some),
    }
}

/// "pdf, .txt *.tar.gz"
fn endings(text: &str) -> Vec<Vec<u8>> {
    let all = text.split([',', ' ', ';']);
    all.map(|e| e.trim_start_matches(['*', '.']))
        .filter(|e| !e.is_empty())
        .map(|e| format!(".{}", e.to_ascii_lowercase()).into_bytes())
        .collect()
}

/// "10 MB", in the units the list shows: a kB is 1000 bytes.
fn size(text: &str) -> Result<u64, String> {
    let wrong = || format!("“{text}” is not a size. Write it like 10 MB");
    let at = text.find(|c: char| c.is_alphabetic()).ok_or_else(wrong)?;
    let (number, unit) = text.split_at(at);
    let number: f64 = number
        .trim()
        .replace(',', ".")
        .parse()
        .map_err(|_| wrong())?;
    let times = match unit.trim().to_ascii_lowercase().as_str() {
        "b" | "byte" | "bytes" => 1.0,
        "k" | "kb" => 1e3,
        "m" | "mb" => 1e6,
        "g" | "gb" => 1e9,
        "t" | "tb" => 1e12,
        "kib" => 1024.0,
        "mib" => 1048576.0,
        "gib" => 1073741824.0,
        "tib" => 1099511627776.0,
        _ => return Err(wrong()),
    };
    // Negative or too large does not wrap: it ends at the nearest number there is.
    Ok((number * times).round() as u64)
}

/// "2026-12-31", "today", "yesterday" or "7 days", which is that long ago. A day begins at
/// midnight here; as the end of a time (`last`) all of it counts.
fn moment(text: &str, now: &ZonedDateTime, last: bool) -> Result<i64, String> {
    let wrong = || format!("“{text}” is not a date. Write it like 2026-12-31, or 7 days");
    let low = text.to_lowercase();
    let zone: &TimeZone = now.time_zone();
    let day = |d: Date| {
        let d = if last { d.tomorrow().ok()? } else { d };
        let start = d
            .to_zoned_datetime(zone.clone())
            .ok()?
            .timestamp()
            .as_second();
        Some(start - i64::from(last))
    };
    let words: Vec<&str> = low.split_whitespace().collect();
    let found = match words.as_slice() {
        ["today"] => day(now.date()),
        ["yesterday"] => now.date().yesterday().ok().and_then(day),
        [n, unit] | [n, unit, "ago"] => {
            let n: i64 = n.parse().ok().filter(|n| *n >= 0).ok_or_else(wrong)?;
            let span = match *unit {
                "hour" | "hours" => Span::new().try_hours(n),
                "day" | "days" => Span::new().try_days(n),
                "week" | "weeks" => Span::new().try_weeks(n),
                "month" | "months" => Span::new().try_months(n),
                "year" | "years" => Span::new().try_years(n),
                _ => return Err(wrong()),
            };
            let then = span.and_then(|s| now.checked_sub(s));
            then.ok().map(|t| t.timestamp().as_second())
        }
        [date] => Date::strptime("%Y-%m-%d", date).ok().and_then(day),
        _ => None,
    };
    found.ok_or_else(wrong)
}

#[test]
fn words_are_understood() {
    for (text, want) in [
        ("10 MB", 10_000_000),
        ("1,5kb", 1500),
        ("2 KiB", 2048),
        ("0 b", 0),
    ] {
        assert_eq!(size(text), Ok(want), "{text}");
    }
    for text in ["10", "MB", "ten MB", "10 miles", "1.2.3 MB"] {
        assert!(size(text).is_err(), "{text}");
    }
    // The clocks were put forward the night before.
    // The rules of Berlin written out: the machine may have no list of time zones.
    let zone = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
    let on = |t: &str| {
        let t: jiff::civil::DateTime = t.parse().unwrap();
        t.to_zoned_datetime(zone.clone()).unwrap()
    };
    let now = on("2026-03-29T12:00:00");
    let at = |t: &str| on(t).timestamp().as_second();
    for (text, last, want) in [
        ("today", false, "2026-03-29T00:00:00"),
        ("today", true, "2026-03-29T23:59:59"),
        ("Yesterday", false, "2026-03-28T00:00:00"),
        ("2024-02-29", true, "2024-02-29T23:59:59"),
        ("1 day", false, "2026-03-28T12:00:00"),
        ("1 month ago", true, "2026-02-28T12:00:00"),
    ] {
        assert_eq!(moment(text, &now, last), Ok(at(want)), "{text}");
    }
    for text in [
        "2026-02-30",
        "31.12.2026",
        "-3 days",
        "3 moons",
        "999999999999 years",
        "x",
    ] {
        assert!(moment(text, &now, false).is_err(), "{text}");
    }
    assert_eq!(
        endings("PDF, *.tar.gz .txt,"),
        [&b".pdf"[..], b".tar.gz", b".txt"]
    );
    let q = Query {
        least: "2 MB".into(),
        most: "1 MB".into(),
        ..Query::default()
    };
    assert!(Limits::new(&q, &now).is_err());
}
