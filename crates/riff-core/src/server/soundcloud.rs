use super::streams::same_version;
use super::text::{format_listeners, soundcloud_url};
use super::youtube::or_str;
use crate::cache::{lock, Cache};
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::Request;
use serde_json::{json, Value};
use std::sync::{LazyLock, Mutex};

const API: &str = "https://api-v2.soundcloud.com";
const UA: &str = "Mozilla/5.0";

static CLIENT_ID: LazyLock<Mutex<(String, i64)>> =
    LazyLock::new(|| Mutex::new(("tHVbSbDP4TaoMbPppngv6Tdry83vNbMQ".into(), 0)));
static LOCKED: LazyLock<Cache<bool>> = LazyLock::new(|| Cache::new(300));
static STREAM_META: LazyLock<Cache<Value>> = LazyLock::new(|| Cache::new(100));

pub fn current_client_id() -> String {
    lock(&CLIENT_ID).0.clone()
}

pub async fn client_id(force: bool) -> String {
    let (current, at) = lock(&CLIENT_ID).clone();
    if !force && js::now_ms() - at < 30 * 60_000 {
        return current;
    }
    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/131.0.0.0 Safari/537.36";
    let Some(html) = Request::get("https://soundcloud.com").ua(ua).timeout(15_000).text().await else { return current };
    let scripts: Vec<String> = jre!(r#"src="(https:\/\/a-v2\.sndcdn\.com\/assets\/[^"]+\.js)""#)
        .all(&html)
        .iter()
        .map(|m| m.str(1).to_string())
        .collect();
    for script in scripts.iter().rev().take(5) {
        let Some(code) = Request::get(script).timeout(15_000).text().await else { continue };
        if let Some(id) = jre!(r#"client_id\s*[:=]\s*["']([a-zA-Z0-9]{32})["']"#).group(&code, 1) {
            *lock(&CLIENT_ID) = (id.clone(), js::now_ms());
            return id;
        }
    }
    current
}

fn thumb(track: &Value) -> String {
    track.first(&["artwork_url", "user.avatar_url"]).text().replacen("-large", "-t500x500", 1)
}

fn artist(track: &Value) -> &Value {
    track.first(&["user.username", "user.name", "publisher_metadata.artist"])
}

pub fn stream_meta(url: &str) -> Option<Value> {
    STREAM_META.get(url)
}

fn remember(url: &str, track: &Value) {
    let id = track.at("id").string_or_empty();
    let link = track.at("permalink_url").string_or_empty();
    let link = if link.is_empty() && !id.is_empty() { format!("https://api.soundcloud.com/tracks/{id}") } else { link };
    STREAM_META.set(
        url,
        json!({
            "id": id,
            "title": track.at("title").string_or_empty(),
            "artist": artist(track).string_or_empty(),
            "thumbnail": thumb(track),
            "url": soundcloud_url(&link),
            "platform": "soundcloud"
        }),
    );
}

fn is_preview(url: &str) -> bool {
    url.contains("/preview/") || url.contains("cf-preview-media")
}

fn locked(t: &Value) -> bool {
    jre!("encrypted", "i").test(&format!("{} {}", t.at("format.protocol").text(), t.at("format.mime_type").text()))
}

fn is_protected(track: &Value) -> bool {
    let list = track.at("media.transcodings").items();
    !list.is_empty() && list.iter().all(locked)
}

pub fn protected(url_or_id: &str) -> bool {
    LOCKED.get(&soundcloud_url(url_or_id)).is_some()
}

async fn transcoding(track: &Value, cid: &str) -> Option<String> {
    let list: Vec<&Value> =
        track.at("media.transcodings").items().iter().filter(|t| !t.at("snipped").truthy() && !locked(t)).collect();
    let by = |protocol: &str| list.iter().copied().find(|t| t.at("format.protocol").text() == protocol);
    let chosen = by("progressive").or_else(|| by("hls")).or_else(|| list.first().copied())?;
    let base = chosen.at("url").text();
    if base.is_empty() {
        return None;
    }
    let sep = if base.contains('?') { '&' } else { '?' };
    let auth = track.at("track_authorization").text();
    let auth =
        if auth.is_empty() { String::new() } else { format!("&track_authorization={}", encode_component(auth)) };
    let json = Request::get(format!("{base}{sep}client_id={cid}{auth}")).ua(UA).timeout(15_000).json().await?;
    let url = json.at("url").text();
    (!url.is_empty() && !is_preview(url) && !url.contains("/cbcs/")).then(|| url.to_string())
}

enum Lookup {
    Found(String),
    Denied,
    Missing,
    Protected,
}

async fn lookup(url: String, cid: &str, pick: fn(&Value) -> Option<&Value>) -> Result<Lookup, String> {
    let res = Request::get(url).ua(UA).timeout(15_000).send().await?;
    if matches!(res.status(), 401 | 403) {
        return Ok(Lookup::Denied);
    }
    if !res.ok() {
        return Ok(Lookup::Missing);
    }
    let json = res.json().await?;
    let Some(track) = pick(&json) else { return Ok(Lookup::Missing) };
    if is_protected(track) {
        for key in [track.at("id").string_or_empty(), soundcloud_url(track.at("permalink_url").text())] {
            LOCKED.set(key, true);
        }
        return Ok(Lookup::Protected);
    }
    Ok(match transcoding(track, cid).await {
        Some(url) => {
            remember(&url, track);
            Lookup::Found(url)
        }
        None => Lookup::Missing,
    })
}

fn best_match(json: &Value) -> Option<&Value> {
    let list = json.at("collection").items();
    list.iter()
        .find(|t| {
            t.at("policy").text() != "SNIP" && t.at("duration").number_or_zero() > 30_000.0 && !t.at("snipped").truthy()
        })
        .or_else(|| list.first())
}

pub async fn direct_stream(url_or_id: &str, fallback_query: &str) -> Option<String> {
    let mut cid = client_id(false).await;
    let norm = soundcloud_url(url_or_id);
    let id = jre!(r"(?:tracks\/|^)(\d{6,})", "i").group(&norm, 1);
    let is_page = jre!(r"^https?:\/\/(?:www\.|m\.)?soundcloud\.com\/[^/]+\/[^/?#]+", "i").test(&norm);
    'attempts: for _ in 0..2 {
        let mut plan: Vec<(String, fn(&Value) -> Option<&Value>)> = Vec::new();
        if let Some(id) = &id {
            plan.push((format!("{API}/tracks/{id}?client_id={cid}"), |v| Some(v)));
        }
        if is_page {
            plan.push((format!("{API}/resolve?url={}&client_id={cid}", encode_component(&norm)), |v| Some(v)));
        }
        if !fallback_query.is_empty() {
            let q = encode_component(fallback_query);
            plan.push((format!("{API}/search/tracks?q={q}&limit=5&client_id={cid}"), best_match));
        }
        for (url, pick) in plan {
            match lookup(url, &cid, pick).await {
                Ok(Lookup::Found(url)) => return Some(url),
                Ok(Lookup::Denied) => {
                    cid = client_id(true).await;
                    continue 'attempts;
                }
                Ok(Lookup::Missing) => {}
                Ok(Lookup::Protected) => return None,
                Err(_) => continue 'attempts,
            }
        }
        break;
    }
    None
}

pub async fn search(query: &str, limit: usize, timeout_ms: u64, fast: bool) -> Vec<Value> {
    let mut cid = if fast { current_client_id() } else { client_id(false).await };
    for _ in 0..if fast { 1 } else { 2 } {
        let url = format!("{API}/search/tracks?q={}&limit={limit}&client_id={cid}", encode_component(query));
        let req = Request::get(url).ua("Mozilla/5.0 (Windows NT 10.0; Win64; x64)").timeout(timeout_ms);
        let Ok(res) = req.send().await else { continue };
        if matches!(res.status(), 401 | 403) {
            if fast {
                tokio::spawn(client_id(true));
                return vec![];
            }
            cid = client_id(true).await;
            continue;
        }
        if !res.ok() {
            continue;
        }
        let Ok(json) = res.json().await else { continue };
        let tracks: Vec<Value> = json
            .at("collection")
            .items()
            .iter()
            .filter_map(|t| {
                let ms = t.first(&["duration", "full_duration"]).number_or_zero();
                if !t.at("id").truthy() || !t.at("title").truthy() || ms < 25_000.0 {
                    return None;
                }
                let plays = t.at("playback_count").number_or_zero();
                Some(json!({
                    "id": t.at("id").string(),
                    "title": t.at("title"),
                    "artist": or_str(artist(t), "unknown artist"),
                    "duration": js::num(js::math_round(ms / 1000.0)),
                    "thumbnail": thumb(t),
                    "url": soundcloud_url(t.at("permalink_url").text()),
                    "platform": "soundcloud",
                    "playCount": js::num(plays),
                    "playsText": if plays > 0.0 { format_listeners(plays) } else { String::new() },
                    "isCached": false
                }))
            })
            .collect();
        if !tracks.is_empty() {
            return tracks;
        }
    }
    vec![]
}

fn plain(text: &str) -> String {
    jre!(r"[^\p{L}\p{N}]").replace_all(&text.to_lowercase(), "")
}

fn is_same_song(track: &Value, title: &str, artist: &str, duration: f64) -> bool {
    let (found, by) = (plain(track.at("title").text()), plain(track.at("artist").text()));
    let wanted = title;
    let (title, seconds) = (plain(title), track.at("duration").number_or_zero());
    let known_artist = jre!(r"[,;&/×]|feat\.?|ft\.?", "i")
        .split(artist)
        .iter()
        .map(|a| plain(a))
        .filter(|a| !a.is_empty())
        .any(|a| found.contains(&a) || by.contains(&a) || (by.chars().count() > 3 && a.contains(&by)));
    !title.is_empty()
        && known_artist
        && found.contains(&title)
        && same_version(wanted, track.at("title").text())
        && seconds >= 45.0
        && (duration <= 0.0 || (seconds - duration).abs() <= 15.0)
}

pub async fn find_song(title: &str, artist: &str, duration: f64) -> Option<Value> {
    let hits = search(&format!("{artist} {title}"), 12, 4000, false).await;
    hits.into_iter().find(|t| is_same_song(t, title, artist, duration))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_song_matches() {
        let hit = |title: &str, artist: &str, duration: i64| json!({ "title": title, "artist": artist, "duration": duration });
        assert!(is_same_song(&hit("ONDA ANDAR - Cachalot", "someone", 130), "cachalot", "ONDA ANDAR", 0.0));
        assert!(is_same_song(&hit("worry (slowed)", "LONOWN", 150), "worry (Slowed)", "LONOWN, riserayss", 0.0));
        assert!(!is_same_song(&hit("addiction (slowed)", "LONOWN", 150), "addiction", "LONOWN", 0.0));
        assert!(!is_same_song(&hit("cachalot", "other", 130), "cachalot", "ONDA ANDAR", 0.0));
        assert!(!is_same_song(&hit("Fever", "Buckshot", 30), "Fever", "Buckshot", 0.0));
        assert!(!is_same_song(&hit("Fever", "Buckshot", 200), "Fever", "Buckshot", 150.0));
    }
}
