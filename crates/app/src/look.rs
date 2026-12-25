//! Icons, colours, and following the desktop's light or dark setting.
use gtk::{gio, glib, prelude::*};
use std::{cell::Cell, cell::RefCell};

thread_local! {
    /// As in the settings: 0 follows the desktop, 1 is light, 2 is dark.
    static THEME: Cell<usize> = const { Cell::new(0) };
    /// Applies the colours again.
    static PAINT: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// What a screen reader calls a widget.
///
/// One of two `unsafe` places in the project; the other is `return_memory`. GTK has had this function since 4.0, but the Rust
/// library offers it only from 4.10 on, and Ubuntu 22.04 has 4.6. Without it every button is
/// read out as "GtkImage" and every file as "GtkListItemWidget".
#[allow(unsafe_code)]
pub fn spoken(w: &impl IsA<gtk::Widget>, text: &str) {
    use glib::translate::ToGlibPtr;
    use std::ffi::{c_int, c_void};
    extern "C" {
        /// As in gtk/gtkaccessible.h. The class pointer stands for any `GtkAccessible`.
        fn gtk_accessible_update_property_value(
            widget: *mut c_void,
            count: c_int,
            properties: *mut c_int,
            values: *const glib::gobject_ffi::GValue,
        );
    }
    let widget: *mut gtk::ffi::GtkWidget = w.as_ref().to_glib_none().0;
    let mut label: c_int = gtk::ffi::GTK_ACCESSIBLE_PROPERTY_LABEL;
    let value = text.to_value();
    // SAFETY: `widget` is a live GtkWidget for as long as `w` is borrowed, and every GtkWidget
    // is a GtkAccessible. Exactly one property and one value are passed, as `count` says, and
    // the value holds a string, which is the type of this property. GTK copies the string and
    // keeps none of the pointers. GTK objects cannot leave the main thread.
    unsafe {
        gtk_accessible_update_property_value(widget.cast(), 1, &mut label, value.to_glib_none().0);
    }
}

/// The same words for the eye, as a tooltip, and for a screen reader.
pub fn name(w: &impl IsA<gtk::Widget>, text: &str) {
    w.set_tooltip_text(Some(text));
    // GTK calls a button with only a picture after the picture.
    let picture = w.as_ref().first_child().filter(|c| c.is::<gtk::Image>());
    match picture.filter(|_| w.is::<gtk::Button>()) {
        Some(p) => spoken(&p, text),
        None => spoken(w, text),
    }
}

/// An icon that only repeats what the text beside it says, so it is not read out.
pub fn icon(name: &str) -> gtk::Image {
    gtk::Image::builder()
        .icon_name(name)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build()
}

/// Escape closes this window.
pub fn escape_closes(win: &gtk::Window) {
    let keys = gtk::EventControllerKey::new();
    let w = win.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| match (key, w.upgrade()) {
        (gtk::gdk::Key::Escape, Some(w)) => {
            w.close();
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    win.add_controller(keys);
}

/// How much larger than usual the text is, for sizes given in pixels.
pub fn text_scale(w: &impl IsA<gtk::Widget>) -> f64 {
    let sample = w.create_pango_layout(Some("0000-00-00 00:00"));
    (f64::from(sample.pixel_size().0) / 118.0).max(1.0)
}

pub fn set_theme(theme: usize) {
    if THEME.replace(theme) != theme {
        PAINT.with_borrow(|p| {
            if let Some(p) = p {
                p();
            }
        });
    }
}

const DARK: &str = "
@define-color chrome #21252B; @define-color page #282C33; @define-color stripe #2C3038;
@define-color picked #3B4B60; @define-color here #313E50; @define-color tab #374457;
@define-color line #35373F; @define-color ink #DCE0E5; @define-color dim #9DA2AB;
@define-color accent #74A5E5; @define-color folder #83AADE; @define-color on_accent #1B1F24;
@define-color teal #35A7B8; @define-color orange #F0994A; @define-color pink #E57DA8;
@define-color violet #A78BE8; @define-color red #EF7B7B; @define-color amber #D9A441;";
const LIGHT: &str = "
@define-color chrome #EBEBEC; @define-color page #FAFAFA; @define-color stripe #F5F5F5;
@define-color picked #D9E0EC; @define-color here #D0D6E1; @define-color tab #DEE4EE;
@define-color line #DBDBDD; @define-color ink #292C33; @define-color dim #5F646D;
@define-color accent #315FA5; @define-color folder #456DA9; @define-color on_accent #FFFFFF;
@define-color teal #14808F; @define-color orange #C9650F; @define-color pink #B83B70;
@define-color violet #6B47C7; @define-color red #C73A3A; @define-color amber #94680A;";

/// For people who need it: black and white, and lines around things instead of tints.
const HIGH_LIGHT: &str = "
@define-color chrome #FFFFFF; @define-color page #FFFFFF; @define-color stripe #FFFFFF;
@define-color picked #FFFFFF; @define-color here #FFFFFF; @define-color tab #FFFFFF;
@define-color line #000000; @define-color ink #000000; @define-color dim #000000;
@define-color accent #00339A; @define-color folder #000000; @define-color on_accent #FFFFFF;
@define-color teal #000000; @define-color orange #000000; @define-color pink #000000;
@define-color violet #000000; @define-color red #000000; @define-color amber #000000;";
const HIGH_DARK: &str = "
@define-color chrome #000000; @define-color page #000000; @define-color stripe #000000;
@define-color picked #000000; @define-color here #000000; @define-color tab #000000;
@define-color line #FFFFFF; @define-color ink #FFFFFF; @define-color dim #FFFFFF;
@define-color accent #8AC4FF; @define-color folder #FFFFFF; @define-color on_accent #000000;
@define-color teal #FFFFFF; @define-color orange #FFFFFF; @define-color pink #FFFFFF;
@define-color violet #FFFFFF; @define-color red #FFFFFF; @define-color amber #FFFFFF;";
const HIGH: &str = "
row:selected, .tiles > child:selected { box-shadow: inset 0 0 0 2px @accent; }
notebook > header tab:checked { box-shadow: inset 0 0 0 1px @ink; }
notebook.active > header tab:checked { box-shadow: inset 0 0 0 3px @accent; }
.terminals button:checked { box-shadow: inset 0 0 0 2px @accent; }
.kind { background: none; }
.crumbs button.star.on image { color: @accent; }
.sidebar row:hover, .tiles > child:hover, .files listview row:hover { box-shadow: inset 0 0 0 1px @ink; }";

pub fn set_up() {
    let (Some(display), Some(settings)) = (gtk::gdk::Display::default(), gtk::Settings::default())
    else {
        return;
    };
    static ICONS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icons.gresource"));
    match gio::Resource::from_data(&glib::Bytes::from_static(ICONS)) {
        Ok(r) => gio::resources_register(&r),
        Err(e) => eprintln!("the icons could not be loaded: {e}"),
    }
    gtk::IconTheme::for_display(&display).add_resource_path("/fm/icons");

    let user_theme = settings.gtk_theme_name().unwrap_or_default().to_string();
    let css = gtk::CssProvider::new();
    let level = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION;
    gtk::style_context_add_provider_for_display(&display, &css, level);
    let schema = gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup("org.gnome.desktop.interface", true));
    let desktop = schema.map(|_| gio::Settings::new("org.gnome.desktop.interface"));
    let source = desktop.clone();
    let paint = std::rc::Rc::new(move || {
        let d = source.as_ref();
        let read = |key: &str| {
            let d = d?;
            let known = d.settings_schema()?.has_key(key);
            known.then(|| d.string(key).to_string())
        };
        let theme = read("gtk-theme").unwrap_or_else(|| user_theme.clone());
        let theme = theme.to_lowercase();
        let dark = match (THEME.get(), read("color-scheme").as_deref()) {
            (1, _) | (0, Some("prefer-light")) => false,
            (2, _) | (0, Some("prefer-dark")) => true,
            _ => theme.ends_with("-dark") || theme.ends_with("inverse"),
        };
        settings.set_gtk_application_prefer_dark_theme(dark);
        // GTK's own plain theme below ours, so the result is the same with every desktop theme.
        let (base, colours, more) = match (theme.contains("contrast"), dark) {
            (false, false) => ("Default", LIGHT, ""),
            (false, true) => ("Default", DARK, ""),
            (true, false) => ("Default-hc", HIGH_LIGHT, HIGH),
            (true, true) => ("Default-hc", HIGH_DARK, HIGH),
        };
        settings.set_gtk_theme_name(Some(base));
        css.load_from_data(&format!("{colours}{}{more}", include_str!("style.css")));
    });
    paint();
    let p = paint.clone();
    PAINT.set(Some(Box::new(move || p())));
    if let Some(d) = desktop {
        d.connect_changed(None, move |_, key| {
            if key == "color-scheme" || key == "gtk-theme" {
                paint();
            }
        });
        // The signal lives as long as the settings object: the whole run.
        std::mem::forget(d);
    }
}

/// A flat icon button that runs a window action and leaves the keyboard focus where it is.
pub fn button(icon: &str, tip: &str, action: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.set_focus_on_click(false);
    name(&b, tip);
    if !action.is_empty() {
        b.set_action_name(Some(action));
    }
    b
}

pub fn menu_button(icon: &str, tip: &str, menu: &gio::Menu) -> gtk::MenuButton {
    let b = gtk::MenuButton::builder()
        .icon_name(icon)
        .menu_model(menu)
        .build();
    b.set_tooltip_text(Some(tip));
    spoken(&b, "menu");
    if let Some(inner) = b.first_child() {
        spoken(&inner, tip); // this part takes the focus
    }
    b.add_css_class("flat");
    b
}

/// Gives memory that was freed back to the system, a second from now. By itself the C library
/// keeps it: hundreds of megabytes after going through 500,000 names.
#[allow(unsafe_code)]
pub fn return_memory() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    let trim = || {
        // SAFETY: takes a plain number, may be called from any thread, and touches free memory only.
        unsafe { malloc_trim(0) };
    };
    glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
        gtk::gio::spawn_blocking(trim);
    });
}
