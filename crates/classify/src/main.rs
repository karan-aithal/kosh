//! Says which folder a text is most like, inside a sandbox. See the library beside it.
//!
//! The model is a table with 256 numbers for each piece of a word. The mean of the rows for a text
//! says what it is about, and the angle between two of them how alike they are.
use classify::{lock_in, ALIKE, CLOSEST, MOST_EXAMPLES, MOST_FOLDERS, MOST_TEXT, NONE};
use std::{
    error::Error,
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::FileExt,
    process::ExitCode,
};
use tokenizers::{Tokenizer, TruncationParams};

/// Pieces of a text that count. More of them were not tried.
const PIECES: usize = 128;
/// Numbers of one row, at most.
const WIDE: usize = 4096;

type Res<T> = Result<T, Box<dyn Error + Send + Sync>>;

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!("The file manager starts this program by itself.");
        return ExitCode::from(2);
    }
    // Without a word: then the other side knows that it did not start.
    let Ok((table, tokenizer)) = lock_in() else {
        return ExitCode::from(3);
    };
    // The usual message asks for the number of the thread, which the filter forbids.
    std::panic::set_hook(Box::new(|_| {}));
    ExitCode::from(u8::from(serve(table, &tokenizer).is_err()))
}

fn serve(table: &'static File, tokenizer: &[u8]) -> Res<()> {
    let (mut from, mut to) = (io::stdin().lock(), io::stdout().lock());
    let mut say = |what: &[u8]| to.write_all(what).and_then(|()| to.flush());
    say(b"R")?;
    let n = number(&mut from)? as usize;
    if n > MOST_FOLDERS {
        return Err("too many".into());
    }
    let folders = (0..n).map(|_| text(&mut from));
    let folders = folders.collect::<io::Result<Vec<_>>>()?;
    let n = number(&mut from)? as usize;
    if n > MOST_EXAMPLES {
        return Err("too many".into());
    }
    let examples = (0..n).map(|_| Ok((number(&mut from)? as usize, text(&mut from)?)));
    let examples = examples.collect::<io::Result<Vec<_>>>()?;
    let ready = Model::new(table, tokenizer).and_then(|m| {
        let of = folders.iter().map(|f| {
            Ok(Folder {
                about: m.meaning(f)?,
                examples: vec![],
            })
        });
        let mut all = of.collect::<Res<Vec<_>>>()?;
        for (i, text) in &examples {
            let folder = all.get_mut(*i).ok_or("no such folder")?;
            folder.examples.push(m.meaning(text)?);
        }
        Ok((all, m))
    });
    let Ok((folders, model)) = ready else {
        return Ok(say(b"D")?);
    };
    say(b"M")?;
    loop {
        let (category, score) = nearest(&model.meaning(&text(&mut from)?)?, &folders);
        let mut answer = category.to_le_bytes().to_vec();
        answer.extend(score.to_le_bytes());
        say(&answer)?;
    }
}

fn number(from: &mut impl Read) -> io::Result<u32> {
    let mut n = [0; 4];
    from.read_exact(&mut n)?;
    Ok(u32::from_le_bytes(n))
}

fn text(from: &mut impl Read) -> io::Result<String> {
    let len = number(from)? as usize;
    if len > MOST_TEXT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = vec![0; len];
    from.read_exact(&mut text)?;
    String::from_utf8(text).map_err(io::Error::other)
}

struct Folder {
    about: Vec<f32>,
    examples: Vec<Vec<f32>>,
}

/// From -1 to 1.
fn alike(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

impl Folder {
    /// By what is said about it, or by what lies in it: whichever fits better.
    fn fits(&self, text: &[f32]) -> f32 {
        let mut all: Vec<_> = self.examples.iter().map(|e| alike(text, e)).collect();
        all.sort_by(|a, b| b.total_cmp(a));
        let close: f32 = all.iter().take(CLOSEST).sum();
        alike(text, &self.about).max(close / CLOSEST as f32)
    }
}

/// The folder that is most like it, and how far it is ahead of the next one.
fn nearest(text: &[f32], folders: &[Folder]) -> (u32, f32) {
    let (mut best, mut next, mut at) = (ALIKE, f32::NEG_INFINITY, NONE);
    for (i, s) in folders.iter().map(|f| f.fits(text)).enumerate() {
        if s >= best {
            (next, best, at) = (if at == NONE { next } else { best }, s, i as u32);
        } else {
            next = next.max(s);
        }
    }
    // Alone it is ahead of nothing, so that says nothing.
    match next.is_finite() {
        true if at != NONE => (at, (best - next).min(1.0)),
        _ => (NONE, 0.0),
    }
}

struct Model {
    words: Tokenizer,
    table: &'static File,
    /// Where the rows begin.
    start: u64,
    wide: usize,
}

impl Model {
    fn new(table: &'static File, tokenizer: &[u8]) -> Res<Model> {
        let mut words = Tokenizer::from_bytes(tokenizer)?;
        words.with_padding(None);
        words.with_truncation(Some(TruncationParams {
            max_length: PIECES,
            ..TruncationParams::default()
        }))?;
        // The length of a description in JSON, the description, and then the numbers.
        let mut len = [0; 8];
        table.read_exact_at(&mut len, 0)?;
        let len = u64::from_le_bytes(len);
        if len > 1 << 20 {
            return Err("no table".into());
        }
        let mut about = vec![0; len as usize];
        table.read_exact_at(&mut about, 8)?;
        let about: serde_json::Value = serde_json::from_slice(&about)?;
        let rows = &about["embeddings"];
        let at = rows["data_offsets"][0].as_u64().ok_or("no start")?;
        let wide = rows["shape"][1].as_u64().ok_or("no shape")? as usize;
        if rows["dtype"] != "F32" || wide == 0 || wide > WIDE {
            return Err("other numbers".into());
        }
        Ok(Model {
            words,
            table,
            start: 8 + len + at,
            wide,
        })
    }

    /// As long as 1, or all zero if there are no words in it.
    fn meaning(&self, text: &str) -> Res<Vec<f32>> {
        let mut sum = vec![0.0_f32; self.wide];
        let mut row = vec![0; self.wide * 4];
        for id in self.words.encode(text, false)?.get_ids() {
            let at = self.start + u64::from(*id) * row.len() as u64;
            self.table.read_exact_at(&mut row, at)?;
            for (s, b) in sum.iter_mut().zip(row.as_chunks().0) {
                *s += f32::from_le_bytes(*b);
            }
        }
        let long = sum.iter().map(|s| s * s).sum::<f32>().sqrt();
        if long > 0.0 {
            sum.iter_mut().for_each(|s| *s /= long);
        }
        Ok(sum)
    }
}
