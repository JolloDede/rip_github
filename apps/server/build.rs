//! Puts the Tailwind build into release binaries, see `handlers::stylesheet`.

use std::{env, fs, path::Path};

const CSS: &str = "assets/output.css";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Debug builds read the file at run time, so they need no rebuild for it.
    let css = if env::var("PROFILE").as_deref() == Ok("release") {
        println!("cargo:rerun-if-changed={CSS}");
        fs::read_to_string(CSS).unwrap_or_else(|err| {
            println!("cargo:warning={CSS}: {err}. The site will have no styling; run `just css` first.");
            String::new()
        })
    } else {
        String::new()
    };
    let out = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    fs::write(Path::new(&out).join("app.css"), css).expect("writing app.css");
}
