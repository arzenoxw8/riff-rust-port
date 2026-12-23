use super::cookies;
use crate::js;
use crate::jre;
use crate::paths::{clear_binary_cache, home, resolve_binary, DATA_DIR};
use crate::process::command;
use crate::{logger, net};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::Semaphore;

pub const MISSING: &str =
    "yt-dlp not found. Put yt-dlp and ffmpeg into the bin folder next to the app, or add them to PATH.";
pub const PLAYER_CLIENTS: [&str; 5] = ["visionos", "tv_embedded", "default", "android_vr", "android"];
pub const RETRY_CLIENTS: [&str; 2] = ["visionos,tv_embedded", "default,android"];
const PROXY_VARS: [&str; 6] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"];

pub static BACKGROUND: Semaphore = Semaphore::const_new(1);

pub fn extractor_args() -> String {
    format!("youtube:player_client={}", PLAYER_CLIENTS.join(","))
}

pub struct CookieJar(Option<PathBuf>);

impl Drop for CookieJar {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn borrow_cookies(args: &mut Vec<String>) -> CookieJar {
    if !cookies::has_login() || args.iter().any(|a| a == "--cookies") {
        return CookieJar(None);
    }
    let name = format!(".yt-cookies-{}-{}-{}.tmp", std::process::id(), js::now_ms(), js::random_base36(6));
    let jar = DATA_DIR.join(name);
    let copied = fs::copy(&*cookies::YT_COOKIES, &jar).is_ok();
    let path = if copied { jar.clone() } else { cookies::YT_COOKIES.clone() };
    args.splice(0..0, ["--cookies".to_string(), path.to_string_lossy().into_owned()]);
    CookieJar(copied.then_some(jar))
}

fn search_path() -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = env::var_os("PATH").map(|p| env::split_paths(&p).collect()).unwrap_or_default();
    let home = home();
    for extra in [
        PathBuf::from("/usr/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".local/bin"),
        home.join(".deno/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ] {
        if !dirs.contains(&extra) {
            dirs.push(extra);
        }
    }
    env::join_paths(dirs).unwrap_or_default()
}

pub fn base_command(args: &[String]) -> Result<Command, String> {
    let bin = resolve_binary("yt-dlp").ok_or(MISSING)?;
    let mut cmd = command(bin);
    cmd.env("PATH", search_path());
    if !args.iter().any(|a| a == "--ffmpeg-location") {
        if let Some(dir) = resolve_binary("ffmpeg").as_deref().and_then(std::path::Path::parent) {
            cmd.arg("--ffmpeg-location").arg(dir);
        }
    }
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Ok(cmd)
}

pub struct Prepared {
    pub command: Command,
    pub jar: CookieJar,
}

pub fn prepare(args: &[String], use_cookies: bool) -> Result<Prepared, String> {
    let mut list = args.to_vec();
    let jar = if use_cookies { borrow_cookies(&mut list) } else { CookieJar(None) };
    for flag in ["--geo-bypass", "--force-ipv4"] {
        if !list.iter().any(|a| a == flag) {
            list.insert(0, flag.into());
        }
    }
    let has_proxy = list.iter().any(|a| a == "--proxy" || a.starts_with("--proxy="));
    let proxy = net::active_proxy();
    if !has_proxy && !proxy.is_empty() {
        list.splice(0..0, ["--proxy".to_string(), proxy.clone()]);
    }
    let mut command = base_command(&list)?;
    if !has_proxy && proxy.is_empty() {
        for var in PROXY_VARS {
            command.env_remove(var);
        }
    }
    Ok(Prepared { command, jar })
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub no_cookies: bool,
    pub quiet: bool,
}

pub async fn run(args: &[String], timeout_ms: u64, opts: Options) -> Result<String, String> {
    let label = args.iter().take(3).cloned().collect::<Vec<_>>().join(" ");
    let mut attempt = 0;
    let (mut child, _jar) = loop {
        let mut prepared = prepare(args, !opts.no_cookies)?;
        match prepared.command.spawn() {
            Ok(child) => break (child, prepared.jar),
            Err(e) => {
                logger::log("error", &format!("yt-dlp spawn error: {label} - {e}"));
                if e.kind() != std::io::ErrorKind::NotFound || attempt > 0 {
                    return Err(e.to_string());
                }
                attempt += 1;
                clear_binary_cache();
            }
        }
    };
    let work = collect(&mut child);
    let (code, stdout, stderr) = if timeout_ms > 0 {
        match tokio::time::timeout(Duration::from_millis(timeout_ms), work).await {
            Ok(done) => done?,
            Err(_) => {
                let _ = child.start_kill();
                return Err(format!("yt-dlp timed out after {timeout_ms}ms"));
            }
        }
    } else {
        work.await?
    };
    if code == Some(0) {
        return Ok(stdout);
    }
    let code = code.map_or("null".into(), |c| c.to_string());
    if !opts.quiet {
        let snippet = if stderr.is_empty() { format!("code {code}") } else { js::slice(&stderr, 0, 300) };
        let expected = stderr.is_empty()
            || jre!(r"not available|unavailable|private video|timed out", "i").test(&snippet);
        logger::log(if expected { "warn" } else { "error" }, &format!("yt-dlp failed: {label} - {snippet}"));
    }
    Err(if stderr.is_empty() { format!("yt-dlp exited with code {code}") } else { stderr })
}

pub async fn collect(child: &mut Child) -> Result<(Option<i32>, String, String), String> {
    let mut out = child.stdout.take().ok_or("missing stdout")?;
    let mut err = child.stderr.take().ok_or("missing stderr")?;
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let (x, y) = tokio::join!(out.read_to_end(&mut a), err.read_to_end(&mut b));
    x.and(y).map_err(|e| e.to_string())?;
    let status = child.wait().await.map_err(|e| e.to_string())?;
    Ok((status.code(), String::from_utf8_lossy(&a).into_owned(), String::from_utf8_lossy(&b).into_owned()))
}

pub fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

pub fn schedule_update(delay: Duration) {
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let stamp = DATA_DIR.join(".ytdlp-auto-update-stamp");
        let last = fs::read_to_string(&stamp).map_or(0.0, |t| js::to_number(&t));
        if js::now_ms() as f64 - last < 12.0 * 3_600_000.0 {
            return;
        }
        let Some(bin) = resolve_binary("yt-dlp") else { return };
        let _ = fs::write(&stamp, js::now_ms().to_string());
        let _ = crate::process::run(bin, ["-U"], Duration::from_secs(60)).await;
        clear_binary_cache();
    });
}
