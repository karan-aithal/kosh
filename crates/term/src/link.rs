//! What a place in a line of text means: a link, or something on the drive.
//!
//! The text comes from any program, so it only ever names something. What may be done with it is
//! for the window to decide.
use std::path::{Path, PathBuf};

/// Beginnings and ends that are tried for a path, each.
const TRIES: usize = 16;

/// The line that was clicked, also if it goes on over several rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub text: String,
    /// Where in `text` the clicked letter begins.
    pub at: usize,
    /// Where the shell is, if that can be seen from here.
    pub folder: Option<PathBuf>,
}

fn quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`' | '<' | '>' | '“' | '”' | '‘' | '’')
}

/// A name can begin after it or end before it. It can also be a part of a name.
fn edge(c: char) -> bool {
    c.is_whitespace() || quote(c) || "()[]{}=:,;|*".contains(c)
}

impl Line {
    /// The clicked text up to the next blanks. Empty if a blank was clicked.
    pub fn word(&self) -> &str {
        self.around(char::is_whitespace).1
    }

    /// The text around the click without such letters, and where it begins.
    fn around(&self, stop: impl Fn(char) -> bool) -> (usize, &str) {
        let (Some(before), Some(after)) = (self.text.get(..self.at), self.text.get(self.at..))
        else {
            return (0, "");
        };
        if after.chars().next().is_none_or(&stop) {
            return (self.at, "");
        }
        let from = before
            .char_indices()
            .rfind(|c| stop(c.1))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let to = self.at + after.find(&stop).unwrap_or(after.len());
        (from, &self.text[from..to])
    }

    /// The address that was clicked, like `https://example.org/`.
    pub fn link(&self) -> Option<&str> {
        let (from, word) = self.around(|c| c.is_whitespace() || c.is_control() || quote(c));
        let at = self.at - from;
        let (start, host) = word.match_indices("://").find_map(|(i, sign)| {
            let part = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
            let before = word[..i].trim_end_matches(part).len();
            let start = before + word[before..i].find(|c: char| c.is_ascii_alphabetic())?;
            Some((start, i + sign.len()))
        })?;
        let mut link = &word[start..];
        // What ends a sentence, or closes a bracket from before the link.
        while let Some(last) = link.chars().last() {
            let open = match last {
                ')' => '(',
                ']' => '[',
                '}' => '{',
                '.' | ',' | ';' | ':' | '!' | '?' => last,
                _ => break,
            };
            if open != last && link.matches(open).count() >= link.matches(last).count() {
                break;
            }
            link = &link[..link.len() - 1];
        }
        let end = start + link.len();
        (start <= at && at < end && host < end).then_some(link)
    }

    /// What was clicked and is `there`. Names can have blanks and signs in them, so the longest
    /// text around the click that names something counts.
    pub fn path(&self, home: &Path, there: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let clicked = self.text.get(self.at..)?.chars().next()?;
        if clicked.is_whitespace() {
            return None;
        }
        let begins = |i: usize| {
            let before = self.text[..i].chars().next_back();
            before.is_none_or(edge) && !self.text[i..].starts_with(char::is_whitespace)
        };
        let ends = |i: usize| {
            let (name, after) = self.text.split_at(i);
            let stops = after.trim_start_matches(['.', '!', '?']);
            let mut rest = stops.chars();
            let done = match stops.len() == after.len() {
                true => rest.next().is_none_or(edge),
                false => rest.next().is_none_or(char::is_whitespace),
            };
            done && !name.ends_with(char::is_whitespace)
        };
        let from = (0..=self.at).rev();
        let from = from.filter(|&i| self.text.is_char_boundary(i) && begins(i));
        let to = self.at + clicked.len_utf8()..=self.text.len();
        let to = to.filter(|&i| self.text.is_char_boundary(i) && ends(i));
        let to: Vec<_> = to.take(TRIES).collect();
        let mut spans: Vec<_> = from
            .take(TRIES)
            .flat_map(|f| to.iter().map(move |t| (f, *t)))
            .collect();
        spans.sort_by_key(|(f, t)| f.abs_diff(*t));
        spans.iter().rev().find_map(|&(f, t)| {
            let name = &self.text[f..t];
            let found = self.on_drive(name, home).filter(|p| there(p));
            // As shells write blanks: `a\ b`.
            let plain = || self.on_drive(&name.replace('\\', ""), home);
            found.or_else(|| plain().filter(|p| name.contains('\\') && there(p)))
        })
    }

    fn on_drive(&self, name: &str, home: &Path) -> Option<PathBuf> {
        match name.strip_prefix('~') {
            Some("") => Some(home.to_owned()),
            Some(rest) if rest.starts_with('/') => Some(home.join(rest.trim_start_matches('/'))),
            _ if name.is_empty() => None,
            _ if name.starts_with('/') => Some(name.into()),
            _ => Some(self.folder.as_ref()?.join(name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The click is on the letter after `^`.
    fn line(text: &str) -> Line {
        let at = text.find('^').unwrap();
        Line {
            text: text.replacen('^', "", 1),
            at,
            folder: Some("/w".into()),
        }
    }

    #[test]
    fn links_end_where_the_text_goes_on() {
        for (text, link) in [
            ("see http^s://a.b/c?d=e#f, and", Some("https://a.b/c?d=e#f")),
            ("(https://a.b/^x_(y)).", Some("https://a.b/x_(y)")),
            ("<https://a.b/^é漢>", Some("https://a.b/é漢")),
            ("url=ftp://^h/", Some("ftp://h/")),
            ("a vscode://^file/x", Some("vscode://file/x")),
            ("^see https://a.b", None),
            ("https://a.b^. x", None),
            ("^://a.b", None),
            ("https^://", None),
            ("https://a.b ^ x", None),
            ("a/b:^3", None),
            ("^", None),
        ] {
            assert_eq!(line(text).link(), link, "{text}");
        }
    }

    #[test]
    fn the_longest_name_that_is_there_counts() {
        let all = [
            "/w/a",
            "/w/a b.txt",
            "/w/b.txt",
            "/w/src/x.rs",
            "/home/me/n",
            "/home/me",
            "/etc/fstab",
            "/w/it's",
            "/w/é漢 1",
            "/w/x:1",
        ];
        let find = |text: &str| {
            let found = line(text).path("/home/me".as_ref(), |p| {
                all.iter().any(|a| p == Path::new(a))
            });
            found.map(|p| p.to_str().unwrap().to_owned())
        };
        for (text, path) in [
            ("a b^.txt", Some("/w/a b.txt")),
            ("-rw 1 me 5 Jan 1 a ^b.txt", Some("/w/a b.txt")),
            ("a  b^.txt", Some("/w/b.txt")),
            ("^a  b.txt", Some("/w/a")),
            ("a\\ ^b.txt", Some("/w/a b.txt")),
            ("src/^x.rs:12:5: error", Some("/w/src/x.rs")),
            ("--> src/^x.rs:12:5", Some("/w/src/x.rs")),
            ("'src/^x.rs'", Some("/w/src/x.rs")),
            ("in (^/etc/fstab).", Some("/etc/fstab")),
            ("edit /etc/^fstab.", Some("/etc/fstab")),
            ("if=/etc/^fstab", Some("/etc/fstab")),
            ("~/^n", Some("/home/me/n")),
            ("^~", Some("/home/me")),
            ("^it's", Some("/w/it's")),
            ("é漢^ 1", None),
            ("é^漢 1", Some("/w/é漢 1")),
            ("x^:1", Some("/w/x:1")),
            ("^no", None),
            ("a ^ b", None),
            ("~^root/n", None),
            ("^", None),
        ] {
            assert_eq!(find(text).as_deref(), path, "{text}");
        }
        // Without a folder only full names mean something.
        let mut l = line("^a /etc/fstab");
        l.folder = None;
        assert_eq!(l.path("/".as_ref(), |_| true), None);
        l.at = 4;
        assert_eq!(l.path("/".as_ref(), |_| true), Some("/etc/fstab".into()));
        // A line made to be slow asks the drive only so often.
        let (long, asked) = (
            line(&("a ".repeat(3000) + "^b" + &" c".repeat(3000))),
            std::cell::Cell::new(0),
        );
        l = long;
        l.path("/".as_ref(), |_| {
            asked.set(asked.get() + 1);
            false
        });
        assert_eq!(asked.get(), TRIES * TRIES);
        // Places that are none.
        l.at = 99999;
        assert_eq!(
            (l.word(), l.link(), l.path("/".as_ref(), |_| true)),
            ("", None, None)
        );
    }
}
