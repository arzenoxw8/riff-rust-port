use crate::{app, emit, main_window, open_detached, web};
use riff_core::google::{self, Cookie};
use riff_core::paths::user_data_dir;
use riff_core::server::youtube::account_profile;
use serde_json::{json, Value};
use std::time::Duration;
use tauri::webview::NewWindowResponse;
use tauri::{Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const LABEL: &str = "signin";
const LOGIN: &str = "https://accounts.google.com/ServiceLogin?service=youtube&uilel=3&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2F";
const UA: &str = if cfg!(target_os = "macos") {
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:135.0) Gecko/20100101 Firefox/135.0"
} else if cfg!(windows) {
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:135.0) Gecko/20100101 Firefox/135.0"
} else {
    "Mozilla/5.0 (X11; Linux x86_64; rv:135.0) Gecko/20100101 Firefox/135.0"
};
const CLEAN: &str = "try{Object.defineProperty(navigator,'webdriver',{get:()=>false});delete window.chrome}catch(_){}";

fn belongs(url: &Url, domains: &[&str]) -> bool {
    let host = url.host_str().unwrap_or("");
    url.scheme() == "https" && domains.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn current() -> Option<WebviewWindow> {
    app()?.get_webview_window(LABEL)
}

fn open() -> tauri::Result<WebviewWindow> {
    let app = app().ok_or(tauri::Error::WindowNotFound)?;
    let handle = app.clone();
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External("about:blank".parse().expect("url")))
        .title("Sign in to YouTube Music")
        .inner_size(520.0, 680.0)
        .user_agent(UA)
        .data_directory(user_data_dir().join("google"))
        .initialization_script_for_all_frames(CLEAN)
        .on_new_window(move |url, _| {
            if belongs(&url, &["youtube.com", "google.com"]) {
                if let Some(window) = handle.get_webview_window(LABEL) {
                    let _ = window.navigate(url);
                }
            } else if matches!(url.scheme(), "http" | "https") {
                open_detached(url.as_str());
            }
            NewWindowResponse::Deny
        });
    if let Some(main) = main_window() {
        builder = builder.parent(&main)?;
    }
    let window = builder.build()?;
    if !google::logged_in() {
        let _ = window.clear_all_browsing_data();
    }
    web::apply_proxy(&window);
    window.navigate(LOGIN.parse().expect("url"))?;
    Ok(window)
}

async fn finish(cookies: &[Cookie]) -> Value {
    let result = match google::save_session(cookies) {
        Ok(()) => json!({ "success": true, "loggedIn": true, "user": account_profile().await }),
        Err(e) => json!({ "success": false, "error": e }),
    };
    emit("youtube-playback-auth", &result);
    result
}

pub async fn login() -> Value {
    google::allow_login();
    if let Some(window) = current() {
        let _ = window.show().and_then(|()| window.set_focus());
        while current().is_some() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        return match google::logged_in() {
            true => json!({ "success": true, "loggedIn": true, "user": google::profile().await }),
            false => json!({ "success": false, "loggedIn": false, "user": null }),
        };
    }
    let window = match open() {
        Ok(window) => window,
        Err(e) => return json!({ "success": false, "loggedIn": false, "error": e.to_string() }),
    };
    let mut cookies = Vec::new();
    while current().is_some() {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Some(found) = web::cookies(&window).await {
            cookies = found;
        }
        let on_youtube = window.url().is_ok_and(|u| belongs(&u, &["youtube.com"]));
        if on_youtube && google::has_auth(&cookies) {
            break;
        }
    }
    let result = finish(&cookies).await;
    let _ = window.close();
    result
}

pub fn clear() {
    if let Some(window) = current() {
        let _ = window.clear_all_browsing_data();
    }
    let _ = std::fs::remove_dir_all(user_data_dir().join("google"));
}
