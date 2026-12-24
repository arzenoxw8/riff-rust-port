use crate::cache::lock;
use crate::fonts;
use crate::js::{self, Js};
use crate::paths::{read_json, DATA_DIR};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const FORMAT: u32 = 1;
const LARGEST: u64 = 1024 * 1024;
const LARGEST_READY: u64 = 8 * 1024 * 1024;
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    pub label: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub default: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Crossfade {
    pub seconds: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub setting: String,
    #[serde(default)]
    pub bass_hz: f64,
    #[serde(default)]
    pub bass_db: f64,
    #[serde(default)]
    pub match_db: f64,
    #[serde(default)]
    pub quiet_seconds: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    #[serde(rename = "type")]
    pub kind: String,
    pub hz: f64,
    pub db: f64,
    #[serde(default = "flat")]
    pub q: f64,
}

fn flat() -> f64 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Font {
    pub data: Arc<str>,
    #[serde(default = "whole")]
    pub size: f64,
}

fn whole() -> f64 {
    100.0
}

fn blank(text: &Arc<str>) -> bool {
    text.is_empty()
}

impl Font {
    pub fn new(bytes: &[u8], size: f64) -> Self {
        Self { data: STANDARD.encode(bytes).into(), size }
    }

    pub fn load(&self) -> Result<(String, Vec<u8>), String> {
        let bytes = STANDARD.decode(self.data.as_bytes()).map_err(|_| "The font in this plugin is damaged")?;
        let font = fonts::unpack(&bytes)?;
        Ok((fonts::family(&font).unwrap_or_default(), fonts::resize(font, self.size)))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plugin {
    #[serde(rename = "rrpl")]
    pub format: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<Setting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crossfade: Option<Crossfade>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<Filter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<Font>,
    #[serde(default, skip_serializing_if = "blank")]
    pub script: Arc<str>,
    #[serde(skip)]
    pub file: String,
    #[serde(skip)]
    pub enabled: bool,
}

impl Plugin {
    pub fn new(name: String) -> Self {
        Self { format: FORMAT, name, ..Self::default() }
    }

    pub fn key(&self, name: &str) -> String {
        let owner = if self.source.is_empty() { &self.file } else { &self.source };
        format!("riff_plugin_{owner}_{name}")
    }

    pub fn read(text: &str) -> Result<Self, String> {
        let mut plugin: Self = serde_json::from_str(text).map_err(|e| format!("This is not a Riff plugin: {e}"))?;
        if plugin.format != FORMAT {
            return Err("This plugin was made for another version of Riff".into());
        }
        if plugin.name.trim().is_empty() {
            return Err("The plugin has no name".into());
        }
        let fine = |s: &Setting| s.min < s.max && s.step > 0.0 && !s.key.is_empty();
        if !plugin.settings.iter().all(fine) {
            return Err("The plugin has a broken setting".into());
        }
        for setting in &mut plugin.settings {
            setting.default = setting.default.clamp(setting.min, setting.max);
        }
        if let Some(fade) = &mut plugin.crossfade {
            fade.seconds = fade.seconds.clamp(0.0, 30.0);
            fade.bass_hz = fade.bass_hz.clamp(20.0, 2000.0);
            fade.bass_db = fade.bass_db.clamp(0.0, 40.0);
            fade.match_db = fade.match_db.clamp(0.0, 12.0);
            fade.quiet_seconds = fade.quiet_seconds.clamp(0.0, 10.0);
        }
        for filter in &mut plugin.filters {
            if !["lowshelf", "peaking", "highshelf"].contains(&filter.kind.as_str()) {
                return Err(format!("The plugin uses an unknown filter: {}", filter.kind));
            }
            filter.hz = filter.hz.clamp(10.0, 22000.0);
            filter.db = filter.db.clamp(-40.0, 24.0);
            filter.q = filter.q.clamp(0.05, 30.0);
        }
        if let Some(font) = &mut plugin.font {
            font.size = font.size.clamp(40.0, 200.0);
            font.load()?;
        }
        Ok(plugin)
    }

    pub fn write(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }
}

pub fn dir() -> PathBuf {
    let dir = DATA_DIR.join("plugins");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn safe_name(name: &str, ending: &str) -> bool {
    let plain = |c: char| c.is_alphanumeric() || " ._-()+".contains(c);
    name.len() > ending.len() && name.to_lowercase().ends_with(ending) && !name.contains("..") && !name.starts_with('.') && name.chars().all(plain)
}

fn enabled(dir: &Path) -> Map<String, Value> {
    read_json(&dir.join("plugins.json")).and_then(|j| j.at("enabled").as_object().cloned()).unwrap_or_default()
}

fn mark(dir: &Path, file: &str, on: bool) {
    let _guard = lock(&WRITING);
    let mut state = enabled(dir);
    if on {
        state.insert(file.into(), json!(true));
    } else {
        state.shift_remove(file);
    }
    let _ = fs::write(dir.join("plugins.json"), json!({ "enabled": state }).to_string());
}

fn names(dir: &Path, ending: &str) -> Vec<String> {
    let mut files: Vec<String> =
        fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|f| safe_name(f, ending)).collect();
    files.sort_by_key(|f| f.to_lowercase());
    files
}

pub fn open(path: &Path) -> Result<String, String> {
    let size = fs::metadata(path).map_err(|e| format!("The file could not be opened: {e}"))?.len();
    let ready = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rrpl"));
    let most = if ready { LARGEST_READY } else { LARGEST };
    if size > most {
        return Err(format!("The file is larger than {} MB, so it was not read", most >> 20));
    }
    let bytes = fs::read(path).map_err(|e| format!("The file could not be read: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "The file is not a text file".into())
}

fn list_in(dir: &Path) -> (Vec<Plugin>, Vec<(String, String)>) {
    let state = enabled(dir);
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for file in names(dir, ".rrpl") {
        match open(&dir.join(&file)).and_then(|text| Plugin::read(&text)) {
            Ok(plugin) => good.push(Plugin { enabled: state.get(&file).is_some_and(Js::truthy), file, ..plugin }),
            Err(problem) => bad.push((file, problem)),
        }
    }
    (good, bad)
}

pub fn list() -> (Vec<Plugin>, Vec<(String, String)>) {
    list_in(&dir())
}

pub fn old() -> Vec<PathBuf> {
    let dir = dir();
    let ready: Vec<String> = list_in(&dir).0.into_iter().map(|p| p.source).collect();
    names(&dir, ".js").into_iter().filter(|f| f != "example-hello.js" && !ready.contains(f)).map(|f| dir.join(f)).collect()
}

pub fn set_enabled(file: &str, on: bool) {
    if safe_name(file, ".rrpl") {
        mark(&dir(), file, on);
    }
}

pub fn remove(file: &str) {
    if safe_name(file, ".rrpl") {
        let _ = fs::remove_file(dir().join(file));
        mark(&dir(), file, false);
    }
}

fn install_in(dir: &Path, plugin: &Plugin) -> Result<String, String> {
    Plugin::read(&plugin.write())?;
    let clean: String = plugin.name.chars().map(|c| if c.is_alphanumeric() || " _-()+".contains(c) { c } else { '-' }).take(60).collect();
    let clean = js::trim(&clean);
    let base = if clean.is_empty() { "plugin" } else { clean };
    let same = |file: &str| open(&dir.join(file)).and_then(|t| Plugin::read(&t)).is_ok_and(|p| p.name == plugin.name && p.source == plugin.source);
    let file = (1..100)
        .map(|n| if n == 1 { format!("{base}.rrpl") } else { format!("{base} {n}.rrpl") })
        .find(|file| !dir.join(file).exists() || same(file))
        .ok_or("There are too many plugins with this name")?;
    fs::write(dir.join(&file), plugin.write()).map_err(|e| format!("The plugin could not be saved: {e}"))?;
    Ok(file)
}

pub fn install(plugin: &Plugin) -> Result<String, String> {
    install_in(&dir(), plugin)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fade(name: &str) -> Plugin {
        let crossfade = Crossfade { seconds: 8.0, setting: "seconds".into(), bass_hz: 190.0, bass_db: 10.0, match_db: 3.5, quiet_seconds: 2.2 };
        Plugin { crossfade: Some(crossfade), source: "a.js".into(), ..Plugin::new(name.into()) }
    }

    #[test]
    fn names_stay_inside_the_folder() {
        assert!(safe_name("Crossfade+.rrpl", ".rrpl"));
        for bad in ["../x.rrpl", "a..rrpl", ".rrpl", "a/b.rrpl", "a\\b.rrpl", "x.js"] {
            assert!(!safe_name(bad, ".rrpl"), "{bad}");
        }
    }

    #[test]
    fn plugins_are_saved_and_read_back() {
        let dir = std::env::temp_dir().join(format!("riff-plugins-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = install_in(&dir, &fade("Cross/../fade+")).unwrap();
        assert!(safe_name(&file, ".rrpl"), "{file}");
        assert_eq!(install_in(&dir, &fade("Cross/../fade+")).unwrap(), file);
        assert_ne!(install_in(&dir, &Plugin { source: "b.js".into(), ..fade("Cross/../fade+") }).unwrap(), file);
        mark(&dir, &file, true);
        fs::write(dir.join("broken.rrpl"), "{}").unwrap();
        let (good, bad) = list_in(&dir);
        assert_eq!((good.len(), bad.len()), (2, 1));
        let saved = good.iter().find(|p| p.file == file).unwrap();
        assert!(saved.enabled);
        assert_eq!(saved.crossfade, fade("x").crossfade);
        assert_eq!(saved.key("seconds"), "riff_plugin_a.js_seconds");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn broken_plugins_are_refused() {
        assert!(Plugin::read(r#"{"rrpl":2,"name":"x"}"#).is_err());
        assert!(Plugin::read(r#"{"rrpl":1,"name":" "}"#).is_err());
        assert!(Plugin::read(r#"{"rrpl":1,"name":"x","filters":[{"type":"magic","hz":1,"db":1}]}"#).is_err());
        assert!(Plugin::read(r#"{"rrpl":1,"name":"x","font":{"data":"aGVsbG8="}}"#).is_err());
        let wild = Plugin::read(r#"{"rrpl":1,"name":"x","crossfade":{"seconds":900}}"#).unwrap();
        assert_eq!(wild.crossfade.unwrap().seconds, 30.0);
    }
}
