//! Where the language model joins in: documents that the rules can't place are read by the worker
//! in its box, and the helper of `classify`, in another, says which of the user's folders the text
//! is most like. If the user turned it on, LM Studio or llama.cpp is asked about those that are
//! still open. Each only ever chooses one of the folders, and the review window shows it as a suggestion.
use crate::{language, review::Going};
use classify::{
    accept, describe,
    local::{self, Door, Local},
    model::{stand, Stand},
    Helper, Trouble, LEAD, MOST_TEXT,
};
use organizer::{sample::needs_reading, Category, Drive, Item, Note, Pick, Reason, Takes};
use std::{
    ffi::OsStr,
    fs::File,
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

/// The local model program, and its model.
pub type Which = (Door, String);

/// What it may use besides our own model.
pub struct With<'a> {
    /// Documents the user has sorted on this drive. They serve as examples.
    pub lessons: &'a [ops::Lesson],
    /// If it is to be asked.
    pub local: Option<Which>,
}

enum State {
    /// The model is not on this computer.
    Absent,
    Works(Helper),
    /// Broke off. The next text gets a new one.
    Broken,
    /// No more tries.
    Over(Trouble),
}

/// Folders for other kinds of files are none for documents.
pub fn takes_documents(c: &Category) -> bool {
    matches!(c.takes, None | Some(Takes::Documents))
}

/// Calls `one` with all numbers below `n`, on some threads. Ends early if `stop` says so.
fn each(n: usize, stop: &(dyn Fn() -> bool + Sync), one: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    let work = || loop {
        match next.fetch_add(1, Relaxed) {
            i if i < n && !stop() => one(i),
            _ => return,
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2).min(4));
    std::thread::scope(|s| (0..threads).for_each(|_| drop(s.spawn(work))));
}

/// Changes picks for documents where a language model has an answer. Without one nothing happens.
/// Says why it could not help, if so. Only an end by the user is an error. Blocks for long.
pub fn add(
    drive: &Drive,
    cats: &[Category],
    groups: &[Vec<Item>],
    picks: &mut [Pick],
    with: With,
    worker: &Path,
    going: &Going,
) -> io::Result<Option<String>> {
    let With { lessons, local } = with;
    let model = language::folder();
    let open: Vec<_> = cats.iter().filter(|c| takes_documents(c)).collect();
    // The user has put it there.
    let placed = |g: &[Item]| {
        let mut all = g.iter();
        all.any(|i| open.iter().any(|c| i.path.starts_with(&c.folder)))
    };
    let asked = (0..groups.len()).filter(|i| needs_reading(&picks[*i]) && !placed(&groups[*i]));
    let asked: Vec<_> = asked.collect();
    // Between fewer than two there is nothing to choose.
    if open.len() < 2 || asked.is_empty() {
        return Ok(None);
    }
    let ready = stand(&model) == Stand::Ready;
    if !ready && local.is_none() {
        return Ok(None);
    }
    let about: Vec<_> = open.iter().map(|c| meant(c)).collect();
    let stop = || going.stop.load(Relaxed);
    let examples = Mutex::new(vec![]);
    going.all.fetch_add(lessons.len(), Relaxed);
    each(lessons.len(), &stop, |i| {
        let (path, folder) = &lessons[i];
        // Moved away or deleted since then: it says nothing any more.
        let text = |c| Some((c, example(drive, path, worker, &stop)?));
        let c = open.iter().position(|c| c.folder == *folder);
        if let Some(e) = c.and_then(text) {
            let mut all = examples.lock().unwrap_or_else(PoisonError::into_inner);
            all.push(e);
        }
        going.seen.fetch_add(1, Relaxed);
    });
    let examples = examples.into_inner();
    let examples = examples.unwrap_or_else(PoisonError::into_inner);
    let start = || {
        let program = classify::beside().unwrap_or_default();
        Helper::start(&program, &model, &about, &examples, &stop)
    };
    let begin = || start().map_or_else(State::Over, State::Works);
    let state = if ready { begin() } else { State::Absent };
    let program = local.as_ref().map_or("", |(d, _)| local::name(d.at));
    let local = local.map(|(door, model)| {
        let mut l = Local::start(door, &model, &about, &stop)?;
        l.teach(&examples);
        Ok(l)
    });
    if stop() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if !matches!(state, State::Works(_)) && !matches!(local, Some(Ok(_))) {
        return Ok(silent(&state, program, &local));
    }
    let (state, local) = (Mutex::new(state), Mutex::new(local));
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
    let odd = AtomicUsize::new(0);
    let ask_local = |name: &OsStr, folder: &OsStr, text: &str| {
        // One question at a time, however many threads there are.
        let mut now = local.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(Ok(o)) = &*now else {
            return None;
        };
        match o.ask(
            &name.to_string_lossy(),
            &folder.to_string_lossy(),
            text,
            &stop,
        ) {
            Ok(c) => c,
            // It can be this one text, such as one too long for the model.
            Err(local::Trouble::Odd | local::Trouble::NoEnd | local::Trouble::Refused(_))
                if odd.fetch_add(1, Relaxed) + 1 < TRIES =>
            {
                None
            }
            Err(e) => {
                *now = Some(Err(e));
                None
            }
        }
    };
    let found = Mutex::new(vec![]);
    each(asked.len(), &stop, |n| {
        let i = asked[n];
        let odd = picks[i] == Pick::NotSure(Note::NoRule);
        let mut texts = groups[i]
            .iter()
            .filter_map(|f| Some((f, read(drive, f, worker, odd, &stop)?)));
        let choice = texts.next().and_then(|(f, text)| {
            let name = f.path.file_name().unwrap_or_default();
            let folder = f.path.parent().and_then(Path::file_name);
            let folder = folder.unwrap_or_default();
            match ask(&describe(name, folder, &text)) {
                Some(c) => Some((i, c, Reason::Contents)),
                None => Some((i, ask_local(name, folder, &text)?, Reason::Local)),
            }
        });
        if let Some(c) = choice {
            let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
            found.push(c);
        }
        going.seen.fetch_add(1, Relaxed);
    });
    if stop() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    for (i, c, why) in found.into_inner().unwrap_or_else(PoisonError::into_inner) {
        let to = cats.iter().position(|x| x.folder == open[c].folder);
        match (to, &picks[i]) {
            // The rules said the same, and can say why.
            (Some(to), Pick::To(p, _)) if p.category == to => {}
            (Some(to), _) => picks[i] = Pick::To(to.into(), why),
            (None, _) => {}
        }
    }
    let state = state.into_inner().unwrap_or_else(PoisonError::into_inner);
    let local = local.into_inner().unwrap_or_else(PoisonError::into_inner);
    Ok(silent(&state, program, &local))
}

/// Why one of them, or both, did not help to the end.
fn silent(
    state: &State,
    program: &str,
    local: &Option<Result<Local, local::Trouble>>,
) -> Option<String> {
    let mut why = vec![];
    if let State::Over(e) = state {
        why.push(format!("The language model could not help: {e}."));
    }
    if let Some(Err(e)) = local {
        let more = match e {
            local::Trouble::WantsKey(_) => " Enter it under “Language model for sorting”.",
            _ => "",
        };
        why.push(format!("{program} could not help: {e}.{more}"));
    }
    (!why.is_empty()).then(|| why.join("\n"))
}

/// What a language model is told about a folder.
fn meant(c: &Category) -> String {
    let name = c.folder.file_name().unwrap_or_default().to_string_lossy();
    match c.about.is_empty() {
        true => name.into(),
        false => format!("{name}: {}", c.about),
    }
}

/// The beginning of its text, if it has any. By its name alone the helper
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
    words(worker, file, stop)
}

/// The beginning of its text, if it has any.
fn words(worker: &Path, file: File, stop: &dyn Fn() -> bool) -> Option<String> {
    let (text, _) = worker::text(worker, file, MOST_TEXT as u32 / 2, stop).ok()?;
    Some(text).filter(|t| !t.trim().is_empty())
}

/// The same about a document the user has sorted. The folder it is in now is left out: the files
/// it is compared with are not in there.
fn example(drive: &Drive, path: &Path, worker: &Path, stop: &dyn Fn() -> bool) -> Option<String> {
    let text = words(worker, drive.open_file(path).ok()??, stop)?;
    Some(describe(path.file_name()?, "".as_ref(), &text))
}
