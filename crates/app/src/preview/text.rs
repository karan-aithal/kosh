//! Reads text files piece by piece, so that the size of a file does not matter. Finds out how the
//! letters are stored, and shows what would be invisible.
use super::colour::{language, Kind, Lexer};
use encoding_rs::{Decoder, Encoding, UTF_16BE, UTF_16LE, UTF_8, WINDOWS_1252};
use std::{
    io::{self, Read, Seek, SeekFrom},
    ops::Range,
};

/// Bytes read at a time.
pub const PIECE: usize = 64 << 10;
/// Of a longer file only so much is shown from either end.
pub const MOST: u64 = 8 << 20;
/// Larger files get no colours.
const COLOURS: u64 = 1 << 20;
/// Characters. A longer line goes on in the next: one of a few megabytes would stop the window.
const LINE: usize = 2000;

pub trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}

/// Some whole lines.
#[derive(Debug, Default)]
pub struct Piece {
    pub text: String,
    /// What to colour, in characters.
    pub colours: Vec<(Range<u32>, Kind)>,
    /// The number of each line. 0: it goes on from the one before, or nobody knows.
    pub numbers: Vec<u32>,
}

pub struct Reader {
    from: Box<dyn Source>,
    pub size: u64,
    /// Bytes read.
    pub read: u64,
    pub encoding: &'static Encoding,
    decoder: Decoder,
    lexer: Option<Lexer>,
    /// Of the line that is being put together. 0 if it is not known.
    number: u32,
    /// The next line of the piece is still the same one of the file.
    goes_on: bool,
    /// The start of a line whose end has not been read, and its characters.
    open: String,
    column: usize,
    after_return: bool,
    pub done: bool,
}

/// How the letters are stored. `None`: this is no text.
pub fn guess(head: &[u8], all: bool) -> Option<&'static Encoding> {
    if let Some((e, _)) = Encoding::for_bom(head) {
        return Some(e);
    }
    if head.contains(&0) {
        let zeros = |from: usize| {
            let these = head.iter().skip(from).step_by(2);
            these.filter(|b| **b == 0).count() * 10 / (head.len() / 2).max(1)
        };
        return match (zeros(0), zeros(1)) {
            (0, 4..) => Some(UTF_16LE),
            (4.., 0) => Some(UTF_16BE),
            _ => None,
        };
    }
    let utf8 = match std::str::from_utf8(head) {
        Ok(_) => true,
        // Cut in the middle of a letter.
        Err(e) => e.error_len().is_none() && !all,
    };
    let odd = |b: &&u8| matches!(b, 0..=8 | 14..=26 | 28..=31 | 127);
    let odd = head.iter().filter(odd).count();
    match utf8 {
        _ if odd * 20 > head.len() => None,
        true => Some(UTF_8),
        false => Some(WINDOWS_1252),
    }
}

/// Reads as much as fits, unless the end comes first.
fn fill(from: &mut dyn Source, most: usize) -> io::Result<Vec<u8>> {
    let mut b = vec![];
    from.take(most as u64).read_to_end(&mut b)?;
    Ok(b)
}

impl Reader {
    /// `None` if it is no text. `name` is only for the colours.
    pub fn new(mut from: Box<dyn Source>, size: u64, name: &str) -> io::Result<Option<Reader>> {
        let head = fill(&mut *from, PIECE)?;
        let Some(encoding) = guess(&head, head.len() < PIECE) else {
            return Ok(None);
        };
        from.rewind()?;
        let language = language(name).filter(|_| size < COLOURS);
        Ok(Some(Reader {
            from,
            size,
            read: 0,
            encoding,
            decoder: encoding.new_decoder(),
            lexer: language.map(Lexer::new),
            number: 1,
            goes_on: false,
            open: String::new(),
            column: 0,
            after_return: false,
            done: false,
        }))
    }

    /// From here on reads only the last piece of the file.
    pub fn go_to_end(&mut self) -> io::Result<()> {
        // An even number, for letters of two bytes.
        let at = self.size.saturating_sub(PIECE as u64) & !1;
        self.from.seek(SeekFrom::Start(at))?;
        self.decoder = self.encoding.new_decoder_without_bom_handling();
        (self.read, self.number, self.done) = (at, 0, false);
        (self.goes_on, self.column, self.after_return) = (false, 0, false);
        self.open.clear();
        self.lexer = None;
        Ok(())
    }

    /// The next piece. It can be empty while there is more.
    pub fn next(&mut self) -> io::Result<Piece> {
        let from_middle = self.number == 0 && self.read > 0;
        // The end view stops where the file ended when it was opened, even if it grows.
        let bytes = fill(&mut *self.from, PIECE)?;
        self.read += bytes.len() as u64;
        self.done = bytes.len() < PIECE || self.read >= MOST && self.number > 0 || from_middle;
        let mut new = String::new();
        let room = self.decoder.max_utf8_buffer_length(bytes.len());
        new.reserve(room.unwrap_or(PIECE * 4));
        // The whole file was read, so half a letter at its end is a mistake in it.
        let _ = self.decoder.decode_to_string(&bytes, &mut new, self.done);
        let mut from = &new[..];
        if from_middle {
            // Most likely the first line is not whole.
            from = from.split_once('\n').map_or(from, |x| x.1);
        }
        let mut p = Piece::default();
        for c in from.chars() {
            self.take(c, &mut p);
        }
        if self.done && !self.open.is_empty() {
            self.end_line(&mut p, false);
        }
        if let Some(l) = &mut self.lexer {
            p.colours = l.read(&p.text);
        }
        Ok(p)
    }

    fn end_line(&mut self, p: &mut Piece, new_line: bool) {
        p.text.push_str(&self.open);
        self.open.clear();
        self.column = 0;
        p.numbers.push(if self.goes_on { 0 } else { self.number });
        self.goes_on = !new_line;
        if new_line && self.number > 0 {
            self.number = self.number.saturating_add(1);
        }
    }

    fn take(&mut self, c: char, p: &mut Piece) {
        let after_return = std::mem::replace(&mut self.after_return, c == '\r');
        match c {
            '\n' if after_return => return,
            '\n' | '\r' => {
                self.open.push('\n');
                return self.end_line(p, true);
            }
            '\t' => self.open.push('\t'),
            // These end a line for GTK, but not here.
            '\u{2028}' | '\u{2029}' => self.mark(c),
            c if c.is_control() || organizer::hides(c) => self.mark(c),
            c => self.open.push(c),
        }
        self.column += 1;
        if self.column >= LINE {
            self.open.push('\n');
            self.end_line(p, false);
        }
    }

    fn mark(&mut self, c: char) {
        self.open.push_str(&format!("[U+{:04X}]", u32::from(c)));
        self.column += 7;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn open(b: &[u8], name: &str) -> Option<Reader> {
        let from = Box::new(Cursor::new(b.to_vec()));
        Reader::new(from, b.len() as u64, name).unwrap()
    }

    fn all(b: &[u8]) -> Option<(String, Vec<u32>)> {
        let mut r = open(b, "a.c")?;
        let (mut text, mut numbers) = (String::new(), vec![]);
        while !r.done {
            let p = r.next().unwrap();
            assert_eq!(
                p.text.ends_with('\n') || p.text.is_empty(),
                !r.done || p.text.ends_with('\n') || p.text.is_empty()
            );
            text += &p.text;
            numbers.extend(p.numbers);
        }
        Some((text, numbers))
    }

    #[test]
    fn finds_out_how_letters_are_stored() {
        let is = |b: &[u8], want: &str| assert_eq!(all(b).unwrap().0, want);
        is("é\r\nb\rc\n".as_bytes(), "é\nb\nc\n");
        is(b"\xef\xbb\xbfabc", "abc");
        is(b"caf\xe9 \x80", "café €");
        let wide =
            |s: &str, f: fn(u16) -> [u8; 2]| -> Vec<u8> { s.encode_utf16().flat_map(f).collect() };
        is(&wide("\u{feff}abc é", u16::to_le_bytes), "abc é");
        is(&wide("abc é or more", u16::to_be_bytes), "abc é or more");
        is(b"", "");
        for no in [
            &b"\x7fELF\0\0\0\x01\0"[..],
            b"\x01\x02\x03\x04abc",
            &[0; 100],
        ] {
            assert!(all(no).is_none());
        }
        // A letter cut in two by the end of what is looked at first.
        let long = "x".repeat(PIECE - 1) + "é\n";
        assert_eq!(open(long.as_bytes(), "").unwrap().encoding, UTF_8);
        assert!(all(long.as_bytes()).unwrap().0.ends_with("xé\n"));
    }

    #[test]
    fn nothing_hides_and_long_lines_are_broken() {
        let (text, _) = all("a\u{202e}b\u{1b}[1m\u{2028}\tc".as_bytes()).unwrap();
        assert_eq!(text, "a[U+202E]b[U+001B][1m[U+2028]\tc");
        let long = format!("1\n{}\n3\n\n5", "é".repeat(LINE * 2 + 1));
        let (text, numbers) = all(long.as_bytes()).unwrap();
        assert_eq!(numbers, [1, 2, 0, 0, 3, 4, 5]);
        assert_eq!(text.lines().count(), 7);
        assert!(text.lines().all(|l| l.chars().count() <= LINE));
        // Exactly as long as fits.
        let (text, numbers) = all(format!("{}\nb", "a".repeat(LINE)).as_bytes()).unwrap();
        assert_eq!((numbers.len(), text.lines().count()), (3, 3));
    }

    /// Lines for ever, without a drive that would have to hold them.
    struct Endless(u64);
    impl Read for Endless {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            for x in b.iter_mut() {
                *x = if self.0 % 10 == 9 {
                    b'\n'
                } else {
                    b'0' + (self.0 % 10) as u8
                };
                self.0 += 1;
            }
            Ok(b.len())
        }
    }
    impl Seek for Endless {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            if let SeekFrom::Start(n) = to {
                self.0 = n;
            }
            Ok(self.0)
        }
    }

    #[test]
    fn of_a_huge_file_only_parts_are_read() {
        let mut r = Reader::new(Box::new(Endless(0)), 5 << 30, "a.c")
            .unwrap()
            .unwrap();
        let first = r.next().unwrap();
        assert_eq!((r.read, r.done), (PIECE as u64, false));
        assert_eq!(first.numbers[..2], [1, 2]);
        assert!(first.colours.is_empty());
        while !r.done {
            r.next().unwrap();
        }
        assert_eq!(r.read, MOST);
        r.go_to_end().unwrap();
        let last = r.next().unwrap();
        assert!(r.done && last.text.starts_with("012345678\n"));
        assert!(last.numbers.iter().all(|n| *n == 0));
    }
}
