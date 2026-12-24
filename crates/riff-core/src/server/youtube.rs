use super::text::*;
use super::{cookies, pace, store};
use crate::cache::{Cache, Memo};
use crate::js::{self, Js};
use crate::net::{Request, Response};
use crate::{jre, logger};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::LazyLock;
use url::Url;

pub const UA_VISIONOS: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const UA_ANDROID_VR: &str = "com.google.android.apps.youtube.vr.oculus/1.61.48 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";
const UA_TV: &str = "Mozilla/5.0 (SMART-TV; LINUX; Tizen 6.5) AppleWebKit/537.36 (KHTML, like Gecko) 85.0.4183.93/6.5 TV Safari/537.36";
const UA_ANDROID: &str = "com.google.android.youtube/19.44.38 (Linux; U; Android 14; en_US; sdk_gphone64_x86_64 Build/UE1A.230829.036) gzip";
const UA_ANDROID_TEST: &str = "com.google.android.youtube/1.9 (Linux; U; Android 11; en_US) gzip";
pub const UA_WEB: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const UA_IOS: &str = "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";

pub const YTM: &str = "https://music.youtube.com";
pub const YTM_CLIENT_VERSION: &str = "1.20250101.01.00";
pub const SONGS_PARAMS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";

pub static ARTISTS: LazyLock<Cache<String>> = LazyLock::new(|| Cache::new(2000));
static LENGTHS: LazyLock<Cache<u64>> = LazyLock::new(|| Cache::new(300));
static REFUSED_AT: AtomicU64 = AtomicU64::new(0);
static VISITOR: LazyLock<Memo<String>> = LazyLock::new(|| Memo::new(1));
static VIBE_SEARCH: LazyLock<Cache<Vec<Value>>> = LazyLock::new(|| Cache::new(35));

pub fn param(url: &Url, name: &str) -> String {
    url.query_pairs().find(|(k, _)| k == name).map_or_else(String::new, |(_, v)| v.into_owned())
}

pub fn is_googlevideo(url: &Url) -> bool {
    url.host_str().is_some_and(|h| h.to_lowercase().ends_with("googlevideo.com"))
}

pub fn video_ua(url: &Url) -> &'static str {
    match param(url, "c").to_uppercase().as_str() {
        "VISIONOS" => UA_VISIONOS,
        "ANDROID_VR" => UA_ANDROID_VR,
        "ANDROID_TESTSUITE" => UA_ANDROID_TEST,
        "IOS" => UA_IOS,
        "WEB" | "WEB_REMIX" | "MWEB" => UA_WEB,
        c if c.starts_with("TVHTML5") => UA_TV,
        c if c.starts_with("ANDROID") => UA_ANDROID,
        _ => UA_VISIONOS,
    }
}

pub fn known_length(url: &str) -> Option<u64> {
    LENGTHS.get(url)
}

pub fn remember_length(url: &str, length: &Value) {
    if let Some(n) = js::parse_int(&length.string()).filter(|n| *n > 0) {
        LENGTHS.set(url, n as u64);
    }
}

pub fn ipv6_bound(url: &str) -> bool {
    jre!(r"ip=[^&]*(?:%3A|:)", "i").test(url)
}

pub async fn playable(url: &str, ua: Option<&str>) -> bool {
    if url.is_empty() {
        return false;
    }
    if url.contains(".m3u8") {
        return true;
    }
    let Ok(parsed) = Url::parse(url) else { return false };
    let google = is_googlevideo(&parsed);
    if google && param(&parsed, "c").eq_ignore_ascii_case("IOS") {
        return false;
    }
    let ua = ua.unwrap_or(if google { video_ua(&parsed) } else { UA_WEB });
    let sent = Request::get(url)
        .ua(ua)
        .headers(&[("Range", "bytes=0-"), ("Accept", "*/*"), ("Accept-Language", "en-US,en;q=0.9")])
        .ipv6(ipv6_bound(url))
        .timeout(5000)
        .send()
        .await;
    if google && sent.as_ref().is_ok_and(|r| r.status() == 403) {
        REFUSED_AT.store(js::now_ms() as u64, Ordering::Relaxed);
    }
    sent.is_ok_and(|r| matches!(r.status(), 200 | 206))
}

pub fn refusing() -> bool {
    (js::now_ms() as u64).saturating_sub(REFUSED_AT.load(Ordering::Relaxed)) < 60_000
}

pub async fn visitor_data(force: bool) -> String {
    if force {
        VISITOR.clear();
    }
    VISITOR
        .get_or("v", || async {
            for url in [
                "https://www.youtube.com/watch?bpctr=9999999999&has_verified=1&v=dQw4w9WgXcQ",
                "https://www.youtube.com/",
            ] {
                let page = Request::get(url).ua(UA_WEB).header("Accept-Language", "en-US,en;q=0.9").timeout(5000);
                let Some(text) = page.text().await else { continue };
                if let Some(found) = jre!(r#""visitorData"\s*:\s*"([^"]{80,})""#).group(&text, 1) {
                    return (found, Some(25 * 60_000));
                }
            }
            (String::new(), None)
        })
        .await
}

struct Client {
    id: &'static str,
    ua: &'static str,
    fields: &'static [(&'static str, &'static str)],
    sdk: Option<u32>,
    embedded: bool,
}

const VISION: Client = Client {
    id: "101",
    ua: UA_VISIONOS,
    fields: &[
        ("clientName", "VISIONOS"),
        ("clientVersion", "1.02"),
        ("deviceMake", "Apple"),
        ("deviceModel", "RealityDevice17,1"),
        ("osName", "visionOS"),
        ("osVersion", "26.5.23O471"),
    ],
    sdk: None,
    embedded: false,
};
const VR: Client = Client {
    id: "28",
    ua: UA_ANDROID_VR,
    fields: &[
        ("clientName", "ANDROID_VR"),
        ("clientVersion", "1.61.48"),
        ("deviceMake", "Oculus"),
        ("deviceModel", "Quest 3"),
        ("osName", "Android"),
        ("osVersion", "12L"),
    ],
    sdk: Some(32),
    embedded: false,
};
const TV_EMBEDDED: Client = Client {
    id: "85",
    ua: UA_TV,
    fields: &[("clientName", "TVHTML5_SIMPLY_EMBEDDED_PLAYER"), ("clientVersion", "2.0")],
    sdk: None,
    embedded: true,
};
const TV_AUTHED: Client = Client {
    id: "7",
    ua: UA_TV,
    fields: &[("clientName", "TVHTML5"), ("clientVersion", "7.20250312.16.00")],
    sdk: None,
    embedded: false,
};

fn pick_audio(data: &Value, quality: &str) -> Result<String, String> {
    let status = data.at("playabilityStatus");
    if status.truthy() && status.at("status").text() != "OK" {
        let state = status.at("status").string_or_empty();
        let state = if state.is_empty() { "UNPLAYABLE" } else { &state };
        return Err(format!("playability: {state} {}", status.at("reason").string_or_empty()));
    }
    let adaptive = data.at("streamingData.adaptiveFormats").items();
    let muxed = data.at("streamingData.formats").items();
    let plain = |f: &&Value| {
        f.at("url").truthy() && !f.at("signatureCipher").truthy() && !f.at("cipher").truthy()
    };
    let audio: Vec<&Value> = adaptive
        .iter()
        .chain(muxed)
        .filter(plain)
        .filter(|f| {
            let mime = f.at("mimeType").text();
            mime.starts_with("audio/") && !mime.contains("mp4a.40.5") && !mime.contains("mp4a.40.29")
        })
        .collect();
    let chosen = if audio.is_empty() {
        muxed.iter().find(|f| f.at("itag") == &json!(18) && plain(f))
    } else {
        let of = |kinds: [&str; 2]| -> Vec<&Value> {
            audio.iter().copied().filter(|f| kinds.iter().any(|k| f.at("mimeType").text().contains(k))).collect()
        };
        let mut pool = match quality {
            "low" | "high" | "max" => audio.clone(),
            _ => Some(of(["mp4", "m4a"]))
                .filter(|p| !p.is_empty())
                .or_else(|| Some(of(["webm", "opus"])).filter(|p| !p.is_empty()))
                .unwrap_or_else(|| audio.clone()),
        };
        let rate = |f: &Value| f.at("bitrate").number_or_zero();
        if quality == "low" {
            pool.sort_by(|a, b| rate(a).total_cmp(&rate(b)));
        } else {
            pool.sort_by(|a, b| rate(b).total_cmp(&rate(a)));
        }
        pool.first().copied()
    };
    let chosen = chosen.ok_or("no audio formats")?;
    let url = chosen.at("url").text().to_string();
    if chosen.at("contentLength").truthy() {
        remember_length(&url, chosen.at("contentLength"));
    }
    Ok(url)
}

async fn query_client(
    client: &Client,
    video_id: &str,
    quality: &str,
    visitor: &str,
    auth: Option<&[(String, String)]>,
) -> Result<String, String> {
    let mut fields: Map<String, Value> =
        client.fields.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
    fields.extend([("userAgent".into(), json!(client.ua)), ("hl".into(), json!("en")), ("gl".into(), json!("US"))]);
    if let Some(sdk) = client.sdk {
        fields.insert("androidSdkVersion".into(), json!(sdk));
    }
    if !visitor.is_empty() && auth.is_none() {
        fields.insert("visitorData".into(), json!(visitor));
    }
    let version = client.fields[1].1;
    let mut context = json!({ "client": fields });
    if client.embedded {
        context["thirdParty"] = json!({ "embedUrl": "https://www.youtube.com/" });
    }
    let body = json!({ "videoId": video_id, "context": context, "contentCheckOk": true, "racyCheckOk": true });
    let mut req = Request::post_json("https://www.youtube.com/youtubei/v1/player?prettyPrint=false", &body)
        .ua(client.ua)
        .headers(&[
            ("X-Goog-Api-Format-Version", "2"),
            ("X-YouTube-Client-Name", client.id),
            ("X-YouTube-Client-Version", version),
        ])
        .timeout(3500);
    match auth {
        Some(list) => {
            for (k, v) in list {
                req = req.header(k, v);
            }
        }
        None if !visitor.is_empty() => req = req.header("X-Goog-Visitor-Id", visitor),
        None => {}
    }
    let res = req.send().await?;
    if res.status() != 200 {
        return Err(format!("status {}", res.status()));
    }
    let url = pick_audio(&res.json().await?, quality)?;
    if playable(&url, Some(client.ua)).await {
        Ok(url)
    } else {
        Err(format!("{} 403", client.fields[0].1))
    }
}

pub async fn direct_stream(video_id: &str, quality: &str) -> Option<String> {
    let id = extract_yt_id(video_id);
    if id.is_empty() {
        return None;
    }
    let mut visitor = visitor_data(false).await;
    let mut age_gate = false;
    match query_client(&VISION, &id, quality, &visitor, None).await {
        Ok(url) => return Some(url),
        Err(e) if jre!("age", "i").test(&e) => age_gate = true,
        Err(e) if jre!("not a bot|LOGIN_REQUIRED", "i").test(&e) => {
            visitor = visitor_data(true).await;
            if let Ok(url) = query_client(&VISION, &id, quality, &visitor, None).await {
                return Some(url);
            }
        }
        Err(_) => {}
    }
    if let Some(auth) = cookies::auth_headers("https://www.youtube.com") {
        if let Ok(url) = query_client(&TV_AUTHED, &id, quality, "", Some(&auth)).await {
            return Some(url);
        }
    }
    let order = if age_gate { [&TV_EMBEDDED, &VR] } else { [&VR, &TV_EMBEDDED] };
    for client in order {
        if let Ok(url) = query_client(client, &id, quality, &visitor, None).await {
            return Some(url);
        }
    }
    None
}

pub fn remix_context(gl: &str) -> Value {
    json!({ "client": { "clientName": "WEB_REMIX", "clientVersion": YTM_CLIENT_VERSION, "hl": "en", "gl": gl } })
}

pub fn ytm_post(endpoint: &str, body: &Value, timeout_ms: u64) -> Request {
    Request::post_json(format!("{YTM}/youtubei/v1/{endpoint}?prettyPrint=false"), body)
        .ua(UA_WEB)
        .headers(&[("Origin", YTM), ("Referer", "https://music.youtube.com/")])
        .timeout(timeout_ms)
}

static STALLED: AtomicU32 = AtomicU32::new(0);
const HELD: &str = "youtube search is resting";

pub fn search_paused() -> bool {
    pace::paused()
}

pub fn resume_search() {
    STALLED.store(0, Ordering::Relaxed);
    pace::resume();
}

async fn send_search(req: Request, timeout_ms: u64) -> Result<Response, String> {
    if !pace::turn().await {
        return Err(HELD.into());
    }
    let sent = req.send().await;
    match &sent {
        Ok(res) if matches!(res.status(), 403 | 429) => pace::refused(),
        Ok(res) if res.ok() => {
            STALLED.store(0, Ordering::Relaxed);
            pace::answered();
        }
        Err(_) if timeout_ms >= 3000 && STALLED.fetch_add(1, Ordering::Relaxed) >= 3 => {
            STALLED.store(0, Ordering::Relaxed);
            pace::stalled();
        }
        _ => {}
    }
    sent
}

async fn songs(query: &str, timeout_ms: u64, retries: u32) -> Result<Vec<Value>, String> {
    if let Some(saved) = pace::recall("songs", query, false) {
        return Ok(saved.items().to_vec());
    }
    match ytm_search(query, Some(SONGS_PARAMS), timeout_ms, retries).await {
        Ok(json) => {
            let found = parse_songs(&json);
            if !found.is_empty() {
                pace::keep("songs", query, &json!(found));
            }
            Ok(found)
        }
        Err(error) => pace::recall("songs", query, true).map(|v| v.items().to_vec()).ok_or(error),
    }
}

pub async fn ytm_search(query: &str, params: Option<&str>, timeout_ms: u64, retries: u32) -> Result<Value, String> {
    let mut body = json!({ "context": remix_context("US"), "query": query });
    if let Some(params) = params {
        body["params"] = json!(params);
    }
    let mut attempt = 0;
    loop {
        let error = match send_search(ytm_post("search", &body, timeout_ms), timeout_ms).await {
            Ok(res) if res.ok() => return res.json().await,
            Ok(res) => {
                logger::log("warn", &format!("ytmusic search status {}", res.status()));
                return Err(format!("ytmusic status {}", res.status()));
            }
            Err(e) => e,
        };
        if error == HELD || search_paused() {
            return Err(error);
        }
        if attempt >= retries || pace::is_quiet() {
            logger::log("warn", &format!("ytmusic search error: {error}"));
            return Err(error);
        }
        attempt += 1;
    }
}

pub async fn ytm_browse(body: &Value, timeout_ms: u64) -> Option<Value> {
    if pace::is_quiet() && !pace::turn().await {
        return None;
    }
    ytm_post("browse", body, timeout_ms).json().await
}

pub async fn ytm_browse_authed(body: &Value, timeout_ms: u64) -> Option<Value> {
    if let Some(auth) = cookies::auth_headers(YTM) {
        let req = auth.iter().fold(ytm_post("browse", body, timeout_ms), |r, (k, v)| r.header(k, v));
        if let Some(found) = req.json().await {
            return Some(found);
        }
    }
    ytm_browse(body, timeout_ms).await
}

pub async fn ytm_next(body: &Value, timeout_ms: u64) -> Option<Value> {
    if pace::is_quiet() && !pace::turn().await {
        return None;
    }
    ytm_post("next", body, timeout_ms).json().await
}

pub fn runs_text(runs: &Value) -> String {
    runs.items().iter().map(|r| r.at("text").text()).collect()
}

pub fn column_runs(row: &Value, index: usize) -> &Value {
    row.at(&format!("flexColumns.{index}.musicResponsiveListItemFlexColumnRenderer.text.runs"))
}

pub fn segments(runs: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for run in runs.items() {
        let text = run.at("text").text();
        if text == " • " {
            out.push(js::trim(&current).to_string());
            current.clear();
        } else {
            current.push_str(text);
        }
    }
    out.push(js::trim(&current).to_string());
    out
}

pub fn row_video_id(row: &Value) -> String {
    row.first(&[
        "playlistItemData.videoId",
        "overlay.musicItemThumbnailOverlayRenderer.content.musicPlayButtonRenderer.playNavigationEndpoint.watchEndpoint.videoId",
    ])
    .text()
    .to_string()
}

pub fn yt_thumb(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

pub fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

pub fn big_thumb(thumbs: &Value, id: &str) -> String {
    let url = thumbs.items().last().map_or_else(|| yt_thumb(id), |t| t.at("url").text().to_string());
    jre!(r"=w\d+-h\d+[^&]*$").replace(&url, "=w544-h544")
}

pub fn row_thumb(row: &Value, id: &str) -> String {
    big_thumb(row.at("thumbnail.musicThumbnailRenderer.thumbnail.thumbnails"), id)
}

fn is_kind(s: &str) -> bool {
    s.eq_ignore_ascii_case("song") || s.eq_ignore_ascii_case("video")
}

pub fn strip_topic_suffix(s: &str) -> String {
    js::trim(&jre!(r"\s*-\s*Topic$", "i").replace(s, "")).to_string()
}

pub fn search_sections(json: &Value) -> &[Value] {
    json.at("contents.tabbedSearchResultsRenderer.tabs.0.tabRenderer.content.sectionListRenderer.contents").items()
}

pub fn parse_songs(json: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for section in search_sections(json) {
        let rows = ["musicShelfRenderer", "itemSectionRenderer", "musicCardShelfRenderer"]
            .iter()
            .flat_map(|k| section.at(&format!("{k}.contents")).items());
        for wrap in rows {
            let row = wrap.at("musicResponsiveListItemRenderer");
            let id = row_video_id(row);
            if !looks_like_yt_id(&id) {
                continue;
            }
            let title = js::trim(&runs_text(column_runs(row, 0))).to_string();
            let mut plays: f64 = 0.0;
            let mut clean = Vec::new();
            for segment in segments(column_runs(row, 1)) {
                if segment.is_empty() || is_kind(&segment) {
                    continue;
                }
                let count = parse_plays(&segment);
                if count > 0.0 && jre!(r"plays?|views?|прослуш|просмотр", "i").test(&segment) {
                    plays = plays.max(count);
                    continue;
                }
                clean.push(segment);
            }
            if plays == 0.0 {
                plays = parse_plays(js::trim(&runs_text(column_runs(row, 2))));
            }
            let mut duration = 0.0;
            if let Some(d) = clean.last().map(|s| ytm_duration(s)).filter(|d| *d > 0.0) {
                duration = d;
                clean.pop();
            }
            let artist = strip_topic_suffix(clean.first().map_or("", String::as_str));
            let album = clean.get(1).cloned().unwrap_or_default();
            let explicit = row.at("badges").items().iter().any(|b| {
                let badge = b.at("musicInlineBadgeRenderer");
                badge.at("icon.iconType").text() == "MUSIC_EXPLICIT_BADGE"
                    || jre!(r"explicit|нецензурн|18\+", "i")
                        .test(badge.at("accessibilityData.accessibilityData.label").text())
            }) || is_text_explicit(&title)
                || is_text_explicit(&album);
            if title.is_empty() || (duration > 0.0 && duration < 30.0) {
                continue;
            }
            out.push(json!({
                "id": id,
                "title": title,
                "artist": if artist.is_empty() { "Unknown Artist" } else { &artist },
                "album": album,
                "duration": js::num(duration),
                "thumbnail": row_thumb(row, &id),
                "isExplicit": explicit,
                "playCount": js::num(plays),
                "playsText": if plays > 0.0 { format_listeners(plays) } else { String::new() }
            }));
        }
    }
    out
}

pub fn or_num(value: &Value, fallback: f64) -> Value {
    let n = value.number_or_zero();
    js::num(if n == 0.0 { fallback } else { n })
}

pub fn or_str(value: &Value, fallback: impl Into<String>) -> String {
    if value.truthy() { value.string() } else { fallback.into() }
}

pub fn song_track(song: &Value, platform: &str) -> Value {
    let id = song.at("id").text();
    json!({
        "id": id,
        "title": song.at("title"),
        "artist": strip_topic(song.at("artist").text()),
        "album": song.at("album"),
        "duration": or_num(song.at("duration"), 180.0),
        "thumbnail": or_str(song.at("thumbnail"), yt_thumb(id)),
        "url": watch_url(id),
        "platform": platform,
        "playCount": song.at("playCount"),
        "playsText": song.at("playsText"),
        "isExplicit": song.at("isExplicit").truthy()
    })
}

pub async fn vibe_search(query: &str, limit: usize) -> Vec<Value> {
    let key = format!("ytm_vibe:{limit}:{}", js::trim(query).to_lowercase());
    if let Some(hit) = VIBE_SEARCH.get(&key) {
        return hit;
    }
    match songs(query, 10_000, 2).await {
        Ok(found) => {
            let tracks: Vec<Value> = found
                .iter()
                .take(limit)
                .map(|s| {
                    let id = s.at("id").text();
                    ARTISTS.set(id, s.at("artist").text().to_string());
                    json!({
                        "id": id,
                        "title": s.at("title"),
                        "artist": s.at("artist"),
                        "duration": or_num(s.at("duration"), 180.0),
                        "thumbnail": or_str(s.at("thumbnail"), yt_thumb(id)),
                        "url": watch_url(id),
                        "platform": "youtube",
                        "isExplicit": s.at("isExplicit")
                    })
                })
                .collect();
            if !tracks.is_empty() {
                VIBE_SEARCH.set_for(key, tracks.clone(), 300_000);
            }
            tracks
        }
        Err(_) if pace::is_quiet() => vec![],
        Err(_) => {
            let mut found = web_search(query, true, 40).await;
            found.truncate(limit);
            found
        }
    }
}

#[derive(Clone, Copy)]
pub struct SearchOptions {
    pub limit: usize,
    pub timeout_ms: u64,
    pub retries: u32,
    pub fallback: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self { limit: 0, timeout_ms: 10_000, retries: 2, fallback: true }
    }
}

impl SearchOptions {
    pub fn quick(limit: usize, timeout_ms: u64) -> Self {
        Self { limit, timeout_ms, retries: 0, fallback: false }
    }
}

pub async fn music_search(query: &str, opts: SearchOptions) -> Vec<Value> {
    let cap = if opts.limit == 0 { usize::MAX } else { opts.limit };
    match songs(query, opts.timeout_ms, opts.retries).await {
        Ok(found) => found
            .iter()
            .take(cap)
            .map(|s| {
                let track = song_track(s, "youtube");
                ARTISTS.set(track.at("id").text(), track.at("artist").text().to_string());
                track
            })
            .collect(),
        Err(_) if opts.fallback && !pace::is_quiet() => {
            let mut found = web_search(query, true, 40).await;
            found.truncate(cap);
            found
        }
        Err(_) => vec![],
    }
}

pub async fn web_search(query: &str, music_only: bool, limit: usize) -> Vec<Value> {
    let kind = format!("web:{music_only}:{limit}");
    let reuse = |any_age| {
        let mut saved = pace::recall(&kind, query, any_age)?.items().to_vec();
        for t in &mut saved {
            t["isCached"] = json!(store::find_cached(t.at("id").text()).is_some());
        }
        Some(saved)
    };
    if let Some(saved) = reuse(false) {
        return saved;
    }
    let found = fetch_web(query, music_only, limit).await;
    if found.is_empty() {
        return reuse(true).unwrap_or_default();
    }
    pace::keep(&kind, query, &json!(found));
    found
}

async fn fetch_web(query: &str, music_only: bool, limit: usize) -> Vec<Value> {
    let body = json!({
        "context": { "client": { "clientName": "WEB", "clientVersion": "2.20250101.00.00", "hl": "en", "gl": "US" } },
        "query": query
    });
    let req = Request::post_json("https://www.youtube.com/youtubei/v1/search?prettyPrint=false", &body)
        .ua("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
        .timeout(8000);
    let Ok(res) = send_search(req, 8000).await else { return vec![] };
    let Ok(json) = res.json().await else { return vec![] };
    let sections = json.first(&[
        "contents.twoColumnSearchResultsRenderer.primaryContents.sectionListRenderer.contents",
        "contents.sectionListRenderer.contents",
    ]);
    let mut out = Vec::new();
    for item in sections.items().iter().flat_map(|s| s.at("itemSectionRenderer.contents").items()) {
        if out.len() >= limit {
            break;
        }
        let v = item.at("videoRenderer");
        let id = v.at("videoId").text();
        if id.is_empty() {
            continue;
        }
        let title = or_str(v.at("title.runs.0.text"), "untitled");
        let owner = v.first(&["ownerText.runs.0.text", "longBylineText.runs.0.text", "shortBylineText.runs.0.text"]);
        let artist = strip_topic(&or_str(owner, "Unknown Artist"));
        let duration = duration_seconds(&or_str(v.at("lengthText.simpleText"), "0:00"));
        if music_only && is_spam(&title, duration, &artist) {
            continue;
        }
        let explicit = v.at("badges").items().iter().any(|b| {
            let badge = b.at("metadataBadgeRenderer");
            jre!(r"explicit|18\+", "i").test(badge.at("label").text())
                || jre!("explicit", "i").test(badge.at("style").text())
                || jre!("explicit", "i").test(badge.at("accessibilityData.label").text())
        }) || is_text_explicit(&title);
        let thumbnail = v.at("thumbnail.thumbnails").items().last().map_or("", |t| t.at("url").text());
        out.push(json!({
            "id": id,
            "title": title,
            "artist": artist,
            "duration": js::num(duration),
            "thumbnail": thumbnail,
            "url": watch_url(id),
            "platform": "youtube",
            "isCached": store::find_cached(id).is_some(),
            "isExplicit": explicit
        }));
    }
    out
}

pub fn stream_expired(timestamp: i64, raw_url: &str) -> bool {
    if jre!(r"(?:[?&]|%3F|%26)c(?:=|%3D)IOS(?:[&%]|$)", "i").test(raw_url) {
        return true;
    }
    let expires = jre!(r"(?:[?&]|%3F|%26)expire(?:=|%3D)(\d+)", "i")
        .group(raw_url, 1)
        .and_then(|s| js::parse_int(&s))
        .filter(|n| *n > 0);
    match expires {
        Some(at) => js::now_ms() >= at * 1000,
        None => js::now_ms() - timestamp >= 7_200_000,
    }
}

pub async fn online() -> bool {
    async fn reach(method: reqwest::Method, url: &str) -> bool {
        Request::new(method, url)
            .ua("Mozilla/5.0 (Riff)")
            .timeout(3500)
            .send()
            .await
            .is_ok_and(|r| (200..500).contains(&r.status()))
    }
    let (a, b, c) = tokio::join!(
        reach(reqwest::Method::HEAD, "https://www.google.com/generate_204"),
        reach(reqwest::Method::GET, "https://itunes.apple.com/search?term=a&limit=1"),
        reach(reqwest::Method::GET, "https://api.deezer.com/chart/0/tracks?limit=1"),
    );
    a || b || c
}

pub async fn proxy_alive(proxy: &str) -> bool {
    let full = if proxy.contains("://") { proxy.to_string() } else { format!("socks5://{proxy}") };
    let Ok(url) = Url::parse(&full) else { return false };
    let Some(port) = url.port().filter(|p| *p > 0) else { return false };
    let host = url.host_str().unwrap_or("127.0.0.1").trim_matches(['[', ']']).to_string();
    let connect = tokio::net::TcpStream::connect((host, port));
    tokio::time::timeout(std::time::Duration::from_millis(1200), connect).await.is_ok_and(|r| r.is_ok())
}

pub async fn account_profile() -> Value {
    let file = crate::paths::DATA_DIR.join("yt_profile.json");
    if !cookies::has_login() {
        return Value::Null;
    }
    for (origin, name, version) in [
        ("https://www.youtube.com", "WEB", "2.20250101.00.00"),
        (YTM, "WEB_REMIX", YTM_CLIENT_VERSION),
    ] {
        let Some(auth) = cookies::auth_headers(origin) else { continue };
        let body = json!({ "context": { "client": { "clientName": name, "clientVersion": version, "hl": "en", "gl": "US" } } });
        let req = Request::post_json(format!("{origin}/youtubei/v1/account/account_menu?prettyPrint=false"), &body)
            .ua(UA_WEB)
            .header("Referer", &format!("{origin}/"))
            .timeout(6000);
        let Some(data) = auth.iter().fold(req, |r, (k, v)| r.header(k, v)).json().await else { continue };
        let Some(header) = find_key(&data, "activeAccountHeaderRenderer") else { continue };
        let name = header.first(&["accountName.simpleText", "accountName.runs.0.text"]).text();
        let handle = header.first(&["channelHandle.runs.0.text", "email.simpleText"]).text();
        let avatar = header.at("accountPhoto.thumbnails").items().last().map_or("", |t| t.at("url").text());
        if !(name.is_empty() && handle.is_empty() && avatar.is_empty()) {
            let profile = json!({ "name": name, "handle": handle, "avatar": avatar, "avatarUrl": avatar });
            let _ = std::fs::write(&file, profile.to_string());
            return profile;
        }
    }
    crate::paths::read_json(&file)
        .filter(|p| p.first(&["name", "handle", "avatar"]).truthy())
        .unwrap_or(Value::Null)
}

pub fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    match node {
        Value::Object(map) => map
            .get(key)
            .filter(|v| v.truthy())
            .or_else(|| map.values().find_map(|v| find_key(v, key))),
        Value::Array(list) => list.iter().find_map(|v| find_key(v, key)),
        _ => None,
    }
}

pub fn walk<'a>(node: &'a Value, max_depth: usize, visit: &mut impl FnMut(&'a Map<String, Value>) -> bool) {
    match node {
        Value::Object(map) if visit(map) && max_depth > 0 => {
            for v in map.values() {
                walk(v, max_depth - 1, visit);
            }
        }
        Value::Array(list) if max_depth > 0 => {
            for v in list {
                walk(v, max_depth - 1, visit);
            }
        }
        _ => {}
    }
}
