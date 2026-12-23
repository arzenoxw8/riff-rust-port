use super::store::{mtime_ms, sha1_hex};
use crate::cache::lock;
use crate::js;
use crate::paths::{cookie_jar_has_yt_login, DATA_DIR};
use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

pub static YT_COOKIES: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("yt-cookies.txt"));
static CHECKED: Mutex<Option<(f64, bool)>> = Mutex::new(None);

pub fn has_login() -> bool {
    let Ok(stat) = fs::metadata(&*YT_COOKIES) else {
        *lock(&CHECKED) = None;
        return false;
    };
    let mtime = mtime_ms(&stat);
    let mut checked = lock(&CHECKED);
    if let Some((at, valid)) = *checked {
        if at == mtime {
            return valid;
        }
    }
    let valid = fs::read_to_string(&*YT_COOKIES).is_ok_and(|t| cookie_jar_has_yt_login(&t));
    *checked = Some((mtime, valid));
    valid
}

pub fn invalidate() {
    *lock(&CHECKED) = None;
}

pub fn auth_headers(origin: &str) -> Option<Vec<(String, String)>> {
    let raw = fs::read_to_string(&*YT_COOKIES).ok()?;
    let mut pairs = Vec::new();
    let mut sapisid = String::new();
    for line in raw.split('\n').map(js::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 7 || !parts[0].contains("youtube.com") {
            continue;
        }
        pairs.push(format!("{}={}", parts[5], parts[6]));
        if parts[5] == "SAPISID" || (sapisid.is_empty() && parts[5] == "__Secure-3PAPISID") {
            sapisid = parts[6].to_string();
        }
    }
    if sapisid.is_empty() {
        return None;
    }
    let ts = js::now_ms() / 1000;
    let hash = sha1_hex(&format!("{ts} {sapisid} {origin}"));
    Some(vec![
        ("Cookie".into(), pairs.join("; ")),
        ("Authorization".into(), format!("SAPISIDHASH {ts}_{hash}")),
        ("Origin".into(), origin.into()),
        ("X-Origin".into(), origin.into()),
        ("X-Goog-AuthUser".into(), "0".into()),
    ])
}
