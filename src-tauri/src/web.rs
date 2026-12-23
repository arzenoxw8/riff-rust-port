use std::path::PathBuf;
use riff_core::paths::user_data_dir;

pub fn data_dir() -> PathBuf {
    user_data_dir().join("webview")
}

pub fn cache_dirs() -> Vec<PathBuf> {
    ["WebKitCache", "CacheStorage", "EBWebView/Default/Cache"].iter().map(|n| data_dir().join(n)).collect()
}

#[cfg(windows)]
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion \
    --autoplay-policy=no-user-gesture-required --allow-file-access-from-files --disable-web-security";

#[cfg(target_os = "linux")]
const FONTS: [&str; 12] = [
    "-apple-system", "BlinkMacSystemFont", "SF Pro Text", "Helvetica Neue", "Segoe UI", "Roboto", "SFMono-Regular", "SF Mono",
    "Menlo", "Consolas", "JetBrains Mono", "Fira Code",
];

#[cfg(target_os = "linux")]
mod platform {
    use super::FONTS;
    use std::sync::Mutex;

    static PROXY: Mutex<String> = Mutex::new(String::new());

    use crate::{app, main_window};
    use riff_core::google::Cookie;
    use std::cell::Cell;
    use std::time::{Duration, Instant};
    use tauri::{Manager, WebviewWindow};
    use tokio::sync::oneshot;
    use webkit2gtk::{
        gio::Cancellable, CacheModel, CookieManagerExt, HardwareAccelerationPolicy, NetworkProxyMode, NetworkProxySettings,
        SettingsExt, WebContextExt, WebInspectorExt, WebViewExt, WebsiteDataManagerExt, WebsiteDataManagerExtManual,
        WebsiteDataTypes,
    };

    pub fn version() -> String {
        let part = |f: unsafe extern "C" fn() -> u32| unsafe { f() };
        format!(
            "WebKitGTK {}.{}.{}",
            part(webkit2gtk::ffi::webkit_get_major_version),
            part(webkit2gtk::ffi::webkit_get_minor_version),
            part(webkit2gtk::ffi::webkit_get_micro_version)
        )
    }

    pub fn software() -> bool {
        const UNACCELERATED: [&str; 9] =
            ["vgem", "vkms", "bochs-drm", "qxl", "ast", "mgag200", "cirrus", "simple-framebuffer", "hyperv_drm"];
        if std::env::var("LIBGL_ALWAYS_SOFTWARE").is_ok_and(|v| v == "1" || v == "true") {
            return true;
        }
        let Ok(nodes) = std::fs::read_dir("/dev/dri") else { return true };
        !nodes.flatten().any(|node| {
            let name = node.file_name();
            let name = name.to_string_lossy();
            let driver = std::fs::read_link(format!("/sys/class/drm/{name}/device/driver"));
            name.starts_with("renderD")
                && std::fs::OpenOptions::new().read(true).write(true).open(node.path()).is_ok()
                && !driver.is_ok_and(|d| d.file_name().is_some_and(|d| UNACCELERATED.iter().any(|u| d == *u)))
        })
    }

    pub fn missing_fonts() -> Vec<&'static str> {
        use gtk::pango::prelude::*;
        let installed: Vec<String> = gtk::gdk::pango_context_get()
            .map(|c| c.list_families().iter().map(|f| f.name().to_lowercase()).collect())
            .unwrap_or_default();
        FONTS.into_iter().filter(|f| !installed.contains(&f.to_lowercase())).collect()
    }

    pub fn open(window: &WebviewWindow, url: String) -> tauri::Result<()> {
        apply_proxy(window);
        window.with_webview(move |webview| {
            let view = webview.inner();
            if let Some(settings) = view.settings() {
                if software() {
                    settings.set_hardware_acceleration_policy(webkit2gtk::HardwareAccelerationPolicy::Never);
                }
                settings.set_allow_file_access_from_file_urls(true);
                settings.set_allow_universal_access_from_file_urls(true);
                settings.set_media_playback_requires_user_gesture(false);
                settings.set_enable_developer_extras(true);
                settings.set_enable_write_console_messages_to_stdout(std::env::var("RIFF_DEBUG").is_ok_and(|v| v == "1"));
            }
            if let Some(context) = view.context() {
                context.set_cache_model(CacheModel::DocumentBrowser);
                context.set_spell_checking_enabled(false);
            }
            let reloaded = Cell::new(None::<Instant>);
            view.connect_web_process_terminated(move |view, _| {
                if reloaded.get().is_none_or(|at| at.elapsed() > Duration::from_secs(10)) {
                    reloaded.set(Some(Instant::now()));
                    view.reload();
                }
            });
            view.connect_context_menu(|_, _, _, _| true);
            view.load_uri(&url);
        })
    }

    pub async fn gpu() -> String {
        let (tx, rx) = oneshot::channel();
        let Some(window) = main_window() else { return String::new() };
        let _ = window.with_webview(move |webview| {
            let policy = webview.inner().settings().map(|s| s.hardware_acceleration_policy());
            let _ = tx.send(policy != Some(HardwareAccelerationPolicy::Never));
        });
        if rx.await.unwrap_or(false) { "enabled".into() } else { "disabled_software".into() }
    }

    pub fn inspect(window: &WebviewWindow) {
        let _ = window.with_webview(|webview| {
            if let Some(inspector) = webview.inner().inspector() {
                if inspector.is_attached() { inspector.close() } else { inspector.show() }
            }
        });
    }

    pub fn set_proxy(proxy: &str) -> bool {
        let mut current = PROXY.lock().unwrap_or_else(|e| e.into_inner());
        if *current == proxy {
            return false;
        }
        *current = proxy.to_string();
        drop(current);
        for window in app().into_iter().flat_map(|a| a.webview_windows().into_values()) {
            apply_proxy(&window);
        }
        true
    }

    pub fn apply_proxy(window: &WebviewWindow) {
        let proxy = PROXY.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let _ = window.with_webview(move |webview| {
            let Some(data) = webview.inner().website_data_manager() else { return };
            if proxy.is_empty() {
                data.set_network_proxy_settings(NetworkProxyMode::NoProxy, None);
            } else {
                let mut settings = NetworkProxySettings::new(Some(&proxy), &["127.0.0.1", "localhost"]);
                data.set_network_proxy_settings(NetworkProxyMode::Custom, Some(&mut settings));
            }
        });
    }

    pub async fn clear_cache() {
        let (tx, rx) = oneshot::channel();
        let Some(window) = main_window() else { return };
        let _ = window.with_webview(move |webview| {
            let Some(data) = webview.inner().website_data_manager() else { return };
            let kinds = WebsiteDataTypes::MEMORY_CACHE
                | WebsiteDataTypes::DISK_CACHE
                | WebsiteDataTypes::SERVICE_WORKER_REGISTRATIONS
                | WebsiteDataTypes::DOM_CACHE;
            data.clear(kinds, gtk::glib::TimeSpan::from_seconds(0), None::<&Cancellable>, move |_| {
                let _ = tx.send(());
            });
        });
        let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
    }

    pub fn clear_memory() {
        if let Some(window) = main_window() {
            let _ = window.with_webview(|webview| {
                if let Some(data) = webview.inner().website_data_manager() {
                    let now = gtk::glib::TimeSpan::from_seconds(0);
                    data.clear(WebsiteDataTypes::MEMORY_CACHE, now, None::<&Cancellable>, |_| {});
                }
            });
        }
    }

    pub async fn cookies(window: &WebviewWindow) -> Option<Vec<Cookie>> {
        let mut all: Vec<Cookie> = Vec::new();
        for site in ["www.youtube.com", "music.youtube.com", "accounts.google.com", "www.google.com"] {
            for cookie in site_cookies(window, format!("https://{site}/")).await? {
                let known = |c: &Cookie| c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path;
                if !all.iter().any(known) {
                    all.push(cookie);
                }
            }
        }
        Some(all)
    }

    async fn site_cookies(window: &WebviewWindow, site: String) -> Option<Vec<Cookie>> {
        let (tx, rx) = oneshot::channel();
        window
            .with_webview(move |webview| {
                let Some(jar) = webview.inner().website_data_manager().and_then(|d| d.cookie_manager()) else { return };
                jar.cookies(&site, None::<&Cancellable>, move |found| {
                    let text = |v: Option<gtk::glib::GString>| v.map(|v| v.to_string()).unwrap_or_default();
                    let read = |mut c: soup::Cookie| Cookie {
                        domain: text(c.domain()),
                        path: text(c.path()),
                        name: text(c.name()),
                        value: text(c.value()),
                        secure: c.is_secure(),
                        http_only: c.is_http_only(),
                        expires: c.expires().map_or(0, |d| d.to_unix()),
                    };
                    let _ = tx.send(found.unwrap_or_default().into_iter().map(read).collect());
                });
            })
            .ok()?;
        rx.await.ok()
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use crate::main_window;
    use riff_core::google::Cookie;
    use tauri::WebviewWindow;

    pub fn version() -> String {
        format!("WebView {}", tauri::webview_version().unwrap_or_default())
    }

    pub fn open(window: &WebviewWindow, url: String) -> tauri::Result<()> {
        window.navigate(url.parse().map_err(tauri::Error::InvalidUrl)?)
    }

    pub fn software() -> bool {
        false
    }

    pub fn missing_fonts() -> Vec<&'static str> {
        Vec::new()
    }

    pub async fn gpu() -> String {
        "enabled".into()
    }

    pub fn inspect(_window: &WebviewWindow) {}

    pub fn set_proxy(_proxy: &str) -> bool {
        false
    }

    pub fn apply_proxy(_window: &WebviewWindow) {}

    pub async fn clear_cache() {
        if let Some(window) = main_window() {
            let _ = window.eval("caches.keys().then((keys) => keys.forEach((key) => caches.delete(key)))");
        }
    }

    pub fn clear_memory() {}

    pub async fn cookies(window: &WebviewWindow) -> Option<Vec<Cookie>> {
        let window = window.clone();
        let found = tauri::async_runtime::spawn_blocking(move || window.cookies()).await.ok()?.ok()?;
        let read = |c: tauri::webview::Cookie<'static>| Cookie {
            domain: match c.domain() {
                Some(d) if c.name().starts_with("__Host-") => d.into(),
                Some(d) => format!(".{d}"),
                None => String::new(),
            },
            path: c.path().unwrap_or("/").into(),
            name: c.name().into(),
            value: c.value().into(),
            secure: c.secure().unwrap_or(false),
            http_only: c.http_only().unwrap_or(false),
            expires: c.expires_datetime().map_or(0, |d| d.unix_timestamp()),
        };
        Some(found.into_iter().map(read).collect())
    }
}

pub use platform::*;
