//! Text out of PDF and Office files. Runs only inside the sandbox: what is wrong or hostile in
//! a file may end this program, and nothing else.
use pdf_extract::{ConvertToFmt, Document, MediaBox, OutputDev, OutputError, PlainTextOutput};
use quick_xml::{
    events::{BytesStart, Event},
    XmlVersion,
};
use std::{
    cell::RefCell,
    fmt,
    io::{BufRead, BufReader, Cursor},
    panic::{catch_unwind, AssertUnwindSafe},
};
use worker::Answer;

type Zip = zip::ZipArchive<Cursor<Vec<u8>>>;

const DAMAGED: &str = "is damaged";
const PASSWORD: &str = "is protected with a password";
/// The first bytes of Office files before 2007, and of newer ones with a password.
const OLD_OFFICE: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";

pub fn text(file: Vec<u8>, most: usize) -> Answer {
    // Some programs put a few bytes before the start of a PDF.
    let start = &file[..file.len().min(1024)];
    if start.windows(5).any(|w| w == b"%PDF-") {
        return pdf(&file, most);
    }
    if file.starts_with(b"PK") {
        return office(file, most);
    }
    if file.starts_with(OLD_OFFICE) {
        return Err("has a password, or is from an Office older than 2007".into());
    }
    let text = String::from_utf8(file).map_err(|_| "is not the document its name says")?;
    let end = text.floor_char_boundary(most);
    Ok((text.as_bytes()[..end].to_vec(), end < text.len()))
}

/// The text so far. Never a blank line, no control characters, no letters that only look like
/// others: they would be in the way of finding.
struct Out {
    text: String,
    most: usize,
    /// Some of the text is missing.
    cut: bool,
}

impl Out {
    fn new(most: usize) -> Out {
        Out {
            text: String::new(),
            most,
            cut: false,
        }
    }

    fn full(&self) -> bool {
        self.text.len() > self.most
    }

    fn push(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                // One letter in print, but typed as two or three.
                'ﬀ' => self.text.push_str("ff"),
                'ﬁ' => self.text.push_str("fi"),
                'ﬂ' => self.text.push_str("fl"),
                'ﬃ' => self.text.push_str("ffi"),
                'ﬄ' => self.text.push_str("ffl"),
                'ﬅ' | 'ﬆ' => self.text.push_str("st"),
                // Marks where a word may be broken.
                '\u{ad}' => {}
                '\u{a0}' => self.text.push(' '),
                c if c.is_control() => self.text.push(' '),
                c => self.text.push(c),
            }
        }
    }

    /// Between the cells of a table.
    fn tab(&mut self) {
        self.text.push('\t');
    }

    fn line(&mut self) {
        let end = self.text.trim_end_matches([' ', '\t']).len();
        self.text.truncate(end);
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }

    fn answer(mut self) -> Answer {
        if self.text.trim().is_empty() && self.cut {
            return Err(DAMAGED.into());
        }
        self.cut |= self.full();
        let end = self.text.floor_char_boundary(self.most);
        self.text.truncate(end);
        Ok((self.text.into_bytes(), self.cut))
    }
}

// PDF

struct Writer<'a>(&'a RefCell<Out>);
impl fmt::Write for Writer<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut out = self.0.borrow_mut();
        match s {
            "\n" => out.line(),
            s => out.push(s),
        }
        // Ends the reading.
        if out.full() {
            return Err(fmt::Error);
        }
        Ok(())
    }
}
impl ConvertToFmt for Writer<'_> {
    type Writer = Self;
    fn convert(self) -> Self {
        self
    }
}

/// The library's own plain text, but it knows how far it came.
struct Pages<'a> {
    plain: PlainTextOutput<Writer<'a>>,
    out: &'a RefCell<Out>,
    page: u32,
}
type Done = Result<(), OutputError>;
impl OutputDev for Pages<'_> {
    fn begin_page(&mut self, page: u32, m: &MediaBox, a: Option<(f64, f64, f64, f64)>) -> Done {
        self.page = page;
        self.plain.begin_page(page, m, a)
    }
    fn end_page(&mut self) -> Done {
        self.out.borrow_mut().line();
        self.plain.end_page()
    }
    fn output_character(
        &mut self,
        at: &pdf_extract::Transform,
        width: f64,
        spacing: f64,
        size: f64,
        c: &str,
    ) -> Done {
        // A letter the library has no meaning for, as in some Japanese files.
        self.out.borrow_mut().cut |= c.is_empty();
        self.plain.output_character(at, width, spacing, size, c)
    }
    fn begin_word(&mut self) -> Done {
        self.plain.begin_word()
    }
    fn end_word(&mut self) -> Done {
        self.plain.end_word()
    }
    fn end_line(&mut self) -> Done {
        self.plain.end_line()
    }
}

/// The library gives up on a file, by an error or a panic, over one odd font. Then only that
/// page is missing.
fn pdf(file: &[u8], most: usize) -> Answer {
    let mut doc = match catch_unwind(|| Document::load_mem(file)) {
        Ok(Ok(doc)) => doc,
        Ok(Err(pdf_extract::Error::Decryption(_) | pdf_extract::Error::InvalidPassword)) => {
            return Err(PASSWORD.into())
        }
        _ => return Err(DAMAGED.into()),
    };
    // Many can be read by all and only forbid printing; the password for that is empty.
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        return Err(PASSWORD.into());
    }
    let out = RefCell::new(Out::new(most));
    let mut pages = Pages {
        plain: PlainTextOutput::new(Writer(&out)),
        out: &out,
        page: 0,
    };
    let all = catch_unwind(AssertUnwindSafe(|| {
        pdf_extract::output_doc(&doc, &mut pages)
    }));
    if !matches!(all, Ok(Ok(()))) && !out.borrow().full() {
        out.borrow_mut().cut = true;
        let numbers = catch_unwind(AssertUnwindSafe(|| doc.get_pages())).unwrap_or_default();
        // ponytail: goes through the list of pages once more for each page; the time limit
        // holds for damaged files with very many.
        for (page, _) in numbers.range(pages.page + 1..) {
            out.borrow_mut().line();
            let one = || pdf_extract::output_doc_page(&doc, &mut pages, *page);
            let _ = catch_unwind(AssertUnwindSafe(one));
            if out.borrow().full() {
                break;
            }
        }
    }
    out.into_inner().answer()
}

// Office

fn office(file: Vec<u8>, most: usize) -> Answer {
    let mut zip = Zip::new(Cursor::new(file)).map_err(|_| DAMAGED)?;
    let mut names: Vec<String> = zip
        .file_names()
        .filter_map(|n| Some(n.ok()?.into_owned()))
        .collect();
    // "slide2" before "slide10".
    names.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
    // The XML files that start like this, but not those in folders below.
    let parts = |starts: &[&str]| -> Vec<String> {
        let rest = |n: &str, s: &str| Some(n.strip_prefix(s)?.strip_suffix(".xml")?.contains('/'));
        let is = |n: &&String| starts.iter().any(|s| rest(n, s) == Some(false));
        names.iter().filter(is).cloned().collect()
    };
    let has = |start: &str| names.iter().any(|n| n.starts_with(start));
    let mut out = Out::new(most);
    if has("word/") {
        flow(&mut zip, &mut out, &parts(&["word/document"]), &["t"]);
        let more = [
            "word/header",
            "word/footer",
            "word/footnotes",
            "word/endnotes",
            "word/comments",
            "word/diagrams/data",
        ];
        flow(&mut zip, &mut out, &parts(&more), &["t"]);
    } else if has("ppt/") {
        for start in ["ppt/slides/", "ppt/notesSlides/", "ppt/diagrams/data"] {
            flow(&mut zip, &mut out, &parts(&[start]), &["t"]);
        }
        // The only text there that is not in a `t`.
        flow(&mut zip, &mut out, &parts(&["ppt/comments/"]), &["text"]);
    } else if has("xl/") {
        sheets(&mut zip, &mut out, &parts);
        let more = ["xl/comments", "xl/drawings/drawing", "xl/diagrams/data"];
        flow(&mut zip, &mut out, &parts(&more), &["t"]);
    } else if has("content.xml") || has("styles.xml") {
        // With a password the parts are there, but scrambled.
        if holds(&mut zip, "META-INF/manifest.xml", b"encryption-data") {
            return Err(PASSWORD.into());
        }
        flow(&mut zip, &mut out, &["content.xml".into()], &["p", "h"]);
        // Headers and footers. In sheets these say "Page 1" in every file.
        if holds(&mut zip, "mimetype", b"opendocument.text") {
            flow(&mut zip, &mut out, &["styles.xml".into()], &["p", "h"]);
        }
    } else {
        return Err("is not a document of a known kind".into());
    }
    out.answer()
}

fn holds(zip: &mut Zip, name: &str, what: &[u8]) -> bool {
    use std::io::Read;
    let Ok(part) = zip.by_name(name) else {
        return false;
    };
    let mut all = vec![];
    // What is asked for is in short parts.
    part.take(1 << 20).read_to_end(&mut all).is_ok() && all.windows(what.len()).any(|w| w == what)
}

/// What comes out of the XML, as far as it matters here.
enum Bit<'a> {
    Start(&'a str, &'a BytesStart<'a>),
    End(&'a str),
    Text(&'a str),
}

/// Not part of what is read: a second version of a picture's text for old programs, how
/// paragraphs look, deleted text, how a word is pronounced.
const PASSED: [&str; 5] = ["Fallback", "pPr", "rPr", "tracked-changes", "rPh"];

/// Goes through one part, as it is unpacked. A part that is not there is no trouble.
fn xml(zip: &mut Zip, name: &str, out: &mut Out, mut each: impl FnMut(&mut Out, Bit)) {
    if zip.index_for_name(name).is_none() {
        return;
    }
    let whole = match zip.by_name(name) {
        Ok(part) => read(BufReader::new(part), out, &mut each),
        Err(_) => None,
    };
    out.cut |= whole.is_none();
}

/// `None` if it could not be read to its end.
fn read(from: impl BufRead, out: &mut Out, each: &mut impl FnMut(&mut Out, Bit)) -> Option<()> {
    let mut reader = quick_xml::Reader::from_reader(from);
    reader.config_mut().expand_empty_elements = true;
    let (mut buf, mut passed) = (vec![], 0usize);
    while !out.full() {
        buf.clear();
        match reader.read_event_into(&mut buf).ok()? {
            Event::Start(e) => {
                let name = e.local_name();
                if passed > 0 || PASSED.contains(&name.as_ref()) {
                    passed += 1;
                } else {
                    each(out, Bit::Start(name.as_ref(), &e));
                }
            }
            Event::End(_) if passed > 0 => passed -= 1,
            Event::End(e) => each(out, Bit::End(e.local_name().as_ref())),
            Event::Eof => break,
            _ if passed > 0 => {}
            Event::Text(t) => each(out, Bit::Text(&t)),
            Event::CData(t) => each(out, Bit::Text(&t)),
            Event::GeneralRef(r) => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    each(out, Bit::Text(c.encode_utf8(&mut [0; 4])));
                } else if let Some(t) = quick_xml::escape::resolve_xml_entity(&r) {
                    each(out, Bit::Text(t));
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn value(e: &BytesStart, name: &str) -> Option<String> {
    let mut all = e.attributes().flatten();
    let a = all.find(|a| a.key.local_name().as_ref() == name)?;
    let value = a.normalized_value(XmlVersion::Implicit1_0).ok()?;
    Some(value.into_owned())
}

/// Text in paragraphs, a line for each; in OpenDocument sheets, a line for each row.
/// `inside` are the elements that hold text; all else is about the document.
fn flow(zip: &mut Zip, out: &mut Out, parts: &[String], inside: &[&str]) {
    for part in parts {
        let (mut deep, mut sheet) = (0usize, false);
        xml(zip, part, out, |out, bit| match bit {
            Bit::Start(name, e) => {
                deep += usize::from(inside.contains(&name));
                match name {
                    "spreadsheet" => sheet = true,
                    "table" if sheet => {
                        out.push(&value(e, "name").unwrap_or_default());
                        out.line();
                    }
                    "tab" => out.tab(),
                    "br" | "cr" | "line-break" => out.line(),
                    "s" if deep > 0 => out.push(" "),
                    _ => {}
                }
            }
            Bit::End(name) => {
                deep = deep.saturating_sub(usize::from(inside.contains(&name)));
                match name {
                    "p" | "h" if sheet => out.push(" "),
                    "table-cell" if sheet => out.tab(),
                    "p" | "h" | "text" | "table-row" => out.line(),
                    _ => {}
                }
            }
            Bit::Text(t) if deep > 0 => out.push(t),
            Bit::Text(_) => {}
        });
        out.line();
    }
}

/// Excel keeps each text once, in a list, and the cells have its number.
fn sheets(zip: &mut Zip, out: &mut Out, parts: &dyn Fn(&[&str]) -> Vec<String>) {
    for part in parts(&["xl/workbook"]) {
        xml(zip, &part, out, |out, bit| {
            if let Bit::Start("sheet", e) = bit {
                out.push(&value(e, "name").unwrap_or_default());
                out.line();
            }
        });
    }
    let (mut list, mut one, mut on) = (vec![], String::new(), false);
    for part in parts(&["xl/sharedStrings"]) {
        xml(zip, &part, out, |_, bit| match bit {
            Bit::Start("t", _) => on = true,
            Bit::End("t") => on = false,
            Bit::End("si") => list.push(std::mem::take(&mut one)),
            Bit::Text(t) if on => one.push_str(t),
            _ => {}
        });
    }
    for part in parts(&["xl/worksheets/"]) {
        let (mut cell, mut shared, mut on) = (String::new(), false, false);
        xml(zip, &part, out, |out, bit| match bit {
            Bit::Start("c", e) => shared = value(e, "t").as_deref() == Some("s"),
            Bit::Start("v" | "t", _) => on = true,
            Bit::End("v" | "t") => on = false,
            Bit::Text(t) if on => cell.push_str(t),
            Bit::End("c") => {
                let known = |n: usize| list.get(n).map_or("", String::as_str);
                match shared {
                    true => out.push(cell.trim().parse().map_or("", known)),
                    false => out.push(&cell),
                }
                out.tab();
                cell.clear();
            }
            Bit::End("row") => out.line(),
            _ => {}
        });
        out.line();
    }
}
