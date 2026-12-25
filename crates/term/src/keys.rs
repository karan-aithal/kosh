//! What a key or the mouse sends to the program, as xterm does it.
use alacritty_terminal::term::TermMode;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    F(u8),
}

impl Key {
    pub(crate) fn bytes(self, m: Mods, mode: TermMode) -> Vec<u8> {
        let held = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
        let letter = |c: char, app: bool| match (held, app) {
            (1, true) => format!("\x1bO{c}"),
            (1, false) => format!("\x1b[{c}"),
            _ => format!("\x1b[1;{held}{c}"),
        };
        let number = |n: u8| match held {
            1 => format!("\x1b[{n}~"),
            _ => format!("\x1b[{n};{held}~"),
        };
        let app = mode.contains(TermMode::APP_CURSOR);
        let text = match self {
            Key::Up => letter('A', app),
            Key::Down => letter('B', app),
            Key::Right => letter('C', app),
            Key::Left => letter('D', app),
            Key::Home => letter('H', app),
            Key::End => letter('F', app),
            Key::Insert => number(2),
            Key::Delete => number(3),
            Key::PageUp => number(5),
            Key::PageDown => number(6),
            Key::F(n @ 1..=4) => letter(char::from(b'O' + n), true),
            Key::F(n @ 5..=12) => number([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n) - 5]),
            Key::F(_) => return vec![],
            Key::Tab if m.shift => "\x1b[Z".into(),
            Key::Enter => alt(m, '\r'),
            Key::Tab => alt(m, '\t'),
            Key::Escape => alt(m, '\x1b'),
            Key::Backspace => alt(m, if m.ctrl { '\x08' } else { '\x7f' }),
            Key::Char(c) if m.ctrl => match with_ctrl(c) {
                Some(c) => alt(m, c),
                None => return vec![],
            },
            Key::Char(c) => alt(m, c),
        };
        text.into_bytes()
    }
}

fn alt(m: Mods, c: char) -> String {
    if m.alt {
        format!("\x1b{c}")
    } else {
        c.to_string()
    }
}

fn with_ctrl(c: char) -> Option<char> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => char::from(c as u8 & 0x1f),
        ' ' | '@' | '2' => '\0',
        '[' | '3' => '\x1b',
        '\\' | '4' => '\x1c',
        ']' | '5' => '\x1d',
        '^' | '6' => '\x1e',
        '_' | '/' | '7' => '\x1f',
        '?' | '8' => '\x7f',
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left = 0,
    Middle = 1,
    Right = 2,
    None = 3,
    WheelUp = 64,
    WheelDown = 65,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Press,
    Release,
    To,
}

#[derive(Clone, Copy, Debug)]
pub struct Mouse {
    pub button: Button,
    pub what: Move,
    pub col: usize,
    pub row: usize,
    pub mods: Mods,
}

impl Mouse {
    /// Empty if the program did not ask for this.
    pub(crate) fn bytes(self, mode: TermMode) -> Vec<u8> {
        let wanted = match (self.what, self.button) {
            (Move::To, Button::None) => TermMode::MOUSE_MOTION,
            (Move::To, _) => TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG,
            _ => TermMode::MOUSE_MODE,
        };
        if !mode.intersects(wanted) {
            return vec![];
        }
        let (m, sgr) = (self.mods, mode.contains(TermMode::SGR_MOUSE));
        let up = self.what == Move::Release;
        let button = if up && !sgr { 3 } else { self.button as u8 };
        let code = button
            + 4 * u8::from(m.shift)
            + 8 * u8::from(m.alt)
            + 16 * u8::from(m.ctrl)
            + 32 * u8::from(self.what == Move::To);
        let (col, row) = (self.col + 1, self.row + 1);
        if sgr {
            let end = if up { 'm' } else { 'M' };
            return format!("\x1b[<{code};{col};{row}{end}").into_bytes();
        }
        // The old way has one byte for each number.
        match (u8::try_from(col + 32), u8::try_from(row + 32)) {
            (Ok(col), Ok(row)) => vec![0x1b, b'[', b'M', 32 + code, col, row],
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_as_xterm_sends_them() {
        let none = Mods::default();
        let (ctrl, alt) = (Mods { ctrl: true, ..none }, Mods { alt: true, ..none });
        let shift = Mods {
            shift: true,
            ..none
        };
        let (plain, app) = (TermMode::NONE, TermMode::APP_CURSOR);
        for (key, mods, mode, want) in [
            (Key::Up, none, plain, "\x1b[A"),
            (Key::Up, none, app, "\x1bOA"),
            (Key::Up, ctrl, app, "\x1b[1;5A"),
            (Key::End, shift, plain, "\x1b[1;2F"),
            (Key::F(1), none, plain, "\x1bOP"),
            (Key::F(4), shift, plain, "\x1b[1;2S"),
            (Key::F(5), none, plain, "\x1b[15~"),
            (Key::F(12), ctrl, plain, "\x1b[24;5~"),
            (Key::Delete, none, plain, "\x1b[3~"),
            (Key::Tab, shift, plain, "\x1b[Z"),
            (Key::Backspace, none, plain, "\x7f"),
            (Key::Backspace, alt, plain, "\x1b\x7f"),
            (Key::Char('c'), ctrl, plain, "\x03"),
            (Key::Char(' '), ctrl, plain, "\0"),
            (Key::Char('é'), alt, plain, "\x1bé"),
            (Key::Char('ö'), ctrl, plain, ""),
        ] {
            assert_eq!(key.bytes(mods, mode), want.as_bytes(), "{key:?} {mods:?}");
        }
    }

    #[test]
    fn the_mouse_is_told_only_when_asked_for() {
        let press = Mouse {
            button: Button::Left,
            what: Move::Press,
            col: 4,
            row: 2,
            mods: Mods::default(),
        };
        let click = TermMode::MOUSE_REPORT_CLICK;
        assert!(press.bytes(TermMode::NONE).is_empty());
        assert_eq!(press.bytes(click), b"\x1b[M \x25\x23");
        assert_eq!(press.bytes(click | TermMode::SGR_MOUSE), b"\x1b[<0;5;3M");
        let up = Mouse {
            what: Move::Release,
            ..press
        };
        assert_eq!(up.bytes(click), b"\x1b[M#\x25\x23");
        assert_eq!(up.bytes(click | TermMode::SGR_MOUSE), b"\x1b[<0;5;3m");
        let drag = Mouse {
            what: Move::To,
            ..press
        };
        assert!(drag.bytes(click).is_empty());
        let far = Mouse { col: 500, ..press };
        assert!(far.bytes(click).is_empty());
        let mode = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        assert_eq!(drag.bytes(mode), b"\x1b[<32;5;3M");
    }
}
