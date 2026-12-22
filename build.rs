use std::{env, fs, path::Path};

fn main() {
    for f in ["build.rs", "assets/app.rc", "assets/app.manifest", "assets/icon.ico"] {
        println!("cargo:rerun-if-changed={f}");
    }
    if env::var_os("CARGO_CFG_WINDOWS").is_none() { return }
    let var = |n: &str| env::var(n).unwrap();
    // Forward slashes: a backslash is an escape to both rc.exe and windres.
    let assets = Path::new(&var("CARGO_MANIFEST_DIR")).join("assets").to_str().unwrap().replace('\\', "/");
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(|p| var(&format!("CARGO_PKG_VERSION_{p}"))).join(",") + ",0";
    let rc = fs::read_to_string("assets/app.rc").unwrap()
        .replace("@ASSETS@", &assets).replace("@NUMBERS@", &numbers).replace("@VERSION@", &var("CARGO_PKG_VERSION"));
    let made = Path::new(&var("OUT_DIR")).join("app.rc");
    fs::write(&made, rc).unwrap();
    embed_resource::compile(&made, embed_resource::NONE).manifest_required().unwrap();
}
