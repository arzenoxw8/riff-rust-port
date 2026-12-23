use crate::{app, emit, restart};
use riff_core::logger;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use tauri_plugin_updater::{Update, UpdaterExt};

const RELEASES: &str = "https://github.com/arzenoxw8/riff-rust-port/releases";

static FOUND: Mutex<Option<Update>> = Mutex::new(None);
static READY: Mutex<Option<(Update, Vec<u8>)>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

fn lock<T>(slot: &'static Mutex<T>) -> MutexGuard<'static, T> {
    slot.lock().unwrap_or_else(|e| e.into_inner())
}

fn describe(update: &Update) -> Value {
    json!({
        "version": update.version,
        "releaseNotes": update.body,
        "publishedAt": update.raw_json["pub_date"],
        "htmlUrl": format!("{RELEASES}/tag/v{}", update.version),
        "canInstall": can_install(),
    })
}

fn failed(error: impl std::fmt::Display) {
    logger::log("error", &format!("Update failed: {error}"));
    emit("update-error", &json!({ "message": error.to_string() }));
}

#[cfg(target_os = "linux")]
fn can_install() -> bool {
    ["/usr/bin/pkexec", "/usr/bin/apt-get"].iter().all(|tool| std::path::Path::new(tool).exists())
}

#[cfg(not(target_os = "linux"))]
fn can_install() -> bool {
    true
}

#[cfg(target_os = "linux")]
fn apply(_: &Update, bytes: &[u8]) -> Result<(), String> {
    let dir = tempfile::Builder::new().prefix("riff-update").tempdir().map_err(|e| e.to_string())?;
    let package = dir.path().join("riff.deb");
    std::fs::write(&package, bytes).map_err(|e| e.to_string())?;
    let done = std::process::Command::new("pkexec")
        .args(["/usr/bin/apt-get", "install", "-y"])
        .arg(&package)
        .output()
        .map_err(|e| format!("pkexec: {e}"))?;
    match done.status.code() {
        Some(0) => Ok(()),
        Some(126 | 127) => Err("Update cancelled".into()),
        _ => Err(format!("The package could not be installed: {}", String::from_utf8_lossy(&done.stderr).trim())),
    }
}

#[cfg(not(target_os = "linux"))]
fn apply(update: &Update, bytes: &[u8]) -> Result<(), String> {
    update.install(bytes).map_err(|e| e.to_string())
}

async fn latest() -> Result<Option<Update>, String> {
    let app = app().ok_or("Riff is still starting")?;
    let builder = app.updater_builder();
    #[cfg(debug_assertions)]
    let builder = match std::env::var("RIFF_UPDATE_URL").ok().and_then(|url| url.parse().ok()) {
        Some(url) => builder.endpoints(vec![url]).map_err(|e| e.to_string())?,
        None => builder,
    };
    let updater = builder.build().map_err(|e| e.to_string())?;
    updater.check().await.map_err(|e| e.to_string())
}

pub async fn check() -> Value {
    match latest().await {
        Ok(Some(update)) => {
            let info = describe(&update);
            *lock(&FOUND) = Some(update);
            emit("update-available", &info);
            json!({ "available": true, "version": info["version"] })
        }
        Ok(None) => json!({ "available": false }),
        Err(error) => {
            logger::log("warn", &format!("Update check failed: {error}"));
            json!({ "available": false, "error": error })
        }
    }
}

pub async fn download() {
    if BUSY.swap(true, Ordering::Relaxed) {
        return;
    }
    let found = lock(&FOUND).clone();
    if let Some(update) = found {
        let (mut done, mut shown) = (0, 0);
        let progress = |size: usize, total: Option<u64>| {
            done += size as u64;
            let percent = total.filter(|t| *t > 0).map_or(0, |t| (done * 100 / t).min(100));
            if percent != shown {
                shown = percent;
                emit("update-progress", &json!({ "percent": percent }));
            }
        };
        match update.download(progress, || {}).await {
            Ok(bytes) => {
                let info = describe(&update);
                *lock(&READY) = Some((update, bytes));
                emit("update-downloaded", &info);
            }
            Err(error) => failed(error),
        }
    }
    BUSY.store(false, Ordering::Relaxed);
}

pub async fn install() {
    let Some((update, bytes)) = lock(&READY).take() else { return };
    riff_core::storage::flush();
    let done = tauri::async_runtime::spawn_blocking(move || {
        let done = apply(&update, &bytes);
        if done.is_err() {
            *lock(&READY) = Some((update, bytes));
        }
        done
    });
    match done.await.map_err(|e| e.to_string()).and_then(|r| r) {
        Ok(()) => restart(),
        Err(error) => failed(error),
    }
}
