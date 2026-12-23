use crate::jre;
use crate::js::{self, Js};
use crate::paths::{read_json, DATA_DIR};
use crate::themes::meta;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 1024 * 1024;
const EXAMPLE: &str = "/**\n * @name Hello plugin\n * @author Riff\n * @version 1.0.0\n * @description Shows a message when the track changes. Edit or delete this file.\n */\nconst off = Riff.on('trackchange', (track) => Riff.toast('Now playing: ' + track.title));\nreturn { stop() { off(); } };\n";

pub fn dir() -> PathBuf {
    let dir = DATA_DIR.join("plugins");
    if !dir.exists() && fs::create_dir_all(&dir).is_ok() {
        let _ = fs::write(dir.join("example-hello.js"), EXAMPLE);
    }
    dir
}

fn safe_name(name: &str) -> bool {
    jre!(r"^[\w.\- ]+\.js$").test(name) && !name.contains("..")
}

fn enabled() -> Map<String, Value> {
    read_json(&dir().join("plugins.json")).and_then(|j| j.at("enabled").as_object().cloned()).unwrap_or_default()
}

fn save(enabled: Map<String, Value>) {
    let _ = fs::write(dir().join("plugins.json"), json!({ "enabled": enabled }).to_string());
}

fn mark(file: &str, on: bool) {
    let mut state = enabled();
    if on {
        state.insert(file.into(), json!(true));
    } else {
        state.shift_remove(file);
    }
    save(state);
}

fn describe(file: &str, code: &str, on: bool) -> Value {
    let name = meta(code, "name");
    json!({
        "file": file,
        "name": if name.is_empty() { jre!(r"\.js$", "i").replace(file, "") } else { name },
        "author": meta(code, "author"),
        "version": meta(code, "version"),
        "description": meta(code, "description"),
        "enabled": on,
        "code": code
    })
}

pub fn list() -> Value {
    let dir = dir();
    let state = enabled();
    let mut files: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|f| safe_name(f))
        .collect();
    files.sort();
    let read = |file: &String| {
        let path = dir.join(file);
        if fs::metadata(&path).ok()?.len() > MAX_BYTES {
            return None;
        }
        let code = String::from_utf8_lossy(&fs::read(path).ok()?).into_owned();
        Some(describe(file, &code, state.get(file).is_some_and(Js::truthy)))
    };
    files.iter().filter_map(read).collect()
}

pub fn set_enabled(file: &str, on: bool) {
    if safe_name(file) {
        mark(file, on);
    }
}

pub fn disable_all() {
    save(Map::new());
}

pub fn remove(file: &str) {
    if safe_name(file) {
        let _ = fs::remove_file(dir().join(file));
        mark(file, false);
    }
}

pub fn import(files: &[PathBuf]) -> usize {
    let copy = |file: &Path| -> Option<()> {
        let name = file.file_name()?.to_string_lossy().into_owned();
        if !safe_name(&name) || fs::metadata(file).ok()?.len() > MAX_BYTES {
            return None;
        }
        fs::copy(file, dir().join(name)).ok().map(|_| ())
    };
    files.iter().filter(|f| copy(f).is_some()).count()
}

pub fn install(payload: &Value) -> Option<Value> {
    let code = payload.at("code").string_or_empty();
    if code.is_empty() || code.len() as u64 > MAX_BYTES {
        return None;
    }
    let wanted = payload.at("file").string_or_empty();
    let wanted = if wanted.is_empty() { "plugin.js".into() } else { wanted };
    let clean = jre!(r"[^a-zA-Z0-9._\- ]+", "g").replace_all(&wanted, "-");
    let mut name = js::trim(&jre!(r"\.{2,}", "g").replace_all(&clean, ".")).to_string();
    if !name.to_lowercase().ends_with(".js") {
        name.push_str(".js");
    }
    if !safe_name(&name) {
        name = format!("mkt-{}.js", js::to_base36(js::now_ms() as u64));
    }
    fs::write(dir().join(&name), &code).ok()?;
    let on = payload.at("enabled").truthy();
    mark(&name, on);
    Some(describe(&name, &code, on))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_descriptions() {
        assert!(safe_name("my plugin-1.js"));
        assert!(!safe_name("../x.js"));
        assert!(!safe_name("a..js"));
        assert_eq!(describe("a.js", EXAMPLE, true).at("version"), &json!("1.0.0"));
        assert_eq!(describe("a.js", "x", false).at("name"), &json!("a"));
    }
}
