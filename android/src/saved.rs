use crate::player::resolve;
use crate::sound::Input;
use crate::streams::playlist;
use crate::store::Store;
use crate::track::{Song, Track};
use crate::ui::{core, toast};
use gpui::{App, AsyncApp};
use riff_core::js::{decode_component, encode_component};
use riff_core::server::{direct, downloads};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU8, Ordering};

const SAVED: &str = "riff_phone_saved";
static PART: AtomicU8 = AtomicU8::new(0);
const LARGEST: usize = 400 * 1024 * 1024;

fn kind(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x1a, 0x45, 0xdf, 0xa3, ..] => Some("webm"),
        [_, _, _, _, b'f' | b's' | b'm', b't' | b'y', b'y' | b'p', b'p', ..] => Some("m4a"),
        [b'I', b'D', b'3', ..] => Some("mp3"),
        [b'f', b'L', b'a', b'C', ..] => Some("flac"),
        [b'O', b'g', b'g', b'S', ..] => Some("ogg"),
        [b'R', b'I', b'F', b'F', ..] => Some("wav"),
        [0xff, second, ..] if second & 0xf6 == 0xf0 => Some("aac"),
        [0xff, second, ..] if second & 0xe0 == 0xe0 => Some("mp3"),
        _ => None,
    }
}

async fn whole(target: &str, part: &AtomicU8) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::new();
    let mut tries = 0;
    loop {
        let mut media = direct::open(target, out.len() as u64).await?;
        out.truncate(media.start as usize);
        let total = media.total;
        let mut problem = None;
        while let Some(chunk) = media.next().await {
            match chunk {
                Ok(chunk) => out.extend_from_slice(&chunk),
                Err(e) => {
                    problem = Some(e.to_string());
                    break;
                }
            }
            if out.len() > LARGEST {
                return Err("this file is too large".into());
            }
            if let Some(total) = total.filter(|t| *t > 0) {
                part.store((out.len() as u64 * 100 / total).min(99) as u8, Ordering::Relaxed);
            }
        }
        if problem.is_none() && total.is_none_or(|t| out.len() as u64 >= t) {
            return Ok(out);
        }
        tries += 1;
        if tries > 2 {
            return Err(problem.unwrap_or_else(|| "the download stopped early".into()));
        }
    }
}

async fn joined(target: &str, part: &AtomicU8) -> Result<Vec<u8>, String> {
    let text = direct::bytes(target).await.ok_or("stream list unavailable")?;
    let base = target.split_once("url=").and_then(|(_, url)| decode_component(url.split('&').next().unwrap_or(url))).unwrap_or_else(|| target.into());
    let list = playlist(&String::from_utf8_lossy(&text), &base, |url| format!("/api/audio-proxy?url={}", encode_component(url))).ok_or("unsupported stream list")?;
    let parts: Vec<String> = list.header.into_iter().chain(list.segments.into_iter().map(|s| s.target)).collect();
    let mut pieces = Vec::with_capacity(parts.len());
    for (i, target) in parts.iter().enumerate() {
        pieces.push(whole(target, &AtomicU8::new(0)).await?);
        part.store((i * 100 / parts.len()) as u8, Ordering::Relaxed);
    }
    Ok(downloads::join_segments(&pieces))
}

async fn save(song: Song, quality: String, part: &AtomicU8) -> Result<(), String> {
    let bytes = match resolve(song.clone(), quality, 0).await? {
        Input::Api(target) if target.starts_with("/api/downloaded-track") => return Ok(()),
        Input::Api(target) => whole(&target, part).await?,
        Input::Hls(target) => joined(&target, part).await?,
        Input::File(_) => return Ok(()),
    };
    let ext = kind(&bytes).filter(|_| bytes.len() > 16_000).ok_or("the source sent something that is not music")?;
    tokio::task::spawn_blocking(move || downloads::keep(&song.title, &song.artist, ext, &bytes)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

pub fn percent() -> u8 {
    PART.load(Ordering::Relaxed)
}

pub fn list(store: &Store) -> Vec<Song> {
    Track::list(&store.parsed(SAVED))
}

pub fn is_kept(song: &Song, cx: &App) -> bool {
    list(core(cx).store.read(cx)).iter().any(|s| s.name_key() == song.name_key())
}

pub async fn fetch(song: Song, cx: &mut AsyncApp) -> Value {
    if cx.update(|cx| is_kept(&song, cx)) {
        return json!({ "success": true });
    }
    let quality = cx.update(|cx| Some(core(cx).store.read(cx).text("riff_audio_quality")).filter(|q| !q.is_empty()).unwrap_or("medium").to_string());
    PART.store(0, Ordering::Relaxed);
    let result = crate::net::run(save(song.clone(), quality, &PART)).await.unwrap_or(Err("the download stopped".into()));
    if let Err(problem) = result {
        log::warn!("download: {problem}");
        return json!({ "success": false, "error": problem });
    }
    cx.update(|cx| {
        core(cx).store.update(cx, |s, cx| {
            let all: Value = std::iter::once(song.clone()).chain(list(s).into_iter().filter(|t| !t.same(&song))).map(|t| t.write()).collect();
            s.set(SAVED, all, cx);
        })
    });
    json!({ "success": true })
}

pub fn discard(song: &Song, cx: &mut App) {
    if let Err(problem) = downloads::discard(&song.title, &song.artist) {
        return toast(format!("Could not remove it: {problem}"), cx);
    }
    core(cx).store.update(cx, |s, cx| {
        let left: Value = list(s).iter().filter(|t| t.name_key() != song.name_key()).map(|t| t.write()).collect();
        s.set(SAVED, left, cx);
    });
    toast(format!("Removed from {}", crate::widgets::here()), cx);
}
