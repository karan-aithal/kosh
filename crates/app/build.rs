//! Packs the icons into the program with GLib's own tool (part of libgtk-4-dev).
use std::{env, fs, path::Path, process::Command};

/// As `ID` in `main.rs`.
const ID: &str = "io.github.karan_aithal.kosh";

fn main() {
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-changed=../../packaging");
    let dir = "icons/scalable/actions";
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("icons folder")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    // The program's own icon: the usual one and those that can be chosen in the settings.
    let app_icons = [32, 48, 128, 256].into_iter().flat_map(|s| {
        ["", "-folder", "-cube", "-maze"].map(|n| format!("{s}x{s}/apps/filemanager-dev{n}.png"))
    });
    // They are not in the public source: their licence is not known.
    let pictures: Vec<String> = app_icons
        .filter(|f| Path::new("icons").join(f).exists())
        .collect();
    if pictures.len() == 16 {
        println!("cargo:rustc-env=APP_PICTURES=1");
    }
    let files: String = names
        .iter()
        .map(|n| format!("scalable/actions/{n}"))
        .chain(pictures)
        .map(|f| format!("<file>{f}</file>"))
        .chain([format!(
            "<file alias=\"scalable/apps/{ID}.svg\">{ID}.svg</file>"
        )])
        .collect();
    let out = env::var("OUT_DIR").expect("OUT_DIR");
    let xml = Path::new(&out).join("icons.xml");
    fs::write(
        &xml,
        format!("<gresources><gresource prefix=\"/fm/icons\">{files}</gresource></gresources>"),
    )
    .expect("write icons.xml");
    let ok = Command::new("glib-compile-resources")
        .args(["--sourcedir=icons", "--sourcedir=../../packaging"])
        .arg(format!("--target={out}/icons.gresource"))
        .arg(&xml)
        .status()
        .expect("glib-compile-resources is missing: sudo apt install libgtk-4-dev");
    assert!(ok.success(), "glib-compile-resources failed");
}
