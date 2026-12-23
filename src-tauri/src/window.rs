use crate::{app, emit, main_window, open_detached, web};
use riff_core::js::Js;
use riff_core::paths::{app_root, mark_tutorial_done, read_json, tutorial_done, user_data_dir};
use riff_core::{launcher, server, storage};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::webview::NewWindowResponse;
use tauri::{LogicalPosition, LogicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const MIN: (f64, f64) = (800.0, 540.0);
const MINI: (f64, f64) = (360.0, 64.0);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Default)]
struct State {
    ready: bool,
    mini: bool,
    auto: bool,
    minimized: bool,
    maximized: bool,
    normal: Option<Bounds>,
    before: Option<Bounds>,
    welcome: Option<Value>,
}

static STATE: Mutex<State> = Mutex::new(State {
    ready: false,
    mini: false,
    auto: false,
    minimized: false,
    maximized: false,
    normal: None,
    before: None,
    welcome: None,
});
static TRAY: AtomicBool = AtomicBool::new(false);
static TRAY_ON_CLOSE: AtomicBool = AtomicBool::new(!cfg!(target_os = "linux"));
static CLOSING: AtomicBool = AtomicBool::new(false);
static SWITCHING: AtomicBool = AtomicBool::new(false);
static SAVES: AtomicU64 = AtomicU64::new(0);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn tray_ready() {
    TRAY.store(true, Ordering::Relaxed);
}

pub fn set_tray_on_close(on: bool) {
    TRAY_ON_CLOSE.store(on, Ordering::Relaxed);
}

pub fn allow_close() {
    CLOSING.store(true, Ordering::Relaxed);
}

fn page(name: &str) -> String {
    riff_core::local_media::file_url(&app_root().join("src/renderer").join(name))
}

fn boot_script() -> String {
    let drag = include_str!(concat!(env!("OUT_DIR"), "/drag.css"));
    let (drag, welcome) = drag.split_once("/*welcome*/").unwrap_or((drag, ""));
    let platform = if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let boot = json!({
        "token": server::token(),
        "platform": platform,
        "drag": drag,
        "welcomeDrag": welcome,
        "missingFonts": web::missing_fonts(),
        "software": web::software(),
        "pitchWorklet": include_str!("pitch.js")
    });
    include_str!("bridge.js").replace("__RIFF_BOOT__", &boot.to_string())
}

fn on_wayland() -> bool {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    cfg!(target_os = "linux")
        && (set("WAYLAND_DISPLAY")
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
            || set("HYPRLAND_INSTANCE_SIGNATURE"))
}

fn work_areas() -> (Bounds, Vec<Bounds>) {
    let fallback = Bounds { x: 0.0, y: 0.0, width: 1280.0, height: 800.0 };
    let Some(app) = app() else { return (fallback, vec![fallback]) };
    let area = |m: &tauri::Monitor| {
        let (scale, area) = (m.scale_factor(), m.work_area());
        let (at, size) = (area.position.to_logical::<f64>(scale), area.size.to_logical::<f64>(scale));
        Bounds { x: at.x, y: at.y, width: size.width, height: size.height }
    };
    let all: Vec<Bounds> = app.available_monitors().unwrap_or_default().iter().map(area).collect();
    let primary = app.primary_monitor().ok().flatten().as_ref().map(area).or_else(|| all.first().copied());
    let primary = primary.unwrap_or(fallback);
    (primary, if all.is_empty() { vec![primary] } else { all })
}

fn overlap(a: Bounds, b: Bounds) -> (f64, f64) {
    (
        (a.x + a.width).min(b.x + b.width) - a.x.max(b.x),
        (a.y + a.height).min(b.y + b.height) - a.y.max(b.y),
    )
}

fn clamp(size: (f64, f64), at: Option<(f64, f64)>, primary: Bounds, areas: &[Bounds]) -> Bounds {
    let home = at.and_then(|(x, y)| {
        let wanted = Bounds { x, y, width: size.0.max(MIN.0), height: size.1.max(MIN.1) };
        let shared = |a: &Bounds| {
            let (w, h) = overlap(wanted, *a);
            w.max(0.0) * h.max(0.0)
        };
        let best = areas.iter().max_by(|a, b| shared(a).total_cmp(&shared(b)))?;
        (shared(best) >= 4000.0).then_some(((x, y), *best))
    });
    let area = home.map_or(primary, |h| h.1);
    let width = size.0.min(area.width.max(MIN.0)).max(MIN.0).round();
    let height = size.1.min(area.height.max(MIN.1)).max(MIN.1).round();
    let (free_x, free_y) = ((area.width - width).max(0.0), (area.height - height).max(0.0));
    let (x, y) = match home {
        Some(((x, y), _)) => (x.clamp(area.x, area.x + free_x).round(), y.clamp(area.y, area.y + free_y).round()),
        None => (area.x + (free_x / 2.0).round(), area.y + (free_y / 2.0).round()),
    };
    Bounds { x, y, width, height }
}

fn read_bounds(saved: &Value) -> Option<Bounds> {
    let saved = if saved.at("bounds").is_object() { saved.at("bounds") } else { saved };
    let n = |key: &str| saved.at(key).as_f64();
    let (width, height) = (n("width")?, n("height")?);
    let (x, y) = (n("x").unwrap_or(f64::NAN), n("y").unwrap_or(f64::NAN));
    (width > 0.0 && height > 0.0).then_some(Bounds { x, y, width, height })
}

fn initial_bounds(saved: &Value) -> (Bounds, bool) {
    let (primary, areas) = work_areas();
    let Some(saved) = read_bounds(saved) else {
        return (clamp((primary.width * 0.82, primary.height * 0.86), None, primary, &areas), false);
    };
    let visible = |a: &Bounds| {
        let (w, h) = overlap(saved, *a);
        w >= saved.width.min(120.0) && h >= saved.height.min(120.0)
    };
    let placed = !on_wayland() && areas.iter().any(visible);
    (clamp((saved.width, saved.height), placed.then_some((saved.x, saved.y)), primary, &areas), placed)
}

fn state_path() -> std::path::PathBuf {
    user_data_dir().join("window-state.json")
}

pub fn create(app: &tauri::App) -> tauri::Result<()> {
    let first_run = !tutorial_done();
    let saved = read_json(&state_path()).unwrap_or(Value::Null);
    let (bounds, placed) = initial_bounds(&saved);
    {
        let mut state = state();
        state.normal = Some(bounds);
        state.maximized = saved.at("isMaximized").truthy();
    }
    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External("about:blank".parse().expect("url")))
        .title("Riff")
        .inner_size(bounds.width, bounds.height)
        .min_inner_size(MIN.0, MIN.1)
        .decorations(cfg!(target_os = "macos"))
        .visible(false)
        .data_directory(web::data_dir())
        .disable_drag_drop_handler()
        .initialization_script(boot_script())
        .on_navigation(|url| matches!(url.scheme(), "file" | "about" | "blob" | "data"))
        .on_new_window(|url, _| {
            if matches!(url.scheme(), "http" | "https") {
                open_detached(url.as_str());
            }
            NewWindowResponse::Deny
        });
    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.transparent(true);
    }
    #[cfg(windows)]
    {
        builder = builder.additional_browser_args(web::BROWSER_ARGS);
    }
    builder = if placed { builder.position(bounds.x, bounds.y) } else { builder.center() };
    let window = builder.build()?;
    window.on_window_event(on_event);
    #[cfg(target_os = "linux")]
    watch_minimize(&window)?;
    web::open(&window, page(if first_run { "welcome.html" } else { "index.html" }))?;
    tauri::async_runtime::spawn(async {
        tokio::time::sleep(Duration::from_secs(4)).await;
        page_ready();
    });
    Ok(())
}

pub fn page_ready() {
    let maximized = {
        let mut state = state();
        if std::mem::replace(&mut state.ready, true) {
            return;
        }
        state.maximized
    };
    if let Some(window) = main_window() {
        let _ = window.show();
        if maximized {
            let _ = window.maximize();
        }
    }
}

pub fn page_loaded() {
    if let Some(result) = state().welcome.take() {
        emit("welcome-result", &result);
    }
}

pub fn finish_welcome(detail: &Value) {
    if tutorial_done() {
        return;
    }
    mark_tutorial_done();
    if detail.at("launcher").truthy() {
        launcher::install();
    }
    if detail.truthy() && !detail.at("skipped").truthy() {
        state().welcome = Some(detail.clone());
    }
    if let Some(window) = main_window() {
        if let Ok(url) = page("index.html").parse() {
            let _ = window.navigate(url);
        }
    }
}

#[cfg(target_os = "linux")]
fn watch_minimize(window: &WebviewWindow) -> tauri::Result<()> {
    use gtk::gdk::WindowState;
    use gtk::prelude::*;
    window.gtk_window()?.connect_window_state_event(|_, event| {
        if event.changed_mask().contains(WindowState::ICONIFIED) {
            let minimized = event.new_window_state().contains(WindowState::ICONIFIED);
            tauri::async_runtime::spawn(async move { minimize_changed(minimized) });
        }
        gtk::glib::Propagation::Proceed
    });
    Ok(())
}

fn minimize_changed(minimized: bool) {
    if std::mem::replace(&mut state().minimized, minimized) == minimized || CLOSING.load(Ordering::Relaxed) {
        return;
    }
    let (mini, auto) = {
        let state = state();
        (state.mini, state.auto)
    };
    if SWITCHING.load(Ordering::Relaxed) {
        return;
    }
    if minimized && auto_mini() && !mini {
        SWITCHING.store(true, Ordering::Relaxed);
        if let Some(window) = main_window() {
            let _ = window.unminimize();
            enter_mini(true);
            if window.is_visible().unwrap_or(true) {
                let _ = window.show();
            }
        }
        settle();
        return;
    }
    if !minimized && auto {
        exit_mini();
    }
    emit("window-visibility", &json!(!minimized));
}

fn settle() {
    tauri::async_runtime::spawn(async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        SWITCHING.store(false, Ordering::Relaxed);
    });
}

pub fn auto_mini() -> bool {
    *riff_core::paths::read_startup_config().get("autoMiniOnMinimize").unwrap_or(&Value::Null) != Value::Bool(false)
}

fn on_event(event: &WindowEvent) {
    match event {
        WindowEvent::Resized(_) | WindowEvent::Moved(_) => {
            let Some(window) = main_window() else { return };
            #[cfg(not(target_os = "linux"))]
            minimize_changed(window.is_minimized().unwrap_or(false));
            let maximized = window.is_maximized().unwrap_or(false);
            if maximized && state().mini && !SWITCHING.load(Ordering::Relaxed) {
                let _ = window.unmaximize();
                exit_mini();
                return;
            }
            save_soon();
        }
        WindowEvent::CloseRequested { api, .. } => {
            save();
            storage::flush();
            let hide = TRAY_ON_CLOSE.load(Ordering::Relaxed) && TRAY.load(Ordering::Relaxed);
            if hide && !CLOSING.load(Ordering::Relaxed) {
                api.prevent_close();
                hide_window();
            }
        }
        _ => {}
    }
}

fn save_soon() {
    let turn = SAVES.fetch_add(1, Ordering::Relaxed) + 1;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if SAVES.load(Ordering::Relaxed) == turn {
            save();
        }
    });
}

fn current_bounds(window: &WebviewWindow) -> Option<Bounds> {
    let scale = window.scale_factor().ok()?;
    let size = window.inner_size().ok()?.to_logical::<f64>(scale);
    let at = window.outer_position().ok()?.to_logical::<f64>(scale);
    Some(Bounds { x: at.x.round(), y: at.y.round(), width: size.width.round(), height: size.height.round() })
}

fn save() {
    let Some(window) = main_window() else { return };
    let shown = window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    let maximized = window.is_maximized().unwrap_or(false);
    let fullscreen = shown && window.is_fullscreen().unwrap_or(false);
    let bounds = current_bounds(&window).filter(|b| b.width >= 400.0 && b.height >= 300.0);
    let mut state = state();
    if !state.ready || state.mini {
        return;
    }
    if shown {
        state.maximized = maximized;
        if !maximized && !fullscreen && bounds.is_some() {
            state.normal = bounds;
        }
    }
    let Some(b) = state.normal else { return };
    let bounds = json!({ "x": b.x as i64, "y": b.y as i64, "width": b.width as i64, "height": b.height as i64 });
    let mut out = bounds.clone();
    out["bounds"] = bounds;
    out["isMaximized"] = json!(state.maximized);
    out["isFullScreen"] = json!(fullscreen);
    drop(state);
    if let Ok(text) = serde_json::to_string_pretty(&out) {
        let _ = storage::replace_file(&state_path(), &text);
    }
}

fn hide_window() {
    if let Some(window) = main_window() {
        let _ = window.hide();
        emit("window-visibility", &json!(false));
    }
}

#[cfg(target_os = "linux")]
pub fn leave_mini() {
    exit_mini();
}

pub fn reveal() {
    #[cfg(target_os = "linux")]
    if crate::notch::active() {
        exit_mini();
        return;
    }
    if let Some(window) = main_window() {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        if state().auto {
            exit_mini();
        }
        emit("window-visibility", &json!(true));
    }
}

pub fn toggle_visible() {
    match main_window().map(|w| w.is_visible().unwrap_or(false)) {
        Some(true) => hide_window(),
        Some(false) => reveal(),
        None => {}
    }
}

pub fn minimize() {
    if auto_mini() && !state().mini {
        SWITCHING.store(true, Ordering::Relaxed);
        enter_mini(true);
        settle();
    } else if let Some(window) = main_window() {
        let _ = window.minimize();
    }
}

pub fn toggle_maximize() {
    if state().mini {
        exit_mini();
    } else if let Some(window) = main_window() {
        let _ = if window.is_maximized().unwrap_or(false) { window.unmaximize() } else { window.maximize() };
    }
}

pub fn toggle_fullscreen() {
    if let Some(window) = main_window() {
        let _ = window.set_fullscreen(!window.is_fullscreen().unwrap_or(false));
    }
}

pub fn close() {
    if let Some(window) = main_window() {
        let _ = window.close();
    }
}

pub fn drag() {
    if let Some(window) = main_window() {
        let _ = window.start_dragging();
    }
}

pub fn set_zoom(factor: f64) {
    if let Some(window) = main_window().filter(|_| factor.is_finite() && (0.25..=5.0).contains(&factor)) {
        let _ = window.set_zoom(factor);
    }
}

pub fn toggle_mini() -> bool {
    if state().mini { exit_mini() } else { enter_mini(false) }
}

fn enter_mini(auto: bool) -> bool {
    let Some(window) = main_window() else { return false };
    #[cfg(target_os = "linux")]
    if crate::notch::available() {
        {
            let mut state = state();
            if state.mini {
                return true;
            }
            state.mini = true;
            state.auto = auto;
        }
        crate::notch::show();
        hide_window();
        return true;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let now = current_bounds(&window);
    {
        let mut state = state();
        if state.mini {
            return true;
        }
        state.mini = true;
        state.auto = auto;
        state.before = if maximized || state.minimized { state.normal } else { now };
    }
    if maximized {
        let _ = window.unmaximize();
    }
    let _ = window.set_min_size(Some(LogicalSize::new(260.0, MINI.1)));
    let _ = window.set_size(LogicalSize::new(MINI.0, MINI.1));
    let _ = window.set_always_on_top(true);
    emit("mini-window-state", &json!(true));
    true
}

fn exit_mini() -> bool {
    let Some(window) = main_window() else { return false };
    let before = {
        let mut state = state();
        if !state.mini {
            return false;
        }
        state.mini = false;
        state.auto = false;
        state.before.take()
    };
    #[cfg(target_os = "linux")]
    if crate::notch::active() {
        crate::notch::hide();
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        emit("window-visibility", &json!(true));
        return false;
    }
    let _ = window.set_always_on_top(false);
    let _ = window.set_min_size(Some(LogicalSize::new(MIN.0, MIN.1)));
    let (primary, areas) = work_areas();
    match before {
        Some(b) => {
            let b = clamp((b.width, b.height), Some((b.x, b.y)), primary, &areas);
            let _ = window.set_size(LogicalSize::new(b.width, b.height));
            if !on_wayland() {
                let _ = window.set_position(LogicalPosition::new(b.x, b.y));
            }
        }
        None => {
            let _ = window.set_size(LogicalSize::new(1000.0, 700.0));
        }
    }
    emit("mini-window-state", &json!(false));
    false
}

pub fn auto_mini_setting(on: bool) {
    riff_core::paths::write_startup_config("autoMiniOnMinimize", json!(on));
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Bounds = Bounds { x: 0.0, y: 0.0, width: 1920.0, height: 1080.0 };

    #[test]
    fn centres_without_a_position() {
        let b = clamp((1000.0, 700.0), None, SCREEN, &[SCREEN]);
        assert_eq!(b, Bounds { x: 460.0, y: 190.0, width: 1000.0, height: 700.0 });
    }

    #[test]
    fn keeps_windows_on_their_screen() {
        let second = Bounds { x: 1920.0, ..SCREEN };
        let b = clamp((900.0, 600.0), Some((3500.0, 900.0)), SCREEN, &[SCREEN, second]);
        assert_eq!((b.x, b.y), (2940.0, 480.0));
        let lost = clamp((900.0, 600.0), Some((9000.0, 9000.0)), SCREEN, &[SCREEN]);
        assert_eq!((lost.x, lost.y), (510.0, 240.0));
    }

    #[test]
    fn enforces_the_minimum() {
        let b = clamp((10.0, 10.0), None, SCREEN, &[SCREEN]);
        assert_eq!((b.width, b.height), MIN);
    }

    #[test]
    fn reads_both_saved_forms() {
        let flat = json!({ "x": 1, "y": 2, "width": 900, "height": 600 });
        assert_eq!(read_bounds(&flat), read_bounds(&json!({ "bounds": flat })));
        assert_eq!(read_bounds(&json!({ "width": 0, "height": 5 })), None);
    }
}
