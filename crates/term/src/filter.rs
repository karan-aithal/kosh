//! Looks through what programs write, before the terminal understands it.
//!
//! Anything can end up on a terminal: a file shown with `cat`, a log, the answer of a server. So
//! of the commands with text in them (`ESC ]`, called OSC) only harmless ones pass, and only
//! short ones. Left out are those that read or fill the clipboard, and links, whose text can say
//! something else than where they lead.
const ESC: u8 = 0x1b;
const LONGEST: usize = 1024;
/// Titles, and asking for or changing colours.
const ALLOWED: [&[u8]; 11] = [
    b"0", b"2", b"4", b"10", b"11", b"12", b"104", b"110", b"111", b"112", b"50",
];

#[derive(Default)]
pub struct Filter {
    /// An ESC came last. It is held back until it is clear what follows.
    esc: bool,
    /// The command with text that is being written.
    osc: Option<Vec<u8>>,
}

impl Filter {
    pub fn pass(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        for &b in bytes {
            if let Some(osc) = &mut self.osc {
                match b {
                    0x07 | 0x18 | 0x1a | ESC => {
                        let good = allowed(osc);
                        if good {
                            out.extend([ESC, b']']);
                            out.extend(&*osc);
                        }
                        self.osc = None;
                        if b == ESC {
                            // Ends it by itself, but it is held back like any other.
                            if good {
                                out.push(0x07);
                            }
                            self.esc = true;
                        } else if good || b != 0x07 {
                            out.push(b);
                        }
                    }
                    0..=0x1f => {}
                    _ if osc.len() <= LONGEST => osc.push(b),
                    _ => {}
                }
            } else if self.esc {
                match b {
                    b']' => {
                        self.esc = false;
                        self.osc = Some(vec![]);
                    }
                    ESC => {}
                    0x18 | 0x1a => {
                        self.esc = false;
                        out.push(b);
                    }
                    // Done at once, and the ESC still counts.
                    0..=0x1f | 0x7f => out.push(b),
                    _ => {
                        self.esc = false;
                        out.extend([ESC, b]);
                    }
                }
            } else if b == ESC {
                self.esc = true;
            } else {
                out.push(b);
            }
        }
    }
}

fn allowed(osc: &[u8]) -> bool {
    let kind = osc.split(|&b| b == b';').next().unwrap_or_default();
    osc.len() <= LONGEST && ALLOWED.contains(&kind)
}

/// A title as it can be shown: one line, not long, nothing invisible in it.
pub fn title(text: &str) -> String {
    let odd = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    text.chars().filter(|&c| !odd(c)).take(120).collect()
}

/// Text to paste, without anything that could act as a key. Lines end as the Enter key would.
pub fn paste(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter(|&c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .map(|c| if c == '\n' { '\r' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In one piece and byte by byte must give the same.
    fn through(text: &[u8]) -> Vec<u8> {
        let (mut whole, mut single) = (vec![], vec![]);
        Filter::default().pass(text, &mut whole);
        let mut f = Filter::default();
        for b in text {
            f.pass(&[*b], &mut single);
        }
        assert_eq!(whole, single);
        whole
    }

    #[test]
    fn only_harmless_commands_pass() {
        for same in [
            &b"plain \r\n\ttext \xc3\xa9 \xff"[..],
            b"\x1b[31mred\x1b[m \x1bM \x1b(0",
            b"\x1b]0;a title\x07rest",
            b"\x1b]11;?\x07",
            b"\x1b]2;caf\xc3\xa9\x07",
        ] {
            assert_eq!(through(same), same);
        }
        for (from, to) in [
            (&b"a\x1b]52;c;?\x07b"[..], &b"ab"[..]),
            (b"a\x1b]52;c;aGk=\x1b\\b", b"a\x1b\\b"),
            (b"a\x1b\x1b]52;c;?\x07b", b"ab"),
            (b"a\x1b\n]52;c;?\x07b", b"a\nb"),
            (b"\x1b]8;;http://x\x1b\\y\x1b]8;;\x1b\\", b"\x1b\\y\x1b\\"),
            (b"\x1b]2;t\x1b\\y", b"\x1b]2;t\x07\x1b\\y"),
            (b"\x1b]52;c;?\x1b]0;t\x07", b"\x1b]0;t\x07"),
            (b"\x1b]52;c;?\x18b", b"\x18b"),
            (b"\x1b]2;never ends", b""),
        ] {
            assert_eq!(through(from), to, "{:?}", String::from_utf8_lossy(from));
        }
        let long = [&b"\x1b]2;"[..], &[b'x'; 5000], b"\x07y"].concat();
        assert_eq!(through(&long), b"y");
    }

    #[test]
    fn nothing_odd_in_titles_and_pastes() {
        assert_eq!(title("a\u{202e}b\u{7}c\nd"), "abcd");
        assert_eq!(title(&"x".repeat(999)).len(), 120);
        assert_eq!(paste("a\r\nb\n\tc"), "a\rb\r\tc");
        assert_eq!(paste("x\x1b[201~\u{9b}y\x03\x7f"), "x[201~y");
    }
}
