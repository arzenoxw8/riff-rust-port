use crate::js::Js;
use crate::jre;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};

pub const IS_WIN: bool = cfg!(windows);
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

static APP_ROOT: OnceLock<PathBuf> = OnceLock::new();

pub fn set_app_root(root: PathBuf) {
    let _ = APP_ROOT.set(root);
}

pub fn app_root() -> PathBuf {
    APP_ROOT.get().cloned().unwrap_or_else(|| {
        env::var_os("RIFF_APP_ROOT").map_or_else(|| PathBuf::from("."), PathBuf::from)
    })
}

pub fn home() -> PathBuf {
    #[cfg(windows)]
    let key = "USERPROFILE";
    #[cfg(not(windows))]
    let key = "HOME";
    env::var_os(key).filter(|v| !v.is_empty()).map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

#[cfg(windows)]
fn local_app_data() -> PathBuf {
    env::var_os("LOCALAPPDATA").map_or_else(|| home().join("AppData").join("Local"), PathBuf::from)
}

fn default_data_dir_path() -> PathBuf {
    #[cfg(windows)]
    return local_app_data().join("Riff");
    #[cfg(target_os = "macos")]
    return home().join("Library/Application Support/Riff");
    #[cfg(not(any(windows, target_os = "macos")))]
    home().join(".cache").join("devsize")
}

fn config_dir() -> PathBuf {
    #[cfg(any(windows, target_os = "macos"))]
    return default_data_dir_path();
    #[cfg(not(any(windows, target_os = "macos")))]
    env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| home().join(".config"), PathBuf::from)
        .join("devsize")
}

pub fn user_data_dir() -> PathBuf {
    if let Some(dir) = env::var_os("RIFF_USER_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    #[cfg(windows)]
    return env::var_os("APPDATA")
        .map_or_else(|| home().join("AppData").join("Roaming"), PathBuf::from)
        .join("Riff");
    #[cfg(target_os = "macos")]
    return home().join("Library/Application Support/Riff");
    #[cfg(not(any(windows, target_os = "macos")))]
    env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| home().join(".config"), PathBuf::from)
        .join("Riff")
}

pub fn resolve(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

pub static DEFAULT_DATA_DIR: LazyLock<PathBuf> = LazyLock::new(default_data_dir_path);
pub static CONFIG_PATH: LazyLock<PathBuf> = LazyLock::new(|| config_dir().join("config.json"));
pub static DATA_DIR: LazyLock<PathBuf> = LazyLock::new(|| {
    if let Ok(dir) = env::var("RIFF_DATA_DIR") {
        if !dir.trim().is_empty() {
            return resolve(dir.trim());
        }
    }
    configured("dataDir").unwrap_or_else(|| DEFAULT_DATA_DIR.clone())
});
pub static CACHE_DIR: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("tracks"));
pub static CUSTOM_LYRICS_DIR: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("custom-lyrics"));
pub static LYRICS_DIR: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("lyrics"));
pub static THUMBNAILS_DIR: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("thumbnails"));
pub static METADATA_PATH: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("metadata.json"));
pub static LIBRARY_DIR: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("library"));
pub static LIBRARY_PATH: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("library.json"));
pub static BIN_DIR: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("bin"));
static STARTUP_PATH: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("startup.json"));

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn read_object(path: &Path) -> Map<String, Value> {
    match read_json(path) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn configured(key: &str) -> Option<PathBuf> {
    let config = read_object(&CONFIG_PATH);
    let dir = config.get(key)?.as_str()?.trim();
    (!dir.is_empty()).then(|| resolve(dir))
}

fn write_config(key: &str, dir: Option<&Path>) -> io::Result<()> {
    let mut config = read_object(&CONFIG_PATH);
    match dir {
        Some(dir) => {
            config.insert(key.into(), json!(resolve(dir).to_string_lossy()));
        }
        None => {
            config.shift_remove(key);
        }
    }
    if let Some(parent) = CONFIG_PATH.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&*CONFIG_PATH, serde_json::to_string_pretty(&Value::Object(config))?)
}

pub fn set_data_dir(dir: &Path) -> io::Result<()> {
    write_config("dataDir", Some(dir))
}

pub fn set_download_dir(dir: Option<&Path>) -> io::Result<()> {
    write_config("downloadDir", dir)
}

pub fn resolve_download_dir() -> Option<PathBuf> {
    configured("downloadDir")
}

#[cfg(not(any(windows, target_os = "macos")))]
fn xdg_download_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| home().join(".config"), PathBuf::from);
    let text = fs::read_to_string(base.join("user-dirs.dirs")).ok()?;
    let raw = text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
    let value = raw.trim().trim_matches('"');
    let dir = match value.strip_prefix("$HOME") {
        Some(rest) => home().join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    (dir.is_absolute() && dir != home()).then_some(dir)
}

pub fn default_download_dir() -> PathBuf {
    #[cfg(windows)]
    if is_writable(Path::new("D:\\")) {
        return PathBuf::from("D:\\Downloads");
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    if let Some(dir) = xdg_download_dir() {
        return dir;
    }
    home().join("Downloads")
}

pub fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".riff-write-{}", std::process::id()));
    let ok = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

pub fn read_startup_config() -> Map<String, Value> {
    read_object(&STARTUP_PATH)
}

pub fn write_startup_config(key: &str, value: Value) -> bool {
    let mut config = read_startup_config();
    config.insert(key.into(), value);
    fs::create_dir_all(&*DATA_DIR).is_ok()
        && fs::write(&*STARTUP_PATH, Value::Object(config).to_string()).is_ok()
}

pub fn startup_flag(key: &str) -> bool {
    read_startup_config().get(key).is_some_and(Js::truthy)
}

fn tutorial_markers() -> [PathBuf; 2] {
    let primary = if IS_WIN { PathBuf::from("C:\\Riff\\.rifftutorial") } else { home().join(".rifftutorial") };
    [primary, DATA_DIR.join(".rifftutorial")]
}

pub fn tutorial_done() -> bool {
    tutorial_markers().iter().any(|f| f.exists())
}

pub fn mark_tutorial_done() -> bool {
    tutorial_markers().iter().any(|f| {
        f.parent().is_some_and(|p| fs::create_dir_all(p).is_ok()) && fs::write(f, APP_VERSION).is_ok()
    })
}

const DATA_ENTRIES: &[&str] = &[
    "tracks", "custom-lyrics", "lyrics", "thumbnails", "library", "bin", "plugins", "themes", "logs", "i18n",
    "metadata.json", "library.json", "startup.json", "yt-cookies.txt", "google-oauth.enc", "spotify-auth.enc",
    ".yt-logged-out", ".rifftutorial",
];

fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_name() == "config.json" {
            continue;
        }
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

pub fn copy_data_entries(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for name in DATA_ENTRIES {
        let src = from.join(name);
        let Ok(meta) = fs::metadata(&src) else { continue };
        if meta.is_dir() {
            copy_dir(&src, &to.join(name))?;
        } else if meta.is_file() {
            fs::copy(&src, to.join(name))?;
        }
    }
    Ok(())
}

pub fn remove_data_entries(dir: &Path) {
    for name in DATA_ENTRIES {
        let target = dir.join(name);
        if target.is_dir() {
            let _ = fs::remove_dir_all(target);
        } else {
            let _ = fs::remove_file(target);
        }
    }
}

pub fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = env::var_os("PATH").map(|p| env::split_paths(&p).collect()).unwrap_or_default();
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    let exts: &[&str] = if IS_WIN { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    dirs.iter()
        .filter(|d| !d.as_os_str().is_empty())
        .flat_map(|d| exts.iter().map(move |e| d.join(format!("{name}{e}"))))
        .find(|p| is_executable(p))
}

#[cfg(windows)]
fn find_in_winget(dir: &Path, exe: &str, depth: u8) -> Option<PathBuf> {
    if depth > 3 {
        return None;
    }
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let path = entry.path();
        if path.is_dir() {
            if depth == 0 && !name.contains("yt-dlp") && !name.contains("ffmpeg") {
                continue;
            }
            if let Some(hit) = find_in_winget(&path, exe, depth + 1) {
                return Some(hit);
            }
        } else if name == exe.to_lowercase() {
            return Some(path);
        }
    }
    None
}

static BINARIES: LazyLock<Mutex<HashMap<String, Option<PathBuf>>>> = LazyLock::new(Mutex::default);

pub fn clear_binary_cache() {
    BINARIES.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn resolve_binary(name: &str) -> Option<PathBuf> {
    let mut cache = BINARIES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache.get(name) {
        match hit {
            Some(path) if !is_executable(path) => {}
            other => return other.clone(),
        }
    }
    let found = locate_binary(name);
    cache.insert(name.into(), found.clone());
    found
}

fn locate_binary(name: &str) -> Option<PathBuf> {
    let exe = if IS_WIN { format!("{name}.exe") } else { name.to_string() };
    let env_key = format!("RIFF_{}", jre!("[^a-z0-9]", "i").replace_all(name, "").to_uppercase());
    let home = home();
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.extend(env::var_os(env_key).filter(|v| !v.is_empty()).map(PathBuf::from));
    for base in [DATA_DIR.clone(), user_data_dir(), home.join(".riff")] {
        candidates.push(base.join("bin").join(&exe));
        candidates.push(base.join(&exe));
    }
    if IS_WIN {
        candidates.push(Path::new("C:\\Riff\\bin").join(&exe));
        candidates.push(Path::new("C:\\Riff").join(&exe));
    }
    if let Some(dir) = env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        if dir != Path::new("/usr/bin") {
            candidates.push(dir.join("bin").join(&exe));
            candidates.push(dir.join(&exe));
            candidates.push(dir.join("resources").join("bin").join(&exe));
        }
    }
    candidates.push(app_root().join("bin").join(&exe));
    #[cfg(windows)]
    {
        let local = local_app_data();
        candidates.push(local.join("Microsoft/WinGet/Links").join(&exe));
        candidates.push(home.join("scoop/shims").join(&exe));
        candidates.push(Path::new("C:\\ProgramData\\chocolatey\\bin").join(&exe));
        candidates.extend(find_in_winget(&local.join("Microsoft/WinGet/Packages"), &exe, 0));
    }
    candidates.into_iter().find(|p| is_executable(p)).or_else(|| find_in_path(name)).or_else(|| {
        let local = home.join(".local").join("bin").join(&exe);
        (!IS_WIN && is_executable(&local)).then_some(local)
    })
}

pub fn cookie_jar_has_yt_login(text: &str) -> bool {
    let (mut login, mut sapisid, mut sid) = (false, false, false);
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 7 {
            continue;
        }
        let domain = parts[0].to_lowercase();
        let domain = domain.strip_prefix('.').unwrap_or(&domain);
        if domain != "youtube.com" && !domain.ends_with(".youtube.com") {
            continue;
        }
        match parts[5] {
            "LOGIN_INFO" => login = true,
            "SAPISID" => sapisid = true,
            "SID" => sid = true,
            _ => {}
        }
    }
    login || (sapisid && sid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_youtube_login() {
        let row = |d: &str, n: &str| format!("{d}\tTRUE\t/\tTRUE\t0\t{n}\tv\n");
        assert!(cookie_jar_has_yt_login(&row(".youtube.com", "LOGIN_INFO")));
        assert!(!cookie_jar_has_yt_login(&row(".youtube.com", "SAPISID")));
        assert!(!cookie_jar_has_yt_login(&row(".notyoutube.com", "LOGIN_INFO")));
        assert!(!cookie_jar_has_yt_login(&row("#HttpOnly_.youtube.com", "LOGIN_INFO")));
    }

    #[test]
    fn resolves_dots() {
        let root = env::temp_dir();
        assert_eq!(resolve(root.join("b/../c/./d")), root.join("c").join("d"));
    }
}
