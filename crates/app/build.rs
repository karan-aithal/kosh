//! Packs the icons into the program with GLib's own tool (part of libgtk-4-dev).
use std::{env, fs, path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=icons");
    let dir = "icons/scalable/actions";
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("icons folder")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    let files: String = names
        .iter()
        .map(|n| format!("<file>scalable/actions/{n}</file>"))
        .collect();
    let out = env::var("OUT_DIR").expect("OUT_DIR");
    let xml = Path::new(&out).join("icons.xml");
    fs::write(
        &xml,
        format!("<gresources><gresource prefix=\"/fm/icons\">{files}</gresource></gresources>"),
    )
    .expect("write icons.xml");
    let ok = Command::new("glib-compile-resources")
        .arg("--sourcedir=icons")
        .arg(format!("--target={out}/icons.gresource"))
        .arg(&xml)
        .status()
        .expect("glib-compile-resources is missing: sudo apt install libgtk-4-dev");
    assert!(ok.success(), "glib-compile-resources failed");
}
