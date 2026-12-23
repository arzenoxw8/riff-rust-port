use crate::{app, main_window, menu, open_detached, restart, shortcuts, signin, updater, web, window};
use riff_core::js::{self, Js};
use riff_core::paths::{self, DATA_DIR};
use riff_core::{
    account, audio_output, discord, google, lan, launcher, local_media, logger, memory, outputs, plugins, server, storage, themes,
    VERSION,
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use tauri::http::{Method, Request, Response};
use tauri::{Runtime, UriSchemeContext, UriSchemeResponder};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder};
use tokio::sync::oneshot;

type Reply = Result<Value, String>;

const EXTERNAL: &str = r"^https:\/\/(?:accounts\.spotify\.com|accounts\.google\.com|music\.youtube\.com|(?:www\.)?youtube\.com|ko-fi\.com|(?:www\.)?last\.fm|github\.com)\/";

pub fn serve<R: Runtime>(context: UriSchemeContext<'_, R>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let trusted = context.webview_label() == "main" && request.method() == Method::POST;
    tauri::async_runtime::spawn(async move {
        let channel = js::decode_component(request.uri().path().trim_start_matches('/')).unwrap_or_default();
        let reply = match serde_json::from_slice::<Vec<Value>>(request.body()) {
            Ok(args) if trusted => handle(&channel, args).await,
            _ => Err("Not allowed".into()),
        };
        let (status, body) = match reply {
            Ok(value) => (200, value.to_string()),
            Err(error) => (500, error),
        };
        let response = Response::builder()
            .status(status)
            .header("Access-Control-Allow-Origin", "*")
            .header("Cache-Control", "no-store")
            .header("Content-Type", "application/json")
            .body(body.into_bytes());
        if let Ok(response) = response {
            responder.respond(response);
        }
    });
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())
}

fn dialog(title: &str, filter: Option<(&str, &[&str])>) -> Option<FileDialogBuilder<tauri::Wry>> {
    let mut dialog = app()?.dialog().file();
    if let Some(window) = main_window() {
        dialog = dialog.set_parent(&window);
    }
    if !title.is_empty() {
        dialog = dialog.set_title(title);
    }
    Some(match filter {
        Some((name, extensions)) => dialog.add_filter(name, extensions),
        None => dialog,
    })
}

async fn pick_files(title: &str, name: &str, extensions: &[&str]) -> Vec<PathBuf> {
    let Some(dialog) = dialog(title, Some((name, extensions))) else { return Vec::new() };
    let (tx, rx) = oneshot::channel();
    dialog.pick_files(move |files| {
        let _ = tx.send(files);
    });
    rx.await.ok().flatten().unwrap_or_default().into_iter().filter_map(|f| f.into_path().ok()).collect()
}

async fn pick_file(title: &str, name: &str, extensions: &[&str]) -> Option<PathBuf> {
    let (tx, rx) = oneshot::channel();
    dialog(title, Some((name, extensions)))?.pick_file(move |file| {
        let _ = tx.send(file);
    });
    rx.await.ok()??.into_path().ok()
}

async fn pick_folders() -> Vec<PathBuf> {
    let Some(dialog) = dialog("", None) else { return Vec::new() };
    let (tx, rx) = oneshot::channel();
    dialog.pick_folders(move |dirs| {
        let _ = tx.send(dirs);
    });
    rx.await.ok().flatten().unwrap_or_default().into_iter().filter_map(|f| f.into_path().ok()).collect()
}

async fn pick_folder(title: &str, start: &Path) -> Value {
    let Some(dialog) = dialog(title, None) else { return Value::Null };
    let (tx, rx) = oneshot::channel();
    dialog.set_directory(start).pick_folder(move |dir| {
        let _ = tx.send(dir);
    });
    let dir = rx.await.ok().flatten().and_then(|d| d.into_path().ok());
    dir.map_or(Value::Null, |d| json!(d.to_string_lossy()))
}

async fn save_file(title: &str, name: &str, filter: (&str, &[&str])) -> Option<PathBuf> {
    let (tx, rx) = oneshot::channel();
    dialog(title, Some(filter))?.set_file_name(name).save_file(move |file| {
        let _ = tx.send(file);
    });
    rx.await.ok()??.into_path().ok()
}

fn written(path: &Path, bytes: &[u8]) -> Reply {
    fs::write(path, bytes).map_err(|e| e.to_string())?;
    Ok(json!({ "success": true, "filePath": path.to_string_lossy() }))
}

fn failure(e: impl ToString) -> Value {
    json!({ "success": false, "error": e.to_string() })
}

fn os_release() -> String {
    fs::read_to_string("/proc/sys/kernel/osrelease").map(|r| r.trim().to_string()).unwrap_or_default()
}

fn diagnostics() -> String {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    let mut lines = vec![
        format!("Riff {VERSION}"),
        format!("OS {} {} {}", std::env::consts::OS, std::env::consts::ARCH, os_release()),
        format!("Tauri {} {}", tauri::VERSION, web::version()),
        format!("Locale {}", locale.unwrap_or_default()),
        format!("Data {}", DATA_DIR.display()),
    ];
    for name in ["yt-dlp", "ffmpeg"] {
        let bin = paths::resolve_binary(name).map_or("NOT FOUND".into(), |p| p.to_string_lossy().into_owned());
        lines.push(format!("{name}: {bin}"));
    }
    lines.push("--- last log lines ---".into());
    lines.extend(logger::tail(60));
    lines.join("\n")
}

fn log_error(data: &Value) {
    static WINDOW: Mutex<(i64, u32)> = Mutex::new((0, 0));
    let mut window = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    let now = js::now_ms();
    if now - window.0 > 60_000 {
        *window = (now, 0);
    }
    if window.1 < 20 && data.is_object() {
        window.1 += 1;
        let level = data.at("level").string_or_empty();
        let stack = data.at("stack").string_or_empty();
        let message = data.at("message").string_or_empty();
        let message = if stack.is_empty() { message } else { format!("{message}\n{stack}") };
        logger::log(if level.is_empty() { "ERROR" } else { &level }, &message);
    }
}

fn wanted_dir(payload: &Value) -> Result<PathBuf, Value> {
    let dir = payload.at("dir").string_or_empty();
    if dir.is_empty() {
        return Err(json!({ "ok": false, "error": "No folder selected" }));
    }
    Ok(paths::resolve(dir))
}

fn nested(a: &Path, b: &Path) -> bool {
    let clean = |p: &Path| p.components().filter(|c| *c != Component::CurDir).collect::<PathBuf>();
    let (a, b) = (clean(a), clean(b));
    a.starts_with(&b) || b.starts_with(&a)
}

fn set_data_dir(payload: &Value) -> Value {
    let failed = |e: &str| json!({ "ok": false, "error": e });
    let target = match wanted_dir(payload) {
        Ok(target) => target,
        Err(e) => return e,
    };
    let current = paths::resolve(&*DATA_DIR);
    let shown = target.to_string_lossy().into_owned();
    if target == current {
        return json!({ "ok": true, "dir": shown, "moved": false });
    }
    if nested(&target, &current) {
        return failed("Choose a folder outside the current music folder");
    }
    if !paths::is_writable(&target) {
        return failed("That folder is not writable");
    }
    let moving = payload.at("move").truthy();
    if moving {
        if let Err(e) = paths::copy_data_entries(&current, &target) {
            return failed(&format!("Could not move files: {e}"));
        }
    }
    if let Err(e) = paths::set_data_dir(&target) {
        return failed(&e.to_string());
    }
    if moving {
        paths::remove_data_entries(&current);
    }
    json!({ "ok": true, "dir": shown, "moved": moving })
}

fn set_download_dir(payload: &Value) -> Reply {
    if payload.at("reset").truthy() {
        paths::set_download_dir(None).map_err(|e| e.to_string())?;
        return Ok(json!({ "ok": true, "dir": paths::default_download_dir(), "reset": true }));
    }
    let target = match wanted_dir(payload) {
        Ok(target) => target,
        Err(e) => return Ok(e),
    };
    if !paths::is_writable(&target) {
        return Ok(json!({ "ok": false, "error": "That folder is not writable" }));
    }
    paths::set_download_dir(Some(&target)).map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "dir": target }))
}

async fn export_account(payload: Value) -> Value {
    let filter: (&str, &[&str]) = ("Riff Account (.rfacc)", &["rfacc"]);
    let Some(path) = save_file("Export Riff account", "riff-account.rfacc", filter).await else {
        return json!({ "canceled": true });
    };
    let payload = if payload.truthy() { payload } else { json!({}) };
    account::encrypt(&payload).and_then(|bytes| written(&path, &bytes)).unwrap_or_else(failure)
}

async fn import_account() -> Value {
    let Some(path) = pick_file("Import Riff account", "Riff Account (.rfacc)", &["rfacc"]).await else {
        return json!({ "canceled": true });
    };
    match fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| account::decrypt(&bytes)) {
        Ok(data) => json!({ "success": true, "data": data, "filePath": path.to_string_lossy() }),
        Err(e) => failure(e),
    }
}

async fn copy_text(text: String) -> Reply {
    #[cfg(target_os = "linux")]
    {
        let window = main_window().ok_or("No window")?;
        window
            .run_on_main_thread(move || {
                let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
                clipboard.set_text(&text);
                clipboard.store();
            })
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = text;
    Ok(Value::Null)
}

async fn handle(channel: &str, args: Vec<Value>) -> Reply {
    let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    let first = arg(0);
    let on = first.truthy();
    let done = Ok(Value::Null);
    match channel {
        "page-ready" => window::page_ready(),
        "page-loaded" => window::page_loaded(),
        "window-drag" => window::drag(),
        "window-minimize" => window::minimize(),
        "window-maximize" => window::toggle_maximize(),
        "window-fullscreen" => window::toggle_fullscreen(),
        "window-close" => window::close(),
        "toggle-devtools" => {
            if let Some(window) = main_window() {
                web::inspect(&window);
            }
        }
        "set-zoom" => window::set_zoom(first.number()),
        "toggle-mini-window" => return Ok(json!(window::toggle_mini())),
        #[cfg(target_os = "linux")]
        "notch-track" => crate::notch::update(&first),
        "set-mini-lyrics" => return Ok(json!(false)),
        "set-tray-on-close" => window::set_tray_on_close(on),
        "get-auto-mini-on-minimize" => return Ok(json!(window::auto_mini())),
        "set-auto-mini-on-minimize" => window::auto_mini_setting(first != Value::Bool(false)),
        "set-window-buttons-visible" => {}
        "welcome-finish" => window::finish_welcome(&first),
        "restart-app" => restart(),
        "app-quit" => crate::quit(),

        "get-server-port" => return Ok(json!(server::active_port())),
        "get-app-version" => return Ok(json!(VERSION)),
        "get-gpu-compositing" => return Ok(json!(web::gpu().await)),
        "get-diagnostics" => return Ok(json!(blocking(diagnostics).await?)),
        "get-audio-output-info" => return Ok(audio_output::info().await),
        "audio-outputs" => {
            outputs::watch(crate::emitter());
            return Ok(outputs::list().await.unwrap_or(Value::Null));
        }
        "select-audio-output" => outputs::select(&first.string_or_empty()).await?,
        "clipboard-write" => return copy_text(first.string_or_empty()).await,
        "log-error" => log_error(&first),
        "open-logs-folder" => open_detached(logger::dir()),
        "open-external" => {
            let url = first.string_or_empty();
            if riff_core::jre!(EXTERNAL, "i").test(&url) {
                open_detached(url);
            }
        }
        "set-app-proxy" => {
            let proxy = first.string_or_empty();
            if web::set_proxy(proxy.trim()) {
                server::settings::proxy(&json!({ "enabled": true, "proxyUrl": proxy.trim() })).await;
            }
            return Ok(json!({ "success": true }));
        }
        "clear-memory-cache" => web::clear_memory(),
        "memory-usage" => return blocking(memory::usage).await,

        "update-check" => return Ok(updater::check().await),
        "update-action" if first == "now" => updater::download().await,
        "update-action" => {}
        "install-update-now" => updater::install().await,

        "read-legacy-storage-json" => return Ok(storage::legacy().unwrap_or(Value::Null)),
        "storage-get-all-sync" => return Ok(storage::all()),
        "storage-save-batch" if first.is_object() => storage::save_soon(first),
        "storage-save-sync" if first.is_object() => {
            blocking(move || storage::save_now(first)).await?;
            return Ok(json!(true));
        }
        "storage-save-batch" | "storage-save-sync" => {}
        "cache-read" => return blocking(storage::read_cache).await,
        "cache-write" => blocking(move || storage::write_cache(&first)).await?,
        "get-cache-size" => {
            return blocking(|| storage::cache_size(web::cache_dirs().iter().map(|d| storage::dir_size(d)).sum())).await;
        }
        "clear-cache" => {
            web::clear_cache().await;
            blocking(storage::clear_cache).await?;
            return Ok(json!(true));
        }
        "get-cache-limit" => return Ok(storage::cache_limit()),
        "set-cache-limit" => return Ok(storage::set_cache_limit(&first)),

        "launcher-info" => return Ok(launcher::info()),
        "install-launcher" => return blocking(launcher::install).await,
        "get-multi-instance" => return Ok(json!(paths::startup_flag("multiInstance"))),
        "set-multi-instance" => {
            paths::write_startup_config("multiInstance", json!(on));
        }
        "get-global-shortcuts" => return Ok(json!(paths::startup_flag("globalShortcuts"))),
        "set-global-shortcuts" => {
            paths::write_startup_config("globalShortcuts", json!(on));
            shortcuts::sync(on);
        }
        "set-media-keys" => shortcuts::media_keys(Some(on)),
        "media-keys-active" => shortcuts::media_keys(None),

        "discord-rpc-update" => discord::update(first),
        "discord-rpc-clear" => discord::clear(),
        "discord-rpc-set-enabled" => {
            let on = if first.is_null() { storage::discord_enabled() } else { on };
            discord::set_enabled(on);
            blocking(move || storage::set_discord_enabled(on)).await?;
        }
        "discord-rpc-get-enabled" => return Ok(json!(discord::enabled())),
        "discord-rpc-get-connected" => return Ok(json!(discord::connected())),
        "discord-rpc-reconnect" => return Ok(json!(discord::reconnect())),

        "pick-media" => {
            let file = pick_file("", "Media", &["png", "jpg", "jpeg", "webp", "gif", "mp4", "webm"]).await;
            return Ok(file.map_or(Value::Null, |f| json!(local_media::file_url(&f))));
        }
        "import-audio-files" => {
            let picked = pick_folders().await;
            return blocking(move || local_media::import(&picked)).await?.map_err(|e| e.to_string());
        }
        "pick-local-files" => {
            return Ok(local_media::describe(pick_files("", "Audio", &local_media::PLAYABLE).await).await);
        }
        "pick-local-folder" => {
            let dirs = pick_folders().await;
            let files = blocking(move || {
                let mut files = Vec::new();
                dirs.iter().for_each(|d| local_media::scan(d, &mut files));
                files
            });
            return Ok(local_media::describe(files.await?).await);
        }
        "rescan-local-metadata" => {
            let files = first.items().iter().filter_map(Value::as_str).filter(|p| !p.is_empty()).map(PathBuf::from);
            return Ok(local_media::describe(files.collect()).await);
        }

        "get-data-dir" => {
            let (dir, default) = (&*DATA_DIR, &*paths::DEFAULT_DATA_DIR);
            return Ok(json!({ "dir": dir, "defaultDir": default, "isCustom": dir != default }));
        }
        "pick-data-dir" => return Ok(pick_folder("Choose music folder", &DATA_DIR).await),
        "set-data-dir" => return blocking(move || set_data_dir(&first)).await,
        "get-download-dir" => {
            let (custom, default) = (paths::resolve_download_dir(), paths::default_download_dir());
            let is_custom = custom.is_some();
            return Ok(json!({ "dir": custom.unwrap_or_else(|| default.clone()), "defaultDir": default, "isCustom": is_custom }));
        }
        "pick-download-dir" => {
            let start = paths::resolve_download_dir().unwrap_or_else(paths::default_download_dir);
            return Ok(pick_folder("Choose download folder", &start).await);
        }
        "set-download-dir" => return set_download_dir(&first),

        "save-playlists-json" => {
            let name = first.at("defaultName").string_or_empty();
            let name = if name.is_empty() { "playlists.json" } else { &name };
            return match save_file("Export playlists as JSON", name, ("JSON", &["json"])).await {
                Some(path) => written(&path, first.at("content").string_or_empty().as_bytes()),
                None => Ok(json!({ "canceled": true })),
            };
        }
        "account-export" => return Ok(export_account(first).await),
        "account-import" => return Ok(import_account().await),
        "show-playlist-context-menu" => {
            let options = arg(1);
            let sort = if options.at("currentSort").truthy() { options.at("currentSort") } else { first.at("currentSort") };
            return Ok(menu::playlist(sort.string_or_empty()).await);
        }

        "youtube-playback-status" => return Ok(json!({ "loggedIn": google::logged_in() })),
        "google-login" | "youtube-playback-login" => return Ok(signin::login().await),
        "youtube-playback-logout" => {
            signin::clear();
            return Ok(google::playback_logout());
        }
        "google-logout" => {
            signin::clear();
            return Ok(google::logout().await);
        }
        "google-auth-status" => return Ok(google::status().await),
        "google-account-info" => return Ok(google::profile().await),
        "google-import-library" => return Ok(google::import_library(first).await),

        "themes-list" => return blocking(themes::list).await,
        "themes-import" => {
            let files = pick_files("Add theme", "CSS theme", &["css"]).await;
            return blocking(move || themes::import(&files)).await;
        }
        "themes-set-enabled" => themes::set_enabled(&first.string_or_empty(), arg(1).truthy()),
        "themes-disable-all" => themes::disable_all(),
        "themes-remove" => themes::remove(&first.string_or_empty()),
        "themes-install-raw" => return Ok(themes::install(&first).unwrap_or(Value::Null)),
        "read-app-css" => return Ok(json!(blocking(themes::app_css).await?)),
        "mkt-fetch" => return Ok(themes::market_fetch(&first.string_or_empty()).await),

        "plugins-list" => return blocking(plugins::list).await,
        "plugins-import" => {
            let files = pick_files("Add plugin", "JavaScript plugin", &["js"]).await;
            return Ok(json!(blocking(move || plugins::import(&files)).await?));
        }
        "plugins-set-enabled" => plugins::set_enabled(&first.string_or_empty(), arg(1).truthy()),
        "plugins-disable-all" => plugins::disable_all(),
        "plugins-remove" => plugins::remove(&first.string_or_empty()),
        "plugins-open-folder" => open_detached(plugins::dir()),
        "plugins-install-raw" => return Ok(plugins::install(&first).unwrap_or(Value::Null)),

        "lanSync:getInfo" => return Ok(lan::info()),
        "lanSync:scanDevices" => return Ok(lan::scan().await),
        "lanSync:connectIp" => return Ok(lan::connect(&first.string_or_empty()).await),
        "lanSync:handoffToDevice" => return Ok(lan::handoff(&first).await),
        "lanSync:pullFromDevice" => return Ok(lan::pull(&first).await),
        "lanSync:mergeWithDevice" => return Ok(lan::merge(&first).await),
        "lanSync:updatePlaybackState" => lan::set_playback(&first),
        "lanSync:stateReply" => lan::reply(&first, "state"),
        "lanSync:mergeReply" => lan::reply(&first, "result"),
        _ => return Err(format!("Unknown channel {channel}")),
    }
    done
}
