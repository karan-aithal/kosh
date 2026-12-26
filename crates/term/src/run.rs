//! The thread of one terminal.
use crate::{filter, go, screen, At, Button, Do, Find, Key, Line, Mods, Mouse, Move, Said, Start};
use alacritty_terminal::{
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    index::{self, Boundary, Column, Direction, Point, Side},
    selection::{Selection, SelectionType},
    term::{cell::Flags, search::RegexSearch, viewport_to_point, Config, Osc52, TermMode},
    vte::ansi::{Processor, Rgb},
    Term,
};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fd::OwnedFd,
    io::Errno,
    process::{pidfd_open, Pid, PidfdFlags},
    pty, termios,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::OsStr,
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::mpsc,
    time::Instant,
};

/// Read before looking whether the window wants something.
const TURN: usize = 64 * 1024;
/// Answers to a program that does not read them are dropped from here on.
const WAITING: usize = 1024 * 1024;

/// A line is followed over this many rows, up and down.
const ROWS: i32 = 20;

/// What the terminal model has to say while it reads.
#[derive(Clone, Default)]
struct Ear(Rc<RefCell<Vec<Event>>>);
impl EventListener for Ear {
    fn send_event(&self, e: Event) {
        self.0.borrow_mut().push(e);
    }
}

#[derive(Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}
impl Size {
    fn new(cols: u16, rows: u16) -> Self {
        // The model needs two columns, for a wide letter.
        Self {
            cols: cols.clamp(2, 1000).into(),
            rows: rows.clamp(1, 500).into(),
        }
    }
    fn tell(self, master: &OwnedFd) {
        let size = termios::Winsize {
            ws_row: self.rows as u16,
            ws_col: self.cols as u16,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let _ = termios::tcsetwinsize(master, size);
    }
}
impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

struct Terminal {
    term: Term<Ear>,
    ear: Ear,
    master: OwnedFd,
    child: Child,
    shell: String,
    far: Option<String>,
    /// The shell has ended, and only its words are left.
    over: bool,
    colours: crate::Palette,
    title: String,
    focused: bool,
    /// Bytes for the program that it has not taken yet.
    out: VecDeque<u8>,
    /// Something changed since the last picture.
    changed: bool,
    /// The window has drawn the last picture.
    ready: bool,
}

/// Until the shell ends, or the window lets go of it.
pub fn run(
    start: Start,
    orders: &mpsc::Receiver<Do>,
    wake: &OwnedFd,
    said: &dyn Fn(Said),
) -> io::Result<()> {
    let size = Size::new(start.cols, start.rows);
    let (master, child) = begin(&start, size)?;
    let end = pidfd_open(Pid::from_child(&child), PidfdFlags::empty())?;
    let ear = Ear::default();
    let config = Config {
        scrolling_history: crate::HISTORY,
        osc52: Osc52::Disabled,
        ..Config::default()
    };
    let shell = start.shell.file_name().unwrap_or_default();
    let mut t = Terminal {
        term: Term::new(config, &size, ear.clone()),
        ear,
        master,
        child,
        shell: shell.to_string_lossy().chars().take(15).collect(),
        far: start.far,
        over: false,
        colours: start.colours,
        title: String::new(),
        focused: false,
        out: VecDeque::new(),
        changed: true,
        ready: true,
    };
    let mut parser: Processor = Processor::new();
    let mut filter = filter::Filter::default();
    let (mut buf, mut clean) = ([0; 4096], vec![]);
    // Nobody has the terminal open any more. It would report that again and again.
    let mut gone = false;
    loop {
        let mut wanted = PollFlags::IN;
        wanted.set(PollFlags::OUT, !t.out.is_empty());
        // A program can ask to hold back a half drawn screen, for a moment.
        let held = parser.sync_timeout().sync_timeout();
        let timeout = held.map(|h| {
            let left = h.saturating_duration_since(Instant::now());
            Timespec {
                tv_sec: left.as_secs() as _,
                tv_nsec: left.subsec_nanos() as _,
            }
        });
        let mut fds = vec![PollFd::new(wake, PollFlags::IN)];
        if !t.over {
            fds.push(PollFd::new(&end, PollFlags::IN));
        }
        if !gone {
            fds.push(PollFd::new(&t.master, wanted));
        }
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
        let ended = fds.get(1).is_some_and(|f| !f.revents().is_empty());
        let master = fds.get(2).map_or(PollFlags::empty(), |f| f.revents());
        drop(fds);
        let _ = rustix::io::read(wake, &mut [0; 8]);
        if held.is_some_and(|h| h <= Instant::now()) {
            parser.stop_sync(&mut t.term);
            t.changed = true;
        }
        loop {
            match orders.try_recv() {
                Ok(order) => t.obey(order),
                Err(mpsc::TryRecvError::Empty) => break,
                // Closing the terminal tells the shell and what runs in it. Waiting for its end
                // costs only this thread.
                Err(mpsc::TryRecvError::Disconnected) => {
                    let Terminal {
                        master, mut child, ..
                    } = t;
                    drop(master);
                    let _ = child.wait();
                    return Ok(());
                }
            }
        }
        if ended || master.intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR) {
            let mut read = 0;
            while read < TURN {
                match rustix::io::read(&t.master, &mut buf) {
                    Ok(0) => gone = true,
                    Ok(n) => {
                        read += n;
                        clean.clear();
                        filter.pass(&buf[..n], &mut clean);
                        parser.advance(&mut t.term, &clean);
                        t.few_marks();
                        t.answer();
                        continue;
                    }
                    Err(Errno::INTR) => continue,
                    Err(Errno::AGAIN) => {}
                    Err(_) => gone = true,
                }
                break;
            }
            t.changed |= read > 0;
            // Its last words were read, unless there are very many.
            if ended && read < TURN {
                // That is how `ssh` says that it was not the shell that ended.
                if t.child.wait()?.code() != Some(255) || t.far.is_none() {
                    return Ok(());
                }
                (t.over, gone, t.changed) = (true, true, true);
                t.out.clear();
                said(Said::Lost);
            }
        }
        if master.contains(PollFlags::OUT) {
            t.write();
        }
        if t.changed && t.ready && parser.sync_bytes_count() == 0 {
            (t.changed, t.ready) = (false, false);
            let mut now = screen::take(&t.term, &t.colours, t.focused, &t.title);
            now.folder = t.folder();
            said(Said::Screen(now));
        }
    }
}

/// The text as a pattern in which nothing has a meaning of its own.
fn as_it_is(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        // Before these two a backslash would give them one.
        if c.is_ascii_punctuation() && c != '<' && c != '>' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Starts the shell in a terminal of its own.
fn begin(start: &Start, size: Size) -> io::Result<(OwnedFd, Child)> {
    use pty::OpenptFlags as F;
    use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
    let master = pty::openpt(F::RDWR | F::NOCTTY | F::CLOEXEC)?;
    pty::grantpt(&master)?;
    pty::unlockpt(&master)?;
    let own = pty::ioctl_tiocgptpeer(&master, F::RDWR | F::NOCTTY | F::CLOEXEC)?;
    if let Ok(mut t) = termios::tcgetattr(&own) {
        t.input_modes |= termios::InputModes::IUTF8;
        let _ = termios::tcsetattr(&own, termios::OptionalActions::Now, &t);
    }
    size.tell(&master);
    fcntl_setfl(&master, fcntl_getfl(&master)? | OFlags::NONBLOCK)?;
    let in_folder = |folder: &Path| {
        // `setsid` makes the terminal the shell's own, then becomes the shell.
        let mut c = Command::new("/usr/bin/setsid");
        c.args([OsStr::new("--ctty"), OsStr::new("--")]);
        c.arg(&start.shell).args(&start.args);
        c.current_dir(folder).env("PWD", folder);
        c.env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor");
        // They tell of the terminal this program was started from.
        for old in [
            "COLUMNS",
            "LINES",
            "TERMCAP",
            "WINDOWID",
            "VTE_VERSION",
            "TERM_PROGRAM",
            "TERM_PROGRAM_VERSION",
            "GNOME_TERMINAL_SCREEN",
            "GNOME_TERMINAL_SERVICE",
            "TMUX",
            "TMUX_PANE",
            "STY",
            "DESKTOP_STARTUP_ID",
            "XDG_ACTIVATION_TOKEN",
        ] {
            c.env_remove(old);
        }
        c.stdin(Stdio::from(own.try_clone()?))
            .stdout(Stdio::from(own.try_clone()?))
            .stderr(Stdio::from(own.try_clone()?));
        c.spawn()
    };
    let child = in_folder(&start.folder).or_else(|_| in_folder(&start.home))?;
    Ok((master, child))
}

impl Terminal {
    fn send(&mut self, bytes: &[u8]) {
        if self.over {
            return;
        }
        self.out.extend(bytes);
        self.write();
    }

    /// As much as the program takes now.
    fn write(&mut self) {
        while !self.out.is_empty() {
            match rustix::io::write(&self.master, self.out.as_slices().0) {
                Ok(n) if n > 0 => drop(self.out.drain(..n)),
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) => return,
                _ => return self.out.clear(),
            }
        }
    }

    /// Someone typed: that belongs at the end of the lines.
    fn typed(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.scroll(Scroll::Bottom);
            self.send(bytes);
        }
    }

    fn scroll(&mut self, by: Scroll) {
        let before = self.term.grid().display_offset();
        self.term.scroll_display(by);
        self.changed |= before != self.term.grid().display_offset();
    }

    fn obey(&mut self, order: Do) {
        let mode = *self.term.mode();
        match order {
            Do::Key(key, mods) => self.typed(&key.bytes(mods, mode)),
            Do::Type(text) => self.typed(text.as_bytes()),
            Do::Paste(text) => {
                let text = filter::paste(&text);
                match mode.contains(TermMode::BRACKETED_PASTE) {
                    true => self.typed(format!("\x1b[200~{text}\x1b[201~").as_bytes()),
                    false => self.typed(text.as_bytes()),
                }
            }
            Do::Size { cols, rows } => {
                let size = Size::new(cols, rows);
                self.term.resize(size);
                size.tell(&self.master);
                self.changed = true;
            }
            Do::Colours(p) => {
                self.colours = *p;
                self.changed = true;
            }
            Do::Focus(on) => {
                self.focused = on;
                self.changed = true;
                if mode.contains(TermMode::FOCUS_IN_OUT) {
                    self.send(if on { b"\x1b[I" } else { b"\x1b[O" });
                }
            }
            Do::Wheel(lines, at) => self.wheel(lines.clamp(-100, 100), at, mode),
            Do::Scroll(lines) => self.scroll(Scroll::Delta(lines)),
            Do::ScrollTo(above) => {
                let now = self.term.grid().display_offset() as i32;
                let to = above.min(crate::HISTORY) as i32;
                self.scroll(Scroll::Delta(to - now));
            }
            Do::Mouse(m) => self.send(&m.bytes(mode)),
            Do::Mark { clicks, at } => {
                let kind = match clicks {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                let (point, side) = self.point(at);
                self.term.selection = Some(Selection::new(kind, point, side));
                self.changed = true;
            }
            Do::MarkTo(at) => {
                let (point, side) = self.point(at);
                if let Some(s) = &mut self.term.selection {
                    s.update(point, side);
                    self.changed = true;
                }
            }
            Do::Copy(tell) => tell(self.term.selection_to_string().unwrap_or_default()),
            Do::Find(text, how, tell) => tell(self.find(&text, how)),
            Do::Line(at, tell) => tell(self.line(at)),
            Do::Busy(tell) => tell(self.busy()),
            Do::Go(folder, tell) => tell(self.go(&folder)),
            Do::Next => self.ready = true,
        }
    }

    fn wheel(&mut self, lines: i32, at: Mouse, mode: TermMode) {
        let (n, up) = (lines.unsigned_abs() as usize, lines > 0);
        let full = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
        if mode.intersects(TermMode::MOUSE_MODE) && !at.mods.shift {
            let button = if up {
                Button::WheelUp
            } else {
                Button::WheelDown
            };
            let what = Move::Press;
            let one = Mouse { button, what, ..at }.bytes(mode);
            self.send(&one.repeat(n));
        } else if mode.contains(full) {
            let key = if up { Key::Up } else { Key::Down };
            self.send(&key.bytes(Mods::default(), mode).repeat(n));
        } else {
            self.scroll(Scroll::Delta(lines));
        }
    }

    fn point(&self, at: At) -> (Point, Side) {
        let g = self.term.grid();
        let col = Column(at.col.min(g.columns() - 1));
        let row = at.row.min(g.screen_lines() - 1);
        let side = if at.right { Side::Right } else { Side::Left };
        (
            viewport_to_point(g.display_offset(), Point::new(row, col)),
            side,
        )
    }

    fn find(&mut self, text: &str, how: Find) -> bool {
        let t = &self.term;
        let marked = t.selection.as_ref().and_then(|s| s.to_range(t));
        let last = Point::new(t.bottommost_line(), t.last_column());
        let (from, way) = match (how, marked) {
            (Find::Newer, Some(m)) => (m.end.add(t, Boundary::None, 1), Direction::Right),
            (Find::Newer, None) => (last.add(t, Boundary::None, 1), Direction::Right),
            (Find::Older, Some(m)) => (m.start.sub(t, Boundary::None, 1), Direction::Left),
            (Find::Here, Some(m)) => (m.start, Direction::Left),
            (_, None) => (last, Direction::Left),
        };
        self.changed = true;
        self.term.selection = None;
        if text.is_empty() {
            return true;
        }
        let text: String = text.chars().take(200).collect();
        let Ok(mut what) = RegexSearch::new(&as_it_is(&text)) else {
            return false;
        };
        let t = &mut self.term;
        let Some(m) = t.search_next(&mut what, from, way, Side::Left, None) else {
            return false;
        };
        let mut s = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
        s.update(*m.end(), Side::Right);
        t.selection = Some(s);
        let row = m.start().line.0 + t.grid().display_offset() as i32;
        let rows = t.screen_lines() as i32;
        if !(0..rows).contains(&row) {
            t.scroll_display(Scroll::Delta(rows / 2 - row));
        }
        true
    }

    /// The line at this place, with the rows it goes on over.
    fn line(&self, at: At) -> Line {
        let (g, clicked) = (self.term.grid(), self.point(at).0);
        let last = g.last_column();
        let goes_on = |l: i32| g[index::Line(l)][last].flags.contains(Flags::WRAPLINE);
        let (mut from, mut to) = (clicked.line.0, clicked.line.0);
        while clicked.line.0 - from < ROWS && from > g.topmost_line().0 && goes_on(from - 1) {
            from -= 1;
        }
        while to - clicked.line.0 < ROWS && to < g.bottommost_line().0 && goes_on(to) {
            to += 1;
        }
        let (mut text, mut place) = (String::new(), 0);
        for l in from..=to {
            for c in 0..=last.0 {
                let here = Point::new(index::Line(l), Column(c));
                let cell = &g[here];
                let filler = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
                if !cell.flags.intersects(filler) {
                    if here <= clicked {
                        place = text.len();
                    }
                    text.push(cell.c);
                    text.extend(cell.zerowidth().unwrap_or_default());
                }
            }
        }
        Line {
            text: text.trim_end().to_owned(),
            at: place,
            folder: self.folder(),
        }
    }

    /// The name of the program in front, unless that is the shell itself.
    fn busy(&self) -> Option<String> {
        if self.over {
            return None;
        }
        if let Some(server) = &self.far {
            return Some(format!("ssh {server}"));
        }
        let front = termios::tcgetpgrp(&self.master).ok()?;
        let id = front.as_raw_nonzero().get();
        let name = std::fs::read(format!("/proc/{id}/comm")).ok()?;
        let name = String::from_utf8_lossy(&name).trim_end().to_owned();
        let own = id.unsigned_abs() == self.child.id();
        (!own || name != self.shell).then(|| filter::title(&name))
    }

    /// Types only if the shell itself waits for a command.
    fn go(&mut self, folder: &Path) -> Result<(), String> {
        if let Some(server) = &self.far {
            return Err(format!(
                "It can't be seen from here whether the shell on {server} waits for a command"
            ));
        }
        if let Some(name) = self.busy() {
            return Err(format!("“{name}” is running in the terminal"));
        }
        let front = termios::tcgetpgrp(&self.master).ok();
        let own = front.is_some_and(|f| f.as_raw_nonzero().get().unsigned_abs() == self.child.id());
        // At a prompt, shells take the keys one by one, show them themselves, and change what the
        // terminal does with Enter: bash and fish leave it as it is, zsh swaps the line ends. While
        // a script in the shell waits for a line, or for one key, one of these is missing.
        // ponytail: `read -e` of bash looks just like a prompt.
        let typing = termios::tcgetattr(&self.master).is_ok_and(|t| {
            use termios::{InputModes as I, LocalModes as L};
            !t.local_modes.intersects(L::ICANON | L::ECHO)
                && (!t.input_modes.contains(I::ICRNL) || t.input_modes.contains(I::INLCR))
        });
        if !own || !typing || !self.out.is_empty() {
            return Err("The shell in the terminal is busy".into());
        }
        let command = go::command(&self.shell, folder);
        let command = command
            .ok_or_else(|| format!("This folder's name can't be typed safely in {}", self.shell))?;
        self.typed(&command);
        Ok(())
    }

    /// Where the shell is, if that folder still exists.
    fn folder(&self) -> Option<PathBuf> {
        if self.far.is_some() {
            return None;
        }
        let link = format!("/proc/{}/cwd", self.child.id());
        let folder = std::fs::read_link(&link).ok()?;
        // Of a deleted folder the system tells a name that is not there, or another one.
        let (a, b) = (
            std::fs::metadata(&link).ok()?,
            std::fs::metadata(&folder).ok()?,
        );
        ((a.dev(), a.ino()) == (b.dev(), b.ino())).then_some(folder)
    }

    /// Letters can have marks above them, without a limit. A file full of marks would fill the
    /// memory with one letter.
    // ponytail: only the cells at the cursor, after each 4 KB. The marks that fit into one
    // reading can still be put on every letter, which needs about as much memory as was written.
    fn few_marks(&mut self) {
        let at = self.term.grid().cursor.point;
        for back in 0..3.min(at.column.0 + 1) {
            let cell = &mut self.term.grid_mut()[at.line][at.column - back];
            if cell.zerowidth().is_some_and(|z| z.len() > 16) {
                cell.extra = None;
            }
        }
    }

    /// Does what the terminal model asked for while it read.
    fn answer(&mut self) {
        let all = std::mem::take(&mut *self.ear.0.borrow_mut());
        for e in all {
            let text = match e {
                Event::PtyWrite(text) => text,
                Event::ColorRequest(i, say) => {
                    let set = self.term.colors()[i];
                    let c = self.colours.at(i);
                    say(set.unwrap_or(Rgb {
                        r: c.0,
                        g: c.1,
                        b: c.2,
                    }))
                }
                Event::Title(t) => {
                    self.title = filter::title(&t);
                    continue;
                }
                Event::ResetTitle => {
                    self.title.clear();
                    continue;
                }
                _ => continue,
            };
            if self.out.len() < WAITING {
                self.send(text.as_bytes());
            }
        }
    }
}
