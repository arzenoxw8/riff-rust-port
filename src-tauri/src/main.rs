#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
#[cfg(target_os = "linux")]
mod gpu;
mod instance;
mod ipc;
mod menu;
#[cfg(target_os = "linux")]
mod notch;
mod shortcuts;
mod signin;
mod updater;
mod web;
mod window;

use riff_core::{discord, lan, launcher, paths, server, storage};
use serde_json::Value;
#[cfg(target_os = "linux")]
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use tauri::{AppHandle, Manager, RunEvent, WebviewWindow};

static APP: OnceLock<AppHandle> = OnceLock::new();

fn app() -> Option<&'static AppHandle> {
    APP.get()
}

fn main_window() -> Option<WebviewWindow> {
    app()?.get_webview_window("main")
}

fn emit(channel: &str, payload: &Value) {
    if let Some(window) = main_window() {
        let _ = window.eval(format!("window.__riffEmit?.({},{payload})", Value::from(channel)));
    }
}

fn emitter() -> riff_core::Emit {
    Arc::new(|channel: &str, payload: Value| emit(channel, &payload))
}

fn open_detached(target: impl AsRef<std::ffi::OsStr>) {
    #[cfg(target_os = "linux")]
    for mut command in open::commands(target) {
        gpu::restore(&mut command);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Ok(mut child) = std::os::unix::process::CommandExt::process_group(&mut command, 0).spawn() {
            std::thread::spawn(move || child.wait());
            return;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = open::that_detached(target);
}

fn restart() {
    storage::flush();
    instance::release();
    if let Some(app) = app() {
        app.request_restart();
    }
}

fn quit() {
    window::allow_close();
    if let Some(app) = app() {
        app.exit(0);
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let _ = APP.set(app.handle().clone());
    let beside = std::env::current_exe()?.with_file_name("app");
    paths::set_app_root(if beside.is_dir() { beside } else { app.path().resource_dir()?.join("app") });
    tauri::async_runtime::block_on(async {
        if let Err(e) = server::start(server::PORT).await {
            riff_core::logger::log("error", &format!("Local server failed: {e}"));
        }
    });
    #[cfg(target_os = "linux")]
    notch::prepare();
    menu::tray(app);
    window::create(app)?;
    shortcuts::sync(paths::startup_flag("globalShortcuts"));
    tauri::async_runtime::spawn(async {
        launcher::refresh();
        discord::set_enabled(storage::discord_enabled());
        lan::start(emitter()).await;
    });
    Ok(())
}

fn main() {
    if std::env::args().any(|a| a == "lyrics" || a == "--lyrics") {
        cli::run();
        return;
    }
    #[cfg(target_os = "linux")]
    gpu::avoid_nvidia();
    if !instance::claim() {
        return;
    }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(shortcuts::plugin())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("riff", ipc::serve)
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("Riff could not start");
    app.run(|_, event| {
        if matches!(event, RunEvent::Exit) {
            storage::flush();
            discord::set_enabled(false);
            lan::stop();
            server::stop();
        }
    });
}
