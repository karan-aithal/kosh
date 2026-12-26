//! Real shells behind a real terminal.
use std::{
    path::Path,
    sync::mpsc::{channel, Receiver},
    time::{Duration, Instant},
};
use term::{
    At, Button, Colour, Do, Find, Key, Mods, Mouse, Move, Palette, Said, Screen, Shell, Start,
};

const LONG: Duration = Duration::from_secs(20);

struct Window {
    shell: Shell,
    said: Receiver<Said>,
    screen: Screen,
}

fn palette() -> Palette {
    let mut basic = [Colour::default(); 16];
    for (i, c) in basic.iter_mut().enumerate() {
        *c = Colour(i as u8, 100, 100);
    }
    Palette {
        basic,
        ink: Colour(250, 250, 250),
        page: Colour(1, 2, 3),
        picked: Colour(9, 9, 9),
        picked_ink: Colour(8, 8, 8),
    }
}

impl Window {
    fn new(shell: &str, folder: &str) -> Self {
        Self::with(Start {
            shell: shell.into(),
            args: vec![],
            far: None,
            folder: folder.into(),
            home: "/".into(),
            cols: 80,
            rows: 24,
            colours: palette(),
        })
    }

    fn with(start: Start) -> Self {
        let (to, said) = channel();
        let shell = Shell::open(start, move |s| drop(to.send(s))).unwrap();
        Self {
            shell,
            said,
            screen: Screen::default(),
        }
    }

    /// A shell that says little: no start-up files, a known prompt.
    fn quiet() -> Self {
        let mut w = Self::new("/bin/sh", "/usr");
        w.wait("a prompt", |s| s.contains(['$', '#']));
        w
    }

    fn line(&self, text: &str) {
        self.shell.send(Do::Type(text.into()));
        self.shell.send(Do::Key(Key::Enter, Mods::default()));
    }

    fn text(&self) -> String {
        let row = |r: &Vec<term::Run>| {
            let mut line = String::new();
            for run in r {
                let gap = run.col.saturating_sub(line.chars().count());
                line += &" ".repeat(gap);
                line += &run.text;
            }
            line.trim_end().to_owned() + "\n"
        };
        self.screen.rows.iter().map(row).collect()
    }

    fn next(&mut self, left: Duration) -> bool {
        match self.said.recv_timeout(left) {
            Ok(Said::Screen(s)) => {
                self.screen = s;
                self.shell.send(Do::Next);
                true
            }
            _ => false,
        }
    }

    fn wait(&mut self, what: &str, good: impl Fn(&str) -> bool) {
        let start = Instant::now();
        while !good(&self.text()) {
            let left = LONG.saturating_sub(start.elapsed());
            assert!(
                self.next(left),
                "no {what}. On the screen:\n{}",
                self.text()
            );
        }
    }

    fn busy(&self) -> Option<String> {
        let (to, answer) = channel();
        self.shell
            .send(Do::Busy(Box::new(move |b| drop(to.send(b)))));
        answer.recv_timeout(LONG).unwrap()
    }

    fn go(&self, to: &Path) -> Result<(), String> {
        let (tell, answer) = channel();
        self.shell
            .send(Do::Go(to.into(), Box::new(move |b| drop(tell.send(b)))));
        answer.recv_timeout(LONG).unwrap()
    }

    /// Until the shell waits for a command.
    fn go_soon(&self, to: &Path) {
        let start = Instant::now();
        while let Err(e) = self.go(to) {
            assert!(start.elapsed() < LONG, "{e}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_folder(&mut self, want: &Path) {
        let start = Instant::now();
        while self.screen.folder.as_deref() != Some(want) {
            let left = LONG.saturating_sub(start.elapsed());
            assert!(
                self.next(left),
                "in {:?}\n{}",
                self.screen.folder,
                self.text()
            );
        }
    }

    fn marked(&self) -> String {
        let (to, answer) = channel();
        self.shell
            .send(Do::Copy(Box::new(move |b| drop(to.send(b)))));
        answer.recv_timeout(LONG).unwrap()
    }

    fn wait_busy(&self, want: Option<&str>) {
        let start = Instant::now();
        while self.busy().as_deref() != want {
            assert!(start.elapsed() < LONG, "still {:?}", self.busy());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// One that has ended stays in the list until its parent, or the first process, takes note. In a
/// container nobody may ever do that.
fn alive(pid: &str) -> bool {
    let stat = std::fs::read(Path::new("/proc").join(pid).join("stat")).unwrap_or_default();
    let stat = String::from_utf8_lossy(&stat);
    let state = stat.rsplit(") ").next().and_then(|s| s.chars().next());
    state.is_some_and(|s| s != 'Z' && s != 'X')
}

#[test]
fn a_shell_starts_in_the_folder_and_ends() {
    let mut w = Window::quiet();
    w.line("pwd; echo $((40+2)); tty; echo $TERM");
    w.wait("answers", |s| {
        s.contains("\n/usr\n42\n/dev/pts/") && s.contains("\nxterm-256color\n")
    });
    w.line("exit");
    let end = loop {
        match w.said.recv_timeout(LONG).unwrap() {
            Said::Ended(why) => break why,
            Said::Screen(_) => w.shell.send(Do::Next),
            Said::Lost => panic!("no server here"),
        }
    };
    assert_eq!(end, None);
}

#[test]
fn a_folder_that_is_gone_gives_the_home_folder() {
    let mut w = Window::new("/bin/sh", "/there is/no such\nfolder");
    w.wait("a prompt", |s| s.contains(['$', '#']));
    w.line("pwd");
    w.wait("home", |s| s.contains("\n/\n"));
}

#[test]
fn a_shell_that_is_not_there_ends() {
    let w = Window::new("/no/such/shell", "/");
    let start = Instant::now();
    loop {
        match w.said.recv_timeout(LONG).unwrap() {
            Said::Ended(_) => break,
            Said::Screen(_) => w.shell.send(Do::Next),
            Said::Lost => panic!("no server here"),
        }
        assert!(start.elapsed() < LONG);
    }
}

#[test]
fn it_knows_what_runs_and_closing_ends_it() {
    let mut w = Window::quiet();
    assert_eq!(w.busy(), None);
    w.line("sh -c 'echo pid $$; exec sleep 1000'");
    w.wait_busy(Some("sleep"));
    w.wait("a number", |s| s.contains("\npid "));
    let text = w.text();
    let pid = text.split("\npid ").nth(1).unwrap().lines().next().unwrap();
    assert!(alive(pid));
    // Ctrl+C reaches it.
    w.shell.send(Do::Key(
        Key::Char('c'),
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    ));
    w.wait_busy(None);
    assert!(!alive(pid));
    w.line("clear; sh -c 'echo pid $$; exec sleep 1000'");
    w.wait_busy(Some("sleep"));
    w.wait("a number", |s| s.starts_with("pid "));
    let text = w.text();
    let pid = text.lines().next().unwrap()[4..].to_owned();
    drop(w);
    let start = Instant::now();
    while alive(&pid) {
        assert!(start.elapsed() < LONG, "it still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn wide_letters_colours_and_marks() {
    let mut w = Window::quiet();
    w.line(
        r"clear; printf '\033[31;1mred\033[m \033[48;5;196mx\033[m 漢字e\314\201!\033[7m \033[m\n'",
    );
    w.wait("the line", |s| s.starts_with("red"));
    let row = &w.screen.rows[0];
    let find = |t: &str| {
        row.iter()
            .find(|r| r.text == t)
            .unwrap_or_else(|| panic!("{t}: {row:?}"))
    };
    assert!(find("red").bold);
    assert_eq!(find("red").ink, Colour(1, 100, 100));
    assert_eq!(find("x").page, Some(Colour(255, 0, 0)));
    assert_eq!((find("漢").col, find("漢").cells), (6, 2));
    assert_eq!(find("字").col, 8);
    assert_eq!(find("e\u{301}").col, 10);
    assert_eq!(find(" ").page, Some(Colour(250, 250, 250)));
}

#[test]
fn text_is_marked_and_pasted() {
    let mut w = Window::quiet();
    w.line("clear; echo 'some words here'");
    w.wait("the words", |s| s.starts_with("some words here"));
    let at = |col| At {
        col,
        row: 0,
        right: false,
    };
    w.shell.send(Do::Mark {
        clicks: 2,
        at: at(6),
    });
    assert_eq!(w.marked(), "words");
    w.shell.send(Do::Mark {
        clicks: 1,
        at: at(0),
    });
    w.shell.send(Do::MarkTo(At {
        right: true,
        ..at(3)
    }));
    assert_eq!(w.marked(), "some");
    // What is pasted is only text: no ESC, no Ctrl+C.
    w.line("clear; cat -v");
    w.wait_busy(Some("cat"));
    w.shell.send(Do::Paste("p\x1b[201~\x03q\n".into()));
    w.wait("the paste", |s| s.matches("p[201~q").count() == 2);
    assert_eq!(w.busy().as_deref(), Some("cat"));
}

#[test]
fn a_program_with_the_whole_screen() {
    let mut w = Window::quiet();
    w.line("seq 1 1000 > /dev/null; seq 1 1000 | less");
    w.wait("a page", |s| {
        s.starts_with("1\n2\n") && s.contains("\n23\n")
    });
    // The wheel scrolls inside it.
    let wheel = Mouse {
        button: Button::None,
        what: Move::Press,
        col: 0,
        row: 0,
        mods: Mods::default(),
    };
    w.shell.send(Do::Wheel(-3, wheel));
    w.wait("lines further on", |s| s.starts_with("4\n5\n"));
    w.shell.send(Do::Size { cols: 40, rows: 10 });
    w.wait("a smaller page", |s| s.lines().count() == 10);
    w.shell.send(Do::Type("q".into()));
    w.wait_busy(None);
}

#[test]
fn hostile_output_gets_no_answer_from_the_clipboard() {
    let mut w = Window::quiet();
    w.line(r"clear; printf '\033]52;c;?\007\033]2;bad\033]52;c;aGk=\007 end\n'; printf '\033]2;%0200d\007' 7");
    w.wait("the end", |s| s.contains("end"));
    let start = Instant::now();
    while w.screen.title.len() != 120 {
        assert!(
            w.next(LONG.saturating_sub(start.elapsed())),
            "{}",
            w.screen.title
        );
    }
    assert!(!w.text().contains("52;"));
}

#[test]
fn a_flood_can_be_stopped_and_scrolled() {
    let mut w = Window::quiet();
    w.line("yes 'a line of some length'");
    w.wait_busy(Some("yes"));
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        assert!(w.next(LONG));
    }
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    w.shell.send(Do::Key(Key::Char('c'), ctrl));
    w.wait_busy(None);
    w.line("echo done-$((1+1))");
    w.wait("the end", |s| s.contains("done-2"));
    assert_eq!(w.screen.history, term::HISTORY);
    w.shell.send(Do::Scroll(50));
    while w.screen.above != 50 {
        assert!(w.next(LONG));
    }
    assert!(w.text().starts_with("a line of"));
    // Typing goes back to the end.
    w.shell.send(Do::Type("x".into()));
    w.wait("the end again", |s| s.contains("done-2"));
    assert_eq!(w.screen.above, 0);
}

#[test]
fn garbage_does_no_harm() {
    let mut w = Window::quiet();
    // Always the same bytes, with many ESCs among them.
    let mut x = 7u32;
    let bytes: Vec<u8> = (0..3_000_000)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            match x >> 28 {
                0..=2 => 0x1b,
                3 | 4 => b"[]P;?0123456789hlmHJKrX"[(x >> 8) as usize % 23],
                _ => (x >> 16) as u8,
            }
        })
        .collect();
    let file = std::env::temp_dir().join(format!("term-garbage-{}", std::process::id()));
    std::fs::write(&file, bytes).unwrap();
    w.line(&format!("cat {}; cat < /dev/null", file.display()));
    w.wait_busy(Some("cat"));
    w.wait_busy(None);
    std::fs::remove_file(&file).unwrap();
    // A reset, and the terminal is as before. The answers it gave may have been typed in.
    w.shell.send(Do::Key(
        Key::Char('c'),
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    ));
    // The shell can lose a line that comes while it still deals with Ctrl+C.
    for _ in 0..20 {
        w.line("printf '\\033c'; echo all-$((2+2))");
        for _ in 0..10 {
            w.next(Duration::from_millis(50));
            if w.text().contains("all-4") {
                return;
            }
        }
    }
    panic!("no answer. On the screen:\n{}", w.text());
}

/// With `FM_ZSH` also in that one.
#[test]
fn the_shell_goes_to_a_folder_only_when_it_waits() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let base = std::env::temp_dir().join(format!("term-go-{}", std::process::id()));
    let shells = ["/bin/bash".to_owned()].into_iter();
    for shell in shells.chain(std::env::var("FM_ZSH")) {
        let mut w = Window::new(&shell, "/usr");
        for name in [
            &b"plain"[..],
            b"it's \\ $(touch bad) `x` !! \"q\" *",
            b"-n",
            b"two\nlines\x1b[A\x03",
            b"not text \xff",
            "漢字 é".as_bytes(),
        ] {
            let to = base.join(OsStr::from_bytes(name));
            std::fs::create_dir_all(&to).unwrap();
            w.go_soon(&to);
            w.wait_folder(&to);
            assert!(std::fs::read_dir(&to).unwrap().next().is_none());
        }
        // A half written command does not run.
        w.shell
            .send(Do::Type(format!("cd {}/plain; ", base.display())));
        w.go_soon(Path::new("/usr"));
        w.wait_folder(Path::new("/usr"));
        // What runs gets nothing.
        w.line("cat");
        w.wait_busy(Some("cat"));
        assert!(w.go(Path::new("/")).unwrap_err().contains("cat"));
        w.shell.send(Do::Key(
            Key::Char('d'),
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        ));
        w.go_soon(Path::new("/usr/bin"));
        w.wait_folder(Path::new("/usr/bin"));
        // Neither does a script in the shell itself that asks for something.
        let ask = if shell.contains("bash") {
            "read -n1 x"
        } else {
            "read -k1 x"
        };
        for ask in ["read x", ask] {
            w.line(&format!("echo as\\king; {ask}; echo go\\t=$x"));
            w.wait("the question", |s| s.trim_end().ends_with("asking"));
            for _ in 0..20 {
                assert!(w.go(Path::new("/")).is_err());
                std::thread::sleep(Duration::from_millis(5));
            }
            w.shell.send(Do::Type("y".into()));
            w.shell.send(Do::Key(Key::Enter, Mods::default()));
            w.wait("the answer", |s| s.contains("got=y"));
            w.line("clear");
            w.wait("an empty screen", |s| !s.contains("got="));
        }
    }
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn an_unknown_shell_gets_nothing() {
    let w = Window::quiet();
    for _ in 0..20 {
        assert!(w.go(Path::new("/")).is_err());
    }
}

#[test]
fn text_cannot_say_where_the_shell_is() {
    let mut w = Window::quiet();
    w.line("printf '\\033]7;file:///etc\\007'; cd bin; echo do\\ne");
    w.wait("the end", |s| s.contains("done"));
    let real = std::fs::canonicalize("/usr/bin").unwrap();
    w.wait_folder(&real);
}

#[test]
fn the_last_words_stay_when_a_server_is_lost() {
    for (code, stays) in [(255, true), (1, false)] {
        let mut w = Window::with(Start {
            shell: "/bin/sh".into(),
            args: vec!["-c".into(), format!("echo last words; exit {code}").into()],
            far: Some("me@web".into()),
            folder: "/".into(),
            home: "/".into(),
            cols: 80,
            rows: 24,
            colours: palette(),
        });
        let mut lost = false;
        let ended = loop {
            match w.said.recv_timeout(LONG).expect("no end") {
                Said::Screen(s) => {
                    w.screen = s;
                    w.shell.send(Do::Next);
                }
                Said::Lost => lost = true,
                Said::Ended(why) => break why.is_none(),
            }
            if lost && w.text().contains("last words") {
                break false;
            }
        };
        assert_eq!((lost, ended), (stays, !stays));
        if stays {
            // Typing does nothing, and nothing is left to ask about.
            w.line("x");
            assert_eq!(w.busy(), None);
        }
    }
}

#[test]
fn a_line_is_read_over_its_rows() {
    let mut w = Window::quiet();
    let long = "x".repeat(79);
    w.line(&format!(
        "clear; echo '漢é one'; echo '{long}漢/{long}'; echo; echo done"
    ));
    w.wait("the end", |s| s.contains("\ndone"));
    let line = |col, row| {
        let (to, answer) = channel();
        let right = false;
        let tell = Box::new(move |l| drop(to.send(l)));
        w.shell.send(Do::Line(At { col, row, right }, tell));
        answer.recv_timeout(LONG).unwrap()
    };
    let l = line(1, 0);
    assert_eq!((l.text.as_str(), l.at), ("漢é one", 0));
    assert_eq!(l.folder.as_deref(), Some(Path::new("/usr")));
    assert_eq!(line(4, 0).word(), "one");
    assert_eq!(line(3, 0).word(), "");
    assert_eq!(line(70, 0).word(), "");
    // The wide letter does not fit at the end of the row and goes to the next.
    for (col, row) in [(0, 1), (78, 1), (0, 2), (2, 2), (0, 3)] {
        assert_eq!(
            line(col, row).word(),
            format!("{long}漢/{long}"),
            "{col} {row}"
        );
    }
    assert_eq!(line(500, 500).text, "");
}

#[test]
fn older_lines_are_searched() {
    let mut w = Window::quiet();
    w.line("clear; echo 'A.b*c (<é漢>'; seq 300 | sed 's/^/no /'; echo axbc; echo; echo done");
    w.wait("the end", |s| s.contains("\ndone"));
    let find = |w: &mut Window, text: &str, how: Find| {
        let (to, answer) = channel();
        let tell = Box::new(move |f| {
            let _ = to.send(f);
        });
        w.shell.send(Do::Find(text.into(), how, tell));
        let found = answer.recv_timeout(LONG).unwrap();
        let (to, answer) = channel();
        w.shell.send(Do::Copy(Box::new(move |t| drop(to.send(t)))));
        (found, answer.recv_timeout(LONG).unwrap())
    };
    let is = |t: &str| (true, t.to_owned());
    // A letter more stays at the same place, and then goes up.
    assert_eq!(find(&mut w, "no 3", Find::Here), is("no 3"));
    assert_eq!(find(&mut w, "no 30", Find::Here), is("no 30"));
    assert_eq!(find(&mut w, "no 30", Find::Older), is("no 30"));
    w.wait("line 30", |s| s.contains("no 30\nno 31"));
    assert_eq!(find(&mut w, "no 30", Find::Newer), is("no 30"));
    w.wait("line 300", |s| s.contains("no 300\n"));
    // Round again from the other end.
    assert_eq!(find(&mut w, "no 30", Find::Newer), is("no 30"));
    w.wait("line 30", |s| s.contains("no 30\nno 31"));
    // Signs mean themselves; capitals count if there are any.
    assert_eq!(find(&mut w, "a.B*c", Find::Older), (false, String::new()));
    assert_eq!(
        find(&mut w, "a.b*c (<é漢>", Find::Older),
        is("A.b*c (<é漢>")
    );
    for odd in [
        "\\",
        "[",
        "((",
        "a{9999999}",
        "\n",
        "漢漢",
        &"x".repeat(9999),
    ] {
        assert!(!find(&mut w, odd, Find::Older).0, "{odd:.20}");
    }
    assert_eq!(find(&mut w, "", Find::Here), is(""));
}
