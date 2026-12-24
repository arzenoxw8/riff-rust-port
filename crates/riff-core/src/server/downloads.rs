use futures_util::future::BoxFuture;
use super::covers::upgrade_artwork;
use super::reply::Reply;
use super::request::{Query, Req};
use super::streams::is_http;
use super::text::{clean_id, soundcloud_url};
use super::{media, store, ytdlp};
use crate::cache::{lock, Memo};
use crate::js;
use crate::net::Request;
use crate::paths::{self, resolve_binary};
use crate::{jre, logger, process};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

const AUDIO: [&str; 10] = ["mp3", "m4a", "flac", "opus", "wav", "ogg", "oga", "aac", "webm", "weba"];
const FORMATS: [&str; 6] = ["mp3", "m4a", "flac", "opus", "wav", "ogg"];
const LEFTOVERS: [&str; 13] =
    ["webp", "webm", "part", "ytdl", "temp", "jpg", "jpeg", "png", "json", "vtt", "m4a", "opus", "mp4"];
const MAX_WAV: usize = 500 * 1024 * 1024;

type Index = Option<(Instant, HashMap<String, String>)>;

static INDEX: Mutex<Index> = Mutex::new(None);
static ACTIVE: LazyLock<Memo<(u16, Value)>> = LazyLock::new(|| Memo::new(1));

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn is_audio(path: &Path) -> bool {
    AUDIO.contains(&extension(path).as_str())
}

pub fn dir() -> PathBuf {
    let dir = paths::resolve_download_dir().unwrap_or_else(paths::default_download_dir);
    let _ = fs::create_dir_all(&dir);
    dir
}

fn sanitize(name: &str) -> String {
    let name = if name.is_empty() { "track" } else { name };
    let name = jre!(r#"[<>:"/\\|?*]"#).replace_all(name, "");
    js::trim(&jre!(r"\s+").replace_all(&name, " ")).to_string()
}

fn base_name(title: &str, artist: &str) -> String {
    let artist = if artist.is_empty() { "unknown artist" } else { artist };
    let title = if title.is_empty() { "untitled" } else { title };
    format!("{} - {}", sanitize(artist), sanitize(title))
}

fn forget_index() {
    *lock(&INDEX) = None;
}

pub fn join_segments(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(parts.iter().map(Vec::len).sum());
    for part in parts {
        if !matches!(part.get(4..8), Some(b"ftyp" | b"styp" | b"sidx" | b"moof")) {
            out.extend_from_slice(part);
            continue;
        }
        let mut rest = part.as_slice();
        while let (Some(size), Some(kind)) = (rest.first_chunk::<4>(), rest.get(4..8)) {
            let size = match u32::from_be_bytes(*size) as usize {
                1 => rest.get(8..16).and_then(|n| n.try_into().ok()).map_or(rest.len(), |n| u64::from_be_bytes(n) as usize),
                n => n,
            };
            let size = if size < 8 { rest.len() } else { size.min(rest.len()) };
            if kind != b"styp" && kind != b"sidx" {
                out.extend_from_slice(&rest[..size]);
            }
            rest = &rest[size..];
        }
        out.extend_from_slice(rest);
    }
    out
}

pub fn keep(title: &str, artist: &str, ext: &str, bytes: &[u8]) -> std::io::Result<()> {
    let target = dir().join(format!("{}.{ext}", base_name(title, artist)));
    let part = target.with_extension("part");
    fs::write(&part, bytes)?;
    fs::rename(part, target)?;
    forget_index();
    Ok(())
}

pub fn discard(title: &str, artist: &str) -> std::io::Result<()> {
    forget_index();
    let result = find(title, artist).map_or(Ok(()), |name| fs::remove_file(dir().join(name)));
    forget_index();
    result
}

pub fn find(title: &str, artist: &str) -> Option<String> {
    if title.is_empty() && artist.is_empty() {
        return None;
    }
    let mut index = lock(&INDEX);
    if index.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(15)) {
        let files = fs::read_dir(dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && is_audio(&e.path()))
            .filter_map(|e| {
                let stem = e.path().file_stem()?.to_string_lossy().to_lowercase();
                Some((stem, e.file_name().to_string_lossy().into_owned()))
            })
            .collect();
        *index = Some((Instant::now(), files));
    }
    index.as_ref()?.1.get(&base_name(title, artist).to_lowercase()).cloned()
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn stamp(prefix: &str, ext: &str) -> String {
    format!("{prefix}_{}_{}.{ext}", js::now_ms(), js::random_base36(6))
}

async fn fetch_cover(url: &str, tmp: &Path) -> Option<Temp> {
    if url.is_empty() {
        return None;
    }
    let url = upgrade_artwork(url);
    let cover = Temp(tmp.join(stamp("cover", "jpg")));
    if is_http(&url) {
        let res = Request::get(&url).timeout(10_000).send().await.ok().filter(|r| r.ok())?;
        let bytes = res.bytes().await.ok().filter(|b| b.len() >= 32)?;
        tokio::fs::write(&cover.0, bytes).await.ok()?;
    } else {
        fs::copy(&url, &cover.0).ok()?;
    }
    Some(cover)
}

struct Folders {
    target: PathBuf,
    tmp: PathBuf,
}

fn folders(q: &Query, allow_sub: bool) -> Folders {
    let custom = q.get("customDir");
    let mut base = dir();
    if !custom.is_empty() && fs::create_dir_all(custom).is_ok() {
        base = PathBuf::from(custom);
    }
    let mut target = base.clone();
    let sub = q.get("subfolder");
    if allow_sub && !sub.is_empty() {
        let name = jre!(r#"[<>:"/\\|?*\x00-\x1f]"#).replace_all(sub, " ");
        let name = jre!(r"\s+").replace_all(&name, " ");
        let mut name = js::trim(&jre!(r"[. ]+$").replace_all(&name, "")).to_string();
        if jre!(r"^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])$", "i").test(&name) {
            name.push('_');
        }
        if name.is_empty() {
            name = "Playlist".into();
        }
        let candidate = base.join(name);
        if fs::create_dir_all(&candidate).is_ok() {
            target = candidate;
        }
    }
    let tmp = base.join(".tmp");
    let _ = fs::create_dir_all(&tmp);
    Folders { target, tmp }
}

fn bitrate(quality: &str) -> &'static str {
    match quality {
        "2" => "256k",
        "4" => "192k",
        "5" => "128k",
        _ => "320k",
    }
}

struct Encode<'a> {
    input: &'a Path,
    cover: Option<&'a Path>,
    output: &'a Path,
    ext: &'a str,
    bitrate: &'a str,
    title: &'a str,
    artist: &'a str,
    start: Option<f64>,
    end: Option<f64>,
}

async fn encode(job: Encode<'_>) -> Result<(), String> {
    let bin = resolve_binary("ffmpeg").ok_or("ffmpeg not found")?;
    let mut args: Vec<String> = vec!["-y".into()];
    let mut push = |list: &[&str]| args.extend(list.iter().map(|s| s.to_string()));
    if let Some(start) = job.start {
        push(&["-ss", &js::number_to_string(start)]);
    }
    if let Some(end) = job.end {
        push(&["-to", &js::number_to_string(end)]);
    }
    push(&["-i", &job.input.to_string_lossy()]);
    if let Some(cover) = job.cover.filter(|_| matches!(job.ext, "mp3" | "m4a" | "flac")) {
        push(&["-i", &cover.to_string_lossy(), "-map", "0:a:0", "-map", "1:v:0", "-c:v", "mjpeg"]);
        if job.ext == "mp3" {
            push(&["-id3v2_version", "3", "-metadata:s:v", "title=Album cover", "-metadata:s:v", "comment=Cover (front)"]);
        } else {
            push(&["-disposition:v:0", "attached_pic"]);
        }
    }
    if matches!(job.ext, "mp3" | "m4a" | "opus" | "ogg") {
        push(&["-b:a", job.bitrate]);
    }
    push(&["-metadata", &format!("title={}", job.title), "-metadata", &format!("artist={}", job.artist)]);
    push(&[&job.output.to_string_lossy()]);
    let done = process::run(bin, &args, Duration::from_secs(1800)).await?;
    if done.ok() {
        return Ok(());
    }
    Err(format!("ffmpeg exited with code {}", done.code.map_or("null".into(), |c| c.to_string())))
}

fn list(dir: &Path) -> HashSet<String> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

struct Partial {
    dir: PathBuf,
    before: HashSet<String>,
    base: String,
    video_id: String,
    ext: String,
    success: bool,
}

impl Drop for Partial {
    fn drop(&mut self) {
        let keep = format!("{}.{}", self.base, self.ext);
        for name in list(&self.dir) {
            let ours = name.starts_with(&self.base) || (!self.video_id.is_empty() && name.contains(&self.video_id));
            if self.before.contains(&name) || !ours || (self.success && name == keep) {
                continue;
            }
            let ext = extension(Path::new(&name));
            if !self.success || (LEFTOVERS.contains(&ext.as_str()) && ext != self.ext) {
                let _ = fs::remove_file(self.dir.join(name));
            }
        }
    }
}

struct Download {
    url: String,
    title: String,
    artist: String,
    ext: String,
    quality: String,
    start: Option<f64>,
    end: Option<f64>,
    raw: bool,
    id: String,
    folders: Folders,
    thumbnail: String,
}

impl Download {
    fn args(&self, template: &Path, target: &str) -> Vec<String> {
        let mut args = ytdlp::strings(&[
            "--no-playlist", "--no-check-certificates", "--no-warnings", "-x", "--audio-format", &self.ext,
            "--audio-quality", &self.quality, "--embed-metadata", "-o", &template.to_string_lossy(),
            "--extractor-args", &ytdlp::extractor_args(),
        ]);
        if !self.raw && self.ext != "wav" {
            args.extend(ytdlp::strings(&["--embed-thumbnail", "--convert-thumbnails", "jpg"]));
        }
        if self.start.is_some() || self.end.is_some() {
            let mut trim = format!("ffmpeg:-ss {}", js::number_to_string(self.start.unwrap_or(0.0)));
            if let Some(end) = self.end.filter(|e| *e != 0.0) {
                trim.push_str(&format!(" -to {}", js::number_to_string(end)));
            }
            args.extend(["--postprocessor-args".into(), trim]);
        }
        args.extend(["--".into(), target.into()]);
        args
    }

    async fn run(self) -> (u16, Value) {
        let temp_name = stamp("raw", "wav");
        let (folder, base) = if self.raw {
            (self.folders.tmp.clone(), temp_name.trim_end_matches(".wav").to_string())
        } else {
            (self.folders.target.clone(), base_name(&self.title, &self.artist))
        };
        let file_name = format!("{base}.{}", self.ext);
        let output = folder.join(&file_name);
        let ok = if self.raw {
            json!({ "success": true, "tempName": temp_name })
        } else {
            json!({ "success": true, "filename": file_name, "directory": folder.to_string_lossy() })
        };
        let cover = if self.raw { None } else { fetch_cover(&self.thumbnail, &self.folders.tmp).await };
        let named = |value: &str, fallback: &str| if value.is_empty() { fallback.to_string() } else { value.to_string() };
        let (title, artist) = (named(&self.title, "untitled"), named(&self.artist, "unknown artist"));
        let job = |input: &'_ Path, output: &'_ Path, trim: bool| {
            let (title, artist) = (title.clone(), artist.clone());
            let cover = cover.as_ref().map(|c| c.0.clone());
            let (input, output) = (input.to_path_buf(), output.to_path_buf());
            let (ext, bitrate) = (self.ext.clone(), bitrate(&self.quality));
            let (start, end) = if trim { (self.start, self.end) } else { (None, None) };
            async move {
                encode(Encode {
                    input: &input,
                    cover: cover.as_deref(),
                    output: &output,
                    ext: &ext,
                    bitrate,
                    title: &title,
                    artist: &artist,
                    start,
                    end,
                })
                .await
            }
        };
        let mut partial = Partial {
            before: list(&folder),
            dir: folder,
            base,
            video_id: self.id.clone(),
            ext: self.ext.clone(),
            success: false,
        };
        if let Some(cached) = store::find_cached(&self.id) {
            if job(&cached, &output, true).await.is_ok() {
                partial.success = true;
                forget_index();
                return (200, ok);
            }
            let _ = fs::remove_file(&output);
        }
        let query = base_name(&self.title, &self.artist).replacen(" - ", " ", 1);
        let target = if !is_http(&self.url) || self.url.contains("deezer.com") {
            format!("ytsearch1:{query} official audio")
        } else {
            self.url.clone()
        };
        let template = partial.dir.join(format!("{}.%(ext)s", partial.base));
        let label = if self.title.is_empty() { &self.url } else { &self.title };
        let options = ytdlp::Options::default();
        let mut result = ytdlp::run(&self.args(&template, &target), 60_000, options).await;
        if let Err(error) = result.clone() {
            logger::log("error", &format!("Download primary failed: {label} {error}"));
            let retry = jre!("403|not a bot|sign in to confirm|drm protected", "i").test(&error);
            if retry && !(self.title.is_empty() && self.artist.is_empty()) {
                let q = [&self.artist, &self.title].into_iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>();
                let q = q.join(" - ");
                let other = if jre!(r"soundcloud\.com|scsearch", "i").test(&target) {
                    format!("ytsearch1:{q} audio")
                } else {
                    format!("scsearch1:{q}")
                };
                result = ytdlp::run(&self.args(&template, &other), 60_000, options).await;
            }
            if result.is_err() && error != ytdlp::MISSING {
                result = ytdlp::run(&self.args(&template, &target), 60_000, options).await;
            }
        }
        if let Err(error) = result {
            logger::log("error", &format!("Download failure: {label} ({error})"));
            return (500, json!({ "success": false, "error": error }));
        }
        partial.success = true;
        drop(partial);
        forget_index();
        if cover.is_some() && matches!(self.ext.as_str(), "mp3" | "m4a" | "flac") && output.exists() {
            let embedded = Temp(PathBuf::from(format!("{}.cover.{}", output.display(), self.ext)));
            if job(&output, &embedded.0, false).await.is_ok() {
                let _ = fs::rename(&embedded.0, &output);
            }
        }
        (200, ok)
    }
}

pub async fn download(q: &Query) -> Reply {
    let url = soundcloud_url(q.get("url"));
    let (title, artist) = (q.get("title"), q.get("artist"));
    if url.is_empty() && (title.is_empty() || artist.is_empty()) {
        return Reply::fail(400, "missing track information");
    }
    let raw = q.flag("raw");
    let format = q.or("format", "mp3").to_lowercase();
    let quality = q.or("quality", "0");
    let seconds = |name: &str| js::parse_float(q.get(name)).map(|n| n.max(0.0));
    let mut id = clean_id(q.get("id"));
    if id.is_empty() {
        id = jre!(r"(?:v=|\/embed\/|\/watch\/|youtu\.be\/|\/v\/)([a-zA-Z0-9_-]{11})").group(&url, 1).unwrap_or_default();
    }
    let job = Download {
        title: title.into(),
        artist: artist.into(),
        ext: if raw {
            "wav".into()
        } else if FORMATS.contains(&format.as_str()) {
            format
        } else {
            "mp3".into()
        },
        quality: if quality.bytes().all(|b| b.is_ascii_digit()) { quality.into() } else { "0".into() },
        start: seconds("start"),
        end: seconds("end"),
        raw,
        id,
        folders: folders(q, !raw),
        thumbnail: q.get("thumbnail").into(),
        url,
    };
    if raw {
        let (status, body) = job.run().await;
        return Reply::json(status, &body);
    }
    let key = json!([
        if job.id.is_empty() { &job.url } else { &job.id },
        base_name(&job.title, &job.artist),
        job.ext,
        job.quality,
        job.start,
        job.end,
        job.folders.target.to_string_lossy()
    ])
    .to_string();
    let (status, body) = ACTIVE.get_or(&key, move || async move { (job.run().await, None) }).await;
    Reply::json(status, &body)
}

fn is_wav_name(name: &str) -> bool {
    jre!(r"^[\w .-]+\.wav$").test(name) && !name.contains("..")
}

pub async fn tmp_file(q: &Query) -> Reply {
    let name = q.get("name");
    if !is_wav_name(name) {
        return Reply::fail(400, "Invalid file name");
    }
    media::serve(&dir().join(".tmp").join(name), "audio/wav", "")
        .await
        .unwrap_or_else(|_| Reply::fail(404, "File not found"))
}

async fn receive(req: &mut Req, path: &Path) -> Result<(), Reply> {
    let broken = |e: String| Reply::fail(400, e);
    let mut file = tokio::fs::File::create(path).await.map_err(|e| broken(e.to_string()))?;
    let Some(mut body) = req.body.take() else { return Ok(()) };
    let mut size = 0;
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame.map_err(|e| broken(e.to_string()))?.into_data() else { continue };
        size += data.len();
        if size > MAX_WAV {
            return Err(Reply::fail(413, "WAV exceeds 300MB limit"));
        }
        file.write_all(&data).await.map_err(|e| broken(e.to_string()))?;
    }
    file.flush().await.map_err(|e| broken(e.to_string()))
}

pub fn encode_upload(req: &mut Req) -> BoxFuture<'_, Reply> {
    Box::pin(receive_and_encode(req))
}

async fn receive_and_encode(req: &mut Req) -> Reply {
    let q = req.query.clone();
    let (title, artist) = (q.or("title", "untitled"), q.or("artist", "unknown artist"));
    let format = q.or("format", "mp3").to_lowercase();
    let ext = if FORMATS.contains(&format.as_str()) { format.as_str() } else { "mp3" };
    let folders = folders(&q, true);
    let cover = fetch_cover(q.get("thumbnail"), &folders.tmp).await;
    let render = Temp(folders.tmp.join(stamp("render", "wav")));
    if let Err(reply) = receive(req, &render.0).await {
        return reply;
    }
    let name = format!("{}.{ext}", base_name(title, artist));
    let output = folders.target.join(&name);
    let result = encode(Encode {
        input: &render.0,
        cover: cover.as_ref().map(|c| c.0.as_path()),
        output: &output,
        ext,
        bitrate: bitrate(q.get("quality")),
        title,
        artist,
        start: None,
        end: None,
    })
    .await;
    let source = q.get("name");
    if is_wav_name(source) {
        let _ = fs::remove_file(folders.tmp.join(source));
    }
    match result {
        Ok(()) => {
            forget_index();
            Reply::ok(json!({ "success": true, "filename": name, "directory": folders.target.to_string_lossy() }))
        }
        Err(e) => {
            logger::log("error", &format!("Encode failure: {title} ({e})"));
            let _ = fs::remove_file(&output);
            Reply::fail(500, e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_segments_lose_their_own_lengths() {
        let atom = |kind: &[u8; 4], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat();
        let head = [atom(b"ftyp", b"iso6"), atom(b"moov", b"..")].concat();
        let piece = |n: u8| [atom(b"styp", b"msdh"), atom(b"sidx", b"10s"), atom(b"moof", &[n]), atom(b"mdat", &[n, n])].concat();
        let kept = |n: u8| [atom(b"moof", &[n]), atom(b"mdat", &[n, n])].concat();
        assert_eq!(join_segments(&[head.clone(), piece(1), piece(2)]), [head, kept(1), kept(2)].concat());
        assert_eq!(join_segments(&[b"ID3 sound one".to_vec(), b"more".to_vec()]), b"ID3 sound onemore");
        let cut = [&99u32.to_be_bytes()[..], b"moof", b"short"].concat();
        assert_eq!(join_segments(std::slice::from_ref(&cut)), cut);
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(base_name("a/b:c", ""), "unknown artist - abc");
        assert_eq!(base_name("", "x  y"), "x y - untitled");
        assert!(is_wav_name("raw_1_ab.wav"));
        assert!(!is_wav_name("../a.wav") && !is_wav_name("a..wav"));
    }
}
