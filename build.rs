//! Compiles the Windows resources and turns the control IDs from resource.h into Rust constants.

use std::fmt::Write;
use std::{env, fs, path::Path};

fn main() {
    for file in [
        "resource.h",
        "dialog.rc",
        "settings.rc",
        "app.manifest",
        "icon.ico",
    ] {
        println!("cargo:rerun-if-changed=assets/{file}");
    }

    let header = fs::read_to_string("assets/resource.h").expect("assets/resource.h");
    let mut ids = String::new();
    for line in header.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let ["#define", name, value] = words[..] {
            writeln!(ids, "pub const {name}: i32 = {value};").unwrap();
        }
    }
    let out = env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("resource.rs"), ids).unwrap();

    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let part = |name: &str| env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap();
    let macros = [
        format!(
            "VER_NUMBER={},{},{},0",
            part("MAJOR"),
            part("MINOR"),
            part("PATCH")
        ),
        format!("VER_TEXT=\"{version}\""),
    ];
    embed_resource::compile("assets/dialog.rc", &macros)
        .manifest_required()
        .unwrap();
}
