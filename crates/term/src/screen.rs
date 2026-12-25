//! A picture of the terminal, ready to be drawn: runs of letters that look alike.
use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::Point,
    term::{cell::Flags, color::Colors, point_to_viewport, Term, TermMode},
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Colour(pub u8, pub u8, pub u8);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Palette {
    /// Black, red, green, yellow, blue, magenta, cyan and white, then the bright ones.
    pub basic: [Colour; 16],
    pub ink: Colour,
    pub page: Colour,
    /// Behind marked text.
    pub picked: Colour,
    pub picked_ink: Colour,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub col: usize,
    /// How many cells it takes.
    pub cells: usize,
    /// Of plain ASCII, or else one single letter with its marks.
    pub text: String,
    pub ink: Colour,
    /// None is the page's own.
    pub page: Option<Colour>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Drawn into the runs already.
    Block,
    /// A block in a window that does not have the keyboard.
    Hollow,
    Line,
    Bar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cursor {
    pub col: usize,
    pub row: usize,
    pub cells: usize,
    pub shape: Shape,
}

#[derive(Clone, Debug, Default)]
pub struct Screen {
    pub rows: Vec<Vec<Run>>,
    pub cursor: Option<Cursor>,
    pub title: String,
    /// The program wants to know about the mouse.
    pub mouse: bool,
    /// How far above the end the view is, and how many lines there are above.
    pub above: usize,
    pub history: usize,
    /// Where the shell is. From the system, not from what is written to the terminal.
    pub folder: Option<PathBuf>,
}

impl Palette {
    /// Number `i` as terminals count: 16 basic ones, a cube of 216, 24 greys, then the
    /// colours of the page.
    pub(crate) fn at(&self, i: usize) -> Colour {
        let step = |n: usize| [0, 95, 135, 175, 215, 255][n % 6];
        match i {
            0..=15 => self.basic[i],
            16..=231 => Colour(step((i - 16) / 36), step((i - 16) / 6), step(i - 16)),
            232..=255 => {
                let v = (8 + 10 * (i - 232)) as u8;
                Colour(v, v, v)
            }
            257 => self.page,
            259..=266 => faint(self.basic[i - 259], self.page),
            268 => faint(self.ink, self.page),
            _ => self.ink,
        }
    }
}

fn faint(c: Colour, page: Colour) -> Colour {
    let mix = |a: u8, b: u8| ((u16::from(a) * 2 + u16::from(b)) / 3) as u8;
    Colour(mix(c.0, page.0), mix(c.1, page.1), mix(c.2, page.2))
}

fn number(c: Rgb) -> Colour {
    Colour(c.r, c.g, c.b)
}

fn resolve(c: Color, set: &Colors, p: &Palette) -> Colour {
    let at = |i: usize| set[i].map_or_else(|| p.at(i), number);
    match c {
        Color::Spec(rgb) => number(rgb),
        Color::Named(n) => at(n as usize),
        Color::Indexed(i) => at(usize::from(i)),
    }
}

pub(crate) fn take<T: EventListener>(
    term: &Term<T>,
    p: &Palette,
    focused: bool,
    title: &str,
) -> Screen {
    let view = term.renderable_content();
    let above = view.display_offset;
    let mut rows: Vec<Vec<Run>> = vec![];
    let cursor = point_to_viewport(above, view.cursor.point).and_then(|at| {
        let shape = match view.cursor.shape {
            CursorShape::Hidden => return None,
            CursorShape::Underline => Shape::Line,
            CursorShape::Beam => Shape::Bar,
            CursorShape::Block if focused => Shape::Block,
            CursorShape::Block | CursorShape::HollowBlock => Shape::Hollow,
        };
        let wide = term.grid()[view.cursor.point]
            .flags
            .contains(Flags::WIDE_CHAR);
        Some(Cursor {
            col: at.column.0,
            row: at.line,
            cells: 1 + usize::from(wide),
            shape,
        })
    });
    let page = view.colors[NamedColor::Background].map_or(p.page, number);
    for cell in view.display_iter {
        let Some(Point { line, column }) = point_to_viewport(above, cell.point) else {
            continue;
        };
        if rows.len() <= line {
            rows.resize_with(line + 1, Vec::new);
        }
        let f = cell.flags;
        if f.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let mut ink = resolve(cell.fg, view.colors, p);
        let mut back = resolve(cell.bg, view.colors, p);
        if f.contains(Flags::DIM) {
            ink = faint(ink, back);
        }
        if f.contains(Flags::INVERSE) {
            std::mem::swap(&mut ink, &mut back);
        }
        let here =
            cursor.is_some_and(|c| c.shape == Shape::Block && (c.row, c.col) == (line, column.0));
        if here {
            (ink, back) = (
                page,
                resolve(Color::Named(NamedColor::Cursor), view.colors, p),
            );
        } else if view.selection.is_some_and(|s| s.contains(cell.point)) {
            (ink, back) = (p.picked_ink, p.picked);
        }
        if f.contains(Flags::HIDDEN) {
            ink = back;
        }
        let marks = cell.zerowidth().unwrap_or_default();
        let c = if cell.c.is_control() { ' ' } else { cell.c };
        let run = Run {
            col: column.0,
            cells: 1 + usize::from(f.contains(Flags::WIDE_CHAR)),
            // Nobody needs more marks on one letter, and each makes drawing slower.
            text: std::iter::once(c)
                .chain(marks.iter().take(8).copied())
                .collect(),
            ink,
            page: Some(back).filter(|b| *b != p.page),
            bold: f.contains(Flags::BOLD),
            italic: f.contains(Flags::ITALIC),
            underline: f.intersects(Flags::ALL_UNDERLINES),
            strike: f.contains(Flags::STRIKEOUT),
        };
        let row = &mut rows[line];
        match row.last_mut() {
            Some(last) if joins(last, &run) => {
                last.text.push(c);
                last.cells += 1;
            }
            _ => row.push(run),
        }
    }
    for row in &mut rows {
        row.retain(|r| {
            r.page.is_some() || r.underline || r.strike || r.text.contains(|c| c != ' ')
        });
    }
    Screen {
        rows,
        cursor,
        title: title.to_owned(),
        mouse: view.mode.intersects(TermMode::MOUSE_MODE),
        above,
        history: term.grid().history_size(),
        folder: None,
    }
}

fn joins(last: &Run, next: &Run) -> bool {
    let look = |r: &Run| (r.ink, r.page, r.bold, r.italic, r.underline, r.strike);
    last.text.is_ascii()
        && next.text.is_ascii()
        && next.cells == 1
        && last.col + last.cells == next.col
        && look(last) == look(next)
}
