//! Where the language model joins in: documents that the rules can't place are read by the worker
//! in its box, and the helper of `classify`, in another, says which of the user's folders the text
//! is most like. It only ever chooses one of them, and the review window shows it as a suggestion.
use crate::{language, review::Going};
use classify::{
    accept, describe,
    model::{stand, Stand},
    Helper, Trouble, LEAD, MOST_TEXT,
};
use organizer::{sample::needs_reading, Category, Drive, Item, Note, Pick, Reason, Takes};
use std::{
    io,
    os::unix::fs::FileExt,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Mutex, PoisonError,
    },
};

/// When the helper has broken off so many times, it is not started again.
const TRIES: usize = 3;

enum State {
    Works(Helper),
    /// Broke off. The next text gets a new one.
    Broken,
    /// No more tries.
    Over(Trouble),
}

/// Changes picks for documents where the helper is sure enough. Without the model nothing happens.
/// Says why it could not help, if so. Only an end by the user is an error. Blocks for long.
pub fn add(
    drive: &Drive,
    cats: &[Category],
    groups: &[Vec<Item>],
    picks: &mut [Pick],
    worker: &Path,
    going: &Going,
) -> io::Result<Option<String>> {
    let model = language::folder();
    // Folders for other kinds of files are none for documents. Between fewer than two there is
    // nothing to choose.
    let fit = |c: &&Category| matches!(c.takes, None | Some(Takes::Documents));
    let open: Vec<_> = cats.iter().filter(fit).collect();
    // The user has put it there.
    let placed = |g: &[Item]| {
        let mut all = g.iter();
        all.any(|i| open.iter().any(|c| i.path.starts_with(&c.folder)))
    };
    let asked = (0..groups.len()).filter(|i| needs_reading(&picks[*i]) && !placed(&groups[*i]));
    let asked: Vec<_> = asked.collect();
    if open.len() < 2 || asked.is_empty() || stand(&model) != Stand::Ready {
        return Ok(None);
    }
    let about: Vec<_> = open.iter().map(|c| meant(c)).collect();
    let stop = || going.stop.load(Relaxed);
    let start = || {
        let program = classify::beside().unwrap_or_default();
        Helper::start(&program, &model, &about, &stop)
    };
    let begin = || start().map_or_else(State::Over, State::Works);
    let state = match begin() {
        State::Over(Trouble::Stopped) => return Err(io::ErrorKind::Interrupted.into()),
        State::Over(e) => return Ok(Some(silent(&e))),
        works => Mutex::new(works),
    };
    going.all.fetch_add(asked.len(), Relaxed);
    let broken = AtomicUsize::new(0);
    let ask = |text: &str| {
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*state, State::Broken) {
            *state = begin();
        }
        let State::Works(h) = &mut *state else {
            return None;
        };
        match h.ask(text, &stop) {
            Ok(v) => accept(v, open.len(), LEAD),
            Err(e) => {
                // One text may do that, but not every one.
                *state = match broken.fetch_add(1, Relaxed) + 1 < TRIES {
                    true => State::Broken,
                    false => State::Over(e),
                };
                None
            }
        }
    };
    let next = AtomicUsize::new(0);
    let found = Mutex::new(vec![]);
    let work = || loop {
        let Some(i) = asked.get(next.fetch_add(1, Relaxed)).filter(|_| !stop()) else {
            return;
        };
        let odd = picks[*i] == Pick::NotSure(Note::NoRule);
        let mut texts = groups[*i]
            .iter()
            .filter_map(|f| read(drive, f, worker, odd, &stop));
        if let Some(c) = texts.next().and_then(|t| ask(&t)) {
            let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
            found.push((*i, c));
        }
        going.seen.fetch_add(1, Relaxed);
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2).min(4));
    std::thread::scope(|s| (0..threads).for_each(|_| drop(s.spawn(work))));
    if stop() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    for (i, c) in found.into_inner().unwrap_or_else(PoisonError::into_inner) {
        let to = cats.iter().position(|x| x.folder == open[c].folder);
        match (to, &picks[i]) {
            // The rules said the same, and can say why.
            (Some(to), Pick::To(p, _)) if p.category == to => {}
            (Some(to), _) => picks[i] = Pick::To(to.into(), Reason::Contents),
            (None, _) => {}
        }
    }
    let why = match state.into_inner().unwrap_or_else(PoisonError::into_inner) {
        State::Over(e) => Some(silent(&e)),
        _ => None,
    };
    Ok(why)
}

fn silent(why: &Trouble) -> String {
    format!("The language model could not help: {why}.")
}

/// What the helper is told about a folder.
fn meant(c: &Category) -> String {
    let name = c.folder.file_name().unwrap_or_default().to_string_lossy();
    match c.about.is_empty() {
        true => name.into(),
        false => format!("{name}: {}", c.about),
    }
}

/// What the helper is told about a file: nothing if there is no text in it. By its name alone it
/// was wrong nearly every second time. `odd`: nobody knows what it is, so it may be no text.
fn read(
    drive: &Drive,
    item: &Item,
    worker: &Path,
    odd: bool,
    stop: &dyn Fn() -> bool,
) -> Option<String> {
    let file = drive.open_same(item).ok()??;
    if odd {
        // Spares a worker for each of very many files.
        let mut head = [0; 4096];
        let n = file.read_at(&mut head, 0).ok()?;
        if head[..n].contains(&0) {
            return None;
        }
    }
    let (text, _) = worker::text(worker, file, MOST_TEXT as u32 / 2, stop).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    let name = item.path.file_name().unwrap_or_default();
    let folder = item.path.parent().and_then(Path::file_name);
    Some(describe(name, folder.unwrap_or_default(), &text))
}
