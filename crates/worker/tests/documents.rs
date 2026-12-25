//! Small documents made here, read by the real worker in its sandbox, and found by a search.
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use worker::Trouble;

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let dir = std::env::temp_dir().join(format!("documents-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Tmp(dir)
    }
    fn zip(&self, name: &str, parts: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(File::create(self.0.join(name)).unwrap());
        for (part, text) in parts {
            let how = zip::write::SimpleFileOptions::default();
            zip.start_file(*part, how).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(file: &Path, most: u32) -> Result<(String, bool), Trouble> {
    let worker = PathBuf::from(env!("CARGO_BIN_EXE_worker"));
    worker::text(&worker, File::open(file).unwrap(), most, &|| false)
}

/// A PDF with one line of text on each page. `None` is a page that no reader understands.
fn pdf(pages: &[Option<&str>]) -> Vec<u8> {
    let (mut out, mut at) = (b"%PDF-1.4\n".to_vec(), vec![]);
    let kids: Vec<_> = (0..pages.len())
        .map(|i| format!("{} 0 R", 4 + 2 * i))
        .collect();
    let mut all = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!(
            "<</Type/Pages/Count {}/Kids[{}]>>",
            pages.len(),
            kids.join(" ")
        ),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    ];
    for (i, page) in pages.iter().enumerate() {
        let size = page.map_or("/x", |_| "[0 0 300 300]");
        let show = format!("BT /F 12 Tf 20 200 Td ({}) Tj ET", page.unwrap_or("lost"));
        let content = 5 + 2 * i;
        all.push(format!(
            "<</Type/Page/Parent 2 0 R/MediaBox {size}/Contents {content} 0 R/Resources<</Font<</F 3 0 R>>>>>>"
        ));
        all.push(format!(
            "<</Length {}>>stream\n{show}\nendstream",
            show.len()
        ));
    }
    for (i, o) in all.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let table = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", all.len() + 1).bytes());
    for a in at {
        out.extend(format!("{a:010} 00000 n \n").bytes());
    }
    let size = all.len() + 1;
    out.extend(format!("trailer<</Size {size}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF").bytes());
    out
}

const WORD: &str = "<w:document><w:p><w:pPr><w:tabs><w:tab/></w:tabs></w:pPr><w:r><w:t>Nee</w:t></w:r>\
    <w:r><w:t>dle &amp; \u{fb01}n&#101;</w:t><w:tab/><w:t>x</w:t></w:r><w:r><w:delText>gone</w:delText></w:r></w:p>\
    <w:p/><mc:Fallback><w:p><w:t>twice</w:t></w:p></mc:Fallback><w:p><w:t>two</w:t></w:p></w:document>";

#[test]
fn text_of_each_kind() {
    let t = Tmp::new("kinds");
    t.zip(
        "a.docx",
        &[
            ("word/document.xml", WORD),
            ("word/header1.xml", "<w:p><w:t>top</w:t></w:p>"),
            ("word/styles.xml", "<w:t>no</w:t>"),
        ],
    );
    t.zip(
        "a.xlsx",
        &[
            (
                "xl/workbook.xml",
                "<sheets><sheet name=\"Q1 &amp; Q2\"/></sheets>",
            ),
            (
                "xl/sharedStrings.xml",
                "<sst><si><t>one</t></si><si><r><t>t</t></r><r><t>wo</t></r></si></sst>",
            ),
            (
                "xl/worksheets/sheet1.xml",
                "<row><c t=\"s\"><v>1</v></c><c><f>1+1</f><v>2</v></c>\
            <c t=\"s\"><v>99</v></c></row><row><c t=\"inlineStr\"><is><t>three</t></is></c></row>",
            ),
        ],
    );
    t.zip(
        "a.pptx",
        &[
            ("ppt/slides/slide10.xml", "<a:p><a:t>ten</a:t></a:p>"),
            (
                "ppt/slides/slide2.xml",
                "<a:p><a:t>t</a:t><a:t>wo</a:t></a:p>",
            ),
            (
                "ppt/notesSlides/notesSlide1.xml",
                "<a:p><a:t>note</a:t></a:p>",
            ),
        ],
    );
    let odf = |kind, body| {
        [
            ("mimetype", kind),
            ("content.xml", body),
            ("styles.xml", "<text:p>foot</text:p>"),
        ]
    };
    t.zip(
        "a.odt",
        &odf(
            "application/vnd.oasis.opendocument.text",
            "<text:tracked-changes><text:p>old</text:p></text:tracked-changes>\
         <text:h>head</text:h><text:p>a<text:s/>b<text:span>c</text:span></text:p>",
        ),
    );
    t.zip("a.ods", &odf("application/vnd.oasis.opendocument.spreadsheet",
        "<office:spreadsheet><table:table table:name=\"S1\"><table:table-row><table:table-cell><text:p>one</text:p>\
         </table:table-cell><table:table-cell><text:p>two</text:p></table:table-cell></table:table-row>\
         </table:table></office:spreadsheet>"));
    t.zip(
        "a.odp",
        &odf(
            "application/vnd.oasis.opendocument.presentation",
            "<draw:page><text:p>slide</text:p></draw:page>",
        ),
    );
    fs::write(
        t.0.join("a.pdf"),
        pdf(&[Some("Hello page"), Some("Second")]),
    )
    .unwrap();
    for (name, want) in [
        ("a.docx", "Needle & fine\tx\ntwo\ntop\n"),
        ("a.xlsx", "Q1 & Q2\ntwo\t2\nthree\n"),
        ("a.pptx", "two\nten\nnote\n"),
        ("a.odt", "head\na bc\nfoot\n"),
        ("a.ods", "S1\none \ttwo\n"),
        ("a.odp", "slide\n"),
        ("a.pdf", "Hello page\nSecond\n"),
    ] {
        assert_eq!(
            text(&t.0.join(name), 1000),
            Ok((want.into(), false)),
            "{name}"
        );
        assert_eq!(
            text(&t.0.join(name), 3),
            Ok((want[..3].into(), true)),
            "{name}"
        );
    }
}

#[test]
fn damaged_locked_and_hostile() {
    let t = Tmp::new("bad");
    let refused = |name: &str, why: &str| {
        assert_eq!(
            text(&t.0.join(name), 1000),
            Err(Trouble::Refused(why.into())),
            "{name}"
        );
    };
    // One page that makes the library give up costs only that page.
    fs::write(
        t.0.join("page.pdf"),
        pdf(&[Some("one"), None, Some("three")]),
    )
    .unwrap();
    assert_eq!(
        text(&t.0.join("page.pdf"), 1000),
        Ok(("one\nthree\n".into(), true))
    );
    fs::write(t.0.join("half.pdf"), &pdf(&[Some("one")])[..60]).unwrap();
    refused("half.pdf", "is damaged");
    t.zip(
        "half.docx",
        &[("word/document.xml", "<w:p><w:t>so far</w:t></w:p><w:p")],
    );
    assert_eq!(
        text(&t.0.join("half.docx"), 1000),
        Ok(("so far\n".into(), true))
    );
    fs::write(t.0.join("zip.docx"), "PK\x03\x04 and nothing").unwrap();
    refused("zip.docx", "is damaged");
    t.zip("other.docx", &[("readme.txt", "x")]);
    refused("other.docx", "is not a document of a known kind");
    fs::write(t.0.join("old.docx"), b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1").unwrap();
    refused(
        "old.docx",
        "has a password, or is from an Office older than 2007",
    );
    t.zip(
        "locked.odt",
        &[
            ("META-INF/manifest.xml", "<manifest:encryption-data/>"),
            ("content.xml", "\u{1}\u{2}"),
        ],
    );
    refused("locked.odt", "is protected with a password");
    // An own entity, made of itself: only the ones of XML itself are known.
    t.zip("laughs.docx", &[("word/document.xml",
        "<!DOCTYPE x [<!ENTITY a \"&a;&a;\"><!ENTITY f SYSTEM \"file:///etc/passwd\">]><w:t>-&a;&f;-</w:t>")]);
    assert_eq!(
        text(&t.0.join("laughs.docx"), 1000),
        Ok(("--\n".into(), false))
    );
    // A few hundred kB that unpack to 40 MB: only as much as was asked for, or an end.
    let much = format!("<w:t>{}</w:t>", "<w:r>aaaaaaaaaa</w:r>".repeat(2_000_000));
    t.zip("bomb.docx", &[("word/document.xml", &much)]);
    assert!(fs::metadata(t.0.join("bomb.docx")).unwrap().len() < 2_000_000);
    assert_eq!(
        text(&t.0.join("bomb.docx"), 1000),
        Ok(("a".repeat(1000), true))
    );
}

#[test]
fn found_by_a_search() {
    // Where the search looks for it: beside the program it is part of.
    let beside = worker::beside().unwrap();
    let _ = fs::remove_file(&beside);
    fs::hard_link(env!("CARGO_BIN_EXE_worker"), &beside).unwrap();
    let t = Tmp::new("search");
    t.zip("letter.DOCX", &[("word/document.xml", WORD)]);
    t.zip("broken.docx", &[("readme.txt", "needle")]);
    fs::write(t.0.join("report.pdf"), pdf(&[Some("a needle here")])).unwrap();
    fs::write(t.0.join("scan.pdf"), pdf(&[Some("")])).unwrap();
    fs::write(t.0.join("other.pdf"), pdf(&[Some("nothing")])).unwrap();
    let q = search::Query {
        text: "needle".into(),
        inside: true,
        ..Default::default()
    };
    let go = AtomicBool::new(false);
    let r = search::find(&t.0, &q, &go, &search::Progress::default(), |_| true).unwrap();
    assert_eq!(
        (r.hits, r.looked, r.not_text, r.skipped),
        (2, 3, 1, 1),
        "{r:?}"
    );
    assert_eq!(r.list[0].1, "is not a document of a known kind");
    let (all, more) = search::lines(&t.0.join("letter.DOCX"), &q, 9, &go).unwrap();
    assert_eq!((all.len(), more), (1, false));
    assert_eq!(
        (all[0].number, all[0].text.as_str()),
        (None, "Needle & fine x")
    );
    assert!(search::lines(&t.0.join("scan.pdf"), &q, 9, &go).is_err());
}

#[test]
fn pages_are_drawn_or_refused() {
    let t = Tmp::new("pages");
    let path = t.0.join("a.pdf");
    let see = |bytes: &[u8], which, side| {
        fs::write(&path, bytes).unwrap();
        let worker = PathBuf::from(env!("CARGO_BIN_EXE_worker"));
        worker::page(&worker, File::open(&path).unwrap(), which, side, &|| false)
    };
    let good = pdf(&[Some("Hello"), Some(""), Some("third")]);
    let dark = |p: &worker::Picture| p.points.chunks(4).filter(|p| p[0] < 100).count();
    let (first, count) = see(&good, 0, 600).unwrap();
    assert_eq!((first.full, first.size, count), ((300, 300), (600, 600), 3));
    assert!(dark(&first) > 50, "letters, though the file brings no font");
    assert_eq!(first.points[..4], [255; 4], "white paper");
    assert_eq!(dark(&see(&good, 1, 600).unwrap().0), 0);
    assert!(matches!(see(&good, 3, 600), Err(Trouble::Refused(_))));
    assert!(see(b"%PDF-1.4 nothing", 0, 600).is_err());
    assert!(see(b"", 0, 600).is_err());

    // Sizes that are none, or enormous, or a line: never more than asked for.
    for size in [
        "0 0 0 0",
        "0 0 1e30 1e30",
        "0 0 999999 1",
        "0 0 -5 1e-9",
        "0 0 300 999999999",
    ] {
        let odd = String::from_utf8(pdf(&[Some("x")])).unwrap();
        let odd = odd.replace("0 0 300 300", size);
        if let Ok((p, _)) = see(odd.as_bytes(), 0, 100) {
            assert!(p.size.0 <= 100 && p.size.1 <= 100, "{size}");
        }
    }
    // Damage anywhere.
    for i in 0..60_usize {
        let mut bad = good.clone();
        for at in (i * 7 % 41..bad.len()).step_by(41 + i * 20) {
            bad[at] = bad[at].wrapping_mul(31).wrapping_add(i as u8 | 1);
        }
        match see(&bad, 0, 100) {
            Ok(_) | Err(Trouble::Refused(_) | Trouble::Crashed) => {}
            Err(e) => panic!("{i}: {e:?}"),
        }
    }
}
