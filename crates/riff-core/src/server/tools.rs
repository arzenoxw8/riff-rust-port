use crate::cache::lock;
use crate::jre;
use crate::js;
use crate::net::Request;
use crate::paths::{clear_binary_cache, resolve_binary, BIN_DIR, IS_WIN};
use crate::{logger, process};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::task::AbortHandle;

#[derive(Default)]
struct State {
    status: &'static str,
    tool: &'static str,
    percent: u32,
    bytes: [(u64, u64); 2],
    error: String,
    ffmpeg_error: String,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State { status: "idle", ..State::default() }));
static JOB: Mutex<Option<AbortHandle>> = Mutex::new(None);
static SIMULATE: LazyLock<AtomicBool> =
    LazyLock::new(|| AtomicBool::new(std::env::var("RIFF_SIMULATE_MISSING_TOOLS").is_ok_and(|v| v == "1")));

fn simulating() -> bool {
    SIMULATE.load(Ordering::Relaxed)
}

pub fn set_simulate_missing(enabled: bool) {
    SIMULATE.store(enabled, Ordering::Relaxed);
}

fn yt_dlp_asset() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "aarch64") => "yt-dlp_arm64.exe",
        ("windows", "x86") => "yt-dlp_x86.exe",
        ("windows", _) => "yt-dlp.exe",
        ("macos", _) => "yt-dlp_macos",
        (_, "aarch64") => "yt-dlp_linux_aarch64",
        _ => "yt-dlp_linux",
    }
}

fn ffmpeg_asset() -> Option<String> {
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "64" };
    match std::env::consts::OS {
        "windows" => Some(format!("ffmpeg-master-latest-win{arch}-gpl.zip")),
        "linux" => Some(format!("ffmpeg-master-latest-linux{arch}-gpl.tar.xz")),
        _ => None,
    }
}

pub fn expected_hash(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let line = js::trim(line);
        let caps = jre!(r"^([a-f0-9]{64})\s+\*?(?:\.\/)?(.+)$", "i").captures(line)?;
        (js::trim(caps.str(2)) == file).then(|| caps.str(1).to_lowercase())
    })
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = if self.0.is_dir() { fs::remove_dir_all(&self.0) } else { fs::remove_file(&self.0) };
    }
}

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Riff/43.1";

fn progress(slot: usize, done: u64, total: Option<u64>) {
    let mut state = lock(&STATE);
    state.bytes[slot].0 = done;
    if let Some(total) = total {
        state.bytes[slot].1 = total;
    }
    let (done, total) = state.bytes.iter().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    state.percent = if total > 0 { (done * 100 / total).min(99) as u32 } else { 0 };
}

async fn fetch(url: &str, dest: &Path, slot: usize) -> Result<String, String> {
    let request = Request::get(url).ua(UA).send();
    let mut res = tokio::time::timeout(Duration::from_secs(25), request).await.map_err(|_| "Request timeout")??;
    if !res.ok() {
        return Err(format!("HTTP {} for {url}", res.status()));
    }
    progress(slot, 0, res.content_length());
    let io = |e: std::io::Error| e.to_string();
    let mut file = tokio::fs::File::create(dest).await.map_err(io)?;
    let mut hash = Sha256::new();
    let mut done = 0;
    loop {
        let next = tokio::time::timeout(Duration::from_secs(60), res.chunk()).await.map_err(|_| "Connection aborted")?;
        let Some(chunk) = next? else { break };
        hash.update(&chunk);
        file.write_all(&chunk).await.map_err(io)?;
        done += chunk.len() as u64;
        progress(slot, done, None);
    }
    file.flush().await.map_err(io)?;
    Ok(super::store::hex(&hash.finalize()))
}

async fn verified(base: &str, sums: &str, asset: &str, dest: &Path, slot: usize, name: &str) -> Result<(), String> {
    let list = Request::get(format!("{base}/{sums}")).ua(UA).timeout(25_000).send().await?;
    if !list.ok() {
        return Err(format!("HTTP {} for {base}/{sums}", list.status()));
    }
    let want =
        expected_hash(&list.text().await?, asset).ok_or_else(|| format!("No checksum published for {asset}"))?;
    if fetch(&format!("{base}/{asset}"), dest, slot).await? != want {
        return Err(format!("{name} checksum mismatch"));
    }
    Ok(())
}

fn make_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn place(from: &Path, to: &Path) -> Result<(), String> {
    make_executable(from)?;
    if fs::rename(from, to).is_err() {
        let staged = to.with_extension("new");
        fs::copy(from, &staged).map_err(|e| e.to_string())?;
        fs::rename(&staged, to).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn binary(name: &str) -> PathBuf {
    BIN_DIR.join(if IS_WIN { format!("{name}.exe") } else { name.to_string() })
}

async fn install_yt_dlp(dry: bool) -> Result<(), String> {
    let asset = yt_dlp_asset();
    let temp = if dry {
        Scratch(std::env::temp_dir().join(format!("riff-sim-{}-{asset}", js::now_ms())))
    } else {
        Scratch(BIN_DIR.join(format!("{asset}.download")))
    };
    let base = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
    verified(base, "SHA2-256SUMS", asset, &temp.0, 0, "yt-dlp").await?;
    if dry { Ok(()) } else { place(&temp.0, &binary("yt-dlp")) }
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find_map(|p| {
        if p.is_dir() {
            find_file(&p, name)
        } else {
            p.file_name().is_some_and(|n| n == name).then_some(p)
        }
    })
}

async fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let done = process::run(program, args, Duration::from_secs(180)).await?;
    if done.ok() {
        return Ok(());
    }
    let error = js::trim(&done.stderr).to_string();
    Err(if error.is_empty() { format!("{program} exited with {:?}", done.code) } else { error })
}

async fn install_ffmpeg_mac(dry: bool) -> Result<(), String> {
    let mut failures = Vec::new();
    for name in ["ffmpeg", "ffprobe"] {
        let archive = Scratch(std::env::temp_dir().join(format!("riff-{}-{name}-macos.zip", js::now_ms())));
        let result = async {
            fetch(&format!("https://evermeet.cx/ffmpeg/getrelease/{name}/zip"), &archive.0, 1).await?;
            if dry {
                return Ok(());
            }
            let dest = binary(name);
            run("/usr/bin/unzip", &["-o", &archive.0.to_string_lossy(), "-d", &BIN_DIR.to_string_lossy()]).await?;
            make_executable(&dest)?;
            run(&dest.to_string_lossy(), &["-version"]).await
        };
        if let Err(e) = result.await {
            failures.push(format!("{name}: {e}"));
        }
    }
    if failures.is_empty() {
        return Ok(());
    }
    Err(format!("Could not install ffmpeg ({}). Install it with: brew install ffmpeg", failures.join("; ")))
}

async fn install_ffmpeg(dry: bool) -> Result<(), String> {
    let Some(asset) = ffmpeg_asset() else { return install_ffmpeg_mac(dry).await };
    let stamp = js::now_ms();
    let archive = Scratch(std::env::temp_dir().join(format!("riff-{stamp}-{asset}")));
    let base = "https://github.com/yt-dlp/FFmpeg-Builds/releases/latest/download";
    verified(base, "checksums.sha256", &asset, &archive.0, 1, "ffmpeg").await?;
    if dry {
        return Ok(());
    }
    let work = Scratch(std::env::temp_dir().join(format!("riff-ffmpeg-{stamp}")));
    fs::create_dir(&work.0).map_err(|e| e.to_string())?;
    let (from, to) = (archive.0.to_string_lossy(), work.0.to_string_lossy());
    let system_tar = r"C:\Windows\System32\tar.exe";
    let tar = if !IS_WIN {
        "tar"
    } else if Path::new(system_tar).exists() {
        system_tar
    } else {
        "tar.exe"
    };
    run(tar, &["-xf", &from, "-C", &to]).await?;
    for name in ["ffmpeg", "ffprobe"] {
        let dest = binary(name);
        let file = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let found = find_file(&work.0, &file).ok_or_else(|| format!("{file} not found inside the archive"))?;
        place(&found, &dest)?;
    }
    Ok(())
}

async fn install(
    name: &str,
    winget: &str,
    work: impl std::future::Future<Output = Result<(), String>>,
) -> Result<(), String> {
    let mut result = work.await;
    if result.is_err() && IS_WIN && !simulating() {
        let args = [
            "install", "--id", winget, "-e", "--accept-source-agreements", "--accept-package-agreements", "--silent",
            "--disable-interactivity",
        ];
        if let Err(e) = run("winget", &args).await {
            logger::log("error", &format!("WinGet install failed for {winget} {e}"));
        }
        clear_binary_cache();
        if resolve_binary(name).is_some() {
            result = Ok(());
        }
    }
    clear_binary_cache();
    result
}

pub fn status() -> Value {
    let found = |name: &str| !simulating() && resolve_binary(name).is_some();
    let (yt_dlp, ffmpeg) = (found("yt-dlp"), found("ffmpeg"));
    let s = lock(&STATE);
    let (done, total) = s.bytes.iter().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    json!({
        "ytDlp": yt_dlp,
        "ytdlp": yt_dlp,
        "ffmpeg": ffmpeg,
        "percent": s.percent,
        "downloadedBytes": done,
        "totalBytes": total,
        "step": if s.tool.is_empty() { String::new() } else { format!("downloading {}", s.tool) },
        "error": s.error,
        "progress": {
            "status": s.status,
            "tool": s.tool,
            "percent": s.percent,
            "downloadedBytes": done,
            "totalBytes": total,
            "error": s.error,
            "ffmpegError": s.ffmpeg_error
        },
        "ffmpegOptional": !simulating() && cfg!(target_os = "macos"),
        "ffmpegError": s.ffmpeg_error
    })
}

pub fn cancel() -> Value {
    if let Some(job) = lock(&JOB).take() {
        job.abort();
    }
    *lock(&STATE) = State { status: "cancelled", ..State::default() };
    status()
}

pub fn ensure() {
    let has = |name: &str| resolve_binary(name).is_some();
    let (has_dlp, has_ffmpeg) = (has("yt-dlp"), has("ffmpeg"));
    let dry = simulating();
    let (need_dlp, need_ffmpeg) = (dry || !has_dlp, dry || !has_ffmpeg);
    {
        let mut state = lock(&STATE);
        if state.status == "downloading" {
            return;
        }
        let tool = match (need_dlp, need_ffmpeg) {
            (true, true) => "yt-dlp & ffmpeg",
            (true, false) => "yt-dlp",
            (false, true) => "ffmpeg",
            _ => "",
        };
        *state = State { status: "downloading", tool, ..State::default() };
    }
    let _ = fs::create_dir_all(&*BIN_DIR);
    let task = tokio::spawn(async move {
        let dlp = async {
            if need_dlp { install("yt-dlp", "yt-dlp.yt-dlp", install_yt_dlp(dry && has_dlp)).await } else { Ok(()) }
        };
        let ffmpeg = async {
            if !need_ffmpeg {
                return Ok(());
            }
            let result = install("ffmpeg", "Gyan.FFmpeg", install_ffmpeg(dry && has_ffmpeg)).await;
            match result {
                Err(e) if cfg!(target_os = "macos") && !dry => {
                    logger::log("error", &format!("ffmpeg install failed {e}"));
                    lock(&STATE).ffmpeg_error = e;
                    Ok(())
                }
                other => other,
            }
        };
        let result = tokio::try_join!(dlp, ffmpeg);
        clear_binary_cache();
        let mut state = lock(&STATE);
        state.tool = "";
        match result {
            Ok(_) => {
                set_simulate_missing(false);
                state.status = "done";
                state.percent = 100;
            }
            Err(e) => {
                logger::log("error", &format!("Tool download failed: {e}"));
                state.status = "error";
                state.error = e;
            }
        }
    });
    *lock(&JOB) = Some(task.abort_handle());
}

pub async fn update_managed_yt_dlp() -> bool {
    let Some(bin) = resolve_binary("yt-dlp").filter(|b| b.parent() == Some(&*BIN_DIR)) else { return false };
    let stamp = BIN_DIR.join(".ytdlp-update-stamp");
    let last = fs::read_to_string(&stamp).map_or(0.0, |t| js::to_number(&t));
    if js::now_ms() as f64 - last < 86_400_000.0 {
        return false;
    }
    let updated = process::run(&bin, ["-U"], Duration::from_secs(120)).await;
    clear_binary_cache();
    if !updated.as_ref().is_ok_and(process::Output::ok) {
        logger::log("error", "yt-dlp update failed");
        return false;
    }
    if !bin.exists() && install_yt_dlp(false).await.is_err() {
        return false;
    }
    let _ = fs::write(stamp, js::now_ms().to_string());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_checksums() {
        let hash = "A".repeat(64);
        let sums = format!("{}  other\n{hash} *./yt-dlp_linux\n", "b".repeat(64));
        assert_eq!(expected_hash(&sums, "yt-dlp_linux"), Some(hash.to_lowercase()));
        assert_eq!(expected_hash(&sums, "yt-dlp"), None);
    }
}
