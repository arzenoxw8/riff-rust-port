use super::reply::Reply;
use super::store::{find_cached, hex, save_track_meta};
use super::text::*;
use super::youtube::{self, or_num, or_str, SearchOptions};
use super::ytdlp::{self, extractor_args, strings};
use super::ytm::{self, split_title, text_of};
use super::{artist::itunes, html, soundcloud, spotify, streams};
use crate::cache::lock;
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::logger;
use crate::net::{get_json, Request, Response};
use crate::paths::{CACHE_DIR, LIBRARY_DIR, THUMBNAILS_DIR};
use futures_util::future::join_all;
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;
use url::Url;

fn coded(status: u16, error: &str) -> Reply {
    Reply::json(status, &json!({ "success": false, "error": error, "status": status }))
}

fn is_network(error: &str) -> bool {
    jre!("fetch|network|dns|econnrefused|etimedout|timeout|timed out|connect|sending request", "i").test(error)
}

pub async fn brand_icon(name: &str) -> Reply {
    let brand: String = name.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect();
    if brand.is_empty() {
        return Reply::empty(400);
    }
    let color = match brand.as_str() {
        "spotify" => "/1ED760",
        "youtubemusic" | "youtube" => "/FF0000",
        "soundcloud" => "/FF5500",
        "applemusic" => "/FA243C",
        "deezer" => "/A238FF",
        "yandexmusic" => "/FFCC00",
        "tiktok" => "/FFFFFF",
        "vk" => "/0077FF",
        "json" => "/7E7A8A",
        _ => "",
    };
    let file = THUMBNAILS_DIR.join(format!("brand_{brand}.svg"));
    let url = format!("https://cdn.simpleicons.org/{brand}{color}");
    let svg = match tokio::fs::read_to_string(&file).await {
        Ok(svg) => Some(svg),
        Err(_) => {
            let svg = Request::get(&url).timeout(6000).text().await.filter(|t| t.contains("<svg"));
            if let Some(svg) = &svg {
                let _ = tokio::fs::write(&file, svg).await;
            }
            svg
        }
    };
    match svg {
        Some(svg) => Reply::new(200, "image/svg+xml", svg).header("Cache-Control", "public, max-age=604800"),
        None => Reply::empty(302).header("Location", url),
    }
}

fn deep_walk(node: &Value, visit: &mut impl FnMut(&Value) -> bool) {
    match node {
        Value::Array(list) => list.iter().for_each(|v| deep_walk(v, visit)),
        Value::Object(map) => {
            if visit(node) {
                map.values().for_each(|v| deep_walk(v, visit));
            }
        }
        _ => {}
    }
}

fn itunes_art(url: &str) -> String {
    url.replacen("100x100", "600x600", 1)
}

async fn apple_album(id: &str) -> Option<Reply> {
    let data = itunes(&format!("https://itunes.apple.com/lookup?id={id}&entity=song")).await;
    let results = data.at("results").items();
    let album = results.iter().find(|r| r.at("wrapperType").text() == "collection")?;
    let tracks: Vec<Value> = results
        .iter()
        .filter(|r| r.at("wrapperType").text() == "track")
        .map(|t| {
            let art = itunes_art(&or_str(t.at("artworkUrl100"), album.at("artworkUrl100").text()));
            json!({
                "title": t.at("trackName").string_or_empty(),
                "artist": or_str(t.at("artistName"), album.at("artistName").text()),
                "duration": js::num(js::math_round(t.at("trackTimeMillis").number_or_zero() / 1000.0)),
                "thumbnail": art,
                "cover": art
            })
        })
        .collect();
    (!tracks.is_empty()).then(|| {
        Reply::ok(json!({
            "success": true,
            "name": or_str(album.at("collectionName"), "Album"),
            "cover": itunes_art(album.at("artworkUrl100").text()),
            "tracks": tracks
        }))
    })
}

fn apple_track(node: &Value) -> Option<Value> {
    let kind = node.at("type").text();
    let recording = node.at("@type").text() == "MusicRecording";
    let text = |v: &Value| js::trim(v.text()).to_string();
    let title = if node.at("title").is_string() {
        text(node.at("title"))
    } else if recording || kind == "songs" {
        text(node.at("name"))
    } else {
        String::new()
    };
    let artist = ["artistName", "artist", "byArtist.name"].iter().map(|p| node.at(p)).find(|v| v.is_string());
    let artist = artist.map(text).unwrap_or_default();
    let raw = node.first(&["durationInMillis", "duration", "duration_ms"]);
    let duration = if let Some(n) = raw.as_f64() {
        Some(js::math_round(if n > 1000.0 { n / 1000.0 } else { n }))
    } else {
        jre!(r"^PT(?:(\d+)M)?(?:(\d+)S)?").captures(raw.text()).map(|c| {
            c.str(1).parse().unwrap_or(0.0) * 60.0 + c.str(2).parse().unwrap_or(0.0)
        })
    };
    let known = matches!(node.at("contentDescriptor.kind").text(), "song" | "music-video")
        || matches!(kind, "songs" | "song" | "library-songs")
        || recording
        || duration.is_some_and(|d| d > 0.0)
        || node.at("audioTraits").truthy();
    if title.is_empty() || artist.is_empty() || !known {
        return None;
    }
    let art = node.first(&["artwork.dictionary.url", "artwork.url"]).text();
    let art = art.replacen("{w}x{h}bb.{f}", "600x600bb.jpg", 1).replacen("{w}x{h}", "600x600", 1);
    let mut track = json!({ "title": title, "artist": artist });
    if let Some(d) = duration {
        track["duration"] = js::num(d);
    }
    track["thumbnail"] = json!(art);
    track["cover"] = json!(art);
    Some(track)
}

pub async fn apple(input: &str) -> Reply {
    if let Some(id) = jre!(r"music\.apple\.com\/(?:[a-z]{2}\/)?album\/(?:[^/]+\/)?(\d+)", "i").group(input, 1) {
        if let Some(reply) = apple_album(&id).await {
            return reply;
        }
    }
    if !jre!(r"music\.apple\.com\/.*?(pl\.(?:u-)?[a-zA-Z0-9_-]+)", "i").test(input) {
        return Reply::fail(400, "Invalid Apple Music playlist URL");
    }
    let page = match html::fetch(input, 15_000).await {
        Ok(page) => page,
        Err(e) => {
            logger::log("error", &format!("Apple import failed: {input} {e}"));
            return if is_network(&e) { coded(504, "network") } else { coded(500, "unknown") };
        }
    };
    match page.status {
        404 => return coded(404, "not_found"),
        429 => return coded(429, "rate_limit"),
        401 | 403 => return coded(403, "private"),
        _ => {}
    }
    let body = &page.body;
    let script = |re: &js::JsRe| re.group(body, 1).and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let data = script(jre!(r#"<script\s+type=["']application\/json["']\s+id=["']serialized-server-data["'][^>]*>([\s\S]*?)<\/script>"#, "i"))
        .or_else(|| script(jre!(r#"<script\s+id=["']schema:music-playlist["']\s+type=["']application\/ld\+json["'][^>]*>([\s\S]*?)<\/script>"#, "i")));
    let Some(data) = data else {
        let private = jre!(r"private|sign\s*in|login", "i").test(body);
        return coded(403, if private { "private" } else { "restricted" });
    };
    let (mut name, mut cover, mut count) = (String::new(), String::new(), 0.0);
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    deep_walk(&data, &mut |node| {
        if name.is_empty() {
            let playlist = node.at("contentDescriptor.kind").text() == "playlist"
                || matches!(node.at("type").text(), "playlists" | "playlist");
            if playlist {
                name = node.first(&["title", "name", "attributes.name"]).text().to_string();
                let art = node.first(&["artwork.dictionary.url", "artwork.url"]).text();
                if !art.is_empty() {
                    cover = art.to_string();
                }
            } else if node.at("@type").text() == "MusicPlaylist" {
                name = node.at("name").text().to_string();
            }
        }
        if count == 0.0 {
            count = node.at("trackCount").as_f64().unwrap_or(0.0);
        }
        let Some(track) = apple_track(node) else { return true };
        let key = format!("{}___{}", track.at("title").text(), track.at("artist").text()).to_lowercase();
        if seen.insert(key) {
            tracks.push(track);
        }
        false
    });
    if name.is_empty() {
        let og = jre!(r#"<meta\s+property=["']og:title["']\s+content=["']([^"']*)["']"#, "i").group(body, 1);
        name = match og {
            Some(t) => js::trim(&jre!(r"\s*on Apple Music\s*$", "i").replace(&t, "")).to_string(),
            None => {
                let t = jre!(r"<title>([^<]*)<\/title>", "i").group(body, 1).unwrap_or_default();
                let t = jre!(r"\s*-\s*Playlist\s*-\s*Apple Music\s*$", "i").replace(&t, "");
                js::trim(&jre!(r"^[^\w\s]+").replace(&t, "")).to_string()
            }
        };
    }
    if tracks.is_empty() {
        return coded(403, "private");
    }
    let total = if count > 0.0 { count } else { tracks.len() as f64 };
    Reply::ok(json!({
        "success": true,
        "name": if name.is_empty() { "Apple Music Playlist" } else { &name },
        "cover": cover.replacen("{w}x{h}bb.{f}", "600x600bb.jpg", 1),
        "hasMore": total > tracks.len() as f64,
        "tracks": tracks,
        "total": js::num(total)
    }))
}

enum YandexLink {
    Playlist(String),
    Track(String),
    Album(String),
}

fn yandex_link(text: &str) -> Option<YandexLink> {
    use YandexLink::*;
    if let Some(c) = jre!(r"users\/([^/?#]+)\/playlists\/(\d+)", "i").captures(text) {
        return Some(Playlist(format!("/users/{}/playlists/{}", c.str(1), c.str(2))));
    }
    if let Some(id) = jre!(r"playlists\/((?:lk\.)?[a-f0-9-]{8,})", "i").group(text, 1) {
        return Some(Playlist(format!("/playlist/{id}")));
    }
    if let Some(c) = jre!(r"album\/(\d+)\/track\/(\d+)", "i").captures(text) {
        return Some(Track(format!("{}:{}", c.str(2), c.str(1))));
    }
    if let Some(id) = jre!(r"track\/(\d+)", "i").group(text, 1) {
        return Some(Track(id));
    }
    jre!(r"album\/(\d+)", "i").group(text, 1).map(Album)
}

async fn yandex_request(path: &str, form: Option<String>) -> Result<Response, String> {
    let url = format!("https://api.music.yandex.net{path}");
    let mut last = String::from("network");
    for attempt in 0..2 {
        let request = match &form {
            Some(body) => Request::post_form(&url, body.clone()),
            None => Request::get(&url),
        };
        let request = request
            .ua("Yandex-Music-API")
            .header("X-Yandex-Music-Client", "YandexMusicAndroid/24023231")
            .header("Accept", "application/json")
            .timeout(15_000);
        match request.send().await {
            Ok(res) if res.status() >= 500 && attempt == 0 => tokio::time::sleep(Duration::from_millis(400)).await,
            Ok(res) => return Ok(res),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn yandex_tracks(ids: &[String]) -> Result<Vec<Value>, String> {
    let mut found = Vec::new();
    for chunk in ids.chunks(100) {
        let res = yandex_request("/tracks", Some(format!("track-ids={}", encode_component(&chunk.join(","))))).await?;
        if res.ok() {
            let data = res.json().await.unwrap_or_default();
            found.extend(data.at("result").items().iter().filter(|t| !t.at("id").is_null()).cloned());
        }
    }
    Ok(found)
}

fn yandex_cover(uri: &str) -> String {
    let uri = uri.replacen("%%", "400x400", 1);
    if uri.is_empty() || streams::is_http(&uri) { uri } else { format!("https://{uri}") }
}

fn yandex_track(t: &Value) -> Option<Value> {
    let mut title = js::trim(&t.at("title").string_or_empty()).to_string();
    if title.is_empty() {
        return None;
    }
    let version = js::trim(t.at("version").text());
    if !version.is_empty() && !title.to_lowercase().contains(&version.to_lowercase()) {
        title = format!("{title} ({version})");
    }
    let names: Vec<&str> = t.at("artists").items().iter().map(|a| a.at("name").text()).filter(|n| !n.is_empty()).collect();
    let artist = if names.is_empty() { t.at("artist").text().to_string() } else { names.join(", ") };
    let mut cover = yandex_cover(t.first(&["ogImage", "coverUri", "albums.0.coverUri", "cover"]).text());
    if cover.is_empty() {
        cover = t.first(&["thumbnail", "image"]).string_or_empty();
    }
    let ms = t.at("durationMs").number_or_zero();
    let duration = if ms > 0.0 { ms / 1000.0 } else { t.at("duration").number_or_zero() };
    Some(json!({
        "title": title,
        "artist": artist,
        "album": t.at("albums.0.title").string_or_empty(),
        "duration": js::num(js::math_round(duration)),
        "cover": cover,
        "thumbnail": cover,
        "image": cover
    }))
}

fn yandex_failure(status: u16) -> Reply {
    match status {
        401 | 403 => coded(403, "private"),
        404 => coded(404, "not found"),
        429 => coded(429, "too many requests"),
        s => coded(s, "Failed to fetch from Yandex Music"),
    }
}

async fn yandex_load(link: YandexLink) -> Result<Reply, String> {
    let (name, cover, raw): (String, String, Vec<Value>) = match link {
        YandexLink::Playlist(path) => {
            let res = yandex_request(&path, None).await?;
            if !res.ok() {
                return Ok(yandex_failure(res.status()));
            }
            let data = res.json().await?;
            let r = if data.at("result").truthy() { data.at("result") } else { &data };
            let id_of = |i: &Value| i.at("id").string();
            let inline = |i: &Value| [i.at("track"), i].into_iter().find(|t| t.at("title").truthy()).cloned();
            let items = r.at("tracks").items();
            let missing: Vec<String> = items
                .iter()
                .filter(|i| inline(i).is_none() && !i.at("id").is_null())
                .map(|i| match i.at("albumId") {
                    Value::Null => id_of(i),
                    album => format!("{}:{}", id_of(i), album.string()),
                })
                .collect();
            let found: HashMap<String, Value> =
                yandex_tracks(&missing).await?.into_iter().map(|t| (id_of(&t), t)).collect();
            let raw = items.iter().map(|i| inline(i).or_else(|| found.get(&id_of(i)).cloned()).unwrap_or_default());
            let cover = yandex_cover(r.first(&["ogImage", "coverUrl", "cover.uri", "cover"]).text());
            (or_str(r.first(&["title", "name"]), "Yandex Music Playlist"), cover, raw.collect())
        }
        YandexLink::Album(id) => {
            let res = yandex_request(&format!("/albums/{id}/with-tracks"), None).await?;
            if !res.ok() {
                return Ok(yandex_failure(res.status()));
            }
            let data = res.json().await?;
            let r = data.at("result");
            let raw = r.at("volumes").items().iter().flat_map(|v| v.items()).map(|t| {
                let mut t = t.clone();
                if t.is_object() && !t.at("albums").truthy() {
                    t["albums"] = json!([{ "title": r.at("title"), "coverUri": r.at("coverUri") }]);
                }
                t
            });
            let cover = yandex_cover(r.first(&["ogImage", "coverUri"]).text());
            (or_str(r.at("title"), "Yandex Music Album"), cover, raw.collect())
        }
        YandexLink::Track(id) => {
            let raw = yandex_tracks(&[id]).await?;
            let first = raw.first().and_then(yandex_track).unwrap_or_default();
            (or_str(first.at("title"), "Yandex Music Track"), first.at("cover").string_or_empty(), raw)
        }
    };
    let tracks: Vec<Value> = raw.iter().filter_map(yandex_track).collect();
    if tracks.is_empty() {
        return Ok(yandex_failure(404));
    }
    let skipped = raw.len() - tracks.len();
    Ok(Reply::ok(json!({
        "success": true, "name": name, "cover": cover, "tracks": tracks, "total": raw.len(), "skipped": skipped
    })))
}

pub async fn yandex(input: &str) -> Reply {
    let Some(link) = yandex_link(js::trim(input)) else { return coded(400, "unsupported link") };
    yandex_load(link).await.unwrap_or_else(|e| {
        logger::log("error", &format!("Yandex import failed: {input} {e}"));
        if is_network(&e) { coded(504, "network") } else { coded(500, &e) }
    })
}

const SONGS_ONLY: &str = "EgWKAQIIAWoKEAMQBBAJEAoQBQ%3D%3D";
const LONG_FORM: &str = r"\b(?:hour|hours|mix|set|live\s+set|full\s+album)\b";

fn has_loop_words(t: &str) -> bool {
    jre!(r"\b(?:1\s*hour|one\s*hour|\d+\s*hours?|hour\s*loop|extended(?:\s+version|\s+mix)?|1\s*час|часовая(?:\s+версия)?|10\s*часов)\b", "i").test(t)
}

fn base_title(t: &str) -> String {
    let s = jre!(r"[\(\[\{][^\)\]\}]*\b(?:1\s*hour|one\s*hour|\d+\s*hours?|hour\s*loop|extended|1\s*час|часовая)\b[^\)\]\}]*[\)\]\}]", "gi")
        .replace_all(t, "");
    let s = jre!(r"\b(?:1\s*hour|one\s*hour|\d+\s*hours?|hour\s*loop|1\s*час|часовая\s+версия)\b", "gi").replace_all(&s, "");
    let s = js::trim(&jre!(r"\s+").replace_all(&s, " ")).to_string();
    if s.is_empty() { t.to_string() } else { s }
}

async fn shorten(track: &mut Value) {
    let title = track.at("title").text().to_string();
    let base = base_title(&title);
    let long = track.at("duration").number_or_zero() > 900.0;
    if jre!(LONG_FORM, "i").test(&base) || !(long || has_loop_words(&title)) {
        return;
    }
    let artist = track.at("artist").text();
    let unknown = artist.is_empty() || jre!(r"^unknown\s+artist$", "i").test(artist);
    let q = if unknown { base.clone() } else { format!("{artist} {base}") };
    let Ok(json) = youtube::ytm_search(&q, Some(SONGS_ONLY), 6000, 1).await else { return };
    let mut found: Vec<(String, f64, String)> = Vec::new();
    youtube::walk(&json, 20, &mut |node| {
        let Some(row) = node.get("musicResponsiveListItemRenderer") else { return true };
        let id = youtube::row_video_id(row);
        let name = youtube::runs_text(youtube::column_runs(row, 0));
        let runs = youtube::column_runs(row, 1).items();
        let duration = runs.iter().rev().map(|r| ytm_duration(r.at("text").text())).find(|d| *d > 0.0).unwrap_or(0.0);
        if looks_like_yt_id(&id) && !name.is_empty() && duration <= 900.0 && !has_loop_words(&name) {
            let thumb = ytm::thumb_or_default(row.at("thumbnail.musicThumbnailRenderer.thumbnail.thumbnails"), &id);
            found.push((id, duration, thumb));
        }
        false
    });
    let best = found.iter().find(|c| c.1 > 30.0 && c.1 <= 600.0).or(found.first());
    if let Some((id, duration, thumb)) = best {
        track["id"] = json!(id);
        track["title"] = json!(base);
        if *duration > 0.0 {
            track["duration"] = js::num(*duration);
        }
        track["thumbnail"] = json!(thumb);
        track["url"] = json!(youtube::watch_url(id));
        track["platform"] = json!("ytmusic");
    }
}

pub async fn youtube_playlist(list_id: &str, platform: &str) -> Value {
    let browse = if list_id.starts_with("VL") { list_id.to_string() } else { format!("VL{list_id}") };
    let mut json = None;
    if platform == "ytmusic" {
        let body = json!({ "context": youtube::remix_context("US"), "browseId": browse });
        json = youtube::ytm_browse(&body, 15_000).await.filter(|j| j.at("contents").truthy() || j.at("header").truthy());
    }
    if json.is_none() {
        let client = json!({ "clientName": "WEB", "clientVersion": "2.20250101.00.00", "hl": "en", "gl": "US" });
        let body = json!({ "context": { "client": client }, "browseId": browse });
        let url = "https://www.youtube.com/youtubei/v1/browse?prettyPrint=false";
        json = Request::post_json(url, &body).ua(youtube::UA_WEB).timeout(15_000).json().await;
    }
    let json = json.unwrap_or_default();
    let list = ytm::parse_playlist(&json);
    let header = json.at("header");
    let micro = json.at("microformat.microformatDataRenderer");
    let names = [
        text_of(micro.at("title")),
        text_of(header.at("musicResponsiveHeaderRenderer.title")),
        text_of(header.at("musicDetailHeaderRenderer.title")),
        text_of(header.at("playlistHeaderRenderer.title")),
        list.name,
    ];
    let hero = header.at("playlistHeaderRenderer.playlistHeaderBannerRenderer.heroImage.thumbnails");
    let covers = [ytm::thumb(hero, 544), list.cover, ytm::thumb(micro.at("thumbnail.thumbnails"), 544)];
    let first = |all: &[String]| all.iter().find(|s| !s.is_empty()).cloned();
    let mut tracks = list.tracks;
    let odd = tracks.iter_mut().filter(|t| {
        t.at("duration").number_or_zero() > 900.0 || has_loop_words(t.at("title").text())
    });
    join_all(odd.take(12).map(shorten)).await;
    tracks.retain(|t| {
        t.at("duration").number_or_zero() <= 900.0 || jre!(LONG_FORM, "i").test(&base_title(t.at("title").text()))
    });
    for t in &mut tracks {
        if platform != "ytmusic" && !t.at("url").text().is_empty() {
            t["platform"] = json!("youtube");
        }
    }
    json!({
        "name": first(&names).unwrap_or_else(|| "YouTube Playlist".into()),
        "cover": first(&covers).unwrap_or_default(),
        "tracks": tracks
    })
}

fn deezer_track(t: &Value, cover: &str) -> Value {
    json!({
        "id": t.at("id").string(),
        "title": t.at("title").string_or_empty(),
        "artist": t.at("artist.name").string_or_empty(),
        "duration": js::num(t.at("duration").number_or_zero()),
        "thumbnail": cover,
        "url": t.at("link").string_or_empty(),
        "platform": "deezer",
        "isExplicit": t.at("explicit_lyrics").truthy()
    })
}

async fn deezer(path: &str) -> Reply {
    let caps = jre!(r"\/(playlist|album|track)\/(\d+)(?:\/|$)", "i").captures(path);
    let Some((kind, id)) = caps.map(|c| (c.str(1).to_lowercase(), c.str(2).to_string())) else {
        return Reply::fail(400, "Unsupported Deezer link");
    };
    let art = |t: &Value| t.first(&["album.cover_xl", "album.cover_big", "album.cover"]).string_or_empty();
    let data = itunes(&format!("https://api.deezer.com/{kind}/{id}")).await;
    let failed = |message: &str| {
        logger::log("error", &format!("Deezer playlist import failed: {message}"));
        Reply::fail(502, message)
    };
    if !data.at("id").truthy() || data.at("error").truthy() {
        return failed(if kind == "track" { "Deezer track was not found" } else { "Deezer playlist was not found" });
    }
    if kind == "track" {
        let cover = art(&data);
        return Reply::ok(json!({
            "success": true,
            "name": or_str(data.at("title"), "Deezer Track"),
            "cover": cover,
            "tracks": [deezer_track(&data, &cover)]
        }));
    }
    let mut items = data.at("tracks.data").items().to_vec();
    let mut next = data.at("tracks.next").text().to_string();
    for _ in 0..100 {
        if next.is_empty() {
            break;
        }
        let page = itunes(&next).await;
        items.extend_from_slice(page.at("data").items());
        next = page.at("next").text().to_string();
    }
    let tracks: Vec<Value> = items
        .iter()
        .filter(|t| t.at("id").truthy() && t.at("title").truthy() && t.at("artist.name").truthy())
        .map(|t| deezer_track(t, &art(t)))
        .collect();
    if tracks.is_empty() {
        return failed("No tracks found in this Deezer playlist");
    }
    Reply::ok(json!({
        "success": true,
        "name": or_str(data.at("title"), "Deezer Playlist"),
        "cover": data.first(&["picture_xl", "picture_big", "picture"]).string_or_empty(),
        "tracks": tracks
    }))
}

fn sc_track(t: &Value) -> Option<Value> {
    if !t.at("id").truthy() || !t.at("title").truthy() {
        return None;
    }
    let by = or_str(t.first(&["user.username", "user.name"]), "unknown artist");
    let (title, artist) = split_title(t.at("title").text(), &by);
    Some(json!({
        "id": t.at("id").string(),
        "title": title,
        "artist": artist,
        "duration": js::num(js::math_round(t.first(&["duration", "full_duration"]).number_or_zero() / 1000.0)),
        "thumbnail": t.first(&["artwork_url", "user.avatar_url"]).string_or_empty(),
        "url": t.at("permalink_url").string_or_empty(),
        "platform": "soundcloud",
        "isCached": false
    }))
}

async fn sc_get(url: impl Fn(&str) -> String) -> Option<Value> {
    for force in [false, true] {
        let cid = soundcloud::client_id(force).await;
        let res = Request::get(url(&cid)).ua("Mozilla/5.0").timeout(15_000).send().await.ok()?;
        if !matches!(res.status(), 401 | 403) {
            return if res.ok() { res.json().await.ok() } else { None };
        }
    }
    None
}

async fn sc_hydration(url: &str) -> Vec<Value> {
    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/131.0.0.0 Safari/537.36";
    let page = Request::get(url).ua(ua).timeout(15_000).text().await.unwrap_or_default();
    let raw = jre!(r"window\.__sc_hydration\s*=\s*(\[[\s\S]*?\]);\s*<\/script>").group(&page, 1).unwrap_or_default();
    serde_json::from_str(&raw).unwrap_or_default()
}

fn hydrated(list: &[Value], kind: &str) -> Option<Value> {
    list.iter().find(|x| x.at("hydratable").text() == kind).map(|x| x.at("data").clone()).filter(Js::truthy)
}

async fn sc_likes(url: &str) -> Option<Reply> {
    let mut user = hydrated(&sc_hydration(url).await, "user");
    if user.is_none() {
        let clean = jre!(r"\/likes\/?(?:[?#].*)?$", "i").replace(url, "");
        let clean = encode_component(&clean);
        user = sc_get(|cid| format!("https://api-v2.soundcloud.com/resolve?url={clean}&client_id={cid}")).await;
    }
    let user = user?;
    let id = or_str(user.at("id"), user.at("urn").text().rsplit(':').next().unwrap_or(""));
    if id.is_empty() {
        return None;
    }
    let mut next = format!("https://api-v2.soundcloud.com/users/{id}/likes?limit=200");
    let mut tracks = Vec::new();
    for _ in 0..25 {
        let base = jre!(r"&?client_id=[^&]+").replace(&next, "");
        let Some(page) = sc_get(|cid| format!("{base}&client_id={cid}")).await else { break };
        let items = page.at("collection").items().iter();
        tracks.extend(items.filter_map(|i| sc_track(if i.at("track").truthy() { i.at("track") } else { i })));
        next = page.at("next_href").text().to_string();
        if next.is_empty() {
            break;
        }
    }
    Some(Reply::ok(json!({
        "success": true,
        "name": format!("{} - Likes", or_str(user.first(&["username", "name"]), "User")),
        "cover": user.first(&["avatar_url", "visuals.visuals.0.visual_url"]).string_or_empty(),
        "tracks": tracks
    })))
}

async fn sc_set(url: &str) -> Option<Reply> {
    let secret = jre!(r"\/(s-[a-zA-Z0-9_-]+)").group(url, 1).map(|s| format!("&secret_token={s}")).unwrap_or_default();
    let list = sc_hydration(url).await;
    let mut playlist = hydrated(&list, "playlist").or_else(|| {
        let data = list.iter().map(|x| x.at("data"));
        data.into_iter().find(|d| d.at("kind").text() == "playlist" || d.at("tracks").is_array()).cloned()
    });
    if playlist.is_none() {
        let target = encode_component(url);
        playlist =
            sc_get(|cid| format!("https://api-v2.soundcloud.com/resolve?url={target}&client_id={cid}{secret}")).await;
    }
    let playlist = playlist?;
    let items = playlist.at("tracks").items();
    let missing: Vec<String> = items.iter().filter(|t| !t.at("title").truthy()).map(|t| t.at("id").string()).collect();
    let mut known: HashMap<String, Value> = HashMap::new();
    for chunk in missing.chunks(50) {
        let ids = chunk.join(",");
        let url = |cid: &str| format!("https://api-v2.soundcloud.com/tracks?ids={ids}&client_id={cid}{secret}");
        let page = sc_get(url).await.unwrap_or_default();
        known.extend(page.items().iter().map(|t| (t.at("id").string(), t.clone())));
    }
    let tracks: Vec<Value> =
        items.iter().filter_map(|t| sc_track(known.get(&t.at("id").string()).unwrap_or(t))).collect();
    (!tracks.is_empty()).then(|| {
        Reply::ok(json!({
            "success": true,
            "name": or_str(playlist.at("title"), "SoundCloud Playlist"),
            "cover": playlist.at("artwork_url").string_or_empty(),
            "tracks": tracks
        }))
    })
}

fn ytdlp_track(item: &Value, youtube_link: bool, platform: &str) -> Option<Value> {
    let id = Some(item.at("id")).filter(|i| i.truthy())?.string();
    if matches!(item.at("title").text(), "[Private video]" | "[Deleted video]") {
        return None;
    }
    let url =
        if youtube_link { youtube::watch_url(&id) } else { item.first(&["webpage_url", "url"]).string_or_empty() };
    if url.is_empty() {
        return None;
    }
    let artists: Vec<&str> = item.at("artists").items().iter().map(Js::text).collect();
    let by = [
        item.at("artist").string_or_empty(),
        artists.join(", "),
        item.first(&["creator", "channel", "uploader", "album_artist"]).string_or_empty(),
    ];
    let by = by.iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
    let (title, artist) = split_title(item.first(&["title", "track", "fulltitle", "name"]).text(), &by);
    let thumbs = item.at("thumbnails");
    let mut thumbnail = if youtube_link {
        ytm::thumb(thumbs, 544)
    } else {
        let list = thumbs.items();
        let best = list.iter().find(|t| matches!(t.at("id").text(), "t500x500" | "large" | "crop" | "original"));
        best.or(list.last()).map(|t| t.at("url").string_or_empty()).unwrap_or_default()
    };
    if thumbnail.is_empty() {
        thumbnail = if youtube_link {
            Some(ytm::upgrade_thumb(item.at("thumbnail").text(), 544))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| youtube::yt_thumb(&id))
        } else {
            item.first(&["thumbnail", "artwork_url", "avatar_url"]).string_or_empty()
        };
    }
    Some(json!({
        "id": id,
        "title": title,
        "artist": artist,
        "duration": js::num(js::math_round(item.at("duration").number_or_zero())),
        "thumbnail": thumbnail,
        "url": url,
        "platform": platform,
        "isCached": false
    }))
}

fn entries(data: &Value) -> Vec<Value> {
    if data.at("entries").is_array() { data.at("entries").items().to_vec() } else { vec![data.clone()] }
}

async fn dump_json(args: &[String], timeout_ms: u64) -> Result<Value, String> {
    let raw = ytdlp::run(args, timeout_ms, ytdlp::Options::default()).await?;
    serde_json::from_str(&raw).map_err(|e| e.to_string())
}

async fn via_ytdlp(target: &str, youtube_link: bool, platform: &str) -> Result<Reply, String> {
    let base = ["--dump-single-json", "--ignore-errors", "--no-warnings", "--no-check-certificates", "--playlist-end", "5000"];
    let mut args = strings(&base);
    if youtube_link {
        args.extend(["--extractor-args".into(), extractor_args()]);
    }
    args.push(target.to_string());
    let mut flat = args.clone();
    if youtube_link {
        flat.insert(0, "--flat-playlist".into());
    }
    let mut data = dump_json(&flat, 60_000).await?;
    let mut items = entries(&data);
    if youtube_link && items.first().is_some_and(|i| !i.at("title").truthy()) {
        data = dump_json(&args, 60_000).await?;
        items = entries(&data);
    }
    let tracks: Vec<Value> = items.iter().filter_map(|i| ytdlp_track(i, youtube_link, platform)).collect();
    if tracks.is_empty() {
        return Err("No tracks found".into());
    }
    let last = data.at("thumbnails").items().last().map(|t| or_str(t.at("url"), t.text())).unwrap_or_default();
    let single = if tracks.len() == 1 { tracks[0].at("thumbnail").text() } else { "" };
    let named = data.first(&["coverUrl", "ogImage"]).string_or_empty();
    let thumb = or_str(data.at("thumbnail.url"), data.at("thumbnail").text());
    let cover = [named.as_str(), &last, &thumb, single].into_iter().find(|s| !s.is_empty()).unwrap_or("");
    Ok(Reply::ok(json!({
        "success": true, "name": or_str(data.at("title"), "Imported playlist"), "cover": cover, "tracks": tracks
    })))
}

pub async fn playlist(input: &str) -> Reply {
    let mut input = input.to_string();
    let short = ["on.soundcloud.com", "soundcloud.app.goo.gl", "link.deezer.com", "deezer.page.link", "vm.tiktok.com", "vt.tiktok.com", "spotify.link"];
    if short.iter().any(|s| input.contains(s)) {
        if let Ok(res) = Request::get(&input).ua("Mozilla/5.0").timeout(15_000).send().await {
            input = res.url().to_string();
        }
    }
    let Ok(mut parsed) = Url::parse(&input) else { return Reply::fail(400, "Unsupported link") };
    let host = parsed.host_str().unwrap_or("").to_lowercase();
    let on = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if on("spotify.com") || input.starts_with("spotify:") {
        return spotify::import(&input).await;
    }
    if on("music.apple.com") {
        return apple(&input).await;
    }
    if host.starts_with("music.yandex.") {
        return yandex(&input).await;
    }
    if on("tiktok.com") {
        return tiktok(&input).await;
    }
    if on("vk.com") || on("vk.ru") {
        return vk("", &input, "").await;
    }
    if on("deezer.com") || host == "deezer.page.link" {
        return deezer(parsed.path()).await;
    }
    let is_sc = on("soundcloud.com");
    let is_yt = on("youtube.com") || host == "youtu.be";
    if !is_sc && !is_yt {
        return Reply::fail(400, "Unsupported link");
    }
    if is_sc && !input.contains("/s-") {
        let keep: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(k, _)| k != "si" && !k.to_lowercase().starts_with("utm_"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        parsed.set_query(None);
        if !keep.is_empty() {
            parsed.query_pairs_mut().extend_pairs(keep);
        }
        input = parsed.to_string();
    }
    if is_sc && jre!(r"\/likes\/?(?:[?#]|$)", "i").test(&input) {
        if let Some(reply) = sc_likes(&input).await {
            return reply;
        }
    }
    if is_sc && input.contains("/sets/") {
        if let Some(reply) = sc_set(&input).await {
            return reply;
        }
    }
    let platform = if is_sc { "soundcloud" } else if host == "music.youtube.com" { "ytmusic" } else { "youtube" };
    let list_id = if is_yt { youtube::param(&parsed, "list") } else { String::new() };
    let target = if list_id.is_empty() {
        input.clone()
    } else {
        format!("https://www.youtube.com/playlist?list={}", encode_component(&list_id))
    };
    let error = match via_ytdlp(&target, is_yt, platform).await {
        Ok(reply) => return reply,
        Err(e) => e,
    };
    if !list_id.is_empty() {
        let mut found = youtube_playlist(&list_id, platform).await;
        if !found.at("tracks").items().is_empty() {
            found["success"] = json!(true);
            return Reply::ok(found);
        }
    }
    if error == "No tracks found" {
        return Reply::fail(200, error);
    }
    logger::log("error", &format!("Playlist import failed: {input} {error}"));
    Reply::fail(500, error)
}

struct Sound {
    id: String,
    title: String,
    artist: String,
    duration: f64,
    cover: String,
}

impl Sound {
    fn new(raw_id: &Value, input: &str, title: &str, fallback: &str, artist: String, duration: f64, cover: String) -> Self {
        let id = or_str(raw_id, &hex(&Md5::digest(input.as_bytes()))[..12]);
        let id = jre!("[^a-zA-Z0-9_-]").replace_all(&format!("tt_{id}"), "");
        let title = jre!(r"#[^\s#]+").replace_all(title, "");
        let title = js::trim(&jre!(r"\s+").replace_all(&title, " ")).to_string();
        let title = if title.is_empty() { fallback.to_string() } else { title };
        Self { id, title, artist, duration, cover }
    }

    fn save(&self) {
        let fields = json!({
            "id": self.id, "title": self.title, "artist": self.artist, "duration": js::num(self.duration),
            "thumbnail": self.cover, "platform": "tiktok"
        });
        save_track_meta(&self.id, fields);
    }

    fn reply(&self) -> Reply {
        let url = format!("http://127.0.0.1:{}/api/local-track?id={}", super::active_port(), encode_component(&self.id));
        Reply::ok(json!({
            "success": true,
            "name": self.title,
            "cover": self.cover,
            "tracks": [{
                "id": self.id, "title": self.title, "artist": self.artist, "duration": js::num(self.duration),
                "thumbnail": self.cover, "cover": self.cover, "isCached": true, "isTikTok": true,
                "staticAudio": true, "url": url, "platform": "tiktok"
            }]
        }))
    }
}

async fn tiktok_direct(input: &str) -> Option<Reply> {
    let data = get_json(&format!("https://www.tikwm.com/api/?url={}", encode_component(input)), 6000).await?;
    let d = data.at("data");
    if data.at("code").as_i64() != Some(0) || !d.truthy() {
        return None;
    }
    let m = d.at("music_info");
    let name = m.at("title").text();
    let original = m.at("original").truthy()
        || name.is_empty()
        || jre!(r"original sound|оригинальный звук|звук\s*-", "i").test(name);
    let raw = if original { or_str(d.at("title"), or_str(m.at("title"), "TikTok Sound")) } else { name.to_string() };
    let artist = if !original && m.at("author").truthy() {
        m.at("author").string()
    } else {
        or_str(d.first(&["author.nickname", "author.unique_id"]), or_str(m.at("author"), "TikTok"))
    };
    let cover = or_str(m.at("cover"), d.first(&["origin_cover", "cover"]).string_or_empty());
    let audio = or_str(m.at("play"), d.first(&["play", "wmplay"]).string_or_empty());
    let duration = or_num(m.at("duration"), d.at("duration").number_or_zero()).number();
    let id = if d.at("id").truthy() { d.at("id") } else { m.at("id") };
    let sound = Sound::new(id, input, &raw, &or_str(m.at("title"), "TikTok Audio"), artist, duration, cover);
    let res = Request::get(audio).ua("Mozilla/5.0").timeout(10_000).send().await.ok().filter(Response::ok)?;
    let bytes = res.bytes().await.ok().filter(|b| b.len() > 1000)?;
    let file = format!("{}.mp3", sound.id);
    tokio::fs::write(CACHE_DIR.join(&file), &bytes).await.ok()?;
    let _ = tokio::fs::write(LIBRARY_DIR.join(&file), &bytes).await;
    sound.save();
    Some(sound.reply())
}

pub async fn tiktok(input: &str) -> Reply {
    let url = js::trim(input);
    if url.is_empty() {
        return Reply::fail(400, "Missing TikTok URL");
    }
    if let Some(reply) = tiktok_direct(url).await {
        return reply;
    }
    let info = match dump_json(&strings(&["--no-playlist", "--dump-single-json", "--no-warnings", url]), 12_000).await {
        Ok(info) => info,
        Err(e) => {
            logger::log("error", &format!("TikTok import failed: {url} {e}"));
            return Reply::fail(500, e);
        }
    };
    let title = or_str(info.first(&["track", "title"]), "TikTok Sound");
    let artist = or_str(info.first(&["artist", "uploader", "creator"]), "TikTok");
    let duration = js::math_round(info.at("duration").number_or_zero());
    let cover = info.at("thumbnail").string_or_empty();
    let sound = Sound::new(info.at("id"), url, &title, "TikTok Audio", js::trim(&artist).into(), duration, cover);
    let meta = json!({
        "title": sound.title, "artist": sound.artist, "duration": js::num(sound.duration), "thumbnail": sound.cover
    });
    streams::download_to_cache(url, &sound.id, "tiktok", &meta).await;
    if let Some(file) = find_cached(&sound.id) {
        let ext = file.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let _ = tokio::fs::copy(&file, LIBRARY_DIR.join(format!("{}.{ext}", sound.id))).await;
    }
    sound.save();
    sound.reply()
}

fn vk_text(text: &str) -> Vec<Value> {
    let is_time = |l: &str| jre!(r"^\d{1,2}:\d{2}$").test(l);
    let lines: Vec<&str> = text
        .lines()
        .map(js::trim)
        .filter(|l| {
            !l.is_empty()
                && !jre!(r"^(?:мне нравится|слушать всё|слушать все|перемешать|плейлист|[eе]|\d+)$", "i").test(l)
        })
        .collect();
    let track = |title: &str, artist: &str, time: &str| {
        json!({ "title": title, "artist": artist, "duration": js::num(duration_seconds(time)) })
    };
    let single: Vec<Value> = lines
        .iter()
        .filter(|l| !is_time(l))
        .filter_map(|l| {
            let c = jre!(r"^(\d+[\.\)]\s*)?([^-–—\t]+?)\s*(?:[-–—]|\t)\s*(.+?)(?:\s*[\(\[]?(\d{1,2}:\d{2})[\)\]]?)?$").captures(l)?;
            let (artist, title) = (js::trim(c.str(2)), js::trim(c.str(3)));
            let fits = !artist.is_empty() && !title.is_empty() && js::len(artist) < 100 && js::len(title) < 150;
            fits.then(|| track(title, artist, c.str(4)))
        })
        .collect();
    let multi: Vec<Value> = lines
        .windows(3)
        .filter(|w| is_time(w[2]) && !is_time(w[0]) && !is_time(w[1]))
        .map(|w| track(w[0], w[1], w[2]))
        .collect();
    if multi.len() > single.len() { multi } else { single }
}

async fn vk_enrich(items: &[Value]) -> Vec<Value> {
    let items = &items[..items.len().min(100)];
    let mut out = Vec::with_capacity(items.len());
    for (b, batch) in items.chunks(6).enumerate() {
        let found = join_all(batch.iter().enumerate().map(|(i, item)| async move {
            let (title, artist) = (item.at("title").text(), item.at("artist").text());
            let options = SearchOptions { limit: 1, timeout_ms: 6000, retries: 1, fallback: true };
            let hits = youtube::music_search(&format!("{artist} - {title}"), options).await;
            let duration = or_num(item.at("duration"), 180.0);
            let Some(hit) = hits.first() else {
                let thumb = item.at("thumbnail").string_or_empty();
                return json!({
                    "id": format!("vk_{}", b * 6 + i), "title": title, "artist": artist, "duration": duration,
                    "thumbnail": thumb, "cover": thumb,
                    "searchQuery": js::trim(&format!("{artist} {title}")), "platform": "ytmusic"
                });
            };
            let thumb = hit.first(&["thumbnail", "cover"]).string_or_empty();
            let thumb = jre!(r#"=w\d+-h\d+[^"]*"#).replace(&thumb, "=w600-h600-l90-rj");
            let id = hit.at("id").string();
            json!({
                "id": id, "title": or_str(hit.at("title"), title), "artist": or_str(hit.at("artist"), artist),
                "album": hit.at("album").string_or_empty(), "duration": or_num(hit.at("duration"), duration.number()),
                "thumbnail": thumb, "cover": thumb,
                "url": or_str(hit.at("url"), youtube::watch_url(&id)), "platform": "ytmusic"
            })
        }));
        out.extend(found.await);
    }
    out
}

fn vk_page(page: &str, tracks: &mut Vec<Value>) {
    let seen = Mutex::new(HashSet::new());
    let mut add = |title: String, artist: String, duration: f64| {
        let key = format!("{artist} - {title}").to_lowercase();
        if !title.is_empty() && !artist.is_empty() && lock(&seen).insert(key) {
            tracks.push(json!({ "title": title, "artist": artist, "duration": js::num(duration) }));
        }
    };
    for c in jre!(r#"data-audio\s*=\s*(?:"([^"]*)"|'([^']*)')"#, "gi").all(page) {
        let raw = html::decode(if c.str(1).is_empty() { c.str(2) } else { c.str(1) });
        let row: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
        if row.len() >= 5 {
            let text = |i: usize| html::strip_tags(&row[i].string_or_empty());
            add(text(3), text(4), row.get(5).map_or(0.0, Js::number_or_zero));
        }
    }
    let marks: Vec<usize> = jre!(r#"class="[^"]*(?:audio_row__performer_title|audio_row)[^"]*""#, "gi")
        .all(page)
        .iter()
        .filter_map(|c| c.span(0))
        .map(|s| s.0)
        .collect();
    for (i, start) in marks.iter().enumerate() {
        let row = &page[*start..marks.get(i + 1).copied().unwrap_or(page.len())];
        let artist = jre!(r#"class="[^"]*audio_row__performers?[^"]*"[^>]*>([\s\S]*?)<\/(?:div|span|a)>"#, "i").group(row, 1);
        let title = jre!(r#"class="[^"]*(?:audio_row__title_inner|audio_row__title|ai_title)[^"]*"[^>]*>([\s\S]*?)<\/(?:div|span|a)>"#, "i").group(row, 1);
        let time = jre!(r#"class="[^"]*(?:audio_row__duration|ai_dur)[^"]*"[^>]*>([^<]+)<\/(?:div|span|a)>"#, "i").group(row, 1);
        if let (Some(artist), Some(title)) = (artist, title) {
            let duration = time.map_or(0.0, |t| duration_seconds(js::trim(&t)));
            add(html::strip_tags(&title), html::strip_tags(&artist), duration);
        }
    }
}

pub async fn vk(text: &str, url: &str, name: &str) -> Reply {
    let mut name = if name.is_empty() { "VK Music".to_string() } else { name.to_string() };
    let (text, url) = (js::trim(text), js::trim(url));
    let mut cover = String::new();
    let mut tracks = vk_text(text);
    if !text.is_empty() {
        if tracks.is_empty() {
            return Reply::fail(400, "Could not parse any tracks from pasted text");
        }
    } else if url.is_empty() {
        return Reply::fail(400, "Neither url nor text was provided");
    } else {
        let page = html::fetch(url, 10_000).await.unwrap_or_default().body;
        if let Some(title) = jre!(r"<title>([^<]+)<\/title>", "i").group(&page, 1) {
            let title = jre!(r"\s*\|\s*(?:VK|ВКонтакте).*$", "i").replace(&title, "");
            if !js::trim(&title).is_empty() {
                name = js::trim(&title).to_string();
            }
        }
        cover = jre!(r#"<meta\s+property="og:image"\s+content="([^"]+)""#, "i")
            .group(&page, 1)
            .or_else(|| jre!(r#"class="[^"]*audio_pl_snippet__cover[^"]*"[^>]*style="[^"]*background-image:\s*url\('?([^'\)]+)'?\)"#, "i").group(&page, 1))
            .unwrap_or_default();
        vk_page(&page, &mut tracks);
        if tracks.is_empty() {
            let args = strings(&["--flat-playlist", "--dump-single-json", url]);
            let data = dump_json(&args, 30_000).await.unwrap_or_default();
            if name == "VK Music" {
                name = or_str(data.at("title"), name);
            }
            if cover.is_empty() {
                cover = data.at("thumbnail").string_or_empty();
            }
            for item in entries(&data) {
                let by = item.first(&["artist", "uploader", "creator"]).text();
                let (title, artist) = split_title(item.first(&["title", "track"]).text(), by);
                if title != "untitled" {
                    tracks.push(json!({
                        "title": title, "artist": artist,
                        "duration": js::num(js::math_round(item.at("duration").number_or_zero())),
                        "thumbnail": item.at("thumbnail").string_or_empty()
                    }));
                }
            }
        }
        if tracks.is_empty() {
            return Reply::fail(404, "No tracks found in VK link");
        }
    }
    let tracks = vk_enrich(&tracks).await;
    if cover.is_empty() {
        cover = tracks.first().map(|t| t.at("cover").string_or_empty()).unwrap_or_default();
    }
    Reply::ok(json!({ "success": true, "name": name, "cover": cover, "tracks": tracks }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_lines() {
        let one = vk_text("1. Artist - Song (3:05)\nOther — Tune");
        assert_eq!(one.len(), 2);
        assert_eq!(one[0], json!({ "title": "Song", "artist": "Artist", "duration": 185 }));
        let many = vk_text("Song\nArtist\n3:05\nTune\nOther\n2:00");
        assert_eq!(many.len(), 2);
        assert_eq!(many[1].at("artist").text(), "Other");
    }

    #[test]
    fn vk_markup() {
        let page = r#"<div data-audio="[1,2,&quot;&quot;,&quot;T &amp;amp; U&quot;,&quot;A&quot;,60]"></div>
            <div class="audio_row__performers"><a>B</a></div>
            <div class="ai_title">C</div><div class="ai_dur">1:01</div>"#;
        let mut tracks = Vec::new();
        vk_page(page, &mut tracks);
        assert_eq!(tracks[0], json!({ "title": "T & U", "artist": "A", "duration": 60 }));
        assert_eq!(tracks[1].at("duration").as_i64(), Some(61));
    }

    #[test]
    fn yandex_links() {
        assert!(matches!(yandex_link("https://music.yandex.ru/album/1/track/2"), Some(YandexLink::Track(t)) if t == "2:1"));
        assert!(matches!(yandex_link("https://music.yandex.ru/users/a/playlists/3"), Some(YandexLink::Playlist(p)) if p == "/users/a/playlists/3"));
        assert!(yandex_link("https://music.yandex.ru/").is_none());
    }

    #[test]
    fn loop_titles() {
        assert!(has_loop_words("Song 1 hour"));
        assert_eq!(base_title("Song (1 hour loop)"), "Song");
    }
}
