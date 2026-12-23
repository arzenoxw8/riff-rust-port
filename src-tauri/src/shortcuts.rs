use crate::{app, emit};
use serde_json::json;
use tauri::plugin::TauriPlugin;
use tauri::Wry;
use tauri_plugin_global_shortcut::{Builder, GlobalShortcutExt, ShortcutState};

const ACTIONS: [(&str, &str); 5] = [
    ("CommandOrControl+Shift+Space", "play-pause"),
    ("CommandOrControl+Shift+ArrowRight", "next"),
    ("CommandOrControl+Shift+ArrowLeft", "prev"),
    ("CommandOrControl+Shift+ArrowUp", "seek-forward"),
    ("CommandOrControl+Shift+ArrowDown", "seek-back"),
];

#[cfg(windows)]
const MEDIA_KEYS: [(&str, &str); 4] =
    [("MediaPlayPause", "toggle"), ("MediaTrackNext", "next"), ("MediaTrackPrevious", "prev"), ("MediaStop", "stop")];

pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new().build()
}

fn register(keys: &'static [(&str, &str)], channel: &'static str, on: bool) {
    let Some(shortcuts) = app().map(|a| a.global_shortcut()) else { return };
    for (key, action) in keys {
        if shortcuts.is_registered(*key) {
            let _ = shortcuts.unregister(*key);
        }
        if on {
            let _ = shortcuts.on_shortcut(*key, move |_, _, event| {
                if event.state == ShortcutState::Pressed {
                    emit(channel, &json!(action));
                }
            });
        }
    }
}

pub fn sync(on: bool) {
    register(&ACTIONS, "media-control", on);
}

#[cfg(windows)]
pub fn media_keys(wanted: Option<bool>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WANTED: AtomicBool = AtomicBool::new(true);
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    match wanted {
        Some(wanted) => WANTED.store(wanted, Ordering::Relaxed),
        None if ACTIVE.swap(true, Ordering::Relaxed) => return,
        None => {}
    }
    register(&MEDIA_KEYS, "media-command", WANTED.load(Ordering::Relaxed) && ACTIVE.load(Ordering::Relaxed));
}

#[cfg(not(windows))]
pub fn media_keys(_wanted: Option<bool>) {}
