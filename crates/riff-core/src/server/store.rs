use super::text::clean_id;
use crate::cache::lock;
use crate::jre;
use crate::js::{self, Js};
use crate::paths::*;
use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const AUDIO_EXTS: [&str; 4] = [".opus", ".webm", ".m4a", ".mp3"];
const TEMP_MAX_AGE_MS: f64 = 600_000.0;
const LYRICS_MAX_AGE_MS: f64 = 30.0 * 86_400_000.0;
const LYRICS_MAX_FILES: usize = 300;
const LIMITS_GB: [f64; 4] = [0.0, 1.0, 5.0, 10.0];

fn load_map(path: &Path) -> Map<String, Value> {
    match read_json(path) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

static META: LazyLock<Mutex<Map<String, Value>>> = LazyLock::new(|| Mutex::new(load_map(&METADATA_PATH)));
static LIBRARY: LazyLock<Mutex<Map<String, Value>>> = LazyLock::new(|| Mutex::new(load_map(&LIBRARY_PATH)));

pub fn sha1_hex(text: &str) -> String {
    hex(&Sha1::digest(text.as_bytes()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn prepare_dirs() {
    for dir in [&*CACHE_DIR, &*CUSTOM_LYRICS_DIR, &*LYRICS_DIR, &*THUMBNAILS_DIR, &*LIBRARY_DIR] {
        let _ = fs::create_dir_all(dir);
    }
}

fn write_meta(meta: &Map<String, Value>) {
    if let Ok(text) = serde_json::to_string_pretty(meta) {
        let _ = fs::write(&*METADATA_PATH, text);
    }
}

pub fn with_meta<T>(f: impl FnOnce(&mut Map<String, Value>) -> (T, bool)) -> T {
    let mut meta = lock(&META);
    let (out, dirty) = f(&mut meta);
    if dirty {
        write_meta(&meta);
    }
    out
}

pub fn meta_of(id: &str) -> Value {
    lock(&META).get(id).cloned().unwrap_or(Value::Null)
}

pub fn with_library<T>(f: impl FnOnce(&mut Map<String, Value>) -> (T, bool)) -> T {
    let mut library = lock(&LIBRARY);
    let (out, dirty) = f(&mut library);
    if dirty {
        if let Ok(text) = serde_json::to_string_pretty(&*library) {
            let _ = fs::write(&*LIBRARY_PATH, text);
        }
    }
    out
}

pub fn meta_key(artist: &str, title: &str) -> String {
    let (a, t) = (js::trim(artist), js::trim(title));
    if a.is_empty() || t.is_empty() {
        return String::new();
    }
    format!("{a}\0{t}")
}

fn matches_key(value: &Value, key: &str) -> bool {
    value.is_object() && !key.is_empty() && meta_key(value.at("artist").text(), value.at("title").text()) == key
}

pub fn meta_cache_id(artist: &str, title: &str) -> String {
    let key = meta_key(artist, title);
    if key.is_empty() {
        return key;
    }
    format!("trk_{}", &sha1_hex(&key)[..12])
}

fn sub_map<'a>(meta: &'a mut Map<String, Value>, name: &str) -> &'a mut Map<String, Value> {
    let entry = meta.entry(name).or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    entry.as_object_mut().expect("object")
}

pub fn save_source(artist: &str, title: &str, data: &Value) {
    let key = meta_key(artist, title);
    let Some(data) = data.as_object().filter(|_| !key.is_empty()) else { return };
    with_meta(|meta| {
        let entry = sub_map(meta, "__sources").entry(key).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        let entry = entry.as_object_mut().expect("object");
        entry.extend(data.clone());
        entry.insert("artist".into(), json!(js::trim(artist)));
        entry.insert("title".into(), json!(js::trim(title)));
        entry.insert("updatedAt".into(), json!(js::now_ms()));
        ((), true)
    });
}

pub fn saved_source(artist: &str, title: &str) -> Option<Value> {
    let key = meta_key(artist, title);
    if key.is_empty() {
        return None;
    }
    let meta = lock(&META);
    let sources = meta.get("__sources")?.as_object()?;
    sources.get(&key).filter(|v| matches_key(v, &key)).or_else(|| sources.values().find(|v| matches_key(v, &key))).cloned()
}

pub fn delete_source(artist: &str, title: &str) {
    let key = meta_key(artist, title);
    if key.is_empty() {
        return;
    }
    with_meta(|meta| {
        let Some(sources) = meta.get_mut("__sources").and_then(Value::as_object_mut) else { return ((), false) };
        let before = sources.len();
        sources.retain(|k, v| *k != key && !matches_key(v, &key));
        ((), sources.len() != before)
    });
}

pub fn save_track_meta(id: &str, fields: Value) {
    if id.is_empty() {
        return;
    }
    with_meta(|meta| {
        let entry = sub_map(meta, id);
        if let Value::Object(fields) = fields {
            entry.extend(fields);
        }
        entry.insert("lastPlayed".into(), json!(js::now_ms()));
        ((), true)
    });
}

pub fn lyrics_key(title: &str, artist: &str) -> String {
    let text = format!("{}\0{}", js::trim(artist).to_lowercase(), js::trim(title).to_lowercase());
    sha1_hex(&text)[..16].to_string()
}

pub fn touch_lyrics(title: &str, artist: &str) {
    if title.is_empty() {
        return;
    }
    with_meta(|meta| {
        let access = sub_map(meta, "__lyricsAccess");
        access.insert(lyrics_key(title, artist), json!(js::now_ms()));
        if access.len() > 1000 {
            let mut order: Vec<(String, f64)> = access.iter().map(|(k, v)| (k.clone(), v.number_or_zero())).collect();
            order.sort_by(|a, b| a.1.total_cmp(&b.1));
            for (key, _) in &order[..order.len() - 800] {
                access.shift_remove(key);
            }
        }
        ((), false)
    });
}

pub fn touch_track(id: &str, title: &str, artist: &str) {
    let now = js::now_ms();
    let (cid, mid) = (clean_id(id), meta_cache_id(artist, title));
    if !title.is_empty() {
        touch_lyrics(title, artist);
    }
    with_meta(|meta| {
        let mut changed = false;
        for key in [&cid, &mid] {
            if let Some(entry) = meta.get_mut(key.as_str()).and_then(Value::as_object_mut) {
                entry.insert("lastPlayed".into(), json!(now));
                changed = true;
            }
        }
        ((), changed)
    });
}

pub fn mtime_ms(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn limit_file() -> PathBuf {
    DATA_DIR.join("cache-limit.json")
}

static LIMIT_GB: AtomicU32 = AtomicU32::new(5);

pub fn cache_limit_gb() -> u32 {
    if let Some(v) = read_json(&limit_file()).map(|v| v.at("limitGb").number()).filter(|v| LIMITS_GB.contains(v)) {
        LIMIT_GB.store(v as u32, Ordering::Relaxed);
    }
    LIMIT_GB.load(Ordering::Relaxed)
}

pub fn set_cache_limit_gb(raw: &Value) -> u32 {
    let n = raw.number();
    let v = if LIMITS_GB.contains(&n) { n as u32 } else { 5 };
    LIMIT_GB.store(v, Ordering::Relaxed);
    let _ = fs::create_dir_all(&*DATA_DIR);
    let _ = fs::write(limit_file(), json!({ "limitGb": v }).to_string());
    v
}

pub fn find_cached(track_id: &str) -> Option<PathBuf> {
    let id = clean_id(track_id);
    if id.is_empty() {
        return None;
    }
    for ext in AUDIO_EXTS {
        let path = CACHE_DIR.join(format!("{id}{ext}"));
        let Ok(meta) = fs::metadata(&path) else { continue };
        if meta.len() > 16_000 || (id.starts_with("tt_") && meta.len() > 1000) {
            if let Ok(file) = fs::OpenOptions::new().append(true).open(&path) {
                let _ = file.set_modified(SystemTime::now());
            }
            return Some(path);
        }
    }
    AUDIO_EXTS
        .iter()
        .map(|ext| LIBRARY_DIR.join(format!("{id}{ext}")))
        .find(|p| fs::metadata(p).is_ok_and(|m| m.len() > 1000))
}

fn cached_by_stem(stem: &str) -> Option<PathBuf> {
    AUDIO_EXTS
        .iter()
        .map(|ext| CACHE_DIR.join(format!("{stem}{ext}")))
        .find(|p| fs::metadata(p).is_ok_and(|m| m.len() > 16_000))
}

pub fn find_cached_by_meta(title: &str, artist: &str) -> Option<PathBuf> {
    if !METADATA_PATH.exists() {
        lock(&META).clear();
    }
    let key = meta_key(artist, title);
    if key.is_empty() {
        return None;
    }
    cached_by_stem(&meta_cache_id(artist, title))
        .or_else(|| {
            let id = saved_source(artist, title)?.at("resolvedId").string_or_empty();
            (!id.is_empty()).then(|| cached_by_stem(&clean_id(&id)))?
        })
        .or_else(|| {
            let ids: Vec<String> = lock(&META)
                .iter()
                .filter(|(id, v)| *id != "__sources" && matches_key(v, &key))
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().find_map(|id| cached_by_stem(id))
        })
}

pub fn prune_disk_cache() {
    let now = js::now_ms() as f64;
    for entry in fs::read_dir(&*CACHE_DIR).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let temp = entry.file_name().to_string_lossy().contains(".temp.");
        if meta.is_file() && if temp { now - mtime_ms(&meta) > TEMP_MAX_AGE_MS } else { meta.len() < 1000 } {
            let _ = fs::remove_file(entry.path());
        }
    }
}

static LRU_RUNNING: AtomicBool = AtomicBool::new(false);

pub fn schedule_lru() {
    if LRU_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::task::spawn_blocking(|| {
        enforce_lru();
        LRU_RUNNING.store(false, Ordering::Release);
    });
}

struct CachedAudio {
    path: PathBuf,
    id: String,
    size: u64,
    last_used: f64,
}

pub fn enforce_lru() {
    let now = js::now_ms() as f64;
    let mut entries = Vec::new();
    let mut total = 0;
    let mut kept = HashSet::new();
    for entry in fs::read_dir(&*CACHE_DIR).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(stat) = entry.metadata() else { continue };
        if !stat.is_file() {
            continue;
        }
        if name.contains(".temp.") {
            if now - mtime_ms(&stat) > TEMP_MAX_AGE_MS {
                let _ = fs::remove_file(entry.path());
            }
            continue;
        }
        let Some((start, _, _)) = jre!(r"\.(opus|webm|m4a|mp3)$", "i").find(&name) else { continue };
        let id = name[..start].to_string();
        let meta = meta_of(&id);
        kept.insert(id.clone());
        if id.starts_with("tt_")
            || meta.at("platform").text() == "tiktok"
            || meta.at("isOffline") == &Value::Bool(true)
            || meta.at("pinned") == &Value::Bool(true)
        {
            continue;
        }
        total += stat.len();
        let last_used = meta.at("lastPlayed").number_or_zero().max(mtime_ms(&stat));
        entries.push(CachedAudio { path: entry.path(), id, size: stat.len(), last_used });
    }
    let limit = u64::from(cache_limit_gb()) * 1024 * 1024 * 1024;
    if limit > 0 && total > limit {
        let target = (limit as f64 * 0.9) as u64;
        entries.sort_by(|a, b| a.last_used.total_cmp(&b.last_used));
        let mut removed = Vec::new();
        for item in entries {
            if total <= target {
                break;
            }
            if fs::remove_file(&item.path).is_ok() {
                total -= item.size;
                kept.remove(&item.id);
                let _ = fs::remove_file(THUMBNAILS_DIR.join(format!("{}.jpg", item.id)));
                removed.push(item.id);
            }
        }
        with_meta(|meta| {
            let before = meta.len();
            for id in &removed {
                meta.shift_remove(id);
            }
            ((), meta.len() != before)
        });
    }
    let thumbs: Vec<_> = fs::read_dir(&*THUMBNAILS_DIR).into_iter().flatten().flatten().collect();
    if thumbs.len() > 250 {
        for thumb in thumbs {
            let name = thumb.file_name().to_string_lossy().into_owned();
            if name.strip_suffix(".jpg").is_some_and(|id| !kept.contains(id)) {
                let _ = fs::remove_file(thumb.path());
            }
        }
    }
}

pub fn prune_lyrics() {
    let now = js::now_ms() as f64;
    let (access, played) = {
        let meta = lock(&META);
        let access: HashMap<String, f64> = meta
            .get("__lyricsAccess")
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.number_or_zero())).collect())
            .unwrap_or_default();
        let mut played: HashMap<String, f64> = HashMap::new();
        for (id, entry) in meta.iter() {
            let last = entry.at("lastPlayed").number_or_zero();
            if id == "__sources" || id == "__lyricsAccess" || !entry.at("title").truthy() || last <= 0.0 {
                continue;
            }
            let slot = played.entry(lyrics_key(entry.at("title").text(), entry.at("artist").text())).or_default();
            *slot = slot.max(last);
        }
        (access, played)
    };
    let mut stale = Vec::new();
    let mut fresh = Vec::new();
    for file in fs::read_dir(&*LYRICS_DIR).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if !jre!(r"_strict_v2_(?:lrc|genius)\.lrc$").test(&name) {
            continue;
        }
        let Ok(stat) = file.metadata() else { continue };
        let hash = js::slice(&name, 0, 16);
        let used = [access.get(&hash), played.get(&hash)].into_iter().flatten().fold(mtime_ms(&stat), |a, b| a.max(*b));
        if now - used > LYRICS_MAX_AGE_MS {
            stale.push((file.path(), hash));
        } else {
            fresh.push((file.path(), hash, used));
        }
    }
    if fresh.len() > LYRICS_MAX_FILES {
        fresh.sort_by(|a, b| a.2.total_cmp(&b.2));
        let excess = fresh.len() - LYRICS_MAX_FILES;
        stale.extend(fresh.drain(..excess).map(|(p, h, _)| (p, h)));
    }
    for (path, _) in &stale {
        let _ = fs::remove_file(path);
    }
    if !stale.is_empty() {
        with_meta(|meta| {
            let access = sub_map(meta, "__lyricsAccess");
            let before = access.len();
            for (_, hash) in &stale {
                access.shift_remove(hash);
            }
            ((), access.len() != before)
        });
    }
}
