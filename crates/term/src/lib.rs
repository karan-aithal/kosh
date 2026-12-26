//! A shell behind a terminal, without anything of the window.
//!
//! One thread owns all of it: the shell, what is on the screen, and the lines above it. The
//! window sends it `Do`s and gets finished pictures, `Screen`, so it never waits for a program
//! that writes a lot. What programs write is not trusted: see `filter`.
mod filter;
mod go;
mod keys;
mod link;
mod run;
mod screen;

pub use go::start_in;
pub use keys::{Button, Key, Mods, Mouse, Move};
pub use link::Line;
pub use screen::{Colour, Cursor, Palette, Run, Screen, Shape};

use rustix::{event, fd::OwnedFd};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{mpsc, Arc},
};

/// Lines kept above the screen.
pub const HISTORY: usize = 10_000;

/// Takes an answer, on the thread of the terminal.
pub type Tell<T> = Box<dyn FnOnce(T) + Send>;

pub enum Do {
    Key(Key, Mods),
    /// Typed text, from the keyboard or an input method.
    Type(String),
    /// Text from the clipboard. Control characters are taken out of it.
    Paste(String),
    Size {
        cols: u16,
        rows: u16,
    },
    Colours(Box<Palette>),
    Focus(bool),
    /// Lines, up is above zero. For a program that uses the whole screen it becomes keys, or a report
    /// if that program asked for the mouse.
    Wheel(i32, Mouse),
    /// Moves the view by lines, up is above zero.
    Scroll(i32),
    /// Shows the lines that lie this far above the end.
    ScrollTo(usize),
    /// For a program that asked for the mouse.
    Mouse(Mouse),
    /// Starts to mark text: 1 for letters, 2 for words, 3 for lines.
    Mark {
        clicks: u32,
        at: At,
    },
    MarkTo(At),
    /// The marked text, empty if there is none.
    Copy(Tell<String>),
    /// Looks for a text, on the screen and in the lines above, marks it and shows it. Answers
    /// whether there is any.
    Find(String, Find, Tell<bool>),
    /// The text around a place, to see what it names.
    Line(At, Tell<Line>),
    /// The program that runs in the shell now. None if the shell waits for a command.
    Busy(Tell<Option<String>>),
    /// Takes the shell to a folder. Answers why not, if it can't: nothing was typed then.
    Go(PathBuf, Tell<Result<(), String>>),
    /// The last picture was drawn: send the next as soon as something changes.
    Next,
}

/// Where to look first. After the last one it goes on from the other end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Find {
    /// At what is marked, or before it: the text has changed. From the end if nothing is marked.
    Here,
    Older,
    Newer,
}

/// A place on the screen. `right` is the right half of the cell.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct At {
    pub col: usize,
    pub row: usize,
    pub right: bool,
}

pub enum Said {
    Screen(Screen),
    /// `ssh` has lost the server. What is on the screen can still be read; nothing else comes.
    Lost,
    /// The shell has ended, with a reason if it never started.
    Ended(Option<String>),
}

pub struct Start {
    /// The full path of the shell.
    pub shell: PathBuf,
    pub args: Vec<OsString>,
    /// The server, if the shell is an `ssh` to one. What runs there can't be seen from here.
    pub far: Option<String>,
    pub folder: PathBuf,
    /// Used if `folder` cannot be opened.
    pub home: PathBuf,
    pub cols: u16,
    pub rows: u16,
    pub colours: Palette,
}

/// Dropping it closes the terminal, which tells the shell and its programs to end.
pub struct Shell {
    to: Option<mpsc::Sender<Do>>,
    wake: Arc<OwnedFd>,
}

impl Shell {
    pub fn open(start: Start, said: impl Fn(Said) + Send + 'static) -> std::io::Result<Self> {
        use event::EventfdFlags as F;
        let wake = Arc::new(event::eventfd(0, F::CLOEXEC | F::NONBLOCK)?);
        let (to, orders) = mpsc::channel();
        let ear = wake.clone();
        std::thread::Builder::new()
            .name("terminal".into())
            .spawn(move || {
                let end = run::run(start, &orders, &ear, &said);
                said(Said::Ended(end.err().map(|e| e.to_string())));
            })?;
        Ok(Self { to: Some(to), wake })
    }

    pub fn send(&self, what: Do) {
        // An error only says that the shell has ended, which `Said::Ended` tells.
        if let Some(to) = &self.to {
            let _ = to.send(what);
        }
        self.wake();
    }

    fn wake(&self) {
        let _ = rustix::io::write(&*self.wake, &1u64.to_ne_bytes());
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.to = None;
        self.wake();
    }
}
