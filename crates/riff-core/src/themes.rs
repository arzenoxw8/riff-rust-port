use crate::js::{self, Js};
use crate::net::Request;
use crate::paths::{app_root, read_json, DATA_DIR};
use crate::jre;
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 2 * 1024 * 1024;

fn dir() -> PathBuf {
    DATA_DIR.join("themes")
}

fn css_path(id: &str) -> PathBuf {
    dir().join(format!("{id}.css"))
}

fn safe_id(id: &str) -> bool {
    jre!("^t[a-z0-9]{4,24}$").test(id)
}

fn new_id() -> String {
    format!("t{}{}", js::to_base36(js::now_ms() as u64), js::random_base36(4))
}

fn index() -> Vec<Value> {
    read_json(&dir().join("index.json")).map(|j| j.at("themes").items().to_vec()).unwrap_or_default()
}

fn write_index(themes: &[Value]) -> io::Result<()> {
    fs::create_dir_all(dir())?;
    fs::write(dir().join("index.json"), json!({ "themes": themes }).to_string())
}

pub fn meta(source: &str, key: &str) -> String {
    let block = jre!(r"\/\*[\s\S]*?\*\/").captures(source).map(|c| c.str(0).to_string()).unwrap_or_default();
    let marker = format!("@{key}");
    block
        .match_indices(&marker)
        .find_map(|(at, _)| {
            let rest = &block[at + marker.len()..];
            let value = rest.trim_start_matches([' ', '\t']);
            let end = value.find(['\r', '\n', '*']).unwrap_or(value.len());
            (value.len() < rest.len() && end > 0).then(|| js::trim(&value[..end]).to_string())
        })
        .unwrap_or_default()
}

fn or(a: String, b: String) -> String {
    if a.is_empty() { b } else { a }
}

fn with_css(entry: &Value, css: String) -> Value {
    let mut out = entry.clone();
    out["css"] = json!(css);
    out
}

pub fn list() -> Value {
    let read = |t: &Value| fs::read_to_string(css_path(&t.at("id").string())).ok().map(|css| with_css(t, css));
    index().iter().filter(|t| t.is_object()).filter_map(read).collect()
}

pub fn import(files: &[PathBuf]) -> Value {
    let mut themes = index();
    let mut added = Vec::new();
    for file in files {
        let Some((entry, css)) = import_one(file) else { continue };
        added.push(with_css(&entry, css));
        themes.push(entry);
    }
    let _ = write_index(&themes);
    Value::Array(added)
}

fn import_one(file: &Path) -> Option<(Value, String)> {
    if fs::metadata(file).ok()?.len() > MAX_BYTES {
        return None;
    }
    let css = String::from_utf8_lossy(&fs::read(file).ok()?).into_owned();
    let id = new_id();
    fs::create_dir_all(dir()).ok()?;
    fs::write(css_path(&id), &css).ok()?;
    let stem = file.file_stem()?.to_string_lossy().into_owned();
    let entry = json!({
        "id": id,
        "name": or(meta(&css, "name"), stem),
        "author": meta(&css, "author"),
        "description": meta(&css, "description"),
        "enabled": false
    });
    Some((entry, css))
}

pub fn set_enabled(id: &str, on: bool) {
    if !safe_id(id) {
        return;
    }
    let mut themes = index();
    themes.iter_mut().filter(|t| t.at("id").text() == id).for_each(|t| t["enabled"] = json!(on));
    let _ = write_index(&themes);
}

pub fn disable_all() {
    let mut themes = index();
    themes.iter_mut().filter(|t| t.is_object()).for_each(|t| t["enabled"] = json!(false));
    let _ = write_index(&themes);
}

pub fn remove(id: &str) {
    if !safe_id(id) {
        return;
    }
    let _ = fs::remove_file(css_path(id));
    let mut themes = index();
    themes.retain(|t| t.at("id").text() != id);
    let _ = write_index(&themes);
}

pub fn install(payload: &Value) -> Option<Value> {
    let css = payload.at("css").string_or_empty();
    if css.is_empty() || css.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut themes = index();
    let wanted = payload.at("id").string_or_empty();
    let existing = themes.iter().position(|t| safe_id(&wanted) && t.at("id").text() == wanted);
    let id = if existing.is_some() { wanted } else { new_id() };
    fs::create_dir_all(dir()).ok()?;
    fs::write(css_path(&id), &css).ok()?;
    let given = |key: &str| payload.at(key).string_or_empty();
    let mut entry = json!({
        "id": id,
        "name": or(given("name"), or(meta(&css, "name"), "Theme".into())),
        "author": or(given("author"), meta(&css, "author")),
        "description": or(given("description"), meta(&css, "description")),
        "enabled": payload.at("enabled").truthy()
    });
    if payload.at("marketId").truthy() {
        entry["marketId"] = json!(payload.at("marketId").string());
    }
    match existing {
        Some(at) => themes[at] = entry.clone(),
        None => themes.push(entry.clone()),
    }
    write_index(&themes).ok()?;
    Some(with_css(&entry, css))
}

pub fn app_css() -> String {
    fs::read_to_string(app_root().join("src/renderer/styles.css")).unwrap_or_default()
}

pub async fn market_fetch(url: &str) -> Value {
    let failed = json!({ "ok": false, "status": 0, "text": "" });
    if !jre!(r"^https?:\/\/", "i").test(url) {
        return failed;
    }
    let Ok(res) = Request::get(url).timeout(30_000).send().await else { return failed };
    let (ok, status) = (res.ok(), res.status());
    match res.text().await {
        Ok(text) => json!({ "ok": ok, "status": status, "text": text }),
        Err(_) => failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_header_metadata() {
        let css = "/**\n * @name  Night owl\n * @author me\n * @description Dark\r\n */ body{}";
        assert_eq!(meta(css, "name"), "Night owl");
        assert_eq!(meta(css, "author"), "me");
        assert_eq!(meta(css, "description"), "Dark");
        assert_eq!(meta(css, "version"), "");
        assert_eq!(meta("body{} @name x", "name"), "");
        assert!(safe_id(&new_id()));
        assert!(!safe_id("../x"));
    }
}
