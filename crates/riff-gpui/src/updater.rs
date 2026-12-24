use crate::{net, ui};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{App, AppContext, Context, Entity, Global};
use minisign_verify::{PublicKey, Signature};
use riff_core::logger;
use riff_core::net::Request;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/arzenoxw8/riff-rust-port/releases";
const KEY: &str = "RWTTmbGKmvZ6KrEp8TxJiJFmEnAl4X4rr+GK3CSyTjIj1xb3w6igRIhS";
const LARGEST: usize = 400 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    url: String,
    signature: String,
}

#[derive(Clone, PartialEq)]
pub enum State {
    Idle,
    Checking,
    Latest,
    Found,
    Loading(u64),
    Ready,
    Installing,
    Installed,
    Failed(String),
}

pub struct Updater {
    pub state: State,
    pub release: Option<Release>,
    package: Option<Arc<Vec<u8>>>,
}

struct Shared(Entity<Updater>);

impl Global for Shared {}

pub fn updater(cx: &App) -> Entity<Updater> {
    cx.global::<Shared>().0.clone()
}

pub fn start(cx: &mut App) {
    let this = cx.new(|_| Updater { state: State::Idle, release: None, package: None });
    cx.set_global(Shared(this.clone()));
    if cfg!(debug_assertions) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(12)).await;
        this.update(cx, |u, cx| u.check(true, cx));
    })
    .detach();
}

fn parts(version: &str) -> Vec<u64> {
    version.trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
}

fn newer(candidate: &str, current: &str) -> bool {
    parts(candidate) > parts(current)
}

fn read(reply: &Value) -> Option<Release> {
    let target = if cfg!(phone) { "android-aarch64" } else if cfg!(windows) { "windows-x86_64" } else { "linux-x86_64" };
    let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(String::from);
    let package = &reply["platforms"][target];
    let url = text(&package["url"]).filter(|u| u.starts_with(RELEASES))?;
    Some(Release { version: text(&reply["version"])?, notes: text(&reply["notes"]).unwrap_or_default(), url, signature: text(&package["signature"])? })
}

fn verify(package: &[u8], signature: &str, version: &str) -> Result<(), String> {
    let bad = |_| "The update's signature could not be read".to_string();
    let text = STANDARD.decode(signature).map_err(|e| bad(e.to_string()))?;
    let signature = Signature::decode(&String::from_utf8_lossy(&text)).map_err(|e| bad(e.to_string()))?;
    let key = PublicKey::from_base64(KEY).map_err(|e| bad(e.to_string()))?;
    key.verify(package, &signature, true).map_err(|_| "The update was not signed by arZenox, so it was refused")?;
    let signed = signature.trusted_comment().split('\t').find_map(|p| p.trim().strip_prefix("version:"));
    if signed == Some(version) { Ok(()) } else { Err("The update's signature belongs to another version".into()) }
}

async fn latest() -> Result<Release, String> {
    let reply = Request::get(format!("{RELEASES}/latest/download/latest.json")).timeout(15_000).send().await?;
    if !reply.ok() {
        return Err(format!("The update server answered {}", reply.status()));
    }
    read(&reply.json().await?).ok_or_else(|| "There is no update package for this system".into())
}

async fn fetch(release: Release, percent: Arc<AtomicU64>) -> Result<Vec<u8>, String> {
    let mut reply = Request::get(&release.url).timeout(900_000).send().await?;
    if !reply.ok() {
        return Err(format!("The update server answered {}", reply.status()));
    }
    let total = reply.content_length().unwrap_or(0);
    let mut package = Vec::new();
    while let Some(chunk) = reply.chunk().await? {
        package.extend_from_slice(&chunk);
        if package.len() > LARGEST {
            return Err("The update is larger than expected".into());
        }
        if let Some(done) = (package.len() as u64 * 100).checked_div(total) {
            percent.store(done.min(100), Ordering::Relaxed);
        }
    }
    verify(&package, &release.signature, &release.version)?;
    Ok(package)
}

#[cfg(target_os = "linux")]
fn install(package: &[u8]) -> Result<(), String> {
    let dir = tempfile::Builder::new().prefix("riff-update").tempdir().map_err(|e| e.to_string())?;
    let file = dir.path().join("riff.deb");
    std::fs::write(&file, package).map_err(|e| e.to_string())?;
    let run = std::process::Command::new("pkexec").args(["/usr/bin/apt-get", "install", "-y"]).arg(&file).output();
    let done = run.map_err(|e| format!("pkexec: {e}"))?;
    match done.status.code() {
        Some(0) => Ok(()),
        Some(126 | 127) => Err("Update cancelled".into()),
        _ => Err(format!("The package could not be installed: {}", String::from_utf8_lossy(&done.stderr).trim())),
    }
}

#[cfg(not(target_os = "linux"))]
fn install(package: &[u8]) -> Result<(), String> {
    let dir = tempfile::Builder::new().prefix("riff-update").tempdir().map_err(|e| e.to_string())?.keep();
    let file = dir.join("riff-setup.exe");
    std::fs::write(&file, package).map_err(|e| e.to_string())?;
    std::process::Command::new(file).args(["/P", "/R"]).spawn().map(|_| ()).map_err(|e| e.to_string())
}

pub fn can_install() -> bool {
    if cfg!(phone) {
        return false;
    }
    !cfg!(target_os = "linux") || ["/usr/bin/pkexec", "/usr/bin/apt-get"].iter().all(|tool| std::path::Path::new(tool).exists())
}

impl Updater {
    fn set(&mut self, state: State, cx: &mut Context<Self>) {
        if let State::Failed(problem) = &state {
            logger::log("warn", &format!("Update: {problem}"));
        }
        self.state = state;
        cx.notify();
    }

    pub fn check(&mut self, quiet: bool, cx: &mut Context<Self>) {
        if matches!(self.state, State::Checking | State::Loading(_) | State::Ready | State::Installing | State::Installed) {
            return;
        }
        self.set(State::Checking, cx);
        cx.spawn(async move |this, cx| {
            let reply = net::run(latest()).await.unwrap_or_else(|| Err("The check was interrupted".into()));
            let _ = this.update(cx, |this, cx| match reply {
                Ok(release) if newer(&release.version, VERSION) => {
                    if quiet {
                        ui::toast(format!("Riff {} is available. Open Settings, then About, to update.", release.version), cx);
                    }
                    this.release = Some(release);
                    this.set(State::Found, cx);
                }
                Ok(_) => this.set(State::Latest, cx),
                Err(problem) => this.set(if quiet { State::Idle } else { State::Failed(problem) }, cx),
            });
        })
        .detach();
    }

    pub fn download(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.release.clone() else { return };
        if matches!(self.state, State::Loading(_)) {
            return;
        }
        self.set(State::Loading(0), cx);
        let percent = Arc::new(AtomicU64::new(0));
        let seen = percent.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let going = this.update(cx, |this, cx| {
                    let going = matches!(this.state, State::Loading(_));
                    if going {
                        this.set(State::Loading(seen.load(Ordering::Relaxed)), cx);
                    }
                    going
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let package = net::run(fetch(release, percent)).await.unwrap_or_else(|| Err("The download was interrupted".into()));
            let _ = this.update(cx, |this, cx| match package {
                Ok(package) => {
                    this.package = Some(Arc::new(package));
                    this.set(State::Ready, cx);
                }
                Err(problem) => this.set(State::Failed(problem), cx),
            });
        })
        .detach();
    }

    pub fn install(&mut self, cx: &mut Context<Self>) {
        let Some(package) = self.package.clone() else { return };
        self.set(State::Installing, cx);
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { install(&package) }).await;
            let _ = this.update(cx, |this, cx| match done {
                Ok(()) => {
                    this.package = None;
                    this.set(State::Installed, cx);
                }
                Err(problem) => {
                    ui::toast(problem, cx);
                    this.set(State::Ready, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SIGNATURE: &str = "untrusted comment: signature from tauri secret key\nRUTTmbGKmvZ6KlO3lWkTiL9obcY3CJdlngkdpUzRFxgADHRmL86Q9cNp8hRwTHNaCHhj6vh4rGjAbjG4RL9PprxFrSRgfP3ZKAY=\ntrusted comment: timestamp:1798034258\tfile:riff-player_0.9.1_amd64.deb\tversion:0.9.1\nb5Oc7W08IdMrhmXos2cy3TvVY9NmXIFZwuRyRwU+TQeHeBwkmkiJ9hQIS1f5ctfnlmDI+BIz3o+L0LA8CYRQBA==\n";

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.1") && newer("1.0.0", "0.9.9") && newer("v0.9.2", "0.9.1"));
        assert!(!newer("0.9.1", "0.9.1") && !newer("0.9.0", "0.9.1") && !newer("junk", "0.9.1"));
    }

    #[test]
    fn a_changed_package_is_refused() {
        let signature = STANDARD.encode(SIGNATURE);
        assert!(verify(b"not the package", &signature, "0.9.1").unwrap_err().contains("refused"));
        assert!(verify(b"x", "junk", "0.9.1").is_err());
    }

    #[test]
    fn the_published_package_passes_when_present() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../dist/riff-player_0.9.1_amd64.deb");
        let Ok(package) = std::fs::read(file) else { return };
        let signature = STANDARD.encode(SIGNATURE);
        assert_eq!(verify(&package, &signature, "0.9.1"), Ok(()));
        assert!(verify(&package, &signature, "0.9.2").unwrap_err().contains("another version"));
    }

    #[test]
    fn only_packages_from_the_release_page_are_used() {
        let reply = |url: &str| json!({ "version": "1.0.0", "platforms": { "linux-x86_64": { "url": url, "signature": "s" }, "windows-x86_64": { "url": url, "signature": "s" } } });
        assert!(read(&reply("https://github.com/arzenoxw8/riff-rust-port/releases/download/v1/a.deb")).is_some());
        assert!(read(&reply("https://example.com/a.deb")).is_none());
    }
}
