//! Names as people see them. A name can hold characters that turn its text round or can't be seen,
//! so that `photo<turn>gpj.exe` looks like a picture. They are written out here.
use std::ffi::OsStr;

/// Turns the direction of the text round, or can't be seen at all.
pub fn hides(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}'
        | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}'
        | '\u{3164}' | '\u{feff}' | '\u{ffa0}')
}

fn write_out(text: &str, odd: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match odd(c) {
            true => out.push_str(&format!("[U+{:04X}]", u32::from(c))),
            false => out.push(c),
        }
    }
    out
}

/// The name of a file, or a path.
pub fn visible(name: impl AsRef<OsStr>) -> String {
    write_out(&name.as_ref().to_string_lossy(), |c| {
        c.is_control() || hides(c)
    })
}

/// A message with names in it. Its own line ends stay.
pub fn plain(message: &str) -> String {
    write_out(message, |c| c != '\n' && (c.is_control() || hides(c)))
}

#[test]
fn nothing_hides_in_a_name() {
    assert_eq!(visible("a\u{202e}gpj.exe"), "a[U+202E]gpj.exe");
    assert_eq!(visible("a\nb"), "a[U+000A]b");
    assert_eq!(
        visible("été 請求書 👨\u{200d}👩.pdf"),
        "été 請求書 👨\u{200d}👩.pdf"
    );
    assert_eq!(plain("“a\u{2067}b”\nc\td"), "“a[U+2067]b”\nc[U+0009]d");
}
