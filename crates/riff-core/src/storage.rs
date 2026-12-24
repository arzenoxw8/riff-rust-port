use crate::cache::lock;
use crate::jre;
use crate::js::Js;
use crate::paths::{read_json, user_data_dir, CACHE_DIR, DATA_DIR, THUMBNAILS_DIR};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
struct Pending {
    snapshot: Option<Value>,
    dirty: bool,
    revision: u64,
}

static PENDING: Mutex<Pending> = Mutex::new(Pending { snapshot: None, dirty: false, revision: 0 });
static WRITING: Mutex<()> = Mutex::new(());

pub fn replace_file(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let written = fs::write(&tmp, text).and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return fs::write(path, text);
    }
    written
}

fn file() -> PathBuf {
    user_data_dir().join("storage.json")
}

pub fn legacy() -> Option<Value> {
    read_json(&file()).filter(|v| v.as_object().is_some_and(|m| !m.is_empty()))
}

pub fn all() -> Value {
    let held = lock(&PENDING).snapshot.clone();
    held.or_else(legacy).unwrap_or(Value::Null)
}

fn write(data: &Value) {
    let _guard = lock(&WRITING);
    if let Ok(text) = serde_json::to_string_pretty(data) {
        let _ = replace_file(&file(), &text);
    }
}

pub fn save_soon(data: Value) {
    let revision = {
        let mut pending = lock(&PENDING);
        pending.snapshot = Some(data);
        pending.dirty = true;
        pending.revision += 1;
        pending.revision
    };
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if lock(&PENDING).revision == revision {
            let _ = tokio::task::spawn_blocking(flush).await;
        }
    });
}

pub fn save_now(data: Value) {
    {
        let mut pending = lock(&PENDING);
        pending.snapshot = Some(data);
        pending.dirty = true;
        pending.revision += 1;
    }
    flush();
}

pub fn flush() {
    let data = {
        let mut pending = lock(&PENDING);
        if !std::mem::take(&mut pending.dirty) {
            return;
        }
        pending.snapshot.clone()
    };
    if let Some(data) = data {
        write(&data);
    }
}

pub fn set_discord_enabled(on: bool) {
    let mut data = all();
    if !data.is_object() {
        data = json!({});
    }
    let text = json!(on.to_string());
    data["riff_discord_rpc"] = text.clone();
    data["devsize_discord_rpc"] = text;
    save_now(data);
}

pub fn discord_enabled() -> bool {
    if let Some(on) = crate::paths::read_startup_config().get("discordRpc") {
        return on.truthy();
    }
    let data = legacy().unwrap_or(Value::Null);
    let stored = ["riff_discord_rpc", "devsize_discord_rpc"].iter().map(|k| data.at(k)).find(|v| !v.is_null());
    stored.is_none_or(|v| match v {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(parsed) => parsed != Value::Bool(false),
            Err(_) => s != "0" && s != "false",
        },
        other => *other != Value::Bool(false),
    })
}

pub fn read_cache() -> Value {
    read_json(&user_data_dir().join("cache.json")).unwrap_or(Value::Null)
}

pub fn write_cache(data: &Value) {
    if data.is_object() || data.is_array() {
        let _ = replace_file(&user_data_dir().join("cache.json"), &data.to_string());
    }
}

fn files_in(dir: &Path) -> Vec<(String, PathBuf, fs::Metadata)> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter_map(|e| {
            let meta = fs::metadata(e.path()).ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), e.path(), meta))
        })
        .collect()
}

pub fn dir_size(dir: &Path) -> u64 {
    files_in(dir).iter().map(|(_, path, m)| if m.is_dir() { dir_size(path) } else { m.len() }).sum()
}

pub fn cache_size(web: u64) -> Value {
    let (mut tracks, mut covers, mut other, mut extra, mut local) = (0, 0, web, 0, 0);
    for (name, _, meta) in files_in(&CACHE_DIR).iter().filter(|f| f.2.is_file()) {
        let slot = if jre!(r"\.(opus|webm|m4a|mp3|wav|flac|ogg)$", "i").test(name) {
            &mut tracks
        } else if jre!(r"\.(jpg|jpeg|png|webp|gif|avif)$", "i").test(name) {
            &mut covers
        } else {
            &mut other
        };
        *slot += meta.len();
    }
    covers += files_in(&THUMBNAILS_DIR).iter().filter(|f| f.2.is_file()).map(|f| f.2.len()).sum::<u64>();
    for (name, path, meta) in files_in(&DATA_DIR) {
        if path == *CACHE_DIR || path == *THUMBNAILS_DIR {
            continue;
        }
        if meta.is_dir() {
            let size: u64 = files_in(&path).iter().filter(|f| f.2.is_file()).map(|f| f.2.len()).sum();
            let is_local = jre!("i18n|lyrics|state|storage", "i").test(&name);
            *(if is_local { &mut local } else { &mut extra }) += size;
        } else {
            *(if jre!(r"\.json$", "i").test(&name) { &mut local } else { &mut extra }) += meta.len();
        }
    }
    json!({
        "audio": tracks + covers,
        "web": web,
        "tracks": tracks,
        "covers": covers,
        "other": other,
        "extra": extra,
        "localData": local
    })
}

pub fn breakdown() -> Value {
    let cache = cache_size(0);
    let (tools, library) = (dir_size(&DATA_DIR.join("bin")), dir_size(&DATA_DIR.join("library")));
    let part = |key: &str| cache.at(key).as_u64().unwrap_or(0);
    let known = part("tracks") + part("covers") + part("localData") + tools + library;
    let total = dir_size(&DATA_DIR);
    let (disk, free) = disk(&DATA_DIR);
    json!({
        "tracks": part("tracks"),
        "covers": part("covers"),
        "lyrics": part("localData"),
        "tools": tools,
        "library": library,
        "other": total.saturating_sub(known),
        "total": total.max(known),
        "disk": disk,
        "free": free
    })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn disk(dir: &Path) -> (u64, u64) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return (0, 0) };
    unsafe {
        let mut info: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut info) != 0 {
            return (0, 0);
        }
        (info.f_blocks as u64 * info.f_frsize as u64, info.f_bavail as u64 * info.f_frsize as u64)
    }
}

#[cfg(windows)]
fn disk(dir: &Path) -> (u64, u64) {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0, 0);
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    if ok == 0 { (0, 0) } else { (total, free) }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
fn disk(_: &Path) -> (u64, u64) {
    (0, 0)
}

pub fn clear_cache() {
    for (name, path, _) in files_in(&CACHE_DIR) {
        if jre!(r"\.(opus|webm|m4a|mp3)$", "i").test(&name) {
            let _ = fs::remove_file(path);
        }
    }
    for (_, path, _) in files_in(&THUMBNAILS_DIR) {
        let _ = fs::remove_file(path);
    }
}

fn allowed_limit(value: &Value) -> Option<u64> {
    let n = value.number();
    [0u64, 1, 5, 10].into_iter().find(|v| *v as f64 == n)
}

pub fn cache_limit() -> Value {
    let saved = read_json(&DATA_DIR.join("cache-limit.json"));
    let limit = saved.and_then(|v| v.get("limitGb").and_then(allowed_limit)).unwrap_or(5);
    json!({ "success": true, "limitGb": limit })
}

pub fn set_cache_limit(raw: &Value) -> Value {
    let limit = allowed_limit(raw).unwrap_or(5);
    let _ = fs::create_dir_all(&*DATA_DIR);
    let _ = fs::write(DATA_DIR.join("cache-limit.json"), json!({ "limitGb": limit }).to_string());
    json!({ "success": true, "limitGb": limit })
}

#[cfg(all(test, target_os = "linux"))]
mod disk_tests {
    #[test]
    fn reads_the_disk() {
        let (total, free) = super::disk(std::path::Path::new("/"));
        assert!(total > 0 && free <= total);
        assert_eq!(super::disk(std::path::Path::new("/no/such/folder")), (0, 0));
    }
}
