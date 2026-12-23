use super::html;
use super::words::{self, Line, Timed};
use super::youtube::or_str;
use crate::cache::lock;
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::{get_json_with, Request};
use crate::process;
use base64::prelude::{Engine, BASE64_STANDARD};
use flate2::read::ZlibDecoder;
use futures_util::future::join_all;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::Read;
use std::sync::Mutex;
use std::time::Duration;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";
const CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Clone, Default, Debug)]
pub struct Found {
    pub synced: String,
    pub plain: String,
    pub instrumental: bool,
}

impl Found {
    pub fn new(synced: &Value, plain: &Value) -> Option<Self> {
        let found = Self { synced: synced.string_or_empty(), plain: plain.string_or_empty(), instrumental: false };
        (!found.best().is_empty()).then_some(found)
    }

    pub fn best(&self) -> &str {
        if self.synced.is_empty() { &self.plain } else { &self.synced }
    }
}

pub fn has_times(text: &str) -> bool {
    jre!(r"\[\d{2}:\d{2}").test(text)
}

pub fn provider_name(raw: &str) -> String {
    let v = js::trim(&raw.to_lowercase()).to_string();
    let has = |s: &str| v.contains(s);
    let name = match v.as_str() {
        "" | "auto" | "ttml" => "",
        "amll" | "amll-ttml" => "apple-music",
        _ if has("apple") => "apple-music",
        "mxm" | "richsync" => "musixmatch",
        _ if has("musixmatch") => "musixmatch",
        _ if has("lyricsplus") || has("lyrics-plus") || v == "kpoe" => "lyricsplus",
        _ if has("lrclib") || v == "lrc" => "lrclib",
        _ if has("netease") || v == "ncm" || v == "yrc" => "netease",
        _ if has("genius") => "genius",
        _ if has("qq") || v == "qrc" => "qqmusic",
        _ if has("kugou") || v == "krc" => "kugou",
        _ if has("spotify") => "spotify",
        "custom" | "local" => "local",
        other => other,
    };
    name.to_string()
}

fn tidy(s: &str) -> String {
    let s = jre!(r"[^\w\s\u0400-\u04FF]", "gi").replace_all(s, " ");
    js::trim(&jre!(r"\s+").replace_all(&s, " ")).to_string()
}

pub fn clean_names(title: &str, artist: &str) -> (String, String) {
    let brackets = jre!(r"\[.*?\]|\(.*?\)");
    let t = brackets.replace_all(title, "");
    let t = jre!(r"official\s*(music)?\s*video|official\s*audio|lyrics|hd|4k|remastered|visualizer|clip\s*officiel|video\s*clip", "gi").replace_all(&t, "");
    let t = jre!(r"ft\.?|feat\.?", "gi").replace_all(&t, "");
    let a = brackets.replace_all(artist, "");
    let a = jre!(r"- topic|vevo|records|official", "gi").replace_all(&a, "");
    (tidy(&t), tidy(&a))
}

pub fn is_instrumental(title: &str, artist: &str) -> bool {
    jre!(r"\b(?:instrumental|breakcore|type\s+beat|backing\s+track|minus\s+one|minusovka|минусовка|karaoke\s+version|karaoke\s+mix)\b", "i")
        .test(&format!("{title} {artist}"))
}

fn meta(s: &str) -> String {
    let s = jre!(r"\s*-\s*topic$", "i").replace(&s.to_lowercase(), "");
    let s = jre!(r"\s*[\(\[][^)\]]*(?:official\s*(?:music\s*)?(?:audio|video)|lyric\s*video|lyrics?|visualizer|hd|hq|4k)[^)\]]*[\)\]]", "gi").replace_all(&s, "");
    js::trim(&jre!(r"[^\p{L}\p{N}]+").replace_all(&s, " ")).to_string()
}

fn strict(title: &str, artist: &str, other_title: &str, other_artist: &str) -> bool {
    let (t, a) = (meta(title), meta(artist));
    !is_instrumental(title, artist)
        && !is_instrumental(other_title, other_artist)
        && !t.is_empty()
        && !a.is_empty()
        && t == meta(other_title)
        && a == meta(other_artist)
}

fn loose(title: &str, artist: &str, other_title: &str, other_artist: &str) -> bool {
    if is_instrumental(title, artist) || is_instrumental(other_title, other_artist) {
        return false;
    }
    let near = |a: &str, b: &str| a.contains(b) || b.contains(a);
    let (t1, t2, a1, a2) = (meta(title), meta(other_title), meta(artist), meta(other_artist));
    !t1.is_empty() && !t2.is_empty() && near(&t1, &t2) && (a1.is_empty() || a2.is_empty() || near(&a1, &a2))
}

async fn get(url: &str, timeout_ms: u64, referer: &str) -> Option<Value> {
    let mut request = Request::get(url).ua(UA).timeout(timeout_ms);
    if !referer.is_empty() {
        request = request.header("Referer", referer);
    }
    request.json().await
}

pub async fn lrclib(title: &str, artist: &str) -> Option<Found> {
    let blank = Found { instrumental: true, ..Found::default() };
    if is_instrumental(title, artist) {
        return Some(blank);
    }
    let (t, a) = clean_names(title, artist);
    let ok = |v: &Value| {
        let name = v.first(&["trackName", "title", "name"]).text();
        strict(title, artist, name, v.first(&["artistName", "artist"]).text())
    };
    let read = |v: &Value| {
        if v.at("instrumental").truthy() { Some(blank.clone()) } else { Found::new(v.at("syncedLyrics"), v.at("plainLyrics")) }
    };
    let load = |url: String| async move { Request::get(url).ua("devsize/2.0").timeout(8000).json().await.unwrap_or_default() };
    let exact = load(format!(
        "https://lrclib.net/api/get?track_name={}&artist_name={}",
        encode_component(&t),
        encode_component(&a)
    ))
    .await;
    if let Some(found) = Some(&exact).filter(|v| ok(v)).and_then(read) {
        return Some(found);
    }
    let query = encode_component(js::trim(&format!("{a} {t}")));
    let list = load(format!("https://lrclib.net/api/search?q={query}")).await;
    list.items().iter().find(|v| ok(v)).and_then(read)
}

async fn curl(url: &str, headers: &[(&str, &str)], timeout_ms: u64) -> Option<String> {
    let seconds = timeout_ms.div_ceil(1000);
    let mut args = vec!["-s".to_string(), "-L".into(), "-A".into(), CHROME.into()];
    for (name, value) in headers {
        args.extend(["-H".into(), format!("{name}: {value}")]);
    }
    args.extend(["--max-time".into(), seconds.to_string(), url.to_string()]);
    let done = process::run("curl", args, Duration::from_secs(seconds + 1)).await.ok()?;
    done.ok().then(|| done.text())
}

const GENIUS: [(&str, &str); 6] = [
    ("Accept", "application/json, text/plain, */*"),
    ("Referer", "https://genius.com/"),
    ("Origin", "https://genius.com"),
    ("Sec-Fetch-Dest", "empty"),
    ("Sec-Fetch-Mode", "cors"),
    ("Sec-Fetch-Site", "same-origin"),
];

async fn genius_api(url: &str, timeout_ms: u64) -> Value {
    let raw = curl(url, &GENIUS, timeout_ms).await.and_then(|t| serde_json::from_str::<Value>(&t).ok());
    if let Some(found) = raw.filter(Js::truthy) {
        return found;
    }
    let mut headers = GENIUS.to_vec();
    headers.push(("User-Agent", CHROME));
    get_json_with(url, timeout_ms, &headers).await.unwrap_or_default()
}

async fn genius_html(url: &str) -> Option<String> {
    let accept = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
    let page = curl(url, &[("Accept", accept), ("Referer", "https://genius.com/")], 8000).await;
    if let Some(page) = page.filter(|p| p.len() > 500) {
        return Some(page);
    }
    html::fetch(url, 8000).await.ok().map(|p| p.body)
}

pub async fn genius_candidates(title: &str, artist: &str, duration: f64) -> Vec<Value> {
    if is_instrumental(title, artist) {
        return vec![];
    }
    let (t, a) = clean_names(title, artist);
    let mut queries = vec![js::trim(&format!("{t} {a}")).to_string(), js::trim(&format!("{title} {artist}")).to_string()];
    queries.dedup();
    let mut seen = HashSet::new();
    let mut hits = Vec::new();
    for q in queries.iter().filter(|q| !q.is_empty()) {
        let data = genius_api(&format!("https://genius.com/api/search/multi?q={}", encode_component(q)), 6000).await;
        for hit in data.at("response.sections").items().iter().flat_map(|s| s.at("hits").items()) {
            let r = hit.at("result");
            let url = r.at("url").text().to_string();
            let name = r.at("title").text();
            let by = r.first(&["primary_artist.name", "artist_names"]).text();
            if hits.len() < 3
                && url.ends_with("-lyrics")
                && !r.at("instrumental").truthy()
                && (loose(title, artist, name, by) || loose(&t, &a, name, by))
                && seen.insert(url.clone())
            {
                hits.push((r.at("id").string(), name.to_string(), by.to_string(), url));
            }
        }
        if hits.len() >= 3 {
            break;
        }
    }
    let pages = hits.into_iter().map(|(id, name, by, url)| async move {
        let lyrics = words::genius_page(&genius_html(&url).await?);
        (!lyrics.is_empty()).then(|| {
            json!({
                "id": format!("genius_{id}"),
                "provider": "genius",
                "providerKey": format!("genius:{id}"),
                "trackName": name,
                "artistName": by,
                "duration": js::num(duration),
                "syncedLyrics": "",
                "plainLyrics": lyrics,
                "instrumental": false,
                "url": url
            })
        })
    });
    join_all(pages).await.into_iter().flatten().collect()
}

pub async fn genius(title: &str, artist: &str) -> String {
    let found = genius_candidates(title, artist, 0.0).await;
    found.first().map(|c| c.at("plainLyrics").string_or_empty()).unwrap_or_default()
}

static MXM: Mutex<(String, i64)> = Mutex::new((String::new(), 0));
const MXM_API: &str = "https://apic-desktop.musixmatch.com/ws/1.1";

async fn mxm_query(title: &str, artist: &str) -> String {
    let (mut token, expires) = lock(&MXM).clone();
    if token.is_empty() || js::now_ms() >= expires {
        let data = get(&format!("{MXM_API}/token.get?app_id=web-desktop-app-v1.0"), 8000, "").await.unwrap_or_default();
        let fresh = data.at("message.body.user_token").text();
        if !fresh.is_empty() {
            token = fresh.to_string();
            *lock(&MXM) = (token.clone(), js::now_ms() + 86_400_000);
        }
    }
    let token = if token.is_empty() { token } else { format!("&usertoken={}", encode_component(&token)) };
    let (t, a) = (encode_component(title), encode_component(artist));
    format!("app_id=web-desktop-app-v1.0{token}&q_track={t}&q_artist={a}")
}

fn mxm_call<'a>(macros: &'a Value, name: &str) -> &'a Value {
    macros.get(name).map_or(&Value::Null, |v| v.at("message.body"))
}

fn mxm_track(macros: &Value) -> &Value {
    let first = mxm_call(macros, "matcher.track.get").at("track");
    if first.truthy() { first } else { mxm_call(macros, "track.get").at("track") }
}

pub async fn musixmatch(title: &str, artist: &str) -> Option<Found> {
    let t = jre!(r"\s*[\(\[][^\)\]]*(?:feat|ft|remix|official|audio)[^\)\]]*[\)\]]", "gi").replace_all(title, "");
    let a = jre!(" - Topic|VEVO", "gi").replace_all(artist, "");
    let or = |s: &str, f: &str| if js::trim(s).is_empty() { f.to_string() } else { js::trim(s).to_string() };
    let query = mxm_query(&or(&t, title), &or(&a, artist)).await;
    let ours = |track: &Value| strict(title, artist, track.at("track_name").text(), track.at("artist_name").text());
    let load = |call: &'static str| {
        let url = format!("{MXM_API}/{call}?{query}");
        async move { get(&url, 8000, "").await.unwrap_or_default() }
    };
    let data = load("macro.subtitles.get").await;
    let macros = data.at("message.body.macro_calls");
    if macros.truthy() {
        if !ours(mxm_track(macros)) {
            return None;
        }
        let synced = mxm_call(macros, "track.subtitles.get").at("subtitle_list.0.subtitle.subtitle_body");
        let plain = mxm_call(macros, "track.lyrics.get").at("lyrics.lyrics_body");
        if let Some(found) = Found::new(synced, plain) {
            return Some(found);
        }
    }
    if !ours(load("matcher.track.get").await.at("message.body.track")) {
        return None;
    }
    let (synced, plain) = tokio::join!(load("matcher.subtitle.get"), load("matcher.lyrics.get"));
    Found::new(synced.at("message.body.subtitle.subtitle_body"), plain.at("message.body.lyrics.lyrics_body"))
}

async fn musixmatch_words(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    let (t, a) = clean_names(title, artist);
    let query = mxm_query(if t.is_empty() { title } else { &t }, if a.is_empty() { artist } else { &a }).await;
    let url = format!("{MXM_API}/macro.subtitles.get?format=json&namespace=lyrics_richsynched&subtitle_format=mxm&{query}");
    let data = get(&url, 3400, "").await?;
    let macros = data.at("message.body.macro_calls");
    let track = mxm_track(macros);
    let length = track.at("track_length").number_or_zero();
    if !strict(title, artist, track.at("track_name").text(), track.at("artist_name").text())
        || (duration > 0.0 && length > 0.0 && (length - duration).abs() > 8.0)
    {
        return None;
    }
    let mut body = mxm_call(macros, "track.richsync.get").at("richsync.richsync_body").clone();
    if !body.truthy() && track.at("commontrack_id").truthy() {
        let id = track.at("commontrack_id").string();
        let url = format!("{MXM_API}/track.richsync.get?format=json&{query}&commontrack_id={id}");
        body = get(&url, 2500, "").await?.at("message.body.richsync.richsync_body").clone();
    }
    let rows = if body.is_string() { serde_json::from_str(body.text()).ok()? } else { body };
    Timed::new("musixmatch", words::from_richsync(&rows))
}

async fn kugou_file(title: &str, artist: &str, keyword: &str, duration: f64, format: &str) -> Option<Vec<u8>> {
    let base = "http://lyrics.kugou.com";
    let ms = js::math_round(duration * 1000.0);
    let url = format!("{base}/search?ver=1&man=yes&client=pc&keyword={}&duration={ms}&hash=", encode_component(keyword));
    let data = get(&url, 5000, "").await?;
    let hit = data.at("candidates").items().iter().find(|c| {
        let mut parts = c.at("filename").text().split('-');
        let (by, name) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        c.at("id").truthy()
            && c.at("accesskey").truthy()
            && strict(title, artist, &or_str(c.at("songname"), name), &or_str(c.at("singername"), by))
    })?;
    let (id, key) = (hit.at("id").string(), hit.at("accesskey").string());
    let url = format!("{base}/download?ver=1&client=pc&id={id}&accesskey={key}&fmt={format}&charset=utf8");
    BASE64_STANDARD.decode(get(&url, 5000, "").await?.at("content").text()).ok()
}

pub async fn kugou(title: &str, artist: &str, duration: f64) -> Option<Found> {
    let raw = kugou_file(title, artist, &format!("{artist} - {title}"), duration, "lrc").await?;
    let text = String::from_utf8_lossy(&raw);
    let text = jre!(r"^\[(id|ti|ar|al|by|hash|sign|qq|total|offset):[^\]]*\]\r?\n?", "gim").replace_all(&text, "");
    Found::new(&json!(js::trim(&text)), &Value::Null)
}

fn decode_krc(raw: &[u8]) -> Option<String> {
    const KEY: [u8; 16] = [64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105];
    let plain: Vec<u8> = raw.get(4..)?.iter().zip(KEY.iter().cycle()).map(|(b, k)| b ^ k).collect();
    let mut text = Vec::new();
    ZlibDecoder::new(plain.as_slice()).take(4 * 1024 * 1024).read_to_end(&mut text).ok()?;
    Some(String::from_utf8_lossy(&text).into_owned())
}

pub async fn kugou_words(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    let (t, a) = clean_names(title, artist);
    let raw = kugou_file(title, artist, &format!("{a} - {t}"), duration, "krc").await?;
    Timed::new("kugou", words::parse_krc(&decode_krc(&raw)?))
}

const NETEASE: &str = "http://music.163.com/api";

async fn netease_song(title: &str, artist: &str, duration: f64, slack: f64, fallback: bool) -> Option<String> {
    let q = format!("{title} {artist}");
    let q = jre!(r"\s*\((?:feat\.|featuring|live)[^)]*\)|\s*\[(?:feat\.|live)[^\]]*\]", "gi").replace_all(&q, "");
    let q = jre!(r"\s*feat\.[^\s]+", "gi").replace_all(&q, "");
    let q = jre!(r"\s*-\s*remaster(ed)?(\s*\d+)?", "gi").replace_all(&q, "");
    let q = encode_component(js::trim(&jre!(r"\s+").replace_all(&q, " ")));
    for path in ["search/get/web", "search/get"].iter().take(if fallback { 2 } else { 1 }) {
        let url = format!("{NETEASE}/{path}?s={q}&type=1&limit=5");
        let data = get(&url, 8000, "https://music.163.com").await.unwrap_or_default();
        let hit = data.at("result.songs").items().iter().find(|s| {
            let names: Vec<&str> = s.first(&["artists", "ar"]).items().iter().map(|a| a.at("name").text()).collect();
            let length = s.first(&["dt", "duration"]).number_or_zero() / 1000.0;
            strict(title, artist, s.at("name").text(), &names.join(" "))
                && (duration <= 0.0 || (length - duration).abs() <= slack)
        });
        if let Some(id) = hit.map(|h| h.at("id")).filter(|id| id.truthy()) {
            return Some(id.string());
        }
    }
    None
}

pub async fn netease(title: &str, artist: &str, duration: f64) -> Option<Found> {
    if is_instrumental(title, artist) {
        return None;
    }
    let id = netease_song(title, artist, duration, 4.0, false).await?;
    let data = get(&format!("{NETEASE}/song/lyric?id={id}&lv=1&kv=1&tv=-1"), 8000, "https://music.163.com").await?;
    let text = data.at("lrc.lyric");
    if has_times(text.text()) { Found::new(text, &Value::Null) } else { Found::new(&Value::Null, text) }
}

pub async fn netease_words(title: &str, artist: &str, duration: f64) -> Option<Vec<Line>> {
    if is_instrumental(title, artist) {
        return None;
    }
    let id = netease_song(title, artist, duration, 3.0, true).await?;
    let url = format!("{NETEASE}/song/lyric?id={id}&lv=1&kv=1&tv=-1&yv=1");
    let data = get(&url, 8000, "https://music.163.com").await?;
    Some(words::parse_yrc(data.at("yrc.lyric").text())).filter(|l| !l.is_empty())
}

pub async fn lyricsplus(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    let (t, a) = clean_names(title, artist);
    if t.is_empty() || is_instrumental(title, artist) {
        return None;
    }
    let length = if duration > 0.0 { format!("&duration={}", js::math_round(duration)) } else { String::new() };
    let query = format!(
        "title={}&artist={}{length}&source=apple,lyricsplus,musixmatch,spotify,musixmatch-word",
        encode_component(&t),
        encode_component(&a)
    );
    for base in ["https://lyricsplus.prjktla.workers.dev", "https://lyrics-plus-backend.vercel.app"] {
        let Some(data) = get(&format!("{base}/v2/lyrics/get?{query}"), 6000, "").await else { continue };
        let m = data.at("metadata");
        let (name, by) = (m.at("title").text(), m.at("artist").text());
        if !name.is_empty() && !by.is_empty() && !loose(title, artist, name, by) && !loose(&t, &a, name, by) {
            continue;
        }
        let source = provider_name(&or_str(m.at("source"), or_str(data.at("source"), "lyricsplus")));
        let source = if source.is_empty() { "lyricsplus" } else { &source };
        let ttml = Timed::new(source, words::parse_ttml(data.at("ttml").text()));
        if let Some(found) = ttml.or_else(|| Timed::new(source, words::from_syllables(data.at("lyrics")))) {
            return Some(found);
        }
    }
    None
}

pub async fn apple_words(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    let (t, a) = clean_names(title, artist);
    if t.is_empty() || is_instrumental(title, artist) {
        return None;
    }
    let term = encode_component(js::trim(&format!("{a} {t}")));
    let data = get(&format!("https://itunes.apple.com/search?term={term}&entity=song&limit=6"), 2400, "").await?;
    let hit = data.at("results").items().iter().find(|i| {
        let (name, by) = (i.at("trackName").text(), i.at("artistName").text());
        let length = i.at("trackTimeMillis").number_or_zero() / 1000.0;
        i.at("trackId").truthy()
            && (loose(title, artist, name, by) || loose(&t, &a, name, by))
            && (duration <= 0.0 || length == 0.0 || (length - duration).abs() <= 8.0)
    })?;
    let file = format!("am-lyrics/{}.ttml", hit.at("trackId").string());
    let mirrors = [
        "https://cdn.jsdelivr.net/gh/Steve-xmh/amll-ttml-db@main",
        "https://raw.githubusercontent.com/Steve-xmh/amll-ttml-db/main",
    ];
    for base in mirrors {
        let xml = Request::get(format!("{base}/{file}")).ua(UA).timeout(2400).text().await.unwrap_or_default();
        if let Some(found) = Timed::new("apple-music", words::parse_ttml(&xml)) {
            return Some(found);
        }
    }
    None
}

pub async fn qq_words(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    let (t, a) = clean_names(title, artist);
    if t.is_empty() || is_instrumental(title, artist) {
        return None;
    }
    let term = encode_component(js::trim(&format!("{a} {t}")));
    let url = format!("https://c.y.qq.com/soso/fcgi-bin/client_search_cp?w={term}&format=json&n=6");
    let data = get(&url, 2600, "https://y.qq.com/").await?;
    let hit = data.at("data.song.list").items().iter().find(|s| {
        let singers: Vec<&str> = s.at("singer").items().iter().map(|x| x.at("name").text()).collect();
        let length = s.at("interval").number_or_zero();
        s.at("songmid").truthy()
            && strict(title, artist, s.at("songname").text(), &singers.join(" "))
            && (duration <= 0.0 || length == 0.0 || (length - duration).abs() <= 6.0)
    })?;
    let id = encode_component(hit.at("songmid").text());
    let url = format!("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={id}&format=json&nobase64=1");
    let data = get(&url, 2600, "https://y.qq.com/").await?;
    let mut raw = data.at("lyric").text().to_string();
    if !jre!(r"[\[\(]\d+").test(&raw) {
        raw = String::from_utf8_lossy(&BASE64_STANDARD.decode(&raw).ok()?).into_owned();
    }
    Timed::new("qqmusic", words::parse_qrc(&raw)).or_else(|| Timed::new("qqmusic", words::parse_yrc(&raw)))
}

pub async fn richsync(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    if is_instrumental(title, artist) { None } else { musixmatch_words(title, artist, duration).await }
}

macro_rules! first_of {
    ($a:expr, $b:expr, $c:expr) => {{
        let (a, b, c) = ($a, $b, $c);
        tokio::pin!(a, b, c);
        let (mut b_done, mut c_done) = (None, None);
        let first = loop {
            tokio::select! {
                v = &mut a => break v,
                v = &mut b, if b_done.is_none() => b_done = Some(v),
                v = &mut c, if c_done.is_none() => c_done = Some(v),
            }
        };
        if first.is_some() {
            return first;
        }
        let second = loop {
            if let Some(v) = b_done.take() {
                break v;
            }
            tokio::select! {
                v = &mut b => break v,
                v = &mut c, if c_done.is_none() => c_done = Some(v),
            }
        };
        if second.is_some() {
            return second;
        }
        match c_done {
            Some(v) => v,
            None => c.await,
        }
    }};
}

pub async fn tier_one(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    first_of!(lyricsplus(title, artist, duration), apple_words(title, artist, duration), richsync(title, artist, duration))
}

pub async fn tier_two(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    let netease = async { Timed::new("netease", netease_words(title, artist, duration).await?) };
    first_of!(qq_words(title, artist, duration), kugou_words(title, artist, duration), netease)
}

pub async fn word_level(title: &str, artist: &str, duration: f64) -> Option<Timed> {
    if is_instrumental(title, artist) {
        return None;
    }
    match tier_one(title, artist, duration).await {
        Some(found) => Some(found),
        None => tier_two(title, artist, duration).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        assert!(strict("Song (Official Video)", "Artist - Topic", "song", "artist"));
        assert!(!strict("Song", "Artist", "Song remix", "Artist"));
        assert!(loose("Song", "Artist", "Song remix", "Artist, Other"));
        assert_eq!(clean_names("Song (feat. X) HD", "ArtistVEVO"), ("Song".into(), "Artist".into()));
        assert_eq!(provider_name("Apple Music"), "apple-music");
        assert_eq!(provider_name("auto"), "");
        assert!(is_instrumental("Dark type beat", ""));
    }

    #[test]
    fn krc_container() {
        use flate2::{write::ZlibEncoder, Compression};
        use std::io::Write;
        let key = [64u8, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105];
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"[0,1]<0,1,0>a").unwrap();
        let body: Vec<u8> = enc.finish().unwrap().iter().zip(key.iter().cycle()).map(|(a, b)| a ^ b).collect();
        let raw = [b"krc1".to_vec(), body].concat();
        assert_eq!(decode_krc(&raw).as_deref(), Some("[0,1]<0,1,0>a"));
    }
}
