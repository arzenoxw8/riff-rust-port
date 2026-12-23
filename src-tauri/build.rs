use std::path::Path;
use std::process::Command;
use std::{env, fs};

fn drag_rules(css: &str, out: &mut String) {
    const PROPERTY: &str = "-webkit-app-region:";
    let mut from = 0;
    while let Some(found) = css[from..].find(PROPERTY) {
        let at = from + found;
        from = at + PROPERTY.len();
        let Some(open) = css[..at].rfind('{') else { continue };
        let start = css[..open].rfind(['{', '}', ';', '>']).map_or(0, |i| i + 1);
        let start = if css[..open].rfind('>').is_some_and(|i| i + 1 == start && !css[..i].ends_with("style")) {
            css[..open].rfind(['{', '}', ';']).map_or(0, |i| i + 1)
        } else {
            start
        };
        let end = css[from..].find([';', '}']).map_or(css.len(), |i| from + i);
        let mut selector = css[start..open].to_string();
        while let (Some(a), Some(b)) = (selector.find("/*"), selector.find("*/")) {
            selector.replace_range(a..b + 2, "");
        }
        out.push_str(&format!("{}{{--riff-drag:{}}}\n", selector.trim(), css[from..end].trim()));
    }
}

fn gpu_library() {
    println!("cargo:rerun-if-changed=gpu/hide.rs");
    fs::create_dir_all("gen").unwrap();
    let built = Command::new(env::var("RUSTC").unwrap())
        .args(["gpu/hide.rs", "--crate-name", "riff_gpu", "--crate-type", "cdylib", "--edition", "2021"])
        .args(["-O", "-C", "panic=abort", "-C", "strip=symbols", "-o", "gen/libriff-gpu.so"])
        .args(["--target", &env::var("TARGET").unwrap()])
        .status();
    assert!(built.is_ok_and(|s| s.success()), "could not build gpu/hide.rs");
}

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        gpu_library();
    }
    let renderer = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../src/renderer");
    let mut out = String::new();
    for name in ["styles.css", "welcome.html"] {
        let path = renderer.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        if name == "welcome.html" {
            out.push_str("/*welcome*/\n");
        }
        drag_rules(&fs::read_to_string(path).unwrap(), &mut out);
    }
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("drag.css"), out).unwrap();
    tauri_build::build();
}
