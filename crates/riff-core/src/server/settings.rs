use futures_util::future::BoxFuture;
use super::cookies::{self, YT_COOKIES};
use super::reply::Reply;
use super::ytdlp::{self, strings, Options};
use super::youtube;
use crate::js::{self, encode_component, Js};
use crate::net;
use crate::jre;
use crate::paths::{app_root, cookie_jar_has_yt_login, read_json, DATA_DIR};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

const PRIVATE_KEYS: &[&str] = &[
    "devsize_favorites", "devsize_history", "devsize_playlists", "riff_local_tracks", "riff_local_files",
    "devsize_local_tracks", "devsize_local_files", "riff_saved_albums", "riff_search_history_v2",
    "riff_favorite_artists", "riff_unfollowed_artists", "riff_artist_meta_cache", "riff_daily_mixes",
    "riff_my_wave_cache", "riff_trending_cache", "riff_wave_skips", "riff_failed_tracks", "riff_mix_feedback",
    "riff_pinned_tracks", "riff_sidebar_pinned_tracks", "riff_pinned_playlists", "riff_user_nickname",
    "riff_user_avatar", "riff_lastfm_sk", "riff_lastfm_user", "riff_spotify_client_id", "riff_owner_profile_backup",
    "devsize_custom_presets", "riff_track_trims", "riff_queue_state", "riff_track_art", "riff_welcome_bg",
    "riff_track_renames", "riff_last_playback_state", "riff_sidebar_library_tracks", "riff_blocked_tracks",
    "riff_top_moments", "riff_blocked_audio_sources", "riff_lottie_lib_cache", "riff_track_stats",
    "riff_playlist_folders", "riff_blocked_artists", "riff_custom_css", "riff_custom_css_backup",
    "riff_removed_local_paths", "riff_sidebar_custom_order", "riff_rejected_lyrics", "riff_lyrics_offsets",
    "riff_mobile_themes", "riff_solar_hud_pos", "riff_defaults_hash", "riff_artist_profile_cache_v1",
    "riff_home_discovery_cache", "riff_trending_region", "undefined", "null", "",
];
const PRIVATE_PREFIXES: &[&str] = &[
    "riff_i18n_", "riff_audio_analysis_", "riff_cache_", "riff_artist_profile_cache_", "riff_trending_",
    "riff_search_history_", "riff_wave_", "riff_community_playlists_cache_",
];
const PRIVATE_PATHS: &[&str] = &["/home/", "/Users/", "C:\\Users\\", "D:\\Users\\"];

fn file() -> PathBuf {
    app_root().join("src/renderer/defaults.json")
}

pub fn defaults() -> Reply {
    let defaults = read_json(&file()).unwrap_or_else(|| json!({}));
    let owner = Path::new("/home/rootless").exists();
    Reply::ok(json!({ "success": true, "defaults": defaults, "isOwnerEnv": owner }))
}

fn shareable(raw: &Value) -> Map<String, Value> {
    let keep = |(k, v): &(&String, &Value)| {
        !PRIVATE_KEYS.contains(&k.as_str())
            && !PRIVATE_PREFIXES.iter().any(|p| k.starts_with(p))
            && !PRIVATE_PATHS.iter().any(|p| v.text().contains(p))
    };
    raw.as_object().into_iter().flatten().filter(keep).map(|(k, v)| (k.clone(), v.clone())).collect()
}

pub fn save_defaults(payload: &Value) -> Reply {
    let text = serde_json::to_string_pretty(&shareable(payload.at("defaults"))).unwrap_or_default();
    match std::fs::write(file(), text) {
        Ok(()) => Reply::ok(json!({ "success": true })),
        Err(e) => Reply::fail(500, e.to_string()),
    }
}

pub fn memes() -> Reply {
    let entries = std::fs::read_dir(app_root().join("assets/devsize")).into_iter().flatten().flatten();
    let names = entries.map(|e| e.file_name().to_string_lossy().into_owned());
    let mut files: Vec<String> = names.filter(|n| jre!(r"\.(png|jpe?g|webp|gif|svg)$", "i").test(n)).collect();
    files.sort();
    let files: Vec<String> = files.iter().map(|n| format!("../../assets/devsize/{}", encode_component(n))).collect();
    Reply::ok(json!({ "success": true, "files": files }))
}

pub async fn proxy(payload: &Value) -> Reply {
    let wanted = js::trim(payload.at("proxyUrl").text()).to_string();
    let enabled = payload.at("enabled").truthy() && !wanted.is_empty();
    net::set_proxy(if enabled && youtube::proxy_alive(&wanted).await { &wanted } else { "" });
    youtube::resume_search();
    Reply::ok(json!({ "success": true }))
}

pub async fn proxy_test(payload: &Value) -> Reply {
    let started = js::now_ms();
    let proxy = js::trim(payload.at("proxyUrl").text());
    let video = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
    let args = strings(&["--no-config", "--proxy", proxy, "--simulate", "--no-warnings", video]);
    match ytdlp::run(&args, 8000, Options::default()).await {
        Ok(_) => Reply::ok(json!({ "success": true, "pingMs": js::now_ms() - started })),
        Err(e) => Reply::fail(200, e),
    }
}

pub async fn account() -> Reply {
    let user = youtube::account_profile().await;
    Reply::ok(json!({ "success": true, "loggedIn": cookies::has_login(), "user": user }))
}

pub fn browser_cookies() -> BoxFuture<'static, Reply> {
    Box::pin(async move {
        let mut source = "";
        for browser in ["firefox", "edge", "chrome", "brave", "opera", "vivaldi", "chromium"] {
            let jar = DATA_DIR.join(format!(".yt-browser-{browser}-{}.txt", js::now_ms()));
            let path = jar.to_string_lossy().into_owned();
            let args = strings(&[
                "--cookies-from-browser", browser, "--cookies", &path, "--skip-download", "--no-warnings",
                "--playlist-items", "0", "https://www.youtube.com",
            ]);
            let _ = ytdlp::run(&args, 12_000, Options { no_cookies: true, quiet: true }).await;
            let text = std::fs::read_to_string(&jar).unwrap_or_default();
            let _ = std::fs::remove_file(&jar);
            if cookie_jar_has_yt_login(&text) && crate::secrets::write_private(&YT_COOKIES, text.as_bytes()).is_ok() {
                cookies::invalidate();
                source = browser;
                break;
            }
        }
        let logged_in = cookies::has_login();
        let user = youtube::account_profile().await;
        let error = if source.is_empty() {
            "No active YouTube session found in system browsers (try Firefox, Edge, Brave, or Chrome)"
        } else {
            ""
        };
        Reply::ok(json!({
            "success": !source.is_empty() && logged_in, "loggedIn": logged_in, "browser": source, "user": user, "error": error
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_settings_stay_out_of_defaults() {
        let raw = json!({ "riff_theme": "dark", "devsize_history": [], "riff_wave_x": 1, "riff_dir": "/home/a/b" });
        assert_eq!(Value::Object(shareable(&raw)), json!({ "riff_theme": "dark" }));
    }
}
