//! Draws one terminal and sends it the keys and the mouse. What it shows comes ready made from
//! the terminal's own thread, so nothing here waits.
use gtk::{gdk, glib, graphene, gsk, pango, prelude::*, subclass::prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
};
use term::{
    At, Button, Colour, Do, Find, Key, Line, Mods, Mouse, Move, Palette, Run, Screen, Shape, Shell,
};

/// Around the letters, in pixels.
const EDGE: f32 = 6.0;
/// Letters that are not ASCII are laid out once each, up to this many.
const LETTERS: usize = 4096;
/// Lines for one step of the wheel.
const STEP: f64 = 3.0;

type Begin = Box<dyn FnOnce(u16, u16, Palette) -> Option<Shell>>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct View {
        /// Starts the shell, once the size is known.
        pub begin: RefCell<Option<Begin>>,
        pub shell: RefCell<Option<Shell>>,
        pub screen: RefCell<Screen>,
        /// The picture was not drawn yet, so the terminal waits with the next.
        pub fresh: Cell<bool>,
        pub grid: Cell<(u16, u16)>,
        /// The shell is on a server.
        pub far: Cell<bool>,
        /// Width and height of a letter.
        pub cell: Cell<(f32, f32)>,
        /// Where the letters stand, from the top of the line.
        pub base: Cell<f32>,
        pub colours: RefCell<Option<Palette>>,
        pub letters: RefCell<HashMap<(String, bool, bool), pango::Layout>>,
        pub drawn: RefCell<Vec<(Vec<Run>, Option<gsk::RenderNode>)>>,
        pub bar: gtk::Adjustment,
        /// The bar follows the terminal now, not the other way round.
        pub following: Cell<bool>,
        pub im: gtk::IMMulticontext,
        /// Text is being marked, or the program follows this button.
        pub held: Cell<Option<Button>>,
        pub pointer: Cell<(usize, usize)>,
        pub wheel: Cell<f64>,
        /// Asked for with the right button.
        pub on_menu: RefCell<Option<super::OnMenu>>,
        /// Ctrl+Shift with a letter, F-keys and such that this panel uses itself.
        pub on_key: RefCell<Option<super::OnKey>>,
        /// Clicked with Ctrl.
        pub on_open: RefCell<Option<super::OnOpen>>,
        /// Something was typed.
        pub on_type: RefCell<Option<Box<dyn Fn()>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for View {
        const NAME: &'static str = "FmTerminal";
        type Type = super::View;
        type ParentType = gtk::Widget;
        fn class_init(c: &mut Self::Class) {
            c.set_css_name("terminal");
        }
    }

    impl ObjectImpl for View {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().listen();
        }
    }

    impl WidgetImpl for View {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (120, 600, -1, -1),
                _ => (60, 240, -1, -1),
            }
        }

        fn size_allocate(&self, w: i32, h: i32, _: i32) {
            self.obj().fit(w as f32, h as f32);
        }

        fn snapshot(&self, s: &gtk::Snapshot) {
            self.obj().draw(s);
        }

        fn realize(&self) {
            self.parent_realize();
            self.im.set_client_widget(Some(&*self.obj()));
        }

        fn unrealize(&self) {
            self.im.set_client_widget(None::<&gtk::Widget>);
            self.parent_unrealize();
        }
    }
}

type OnMenu = Box<dyn Fn(f64, f64)>;
type OnOpen = Box<dyn Fn(At)>;
/// Gives back whether it used the key.
type OnKey = Box<dyn Fn(gdk::Key, Mods) -> bool>;

glib::wrapper! {
    pub struct View(ObjectSubclass<imp::View>) @extends gtk::Widget,
        @implements gtk::Buildable, gtk::ConstraintTarget;
}

impl View {
    pub fn new(
        begin: impl FnOnce(u16, u16, Palette) -> Option<Shell> + 'static,
        on_type: impl Fn() + 'static,
        on_key: impl Fn(gdk::Key, Mods) -> bool + 'static,
        on_menu: impl Fn(f64, f64) + 'static,
        on_open: impl Fn(At) + 'static,
    ) -> Self {
        let v: Self = glib::Object::builder()
            .property("focusable", true)
            .property("hexpand", true)
            .property("vexpand", true)
            .property("overflow", gtk::Overflow::Hidden)
            .build();
        let i = v.imp();
        *i.begin.borrow_mut() = Some(Box::new(begin));
        *i.on_type.borrow_mut() = Some(Box::new(on_type));
        *i.on_key.borrow_mut() = Some(Box::new(on_key));
        *i.on_menu.borrow_mut() = Some(Box::new(on_menu));
        *i.on_open.borrow_mut() = Some(Box::new(on_open));
        crate::look::spoken(&v, "Terminal");
        v
    }

    pub fn is_far(&self) -> bool {
        self.imp().far.get()
    }

    pub fn set_far(&self, far: bool) {
        self.imp().far.set(far);
    }

    pub fn bar(&self) -> &gtk::Adjustment {
        &self.imp().bar
    }

    pub fn tell(&self, what: Do) {
        if let Some(shell) = &*self.imp().shell.borrow() {
            shell.send(what);
        }
    }

    /// A key, or text, for the program.
    fn typed(&self, what: Do) {
        self.tell(what);
        if let Some(f) = &*self.imp().on_type.borrow() {
            f();
        }
    }

    pub fn paste(&self, text: String) {
        self.typed(Do::Paste(text));
    }

    /// A new picture from the terminal.
    pub fn show_screen(&self, screen: Screen) {
        let i = self.imp();
        let (all, page) = (screen.history + screen.rows.len(), screen.rows.len());
        i.following.set(true);
        i.bar.configure(
            (screen.history - screen.above.min(screen.history)) as f64,
            0.0,
            all as f64,
            1.0,
            page as f64,
            page as f64,
        );
        i.following.set(false);
        i.screen.replace(screen);
        i.fresh.set(true);
        self.queue_draw();
    }

    /// The size of a letter now. All that was laid out is forgotten if it changed.
    fn letter(&self) -> (f32, f32) {
        let i = self.imp();
        let sample = self.create_pango_layout(Some(&"M".repeat(64)));
        let (w, h) = sample.size();
        let unit = pango::SCALE as f32;
        let now = ((w as f32 / 64.0 / unit).max(1.0), (h as f32 / unit).ceil());
        i.base.set(sample.baseline() as f32 / unit);
        if i.cell.replace(now) != now {
            i.letters.borrow_mut().clear();
            i.drawn.borrow_mut().clear();
        }
        now
    }

    /// Tells the terminal how much fits, and starts the shell the first time.
    fn fit(&self, w: f32, h: f32) {
        let i = self.imp();
        let (cw, ch) = self.letter();
        let count = |all: f32, one: f32| ((all - 2.0 * EDGE) / one).floor().clamp(1.0, 1000.0);
        let grid = (count(w, cw) as u16, count(h, ch) as u16);
        if let Some(begin) = i.begin.take() {
            i.grid.set(grid);
            let p = self.palette();
            *i.colours.borrow_mut() = Some(p.clone());
            *i.shell.borrow_mut() = begin(grid.0, grid.1, p);
            self.tell(Do::Focus(self.has_focus()));
        } else if i.grid.replace(grid) != grid {
            let (cols, rows) = grid;
            self.tell(Do::Size { cols, rows });
        }
    }

    /// The colours of the window's own style.
    fn palette(&self) -> Palette {
        let style = self.style_context();
        let get = |name: &str, or: u8| match style.lookup_color(name) {
            Some(c) => {
                let part = |v: f32| (v * 255.0).round() as u8;
                Colour(part(c.red()), part(c.green()), part(c.blue()))
            }
            None => Colour(or, or, or),
        };
        let (ink, page, picked) = (get("ink", 220), get("page", 30), get("picked", 80));
        let hex = |c: u32| Colour((c >> 16) as u8, (c >> 8) as u8, c as u8);
        let dark = page.0 < 128;
        let basic = if dark { DARK } else { LIGHT };
        // With high contrast nothing is tinted: marked text is turned round.
        let (picked, picked_ink) = match picked == page {
            true => (ink, page),
            false => (picked, ink),
        };
        Palette {
            basic: basic.map(hex),
            ink,
            page,
            picked,
            picked_ink,
        }
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let i = self.imp();
        let (cw, ch) = self.letter();
        let p = self.palette();
        if i.colours.borrow().as_ref() != Some(&p) {
            *i.colours.borrow_mut() = Some(p.clone());
            self.tell(Do::Colours(Box::new(p.clone())));
        }
        let screen = i.screen.borrow();
        s.translate(&graphene::Point::new(EDGE, EDGE));
        let mut drawn = i.drawn.borrow_mut();
        drawn.resize(screen.rows.len(), Default::default());
        for (n, (row, old)) in screen.rows.iter().zip(drawn.iter_mut()).enumerate() {
            if old.0 != *row {
                *old = (row.clone(), self.draw_row(row));
            }
            if let Some(node) = &old.1 {
                s.save();
                s.translate(&graphene::Point::new(0.0, n as f32 * ch));
                s.append_node(node);
                s.restore();
            }
        }
        if let Some(c) = screen.cursor {
            let (x, y) = (c.col as f32 * cw, c.row as f32 * ch);
            let (w, ink) = (c.cells as f32 * cw, rgba(p.ink));
            let fill = |x, y, w, h| s.append_color(&ink, &graphene::Rect::new(x, y, w, h));
            match c.shape {
                Shape::Block => {}
                Shape::Bar => fill(x, y, 2.0, ch),
                Shape::Line => fill(x, y + ch - 2.0, w, 2.0),
                Shape::Hollow => {
                    fill(x, y, w, 1.0);
                    fill(x, y + ch - 1.0, w, 1.0);
                    fill(x, y, 1.0, ch);
                    fill(x + w - 1.0, y, 1.0, ch);
                }
            }
            // Where an input method shows its choices.
            let e = EDGE;
            i.im.set_cursor_location(&gdk::Rectangle::new(
                (x + e) as i32,
                (y + e) as i32,
                w as i32,
                ch as i32,
            ));
        }
        if i.fresh.replace(false) {
            self.tell(Do::Next);
        }
    }

    fn draw_row(&self, row: &[Run]) -> Option<gsk::RenderNode> {
        let (cw, ch) = self.imp().cell.get();
        let s = gtk::Snapshot::new();
        for r in row {
            if let Some(page) = r.page {
                // To whole pixels, or fine lines show between neighbours.
                let (from, to) = (r.col as f32 * cw, (r.col + r.cells) as f32 * cw);
                let area = graphene::Rect::new(from.round(), 0.0, to.round() - from.round(), ch);
                s.append_color(&rgba(page), &area);
            }
        }
        for r in row {
            let (x, w, ink) = (r.col as f32 * cw, r.cells as f32 * cw, rgba(r.ink));
            if r.text.contains(|c| c != ' ') {
                let text = self.lay_out(r);
                // A letter from another font can be higher, but stands on the same line.
                let y = self.imp().base.get() - text.baseline() as f32 / pango::SCALE as f32;
                s.save();
                s.translate(&graphene::Point::new(x, y.round()));
                s.append_layout(&text, &ink);
                s.restore();
            }
            if r.underline {
                s.append_color(&ink, &graphene::Rect::new(x, ch - 2.0, w, 1.0));
            }
            if r.strike {
                s.append_color(&ink, &graphene::Rect::new(x, (ch / 2.0).round(), w, 1.0));
            }
        }
        s.to_node()
    }

    fn lay_out(&self, r: &Run) -> pango::Layout {
        let make = || {
            let l = self.create_pango_layout(Some(&r.text));
            let a = pango::AttrList::new();
            if r.bold {
                a.insert(pango::AttrInt::new_weight(pango::Weight::Bold));
            }
            if r.italic {
                a.insert(pango::AttrInt::new_style(pango::Style::Italic));
            }
            l.set_attributes(Some(&a));
            l
        };
        if r.text.is_ascii() {
            return make();
        }
        let mut letters = self.imp().letters.borrow_mut();
        if letters.len() >= LETTERS {
            letters.clear();
        }
        let key = (r.text.clone(), r.bold, r.italic);
        letters.entry(key).or_insert_with(make).clone()
    }

    fn at(&self, x: f64, y: f64) -> At {
        let (cw, ch) = self.imp().cell.get();
        let (x, y) = ((x as f32 - EDGE) / cw, (y as f32 - EDGE) / ch);
        At {
            col: x.max(0.0) as usize,
            row: y.max(0.0) as usize,
            right: x.fract() >= 0.5,
        }
    }

    fn mouse(&self, button: Button, what: Move, x: f64, y: f64, mods: Mods) -> Mouse {
        let (at, (cols, rows)) = (self.at(x, y), self.imp().grid.get());
        Mouse {
            button,
            what,
            col: at.col.min(usize::from(cols) - 1),
            row: at.row.min(usize::from(rows) - 1),
            mods,
        }
    }

    /// Marked text goes where the middle button takes it from, as everywhere.
    fn offer(&self) {
        let v = self.clone();
        glib::spawn_future_local(async move {
            let text = v.marked().await;
            if !text.is_empty() {
                v.display().primary_clipboard().set_text(&text);
            }
        });
    }

    pub async fn marked(&self) -> String {
        let (to, answer) = futures_channel::oneshot::channel();
        self.tell(Do::Copy(Box::new(move |t| drop(to.send(t)))));
        answer.await.unwrap_or_default()
    }

    /// Whether there is any.
    pub async fn find(&self, text: String, how: Find) -> bool {
        let (to, answer) = futures_channel::oneshot::channel();
        self.tell(Do::Find(
            text,
            how,
            Box::new(move |f| {
                let _ = to.send(f);
            }),
        ));
        answer.await.unwrap_or_default()
    }

    /// The text around a place.
    pub async fn line(&self, at: At) -> Line {
        let (to, answer) = futures_channel::oneshot::channel();
        self.tell(Do::Line(at, Box::new(move |l| drop(to.send(l)))));
        answer.await.unwrap_or_default()
    }

    /// The program that runs in it, if it is not the shell waiting for a command.
    pub async fn busy(&self) -> Option<String> {
        let (to, answer) = futures_channel::oneshot::channel();
        self.tell(Do::Busy(Box::new(move |t| drop(to.send(t)))));
        answer.await.ok().flatten()
    }

    /// Takes the shell there, or tells why not.
    pub async fn go(&self, folder: PathBuf) -> Result<(), String> {
        let (to, answer) = futures_channel::oneshot::channel();
        self.typed(Do::Go(folder, Box::new(move |r| drop(to.send(r)))));
        let ended = |_| Err("The terminal has ended".into());
        answer.await.unwrap_or_else(ended)
    }

    /// Where the shell is.
    pub fn folder(&self) -> Option<PathBuf> {
        self.imp().screen.borrow().folder.clone()
    }

    fn listen(&self) {
        let keys = gtk::EventControllerKey::new();
        let im = &self.imp().im;
        im.set_use_preedit(false);
        keys.set_im_context(Some(im));
        let v = self.downgrade();
        im.connect_commit(move |_, text| {
            if let Some(v) = v.upgrade() {
                v.typed(Do::Type(text.into()));
            }
        });
        let v = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            v.upgrade()
                .map_or(glib::Propagation::Proceed, |v| v.key(key, held(state)))
        });
        self.add_controller(keys);

        let focus = gtk::EventControllerFocus::new();
        let tell = |on| {
            let v = self.downgrade();
            move |_: &gtk::EventControllerFocus| {
                if let Some(v) = v.upgrade() {
                    v.tell(Do::Focus(on));
                }
            }
        };
        focus.connect_enter(tell(true));
        focus.connect_leave(tell(false));
        self.add_controller(focus);

        let bar = &self.imp().bar;
        let v = self.downgrade();
        bar.connect_value_changed(move |b| {
            let Some(v) = v.upgrade().filter(|v| !v.imp().following.get()) else {
                return;
            };
            let above = b.upper() - b.page_size() - b.value();
            v.tell(Do::ScrollTo(above.round().max(0.0) as usize));
        });
        self.listen_to_mouse();
    }

    fn listen_to_mouse(&self) {
        let click = gtk::GestureClick::builder().button(0).build();
        let v = self.downgrade();
        click.connect_pressed(move |g, n, x, y| {
            let Some(v) = v.upgrade() else { return };
            v.grab_focus();
            let button = match g.current_button() {
                1 => Button::Left,
                2 => Button::Middle,
                3 => Button::Right,
                _ => return,
            };
            let mods = held(g.current_event_state());
            v.imp().held.set(Some(button));
            // Shift is for the terminal itself, also in a program that asked for the mouse.
            if v.imp().screen.borrow().mouse && !mods.shift {
                v.tell(Do::Mouse(v.mouse(button, Move::Press, x, y, mods)));
                return;
            }
            match button {
                // Opens what is there, once the button is up again.
                Button::Left if mods.ctrl => v.imp().held.set(None),
                Button::Left => {
                    let clicks = (n.max(1) as u32 - 1) % 3 + 1;
                    let at = v.at(x, y);
                    v.tell(Do::Mark { clicks, at });
                }
                Button::Middle => super::paste(&v, &v.display().primary_clipboard()),
                _ => {
                    if let Some(f) = &*v.imp().on_menu.borrow() {
                        f(x, y);
                    }
                }
            }
        });
        let v = self.downgrade();
        click.connect_released(move |g, n, x, y| {
            let Some(v) = v.upgrade() else { return };
            let mods = held(g.current_event_state());
            let mine = mods.shift || !v.imp().screen.borrow().mouse;
            if (g.current_button(), n) == (1, 1) && mods.ctrl && mine {
                if let Some(f) = &*v.imp().on_open.borrow() {
                    f(v.at(x, y));
                }
            }
        });
        self.add_controller(click);

        // Also outside of the window, for as long as the button is down.
        let drag = gtk::GestureDrag::builder().button(0).build();
        let v = self.downgrade();
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(v), Some((x, y))) = (v.upgrade(), g.start_point()) else {
                return;
            };
            v.moved(x + dx, y + dy, held(g.current_event_state()));
        });
        let v = self.downgrade();
        drag.connect_drag_end(move |g, dx, dy| {
            let (Some(v), Some((x, y))) = (v.upgrade(), g.start_point()) else {
                return;
            };
            let (x, y, mods) = (x + dx, y + dy, held(g.current_event_state()));
            let Some(button) = v.imp().held.take() else {
                return;
            };
            if v.imp().screen.borrow().mouse && !mods.shift {
                v.tell(Do::Mouse(v.mouse(button, Move::Release, x, y, mods)));
            } else if button == Button::Left {
                v.offer();
            }
        });
        self.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        let v = self.downgrade();
        motion.connect_motion(move |c, x, y| {
            let Some(v) = v.upgrade() else { return };
            let at = v.at(x, y);
            let new = v.imp().pointer.replace((at.col, at.row)) != (at.col, at.row);
            if new && v.imp().held.get().is_none() && v.imp().screen.borrow().mouse {
                let mods = held(c.current_event_state());
                v.tell(Do::Mouse(v.mouse(Button::None, Move::To, x, y, mods)));
            }
        });
        self.add_controller(motion);

        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let v = self.downgrade();
        wheel.connect_scroll(move |c, _, dy| {
            let Some(v) = v.upgrade() else {
                return glib::Propagation::Proceed;
            };
            // Touch pads move by parts of a line.
            let all = v.imp().wheel.get() - dy * STEP;
            v.imp().wheel.set(all.fract());
            let (col, row) = v.imp().pointer.get();
            let at = Mouse {
                button: Button::None,
                what: Move::Press,
                col,
                row,
                mods: held(c.current_event_state()),
            };
            if all.trunc() != 0.0 {
                v.tell(Do::Wheel(all.trunc() as i32, at));
            }
            glib::Propagation::Stop
        });
        self.add_controller(wheel);
    }

    fn moved(&self, x: f64, y: f64, mods: Mods) {
        let Some(button) = self.imp().held.get() else {
            return;
        };
        if self.imp().screen.borrow().mouse && !mods.shift {
            self.tell(Do::Mouse(self.mouse(button, Move::To, x, y, mods)));
        } else if button == Button::Left {
            // Above or below the edge there is more.
            // ponytail: one line for each move of the mouse, not while it is held still there.
            if y < 0.0 {
                self.tell(Do::Scroll(1));
            } else if y > f64::from(self.height()) {
                self.tell(Do::Scroll(-1));
            }
            self.tell(Do::MarkTo(self.at(x, y)));
        }
    }

    /// F-keys and Ctrl+Shift belong to the window, all else to the program. F-keys that the
    /// window uses do not come here at all.
    fn key(&self, key: gdk::Key, m: Mods) -> glib::Propagation {
        use gdk::Key as K;
        if let Some(f) = &*self.imp().on_key.borrow() {
            if f(key, m) {
                return glib::Propagation::Stop;
            }
        }
        let rows = i32::from(self.imp().grid.get().1);
        if m.shift && !m.ctrl && !m.alt {
            let far = term::HISTORY as i32;
            let by = match key {
                K::Page_Up | K::KP_Page_Up => rows - 1,
                K::Page_Down | K::KP_Page_Down => 1 - rows,
                K::Home | K::KP_Home => far,
                K::End | K::KP_End => -far,
                _ => 0,
            };
            if by != 0 {
                self.tell(Do::Scroll(by));
                return glib::Propagation::Stop;
            }
        }
        let k = match key {
            K::Return | K::KP_Enter | K::ISO_Enter => Key::Enter,
            K::Tab | K::ISO_Left_Tab | K::KP_Tab => Key::Tab,
            K::BackSpace => Key::Backspace,
            K::Escape => Key::Escape,
            K::Up | K::KP_Up => Key::Up,
            K::Down | K::KP_Down => Key::Down,
            K::Left | K::KP_Left => Key::Left,
            K::Right | K::KP_Right => Key::Right,
            K::Home | K::KP_Home => Key::Home,
            K::End | K::KP_End => Key::End,
            K::Insert | K::KP_Insert => Key::Insert,
            K::Delete | K::KP_Delete => Key::Delete,
            K::Page_Up | K::KP_Page_Up => Key::PageUp,
            K::Page_Down | K::KP_Page_Down => Key::PageDown,
            K::F1 => Key::F(1),
            K::F2 => Key::F(2),
            K::F3 => Key::F(3),
            K::F4 => Key::F(4),
            K::F5 => Key::F(5),
            K::F6 => Key::F(6),
            K::F7 => Key::F(7),
            K::F8 => Key::F(8),
            K::F9 => Key::F(9),
            K::F10 => Key::F(10),
            K::F11 => Key::F(11),
            K::F12 => Key::F(12),
            _ => match key.to_unicode() {
                // Ctrl+Shift+T opens the last tab again, for example.
                Some(c) if !(m.ctrl && m.shift && c.is_alphabetic()) => Key::Char(c),
                _ => return glib::Propagation::Proceed,
            },
        };
        self.typed(Do::Key(k, m));
        glib::Propagation::Stop
    }
}

fn held(s: gdk::ModifierType) -> Mods {
    use gdk::ModifierType as M;
    Mods {
        shift: s.contains(M::SHIFT_MASK),
        alt: s.contains(M::ALT_MASK),
        ctrl: s.contains(M::CONTROL_MASK),
    }
}

fn rgba(c: Colour) -> gdk::RGBA {
    let part = |v: u8| f32::from(v) / 255.0;
    gdk::RGBA::new(part(c.0), part(c.1), part(c.2), 1.0)
}

/// Black, red, green, yellow, blue, magenta, cyan and white, then the bright ones.
const DARK: [u32; 16] = [
    0x3A3F49, 0xEF7B7B, 0x8CC47F, 0xD9A441, 0x74A5E5, 0xB79BEA, 0x4DB6C6, 0xC3C8D0, 0x737A86,
    0xFF9C9C, 0xA8DB9C, 0xF0C468, 0x9CC2F5, 0xD0B9FA, 0x7BD3E0, 0xF2F4F7,
];
const LIGHT: [u32; 16] = [
    0x292C33, 0xC73A3A, 0x34762D, 0x94680A, 0x315FA5, 0x7A48B8, 0x14808F, 0x8A8F98, 0x5F646D,
    0xDB4F4F, 0x45913D, 0xA97A14, 0x4577C2, 0x9463D1, 0x1F97A7, 0xD2D5DA,
];
