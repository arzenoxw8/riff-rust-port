use gpui::{App, AssetSource, Result, SharedString};
use riff_core::net::Request;
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock};

macro_rules! icons {
    ($($name:literal)*) => {
        fn icon(name: &str) -> Option<&'static [u8]> {
            match name { $($name => Some(include_bytes!(concat!("../assets/icons/", $name, ".svg"))),)* _ => None }
        }
        #[cfg(test)]
        const NAMES: &[&str] = &[$($name),*];
    };
}

icons! {
    "add" "added" "folder-fill" "fx-effects" "fx-enhance" "fx-eq" "fx-reset" "fx-sleep" "fx-tempo" "src-soundcloud" "src-youtube" "src-ytmusic" "mic" "nav-about" "nav-banners" "nav-advanced" "nav-interface" "nav-links" "nav-memory" "nav-storage" "nav-theme" "nav-tracks" "nav-plugins" "nav-convert" "chart" "notch-left" "notch-right" "person" "play-circle"
    "add-list" "audio" "check" "clock" "close" "collapse" "create" "devices" "disc" "dots" "down" "download" "edit" "flame" "folder" "heart" "heart-fill" "history" "home" "info"
    "left" "left-fill" "library" "link" "lyrics" "maximize" "memory" "mini" "minimize" "more" "more-up" "mute" "new-list" "next" "note" "palette" "panel" "pause"
    "pin" "play" "play-next" "plus" "presets" "prev" "queue" "radio" "repeat" "repeat-one" "right" "right-fill" "save-preset" "search" "settings" "shuffle"
    "side-panel" "sort" "spinner" "trash" "tune" "up" "user" "verified" "volume"
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(height) = path.strip_prefix("bar/").and_then(|h| h.parse::<u16>().ok()) {
            let bar = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 {height}"><rect width="4" height="{height}" rx="2"/></svg>"#);
            return Ok(Some(Cow::Owned(bar.into_bytes())));
        }
        let found = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg")).and_then(icon);
        Ok(found.map(Cow::Borrowed))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub fn fonts(cx: &App) -> Result<()> {
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/InterDisplay-Regular.otf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/InterDisplay-Medium.otf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/InterDisplay-SemiBold.otf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/InterDisplay-Bold.otf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/InterDisplay-ExtraBold.otf")),
    ])
}

static DISPLAY: AtomicBool = AtomicBool::new(false);

static OWN: RwLock<Option<SharedString>> = RwLock::new(None);

fn own_font() -> Option<SharedString> {
    OWN.read().unwrap_or_else(PoisonError::into_inner).clone()
}

pub fn text_font() -> SharedString {
    own_font().unwrap_or("Inter Display".into())
}

pub fn use_font(family: Option<SharedString>, cx: &mut App) {
    *OWN.write().unwrap_or_else(PoisonError::into_inner) = family;
    cx.refresh_windows();
}

pub fn display_font() -> SharedString {
    own_font().unwrap_or_else(|| downloaded().into())
}

pub fn downloaded() -> &'static str {
    if DISPLAY.load(Ordering::Relaxed) { "Unbounded" } else { "Inter Display" }
}

async fn display_file() -> Option<Vec<u8>> {
    let path = riff_core::paths::DATA_DIR.join("fonts/Unbounded-SemiBold.ttf");
    if let Ok(saved) = tokio::fs::read(&path).await {
        return Some(saved);
    }
    let sheet = Request::get("https://fonts.googleapis.com/css2?family=Unbounded:wght@600").ua("Riff").timeout(10_000).send().await.ok()?.text().await.ok()?;
    let url = sheet.split("url(").nth(1)?.split(')').next()?.trim_matches(['"', '\'']).to_string();
    if !url.starts_with("https://fonts.gstatic.com/") || !url.ends_with(".ttf") {
        return None;
    }
    let font = Request::get(url).ua("Riff").timeout(20_000).send().await.ok()?.bytes().await.ok()?.to_vec();
    if !font.starts_with(&[0, 1, 0, 0]) {
        return None;
    }
    let _ = tokio::fs::create_dir_all(path.parent()?).await;
    let _ = tokio::fs::write(&path, &font).await;
    Some(font)
}

pub fn load_display_font(cx: &App) {
    cx.spawn(async move |cx| {
        let Some(font) = crate::net::run(display_file()).await.flatten() else { return };
        cx.update(|cx| {
            if cx.text_system().add_fonts(vec![Cow::Owned(font)]).is_ok() {
                DISPLAY.store(true, Ordering::Relaxed);
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_a_drawing() {
        assert!(NAMES.iter().all(|n| icon(n).is_some_and(|d| d.starts_with(b"<svg") && d.ends_with(b"</svg>\n"))));
    }
}
