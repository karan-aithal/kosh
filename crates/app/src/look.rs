//! Icons, colours, and following the desktop's light or dark setting.
use gtk::{gio, glib, prelude::*};
use std::{cell::Cell, cell::RefCell};

thread_local! {
    /// As in the settings: 0 follows the desktop, 1 is light, 2 is dark.
    static THEME: Cell<usize> = const { Cell::new(0) };
    /// Applies the colours again. Not there while a high-contrast theme is in use.
    static PAINT: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// False when a high-contrast desktop theme is left in charge.
pub fn own_colours() -> bool {
    PAINT.with_borrow(Option::is_some)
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
    if user_theme.to_lowercase().contains("contrast") {
        return; // The owner needs that theme more than our colours.
    }
    let css = gtk::CssProvider::new();
    let level = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION;
    gtk::style_context_add_provider_for_display(&display, &css, level);
    // GTK's own plain theme below ours, so the result is the same with every desktop theme.
    settings.set_gtk_theme_name(Some("Default"));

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
        let dark = match (THEME.get(), read("color-scheme").as_deref()) {
            (1, _) | (0, Some("prefer-light")) => false,
            (2, _) | (0, Some("prefer-dark")) => true,
            _ => read("gtk-theme")
                .unwrap_or_else(|| user_theme.clone())
                .ends_with("-dark"),
        };
        settings.set_gtk_application_prefer_dark_theme(dark);
        let colours = if dark { DARK } else { LIGHT };
        css.load_from_data(&format!("{colours}{}", include_str!("style.css")));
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
    b.set_tooltip_text(Some(tip));
    if !action.is_empty() {
        b.set_action_name(Some(action));
    }
    b
}

pub fn menu_button(icon: &str, tip: &str, menu: &gio::Menu) -> gtk::MenuButton {
    let b = gtk::MenuButton::builder()
        .icon_name(icon)
        .menu_model(menu)
        .tooltip_text(tip)
        .build();
    b.add_css_class("flat");
    b
}
