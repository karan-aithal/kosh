//! Colours for source code: comments, strings, numbers and the words of the language. A simple
//! reader of our own, that goes through the text once, whatever is in it. It can be fooled, and
//! then a colour is wrong; the libraries for this work with patterns that a file can make slow.
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Comment,
    Text,
    Number,
    Word,
}

pub struct Language {
    /// Endings and whole names, in small letters.
    files: &'static str,
    /// Starts a comment up to the end of the line.
    line: &'static [&'static str],
    /// Go on over several lines: start, end, what it is.
    long: &'static [(&'static str, &'static str, Kind)],
    /// Text between two of these, in one line.
    quotes: &'static str,
    words: &'static str,
    /// Lines that begin with this are headings, and the rest is no code.
    heading: &'static str,
}

const C_LONG: &[(&str, &str, Kind)] = &[("/*", "*/", Kind::Comment)];
const JS_LONG: &[(&str, &str, Kind)] = &[("/*", "*/", Kind::Comment), ("`", "`", Kind::Text)];
const PY_LONG: &[(&str, &str, Kind)] =
    &[("\"\"\"", "\"\"\"", Kind::Text), ("'''", "'''", Kind::Text)];

#[rustfmt::skip]
static LANGUAGES: &[Language] = &[
    Language { files: "rs", line: &["//"], long: C_LONG, quotes: "\"'", heading: "",
        words: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type union unsafe use where while" },
    Language { files: "c h cc cpp cxx hpp hh ino", line: &["//"], long: C_LONG, quotes: "\"'", heading: "",
        words: "auto bool break case catch char class const constexpr continue default delete do double else enum explicit extern false final float for friend goto if inline int long namespace new noexcept nullptr NULL operator override private protected public register return short signed sizeof static struct switch template this throw true try typedef typename union unsigned using virtual void volatile while define include ifdef ifndef endif pragma" },
    Language { files: "java kt kts cs scala swift dart groovy gradle", line: &["//"], long: C_LONG, quotes: "\"'", heading: "",
        words: "abstract as async await bool boolean break byte case catch char class const continue def default do double else enum extends false final finally float for foreach fun func get if implements import in init int interface internal is let long namespace new nil null object override package private protected public readonly return sealed set short static string struct super switch this throw throws true try typealias using val var virtual void when where while yield" },
    Language { files: "js mjs cjs jsx ts tsx", line: &["//"], long: JS_LONG, quotes: "\"'", heading: "",
        words: "abstract any as async await boolean break case catch class const continue debugger declare default delete do else enum export extends false finally for from function get if implements import in instanceof interface keyof let namespace new null number of private protected public readonly return set static string super switch this throw true try type typeof undefined var void while with yield" },
    Language { files: "go", line: &["//"], long: JS_LONG, quotes: "\"'", heading: "",
        words: "any bool break byte case chan const continue default defer else error fallthrough false float64 for func go goto if import int interface iota len make map nil package range return rune select string struct switch true type uint var" },
    Language { files: "php", line: &["//", "#"], long: C_LONG, quotes: "\"'", heading: "",
        words: "abstract array as break case catch class const continue default do echo else elseif extends false final finally fn for foreach function global if implements include interface isset match namespace new null private protected public require return static switch this throw trait true try use var while" },
    Language { files: "py pyw pyi", line: &["#"], long: PY_LONG, quotes: "\"'", heading: "",
        words: "and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return self True try while with yield match case" },
    Language { files: "sh bash zsh fish ksh .bashrc .profile .zshrc", line: &["#"], long: &[], quotes: "\"'", heading: "",
        words: "break case continue do done echo elif else esac eval exec exit export fi for function if in local read readonly return select set shift source then trap unset until while" },
    Language { files: "rb rake gemfile rakefile", line: &["#"], long: &[], quotes: "\"'", heading: "",
        words: "alias and begin break case class def do else elsif end ensure false for if in module next nil not or raise redo require rescue retry return self super then true undef unless until when while yield" },
    Language { files: "pl pm r jl", line: &["#"], long: &[], quotes: "\"'", heading: "",
        words: "begin break do else elsif elseif end false FALSE for foreach function if in last let my next NULL our package repeat return sub TRUE true unless until use using while" },
    Language { files: "toml yaml yml ini conf cfg properties env service desktop dockerfile makefile mk cmake gitignore .gitignore .env tf nix", line: &["#", ";"], long: &[], quotes: "\"'", heading: "",
        words: "true false null yes no on off FROM RUN COPY ADD CMD ENTRYPOINT ENV ARG EXPOSE WORKDIR USER VOLUME LABEL include ifeq ifdef ifndef else endif" },
    Language { files: "json jsonc json5 geojson webmanifest ipynb", line: &["//"], long: C_LONG, quotes: "\"", heading: "",
        words: "true false null" },
    Language { files: "css scss sass less", line: &[], long: C_LONG, quotes: "\"'", heading: "",
        words: "important media import keyframes supports font-face" },
    Language { files: "sql", line: &["--"], long: C_LONG, quotes: "'\"", heading: "",
        words: "ADD ALL ALTER AND AS ASC BEGIN BETWEEN BY CASE COMMIT CONSTRAINT CREATE CROSS DEFAULT DELETE DESC DISTINCT DROP ELSE END EXISTS FOREIGN FROM FULL GROUP HAVING IF IN INDEX INNER INSERT INTEGER INTO IS JOIN KEY LEFT LIKE LIMIT NOT NULL ON OR ORDER OUTER PRIMARY REFERENCES RIGHT ROLLBACK SELECT SET TABLE TEXT THEN UNION UNIQUE UPDATE VALUES VIEW WHEN WHERE WITH add all alter and as asc begin between by case commit constraint create cross default delete desc distinct drop else end exists foreign from full group having if in index inner insert integer into is join key left like limit not null on or order outer primary references right rollback select set table text then union unique update values view when where with" },
    Language { files: "lua", line: &["--"], long: &[("--[[", "]]", Kind::Comment), ("[[", "]]", Kind::Text)], quotes: "\"'", heading: "",
        words: "and break do else elseif end false for function goto if in local nil not or repeat return then true until while" },
    Language { files: "hs elm", line: &["--"], long: &[("{-", "-}", Kind::Comment)], quotes: "\"", heading: "",
        words: "case class data deriving do else if import in infix instance let module newtype of then type where" },
    Language { files: "html htm xml svg xhtml vue xsd xsl plist ui", line: &[], long: &[("<!--", "-->", Kind::Comment)], quotes: "\"", heading: "", words: "<" },
    Language { files: "md markdown", line: &[], long: &[("```", "```", Kind::Text)], quotes: "`", heading: "#", words: "" },
];

/// By the name of the file.
pub fn language(name: &str) -> Option<&'static Language> {
    let name = name.to_lowercase();
    let end = name.rsplit_once('.').map(|x| x.1);
    let known = |l: &&Language| {
        let mut files = l.files.split(' ');
        files.any(|f| f == name || Some(f) == end)
    };
    LANGUAGES.iter().find(known)
}

/// Goes on where the last piece ended.
pub struct Lexer {
    language: &'static Language,
    inside: Option<(&'static str, Kind)>,
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Lexer {
    pub fn new(language: &'static Language) -> Lexer {
        Lexer {
            language,
            inside: None,
        }
    }

    /// What to colour, in characters from the start of `text`, which has to end with a line.
    pub fn read(&mut self, text: &str) -> Vec<(Range<u32>, Kind)> {
        let l = self.language;
        let tags = l.words == "<";
        let mut out: Vec<(Range<u32>, Kind)> = vec![];
        // Bytes and characters gone through, and the character before.
        let (mut at, mut n, mut before) = (0, 0u32, '\n');
        // Where this line ends, and the quotes known to have no partner in it: looking for that
        // again from each of them would take forever in a line full of them.
        let (mut line_end, mut alone) = (0, String::new());
        while at < text.len() {
            let rest = &text[at..];
            if at >= line_end {
                line_end = at + rest.find('\n').map_or(rest.len(), |i| i + 1);
                alone.clear();
            }
            let line = rest[..line_end - at].trim_end_matches('\n');
            let c = rest.chars().next().unwrap_or(' ');
            let starts = |s: &&str| rest.starts_with(*s);
            let long = l.long.iter().find(|x| rest.starts_with(x.0));
            let (len, kind) = if let Some((end, kind)) = self.inside {
                match rest.find(end) {
                    Some(i) => {
                        self.inside = None;
                        (i + end.len(), Some(kind))
                    }
                    None => (rest.len(), Some(kind)),
                }
            } else if let Some(&(start, end, kind)) = long {
                self.inside = Some((end, kind));
                (start.len(), Some(kind))
            } else if l.line.iter().any(starts)
                && (c == '/' || c == '-' || !in_word(before) && !"$&\\{".contains(before))
            {
                (line.len(), Some(Kind::Comment))
            } else if before == '\n' && !l.heading.is_empty() && rest.starts_with(l.heading) {
                (line.len(), Some(Kind::Word))
            } else if l.quotes.contains(c) && !in_word(before) && !alone.contains(c) {
                let single = l.files == "rs" && c == '\'';
                match quoted(line, c, single) {
                    Some(len) => (len, Some(Kind::Text)),
                    None => {
                        if !single {
                            alone.push(c);
                        }
                        (1, None)
                    }
                }
            } else if tags && c == '<' {
                let end = rest[1..].find(|c: char| !(in_word(c) || "/!?:-".contains(c)));
                (end.map_or(rest.len(), |e| e + 1), Some(Kind::Word))
            } else if in_word(c) {
                let number = c.is_ascii_digit();
                let end = rest.find(|c: char| !(in_word(c) || number && c == '.'));
                let len = end.unwrap_or(rest.len());
                let known = || !tags && l.words.split(' ').any(|w| w == &rest[..len]);
                let kind = match number {
                    true if l.heading.is_empty() && !tags => Some(Kind::Number),
                    false if known() => Some(Kind::Word),
                    _ => None,
                };
                (len, kind)
            } else {
                (c.len_utf8(), None)
            };
            let piece = &rest[..len];
            let end = n + piece.chars().count() as u32;
            if let Some(kind) = kind {
                match out.last_mut() {
                    Some((r, k)) if *k == kind && r.end == n => r.end = end,
                    _ => out.push((n..end, kind)),
                }
            }
            before = piece.chars().next_back().unwrap_or(before);
            (at, n) = (at + len, end);
        }
        out
    }
}

/// The length of the text that starts this line, with its quotes. `single`: one character of Rust,
/// or else it is a lifetime.
fn quoted(line: &str, quote: char, single: bool) -> Option<usize> {
    // The longest is '\u{10FFFF}'.
    let most = if single { 12 } else { usize::MAX };
    let mut skip = false;
    for (n, (i, c)) in line.char_indices().take(most).enumerate().skip(1) {
        match c {
            _ if skip => skip = false,
            '\\' => skip = true,
            c if c == quote => {
                let one = !single || n == 2 || line[1..].starts_with('\\');
                return one.then_some(i + 1);
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn see(name: &str, pieces: &[&str]) -> Vec<(String, Kind)> {
        let mut l = Lexer::new(language(name).unwrap());
        let mut all = vec![];
        for p in pieces {
            let of = |r: Range<u32>| {
                let chars = p.chars().skip(r.start as usize);
                chars.take(r.len()).collect::<String>()
            };
            all.extend(l.read(p).into_iter().map(|(r, k)| (of(r), k)));
        }
        all
    }

    #[test]
    fn colours_what_it_should() {
        use Kind::{Comment, Number, Text, Word};
        let is = |name, text: &[&str], want: &[(&str, Kind)]| {
            let want: Vec<_> = want.iter().map(|(t, k)| ((*t).to_owned(), *k)).collect();
            assert_eq!(see(name, text), want, "{name}");
        };
        is(
            "a.RS",
            &["fn é<'a>(x: &'a str) { let c = '\\''; \"// é\\\" no\"; 0x1f } // end\n"],
            &[
                ("fn", Word),
                ("let", Word),
                ("'\\''", Text),
                ("\"// é\\\" no\"", Text),
                ("0x1f", Number),
                ("// end", Comment),
            ],
        );
        // A comment that goes on in the next piece.
        let two = &["a /* b\n", "c */ if \"open\n", "int x\n"];
        is(
            "a.c",
            two,
            &[
                ("/* b\n", Comment),
                ("c */", Comment),
                ("if", Word),
                ("int", Word),
            ],
        );
        is(
            "x.py",
            &["s = '''a\n", "b''' # c\n"],
            &[("'''a\n", Text), ("b'''", Text), ("# c", Comment)],
        );
        is("Makefile", &["a: $# b#c\n#d"], &[("#d", Comment)]);
        is(
            "a.md",
            &["# Top\nit's `x` in 2\n"],
            &[("# Top", Word), ("`x`", Text)],
        );
        is(
            "a.html",
            &["<b id=\"1\">it's</b>"],
            &[("<b", Word), ("\"1\"", Text), ("</b", Word)],
        );
        assert!(language("a.txt").is_none() && language("rs").is_some());
    }

    /// Every ending must lead somewhere, and time grows with the length only.
    #[test]
    fn nothing_makes_it_slow() {
        let begun = std::time::Instant::now();
        for bad in ["\"", "'", "/*", "\\\"", "<", "`", "#", "a", "é/", "'\\"] {
            let text = bad.repeat(1_000_000 / bad.len());
            // The reader before it breaks long lines like this.
            let lines: Vec<_> = text
                .as_bytes()
                .chunks(2000)
                .map(String::from_utf8_lossy)
                .collect();
            let text = lines.join("\n");
            for name in ["a.rs", "a.js", "a.sql", "a.html", "a.md"] {
                Lexer::new(language(name).unwrap()).read(&text);
            }
        }
        assert!(begun.elapsed().as_secs() < 60);
    }
}
