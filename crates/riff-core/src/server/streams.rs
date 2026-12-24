use super::reply::Reply;
use super::request::Query;
use super::text::*;
use super::youtube::{self, watch_url, yt_thumb, SearchOptions};
use super::{active_port, cookies, covers, downloads, soundcloud, store, ytdlp};
use crate::cache::{lock, Cache};
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::Request;
use crate::paths::{resolve_binary, CACHE_DIR, METADATA_PATH};
use crate::search_text::{normalize_search, tokenize_search};
use crate::{logger, process};
use futures_util::future::join_all;
use indexmap::IndexSet;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use unicode_normalization::UnicodeNormalization;

const VARIANTS: [&str; 15] = [
    "remix", "rmx", "nightcore", "daycore", "slowed", "sped up", "speed up", "karaoke", "instrumental", "off vocal",
    "cover", "8d", "mashup", "歌ってみた", "リミックス",
];
const SOURCES: [&str; 3] = ["ytmusic", "soundcloud", "youtube"];

#[derive(Clone)]
struct Entry {
    at: i64,
    data: Value,
}

#[derive(Clone, Default)]
struct Cycle {
    last: String,
    tried: IndexSet<String>,
}

type Waiter = watch::Receiver<Option<String>>;

static URLS: LazyLock<Cache<Entry>> = LazyLock::new(|| Cache::new(150));
static INFLIGHT: LazyLock<Mutex<HashMap<String, Waiter>>> = LazyLock::new(Mutex::default);
static CYCLES: LazyLock<Cache<Cycle>> = LazyLock::new(|| Cache::new(150));
static DOWNLOADING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
static PREFETCHING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

fn split_artists(s: &str) -> Vec<&str> {
    jre!(r"[,;&\/]|\s+(?:feat\.?|ft\.?|with|x|×)\s+", "i").split(s)
}

fn has_variant(text: &str, tokens: &[String], marker: &str) -> bool {
    if jre!(r"[\u3040-\u30ff\u3400-\u9fff]").test(marker) {
        return text.contains(marker);
    }
    format!(" {} ", tokens.join(" ")).contains(&format!(" {marker} "))
}

const ALTERED: [&str; 45] = [
    "remix", "rmx", "nightcore", "daycore", "slowed", "sped", "speed up", "speedup", "spedup", "reverb", "karaoke", "instrumental",
    "off vocal", "cover", "covered", "8d", "mashup", "bootleg", "flip", "edit", "repeated", "loop", "looped", "hour", "hours",
    "extended", "live", "acoustic", "boosted", "bassboosted", "chopped", "screwed", "tribute", "parody", "acapella", "cappella",
    "reversed", "pitched", "lofi", "lo fi", "type beat", "piano", "original speed", "歌ってみた", "リミックス",
];
const OPTIONAL: [&str; 4] = ["edit", "extended", "reverb", "original speed"];

fn alterations(text: &str) -> Vec<&'static str> {
    let tokens: Vec<String> = tokenize_search(text)
        .iter()
        .flat_map(|t| t.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).map(str::to_string).collect::<Vec<_>>())
        .collect();
    let normal = normalize_search(text).nfc().collect::<String>();
    ALTERED.into_iter().filter(|m| has_variant(&normal, &tokens, m)).collect()
}

pub fn same_version(wanted: &str, found: &str) -> bool {
    let (wanted, found) = (alterations(wanted), alterations(found));
    let sped = |m: &str| m.starts_with("sped") || m.starts_with("speed");
    let has = |list: &[&str], m: &str| list.contains(&m) || (sped(m) && list.iter().any(|o| sped(o)));
    found.iter().all(|m| has(&wanted, m) || (*m == "reverb" && has(&wanted, "slowed")))
        && wanted.iter().all(|m| OPTIONAL.contains(m) || has(&found, m))
}

fn same_song(title: &str, found: &str) -> bool {
    let core = jre!(r"[\(\[]\s*(?:feat\.?|ft\.?|with)\s[^)\]]*[\)\]]|\s(?:feat\.?|ft\.?)\s.*$", "i").replace_all(title, " ");
    let core = jre!(r"(?:radio|single|album|original|video) (?:edit|version|mix)|(?:\d{4}\s+)?remaster(?:ed)?(?:\s+\d{4})?|official (?:music )?(?:video|audio)", "i").replace_all(&core, " ");
    let (wanted, have) = (tokenize_search(&core), tokenize_search(found));
    let squeeze = |t: &str| normalize_search(t).chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let hits = wanted.iter().filter(|t| have.contains(t)).count();
    let squeezed = squeeze(&core);
    same_version(title, found)
        && (hits * 4 >= wanted.len() * 3 || (squeezed.chars().count() > 3 && squeeze(found).contains(&squeezed)))
}

fn faithful_upload(title: &str, artist: &str, cand: &Value) -> bool {
    const PLAIN: [&str; 24] = [
        "official", "audio", "video", "music", "lyrics", "lyric", "visualizer", "hq", "hd", "explicit", "clean", "remaster",
        "remastered", "original", "version", "album", "single", "full", "song", "track", "by", "the", "prod", "mv",
    ];
    let author = tokenize_search(&strip_topic(&cand.first(&["artist", "author", "uploader"]).string_or_empty()));
    let artists = tokenize_search(artist);
    if artists.is_empty() || (!author.is_empty() && author.iter().all(|t| artists.contains(t))) {
        return true;
    }
    let found = jre!(r"[\(\[]?\s*\b(?:feat|ft|prod|produced by)\b.*$", "i").replace_all(cand.at("title").text(), " ");
    let wanted = tokenize_search(title);
    let letters = |t: &&String| t.chars().any(char::is_alphabetic);
    tokenize_search(&found)
        .iter()
        .filter(letters)
        .all(|t| wanted.contains(t) || artists.contains(t) || author.contains(t) || PLAIN.contains(&t.as_str()))
        && !jre!(r"\s[+=x×]\s", "i").test(&found.replace(title, " "))
}

fn trusted(title: &str, artist: &str, own_id: &str, source: &Value) -> bool {
    let (name, id) = (source.at("title").text(), source.at("id").string_or_empty());
    title.is_empty() || name.is_empty() || (!id.is_empty() && id == own_id)
        || (same_song(title, name) && (source.at("platform").text() != "soundcloud" || faithful_upload(title, artist, source)))
}

pub fn score_candidate(title: &str, artist: &str, duration: f64, cand: &Value) -> f64 {
    let wanted = tokenize_search(title);
    let found = tokenize_search(cand.at("title").text());
    if wanted.is_empty() || found.is_empty() {
        return -999.0;
    }
    let raw_artist = strip_topic(js::trim(artist));
    let generic = raw_artist.is_empty() || jre!(r"^unknown\s+artist$", "i").test(&raw_artist);
    let artist_tokens = if generic { vec![] } else { tokenize_search(&raw_artist) };
    let author = strip_topic(js::trim(&cand.first(&["artist", "author", "uploader", "channel"]).string_or_empty()));
    let author = js::trim(&jre!(r"\s*vevo$", "i").replace(&author, "")).to_string();
    let author_tokens = tokenize_search(&author);
    let has = |token: &String| author_tokens.contains(token) || found.contains(token);
    let mut score = 0.0;
    if !artist_tokens.is_empty() {
        let primary = split_artists(&raw_artist).first().copied().filter(|s| !s.is_empty()).unwrap_or(&raw_artist);
        let primary_tokens = tokenize_search(primary);
        let (joined, primary, author_joined) =
            (artist_tokens.join(" "), primary_tokens.join(" "), author_tokens.join(" "));
        let parts: Vec<String> = split_artists(&author).into_iter().map(|p| tokenize_search(p).join(" ")).collect();
        let part = |name: &String| !name.is_empty() && parts.contains(name);
        let exact = (!author_joined.is_empty()
            && (author_joined == joined || (!primary.is_empty() && author_joined == primary)))
            || part(&primary)
            || part(&joined);
        let hits = artist_tokens.iter().filter(|t| has(t)).count();
        let partial = hits == artist_tokens.len()
            || (!primary_tokens.is_empty() && primary_tokens.iter().all(has))
            || (artist_tokens.len() >= 3 && hits as f64 / artist_tokens.len() as f64 >= 0.6);
        score += if exact {
            70.0
        } else if partial {
            50.0
        } else {
            -100.0
        };
    }
    let hits = wanted.iter().filter(|t| found.contains(t)).count();
    let ratio = hits as f64 / wanted.len() as f64;
    if hits == 0 {
        score -= 100.0;
    } else {
        score += js::math_round(ratio * 50.0);
        if wanted.len() >= 2 && ratio < 0.35 {
            score -= 60.0;
        }
    }
    let norm = |t: &str, a: &str| normalize_search(&format!("{t} {a}")).nfc().collect::<String>();
    let (want_text, cand_text) = (norm(title, &raw_artist), norm(cand.at("title").text(), &author));
    let want_tokens: Vec<String> = wanted.iter().chain(&artist_tokens).cloned().collect();
    let cand_tokens: Vec<String> = found.iter().chain(&author_tokens).cloned().collect();
    for marker in VARIANTS {
        if !has_variant(&want_text, &want_tokens, marker) && has_variant(&cand_text, &cand_tokens, marker) {
            score -= 80.0;
        }
    }
    let length = cand.at("duration").number_or_zero();
    if duration > 0.0 && length > 0.0 {
        let diff = (duration - length).abs();
        if diff <= 5.0 {
            score += 25.0;
        } else if diff > 20.0 {
            score -= 40.0;
        }
    }
    score
}

fn search_queries(artist: &str, title: &str, fallback: &str) -> Vec<String> {
    let squash = |s: &str| js::trim(&jre!(r"\s+").replace_all(s, " ")).to_string();
    let (a, t) = (squash(&strip_topic(js::trim(artist))), squash(title));
    let mut out: Vec<String> = Vec::new();
    let mut push = |q: String| {
        let q = squash(&q);
        if !q.is_empty() && !out.contains(&q) {
            out.push(q);
        }
    };
    match (a.is_empty(), t.is_empty()) {
        (false, false) => {
            push(format!("{a} - {t}"));
            push(format!("{t} {a}"));
        }
        (true, false) => push(t),
        (false, true) => push(a),
        _ => {}
    }
    push(fallback.to_string());
    out
}

fn next_source(previous: &str) -> &'static str {
    SOURCES.iter().position(|s| *s == previous).map_or("soundcloud", |i| SOURCES[(i + 1) % SOURCES.len()])
}

pub fn proxied(url: &str) -> String {
    format!("http://127.0.0.1:{}/api/audio-proxy?url={}", active_port(), encode_component(url))
}

fn stream_data(url: &str) -> Value {
    let hls = url.contains(".m3u8");
    let proxy = proxied(url);
    json!({
        "success": true,
        "isLocal": false,
        "streamUrl": if hls { url } else { &proxy },
        "rawStreamUrl": url,
        "proxyUrl": proxy,
        "isHls": hls
    })
}

fn expired(entry: &Entry) -> bool {
    youtube::stream_expired(entry.at, entry.data.first(&["rawStreamUrl", "streamUrl"]).text())
}

pub fn evict(url: &str) {
    let encoded = encode_component(url);
    URLS.retain(|_, e| {
        let stream = e.data.at("streamUrl").text();
        !expired(e)
            && (url.is_empty()
                || (e.data.at("rawStreamUrl").text() != url && stream != url && !stream.contains(&encoded)))
    });
}

pub fn clear_urls() {
    URLS.clear();
}

pub fn trim_caches() {
    evict("");
    URLS.trim(35);
}

fn remember(keys: &[String], data: &Value) {
    for key in keys {
        URLS.set(key.clone(), Entry { at: js::now_ms(), data: data.clone() });
    }
}

struct Lead {
    key: String,
    done: watch::Sender<Option<String>>,
}

impl Lead {
    fn start(key: &str) -> Self {
        let (done, waiter) = watch::channel(None);
        lock(&INFLIGHT).insert(key.to_string(), waiter);
        Self { key: key.to_string(), done }
    }
}

impl Drop for Lead {
    fn drop(&mut self) {
        let mut map = lock(&INFLIGHT);
        if map.get(&self.key).is_some_and(|w| w.same_channel(&self.done.subscribe())) {
            map.remove(&self.key);
        }
    }
}

struct Marked<'a>(&'a Mutex<HashSet<String>>, String);

impl<'a> Marked<'a> {
    fn new(set: &'a Mutex<HashSet<String>>, key: &str) -> Option<Self> {
        lock(set).insert(key.to_string()).then(|| Self(set, key.to_string()))
    }
}

impl Drop for Marked<'_> {
    fn drop(&mut self) {
        lock(self.0).remove(&self.1);
    }
}

fn http_lines(raw: &str) -> Vec<String> {
    raw.lines().map(js::trim).filter(|l| l.starts_with("http")).map(str::to_string).collect()
}

struct Job {
    url: String,
    clean_id: String,
    exact_id: String,
    platform: String,
    title: String,
    artist: String,
    duration: Value,
    thumbnail: String,
    quality: String,
    for_share: bool,
    force_ytdlp: bool,
    soundcloud: bool,
    need_auth: bool,
    cache_keys: Vec<String>,
    cycle_key: String,
    prefetch: bool,
    allow_cache: bool,
}

struct Found {
    url: String,
    id: Option<String>,
    source: Option<Value>,
}

fn source_meta(cand: &Value, platform: &str) -> Value {
    let id = cand.at("id").string_or_empty();
    let sc = platform == "soundcloud";
    let or = |field: &str, fallback: String| {
        let v = cand.at(field).string_or_empty();
        if v.is_empty() && !sc { fallback } else { v }
    };
    json!({
        "id": id,
        "title": cand.at("title").string_or_empty(),
        "artist": cand.at("artist").string_or_empty(),
        "thumbnail": or("thumbnail", yt_thumb(&id)),
        "url": or("url", watch_url(&id)),
        "platform": platform
    })
}

impl Job {
    fn format(&self) -> &'static str {
        match self.quality.as_str() {
            "low" => "wa[acodec!=mp4a.40.5][acodec!=mp4a.40.29]/wa/ba/18/b/best",
            "high" | "max" => "ba/18/b/best",
            _ => "ba[ext=m4a]/ba[ext=webm]/ba/18/b/best",
        }
    }

    async fn youtube_dlp(&mut self, id: &str) -> Option<String> {
        let url = watch_url(id);
        for client in ytdlp::PLAYER_CLIENTS {
            let extractor = format!("youtube:player_client={client}");
            let args = ytdlp::strings(&[
                "--no-config", "-g", "--no-warnings", "--no-playlist", "--no-check-certificates", "--socket-timeout",
                "10", "--retries", "1", "--extractor-args", &extractor, "-f", self.format(), "--", &url,
            ]);
            let options = |no_cookies| ytdlp::Options { quiet: true, no_cookies };
            let error = match ytdlp::run(&args, 12_000, options(true)).await {
                Ok(raw) => {
                    if let Some(url) = first_playable(&raw).await {
                        return Some(url);
                    }
                    continue;
                }
                Err(e) => e,
            };
            if error == ytdlp::MISSING {
                return None;
            }
            if jre!("confirm your age|age-restricted|LOGIN_REQUIRED", "i").test(&error) && cookies::has_login() {
                if let Ok(raw) = ytdlp::run(&args, 12_000, options(false)).await {
                    if let Some(url) = first_playable(&raw).await {
                        return Some(url);
                    }
                }
            }
            if jre!("confirm your age|not a bot|Sign in to confirm|age-restricted|LOGIN_REQUIRED", "i").test(&error) {
                self.need_auth = true;
            }
        }
        None
    }

    async fn youtube(&mut self, id: &str) -> Option<String> {
        let id = extract_yt_id(id);
        if id.is_empty() {
            return None;
        }
        if !self.force_ytdlp {
            if let Some(url) = youtube::direct_stream(&id, &self.quality).await {
                return Some(url);
            }
        }
        self.youtube_dlp(&id).await
    }

    async fn soundcloud(&self, url: &str, id: &str) -> Option<String> {
        let target = if url.is_empty() { id } else { url };
        if soundcloud::protected(target) {
            return None;
        }
        let direct = soundcloud::direct_stream(target, "").await;
        if direct.is_some() || !is_http(url) || soundcloud::protected(target) {
            return direct;
        }
        let args = ytdlp::strings(&[
            "--no-config", "-g", "--no-warnings", "--no-playlist", "--no-check-certificates", "--socket-timeout", "8",
            "--retries", "1", "-f",
            "http_mp3_128/bestaudio[ext=mp3][protocol^=http][protocol!=http_dash_segments]/bestaudio[ext=m4a][protocol^=http]/bestaudio[protocol=https]/bestaudio/18/best",
            "--", url,
        ]);
        let raw = ytdlp::run(&args, 10_000, ytdlp::Options::default()).await.ok()?;
        http_lines(&raw).into_iter().find(|l| !jre!("preview|drm|cf-preview-media", "i").test(l))
    }

    fn reply(&self, found: Found) -> Reply {
        let Found { url, id, source } = found;
        let final_id = id.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| self.clean_id.clone());
        let video = is_yt_id(&final_id);
        let page = if video { watch_url(&final_id) } else { self.url.clone() };
        if self.for_share {
            return Reply::ok(json!({ "success": true, "streamUrl": url, "shareWebUrl": page }));
        }
        let sc = soundcloud::stream_meta(&url);
        let sc_id = sc.as_ref().map(|m| m.at("id").string_or_empty()).filter(|s| !s.is_empty());
        let platform = if self.platform.is_empty() { "ytmusic" } else { &self.platform };
        let source = source.or(sc).unwrap_or_else(|| {
            let thumb = if self.thumbnail.is_empty() && video { yt_thumb(&final_id) } else { self.thumbnail.clone() };
            json!({
                "id": final_id,
                "title": self.title,
                "artist": self.artist,
                "thumbnail": thumb,
                "url": page,
                "platform": platform
            })
        });
        let resolved = id.filter(|s| !s.is_empty()).or(sc_id).unwrap_or(final_id);
        let mut data = stream_data(&url);
        data["sourceMeta"] = source.clone();
        if !resolved.is_empty() {
            data["resolvedId"] = json!(resolved);
        }
        let source_platform = source.at("platform").text();
        let source_url = source.at("url").string_or_empty();
        if !self.cycle_key.is_empty() && !source_platform.is_empty() {
            let mut cycle = CYCLES.get(&self.cycle_key).unwrap_or_default();
            cycle.last = source_platform.to_string();
            cycle.tried.extend([&resolved, &source_url].into_iter().filter(|s| !s.is_empty()).cloned());
            CYCLES.set(self.cycle_key.clone(), cycle);
        }
        if !self.prefetch && !store::meta_key(&self.artist, &self.title).is_empty() {
            let link = match (&source_url, is_yt_id(&resolved)) {
                (link, _) if !link.is_empty() => link.clone(),
                (_, true) => watch_url(&resolved),
                _ => self.url.clone(),
            };
            let fields = json!({
                "resolvedId": resolved,
                "url": link,
                "platform": if source_platform.is_empty() { platform } else { source_platform },
                "sourceMeta": source
            });
            store::save_source(&self.artist, &self.title, &fields);
        }
        let mut keys = self.cache_keys.clone();
        if !resolved.is_empty() {
            keys.push(format!("{}_{}", resolved.to_lowercase(), self.quality));
        }
        remember(&keys, &data);
        if self.allow_cache && !self.prefetch {
            let meta_id = store::meta_cache_id(&self.artist, &self.title);
            let pick = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { a.to_string() };
            let (primary, secondary) = (pick(&self.clean_id, &meta_id), pick(&resolved, &meta_id));
            let meta = json!({
                "title": self.title,
                "artist": self.artist,
                "duration": self.duration,
                "thumbnail": self.thumbnail,
                "sourceMeta": source
            });
            let platform = source_platform.to_string();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(600)).await;
                cache_stream(&url, &primary, &secondary, &platform, &meta).await;
            });
        }
        Reply::ok(data)
    }

    async fn tier(&self, tier: &str, queries: &[String], target: &str, skip: &HashSet<String>) -> Vec<(f64, Value)> {
        if tier != "soundcloud" && queries.len() > 1 {
            let first = Box::pin(self.tier(tier, &queries[..1], target, skip)).await;
            if first.first().is_some_and(|(score, _)| *score >= 60.0) || youtube::search_paused() {
                return first;
            }
        }
        let jobs = queries.iter().map(|q| async move {
            match tier {
                "ytmusic" => youtube::music_search(q, SearchOptions::quick(10, 3000)).await,
                "soundcloud" => soundcloud::search(q, 10, 2500, false).await,
                _ => youtube::web_search(q, false, 12).await,
            }
        });
        let mut seen = HashSet::new();
        let mut out: Vec<(f64, Value)> = Vec::new();
        for mut cand in join_all(jobs).await.into_iter().flatten() {
            let id = js::trim(&cand.at("id").string_or_empty()).to_string();
            let url = js::trim(cand.at("url").text()).to_string();
            if (tier != "soundcloud" && !is_yt_id(&id)) || skip.contains(&id) || skip.contains(&url) {
                continue;
            }
            let key = if id.is_empty() { url } else { id };
            if key.is_empty() || !seen.insert(key) {
                continue;
            }
            if !same_song(target, cand.at("title").text())
                || (tier == "soundcloud" && !faithful_upload(target, &self.artist, &cand))
            {
                continue;
            }
            let (want, have) = (self.duration.number_or_zero(), cand.at("duration").number_or_zero());
            if tier == "soundcloud" && want > 0.0 && have > 0.0 && (want - have).abs() > 30.0 {
                continue;
            }
            cand["platform"] = json!(tier);
            let score = score_candidate(target, &self.artist, self.duration.number_or_zero(), &cand);
            out.push((score, cand));
        }
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out
    }

    async fn try_batch(&mut self, picks: &[&Value], tier: &str, failed: &mut HashSet<String>) -> Option<Found> {
        for cand in picks {
            let (id, url) = (cand.at("id").string_or_empty(), cand.at("url").string_or_empty());
            failed.extend([&id, &url].into_iter().filter(|s| !s.is_empty() && (tier == "soundcloud" || **s == id)).cloned());
            let stream = match tier {
                "soundcloud" => self.soundcloud(&url, &id).await,
                _ if self.force_ytdlp => None,
                _ => youtube::direct_stream(&id, &self.quality).await,
            };
            if let Some(url) = stream {
                return Some(Found { url, id: Some(id), source: Some(source_meta(cand, tier)) });
            }
        }
        if tier == "soundcloud" {
            return None;
        }
        let first = picks.first()?;
        let id = first.at("id").text();
        let url = self.youtube_dlp(id).await?;
        Some(Found { url, id: Some(id.to_string()), source: Some(source_meta(first, tier)) })
    }
}

async fn first_playable(raw: &str) -> Option<String> {
    for line in http_lines(raw) {
        if youtube::playable(&line, None).await {
            return Some(line);
        }
    }
    None
}

pub fn is_http(url: &str) -> bool {
    jre!(r"^https?:\/\/", "i").test(url)
}

pub async fn info(q: &Query) -> Reply {
    let timeout = q.int("timeout").map_or(20, |t| t.clamp(5, 30)) as u64;
    match tokio::time::timeout(Duration::from_secs(timeout), resolve(q, timeout)).await {
        Ok(reply) => reply,
        Err(_) => Reply::fail(504, "Stream resolution timed out"),
    }
}

async fn resolve(q: &Query, timeout: u64) -> Reply {
    let mut platform = q.or("source", q.or("platform", "ytmusic")).to_string();
    let mut title = q.get("title").to_string();
    let artist = strip_topic(q.get("artist"));
    let mut url = soundcloud_url(q.get("url"));
    let raw_id = q.get("id");
    let bust = !q.get("bust").is_empty();
    let for_share = q.get("forShare") == "1";
    let force_ytdlp = q.get("forceYtDlp") == "1";
    let quality = q.or("quality", "medium").to_string();
    let fallback = js::trim(q.get("q")).to_string();
    let exact = q.flag("exact");
    let origin = js::trim(&q.get("platform").to_lowercase()).to_string();
    let source = js::trim(&q.get("source").to_lowercase()).to_string();
    let known_source = SOURCES.contains(&source.as_str());
    let reset = q.flag("resetSource");
    let switch = q.flag("switchSource");
    if exact && known_source {
        platform = source.clone();
    }
    let mut clean = clean_id(raw_id);
    if clean.is_empty() {
        if let Some((_, rest)) = url.split_once("v=") {
            clean = clean_id(rest.split('&').next().unwrap_or(""));
        }
    }
    let exact_id = if is_yt_id(raw_id) {
        js::trim(raw_id).to_string()
    } else if is_yt_id(&clean) {
        clean.clone()
    } else {
        extract_yt_id(&url)
    };
    if clean.is_empty() {
        clean = exact_id.clone();
    }
    const OTHER_ORIGINS: [&str; 13] = [
        "soundcloud", "spotify", "local", "deezer", "itunes", "apple", "yandex", "tiktok", "vk", "genius", "lastfm",
        "musicbrainz", "archive",
    ];
    let lower_platform = platform.to_lowercase();
    let origin_platform = if !origin.is_empty() {
        origin.clone()
    } else if OTHER_ORIGINS.contains(&lower_platform.as_str()) {
        lower_platform
    } else {
        String::new()
    };
    let yt_origin = matches!(origin_platform.as_str(), "youtube" | "ytmusic")
        || (origin_platform.is_empty() && source.is_empty() && jre!(r"(?:youtube\.com|youtu\.be)", "i").test(&url));
    let switching = reset || switch || (!source.is_empty() && !origin.is_empty() && source != origin);
    let on_soundcloud = |u: &str| jre!(r"soundcloud\.com", "i").test(u);
    let is_sc = platform == "soundcloud" || origin == "soundcloud" || source == "soundcloud" || on_soundcloud(&url);
    if exact_id.is_empty() && jre!("cand_|dz_|it_|sp_|ym_|gn_|lfm_|mb_|ia_|tt_|vk_", "i").test(&url) {
        url.clear();
    }
    if is_sc && title.is_empty() && artist.is_empty() {
        if let Some(slug) = jre!(r"soundcloud\.com\/[^/]+\/([^/?#]+)").group(&url, 1).filter(|s| s != "sets") {
            title = js::trim(&jre!(r"[-_]+").replace_all(&slug, " ")).to_string();
        }
    }
    if !METADATA_PATH.exists() {
        store::with_meta(|m| (m.clear(), false));
    }
    let meta_key = store::meta_key(&artist, &title);
    let has_meta = !meta_key.is_empty();
    let fresh_source = reset || switching;
    let mut cached = if fresh_source { None } else { store::find_cached(&clean) };
    if !fresh_source && cached.is_none() && has_meta {
        cached = store::find_cached_by_meta(&title, &artist);
    }
    let own_id = if clean.is_empty() { exact_id.clone() } else { clean.clone() };
    let mut cached = cached.filter(|path| {
        let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let indexed = store::meta_of(&id);
        let known = indexed.at("sourceMeta").clone();
        let saved = store::saved_source(&artist, &title).unwrap_or_default();
        trusted(&title, &artist, &own_id, if known.truthy() { &known } else { saved.at("sourceMeta") })
    });
    if force_ytdlp {
        if let Some(path) = cached.take() {
            let _ = std::fs::remove_file(path);
        }
    }
    if let Some(path) = cached.filter(|_| !for_share) {
        let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let saved = store::saved_source(&artist, &title).unwrap_or_default();
        let indexed = store::meta_of(&id);
        let pick = |a: &Value, b: &Value, c: &str| youtube::or_str(a, youtube::or_str(b, c));
        let none = Value::Null;
        let resolved = pick(saved.at("resolvedId"), indexed.at("id"), &id);
        let source = [saved.at("sourceMeta"), indexed.at("sourceMeta")].into_iter().find(|v| v.truthy()).cloned();
        let source = source.unwrap_or_else(|| {
            json!({
                "id": resolved,
                "title": pick(indexed.at("title"), &none, &title),
                "artist": pick(indexed.at("artist"), &none, &artist),
                "thumbnail": pick(indexed.at("thumbnail"), &none, q.get("thumbnail")),
                "platform": pick(saved.at("platform"), indexed.at("platform"), &platform),
                "url": pick(saved.at("url"), &none, &url)
            })
        });
        let e = encode_component;
        return Reply::ok(json!({
            "success": true,
            "isLocal": true,
            "cachedId": id,
            "resolvedId": resolved,
            "sourceMeta": source,
            "streamUrl": format!(
                "http://127.0.0.1:{}/api/local-track?id={}&title={}&artist={}",
                active_port(), e(&id), e(&title), e(&artist)
            )
        }));
    }
    if !bust && !fresh_source && !for_share && has_meta {
        if let Some(name) = downloads::find(&title, &artist) {
            return Reply::ok(json!({
                "success": true,
                "isLocal": true,
                "isDownload": true,
                "streamUrl": format!(
                    "http://127.0.0.1:{}/api/downloaded-track?name={}", active_port(), encode_component(&name)
                )
            }));
        }
    }
    let main = [&clean, &url, &fallback, &meta_key].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
    let cache_key = format!("{}_{quality}", main.to_lowercase());
    let mut cache_keys = vec![cache_key.clone()];
    if !clean.is_empty() {
        cache_keys.push(format!("{}_{quality}", clean.to_lowercase()));
    }
    if has_meta {
        cache_keys.push(format!("{meta_key}\0{quality}"));
    }
    let lookup = |keys: &[String]| keys.iter().find_map(|k| URLS.get(k));
    if force_ytdlp || bust || fresh_source {
        cache_keys.iter().for_each(|k| {
            URLS.remove(k);
        });
    } else if !for_share {
        if let Some(hit) = lookup(&cache_keys) {
            if !expired(&hit) {
                return Reply::ok(hit.data);
            }
            cache_keys.iter().for_each(|k| {
                URLS.remove(k);
            });
        }
    }
    if !bust && !force_ytdlp && !fresh_source {
        let waiter = lock(&INFLIGHT).get(&cache_key).cloned();
        if let Some(mut waiter) = waiter {
            let wait = Duration::from_millis((timeout * 1000).clamp(1000, 15_000));
            let ready = tokio::time::timeout(wait, waiter.wait_for(Option::is_some)).await;
            let stream = ready.ok().and_then(Result::ok).and_then(|v| v.clone());
            if let Some(stream) = stream {
                let data = lookup(&cache_keys).filter(|e| !expired(e)).map_or_else(|| stream_data(&stream), |e| e.data);
                return Reply::ok(data);
            }
        }
    }
    if yt_origin && !exact_id.is_empty() && !url.starts_with("http") {
        url = watch_url(&exact_id);
    }
    let lead = Lead::start(&cache_key);
    let queries = search_queries(&artist, &title, &fallback);
    let cycle_key =
        [&meta_key, &clean].into_iter().find(|s| !s.is_empty()).or(queries.first()).cloned().unwrap_or_default();
    let mut job = Job {
        url,
        clean_id: clean,
        exact_id,
        platform,
        title,
        artist,
        duration: json!(q.or("duration", "0")),
        thumbnail: q.get("thumbnail").to_string(),
        quality,
        for_share,
        force_ytdlp,
        soundcloud: is_sc,
        need_auth: false,
        cache_keys,
        cycle_key,
        prefetch: q.flag("prefetch"),
        allow_cache: q.flag("allowCache"),
    };
    let mut failed: HashSet<String> =
        q.get("blocked").split(',').map(js::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
    let direct_ok = yt_origin && is_yt_id(&job.exact_id) && !switching && !failed.contains(&job.exact_id);

    if !for_share
        && exact
        && source == "soundcloud"
        && !reset
        && is_http(&job.url)
        && on_soundcloud(&job.url)
        && !failed.contains(&job.url)
        && !failed.contains(&job.clean_id)
    {
        return match job.soundcloud(&job.url, &job.clean_id).await {
            Some(stream) => {
                let id = Some(job.clean_id.clone());
                finish(&lead, &job, Found { url: stream, id, source: None })
            }
            None => Reply::json(
                502,
                &json!({ "success": false, "exact": true, "needAuth": false, "error": "could not extract exact audio stream" }),
            ),
        };
    }
    if direct_ok {
        let id = job.exact_id.clone();
        if let Some(stream) = job.youtube(&id).await {
            let source = (!for_share).then(|| {
                json!({
                    "id": id,
                    "title": job.title,
                    "artist": job.artist,
                    "thumbnail": if job.thumbnail.is_empty() { yt_thumb(&id) } else { job.thumbnail.clone() },
                    "url": watch_url(&id),
                    "platform": if origin_platform == "youtube" { "youtube" } else { "ytmusic" }
                })
            });
            return finish(&lead, &job, Found { url: stream, id: Some(id), source });
        }
        failed.insert(id);
    }
    if is_sc && !switching && !for_share && !force_ytdlp && on_soundcloud(&job.url) && !failed.contains(&job.url) {
        let (link, id) = (job.url.clone(), job.clean_id.clone());
        if let Some(stream) = job.soundcloud(&link, &id).await {
            return finish(&lead, &job, Found { url: stream, id: Some(id), source: None });
        }
        failed.extend([link, id].into_iter().filter(|s| !s.is_empty()));
    }
    let saved = if has_meta { store::saved_source(&job.artist, &job.title) } else { None };
    let saved = saved.filter(|s| trusted(&job.title, &job.artist, &own_id, s.at("sourceMeta")));
    if !fresh_source && !force_ytdlp {
        if let Some(saved) = &saved {
            let id = js::trim(&saved.at("resolvedId").string_or_empty()).to_string();
            let link = js::trim(&saved.at("url").string_or_empty()).to_string();
            let source = Some(saved.at("sourceMeta").clone()).filter(|v| v.truthy());
            if saved.at("platform").text() == "soundcloud"
                && !(id.is_empty() && link.is_empty())
                && !failed.contains(&id)
                && !failed.contains(&link)
            {
                if let Some(stream) = job.soundcloud(&link, &id).await {
                    return finish(&lead, &job, Found { url: stream, id: Some(id), source });
                }
            } else if is_yt_id(&id) && !failed.contains(&id) {
                if let Some(stream) = job.youtube(&id).await {
                    return finish(&lead, &job, Found { url: stream, id: Some(id), source });
                }
                failed.insert(id);
            }
        }
    }
    if !queries.is_empty() {
        let cycle = CYCLES.get(&job.cycle_key);
        let previous = saved.filter(|_| cycle.is_none());
        let last = cycle
            .as_ref()
            .map(|c| c.last.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| previous.as_ref().map(|p| p.at("platform").string_or_empty()))
            .unwrap_or_default();
        let start = if reset || switch {
            let start = if known_source && source != last {
                source.as_str()
            } else if !last.is_empty() {
                next_source(&last)
            } else {
                next_source(&origin)
            };
            if let Some(mut cycle) = cycle {
                if start == "ytmusic" && last == "youtube" {
                    cycle.tried.clear();
                    CYCLES.set(job.cycle_key.clone(), cycle);
                } else {
                    failed.extend(cycle.tried);
                }
            }
            if let Some(p) = &previous {
                failed.extend(
                    [p.at("resolvedId"), p.at("url")].map(Js::string_or_empty).into_iter().filter(|s| !s.is_empty()),
                );
            }
            start
        } else if known_source {
            source.as_str()
        } else if youtube::refusing() {
            "soundcloud"
        } else {
            "ytmusic"
        };
        let first = SOURCES.iter().position(|s| *s == start).unwrap_or(0);
        let target = [&job.title, &fallback].into_iter().find(|s| !s.is_empty()).unwrap_or(&queries[0]).clone();
        let max = if job.need_auth || youtube::refusing() { 1 } else { 3 };
        let mut rest: Vec<(f64, Value, &str)> = Vec::new();
        for offset in 0..SOURCES.len() {
            let tier = SOURCES[(first + offset) % SOURCES.len()];
            let ranked = job.tier(tier, &queries, &target, &failed).await;
            let strong: Vec<&Value> = ranked.iter().filter(|(s, _)| *s >= 40.0).take(max).map(|(_, c)| c).collect();
            if !strong.is_empty() {
                if let Some(found) = job.try_batch(&strong, tier, &mut failed).await {
                    return finish(&lead, &job, found);
                }
            }
            rest.extend(ranked.into_iter().filter(|(s, _)| *s < 40.0 && *s >= 20.0).map(|(s, c)| (s, c, tier)));
        }
        rest.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, cand, tier) in rest.iter().take(2) {
            if let Some(found) = job.try_batch(&[cand], tier, &mut failed).await {
                return finish(&lead, &job, found);
            }
        }
    }
    if for_share {
        return share_fallback(&job).await;
    }
    let protected = soundcloud::protected(&job.url);
    let refused = youtube::search_paused();
    let error = match (protected, refused) {
        (true, true) => "SoundCloud only has a copy-protected version, and YouTube is refusing searches right now",
        (true, false) => "only a copy-protected version was found",
        (false, true) => "YouTube is refusing searches right now, try again later",
        _ if youtube::refusing() => "YouTube refused this song and no other source has it, try again later",
        _ => "the right version of this song was not found",
    };
    Reply::json(
        500,
        &json!({ "success": false, "needAuth": job.need_auth, "protected": protected, "refused": refused, "error": error }),
    )
}

fn finish(lead: &Lead, job: &Job, found: Found) -> Reply {
    let url = found.url.clone();
    let reply = job.reply(found);
    lead.done.send_replace(Some(url));
    reply
}

async fn share_fallback(job: &Job) -> Reply {
    let (mut stream, mut page) = (String::new(), String::new());
    if !job.title.is_empty() || !job.artist.is_empty() {
        let lead = if job.artist.is_empty() { String::new() } else { format!("{} - ", job.artist) };
        let args = ytdlp::strings(&[
            "--no-config", "--no-warnings", "--no-playlist", "--extractor-args", &ytdlp::extractor_args(), "--print",
            "%(webpage_url)s\n%(url)s", "-f", "bestaudio[ext=m4a]/bestaudio",
            &format!("ytsearch1:{} audio", js::trim(&format!("{lead}{}", job.title))),
        ]);
        if let Ok(raw) = ytdlp::run(&args, 10_000, ytdlp::Options::default()).await {
            let lines: Vec<&str> = raw.lines().map(js::trim).filter(|l| !l.is_empty()).collect();
            match lines.as_slice() {
                [first, second, ..] => (page, stream) = (first.to_string(), second.to_string()),
                [one] if one.starts_with("http") && (one.contains("youtube.com") || one.contains("youtu.be")) => {
                    page = one.to_string();
                }
                [one] if one.starts_with("http") => stream = one.to_string(),
                _ => {}
            }
        }
    }
    if page.is_empty() {
        let on_yt = job.url.contains("youtube.com") || job.url.contains("youtu.be");
        if on_yt {
            page = job.url.clone();
        } else if !job.clean_id.is_empty() && !job.soundcloud && matches!(job.platform.as_str(), "youtube" | "ytmusic") {
            page = watch_url(&job.clean_id);
        }
    }
    Reply::ok(json!({ "success": true, "streamUrl": stream, "shareWebUrl": page }))
}

pub async fn prefetch(url: &str, id: &str, platform: &str) {
    let url = soundcloud_url(url);
    let mut clean = clean_id(id);
    if clean.is_empty() {
        if let Some((_, rest)) = url.split_once("v=") {
            clean = clean_id(rest.split('&').next().unwrap_or(""));
        }
    }
    let key = format!("{}_medium", if clean.is_empty() { &url } else { &clean }.to_lowercase());
    if lock(&PREFETCHING).len() > 2 || URLS.has(&key) || lock(&INFLIGHT).contains_key(&key) {
        return;
    }
    let Some(_mark) = Marked::new(&PREFETCHING, &key) else { return };
    let lead = Lead::start(&key);
    let stream = if platform == "soundcloud" || url.contains("soundcloud.com") {
        soundcloud::direct_stream(if url.is_empty() { &clean } else { &url }, "").await
    } else if !extract_yt_id(&clean).is_empty() {
        youtube::direct_stream(&clean, "medium").await
    } else {
        None
    };
    if let Some(stream) = stream {
        remember(&[key], &stream_data(&stream));
        lead.done.send_replace(Some(stream));
    }
}

fn track_meta(id: &str, meta: &Value, platform: &str, size: u64, auto: bool) -> Value {
    json!({
        "id": id,
        "title": meta.at("title").string_or_empty(),
        "artist": meta.at("artist").string_or_empty(),
        "duration": if meta.at("duration").truthy() { meta.at("duration").clone() } else { json!(0) },
        "thumbnail": meta.at("thumbnail").string_or_empty(),
        "platform": platform,
        "sourceMeta": meta.at("sourceMeta"),
        "isAutoCache": auto,
        "fileSize": size
    })
}

fn spawn_thumbnail(id: &str, meta: &Value) {
    let thumb = meta.at("thumbnail").text();
    if !thumb.is_empty() {
        tokio::spawn(covers::cache_thumbnail(id.to_string(), thumb.to_string()));
    }
}

async fn fetch_to(url: &str, temp: &Path) -> Result<u64, String> {
    if url.contains(".m3u8") {
        let ffmpeg = resolve_binary("ffmpeg").ok_or("ffmpeg unavailable for HLS cache")?;
        let out = temp.to_string_lossy();
        let args = ["-y", "-i", url, "-vn", "-c:a", "aac", "-b:a", "192k", &out];
        let done = process::run(ffmpeg, args, Duration::from_secs(120)).await?;
        if !done.ok() {
            return Err(format!("ffmpeg exit {:?}", done.code));
        }
    } else {
        let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
        let mut req = Request::get(url).ua(youtube::UA_WEB).timeout(45_000);
        if youtube::is_googlevideo(&parsed) {
            req = req.ua(youtube::video_ua(&parsed)).header("Range", "bytes=0-").ipv6(youtube::ipv6_bound(url));
        }
        let mut res = req.send().await?;
        if !res.ok() {
            return Err(format!("HTTP {}", res.status()));
        }
        let mut file = tokio::fs::File::create(temp).await.map_err(|e| e.to_string())?;
        while let Some(chunk) = res.chunk().await? {
            tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await.map_err(|e| e.to_string())?;
        }
        tokio::io::AsyncWriteExt::flush(&mut file).await.map_err(|e| e.to_string())?;
    }
    std::fs::metadata(temp).map(|m| m.len()).map_err(|e| e.to_string())
}

pub async fn cache_stream(url: &str, primary: &str, secondary: &str, platform: &str, meta: &Value) {
    let meta_id = store::meta_cache_id(meta.at("artist").text(), meta.at("title").text());
    let ids: IndexSet<String> =
        [clean_id(primary), clean_id(secondary), meta_id].into_iter().filter(|s| !s.is_empty()).collect();
    let Some(main) = ids.first().filter(|_| !url.is_empty()) else { return };
    if ids.iter().any(|id| lock(&DOWNLOADING).contains(id) || store::find_cached(id).is_some()) {
        return;
    }
    let hls = url.contains(".m3u8");
    let ext = if hls {
        ".m4a"
    } else if url.contains("mime=audio%2Fwebm") || url.contains("mime=audio/webm") {
        ".webm"
    } else if url.contains(".mp3") {
        ".mp3"
    } else {
        ".m4a"
    };
    let temp = CACHE_DIR.join(format!("{main}.temp{ext}"));
    spawn_thumbnail(main, meta);
    let result = {
        let Some(_mark) = Marked::new(&DOWNLOADING, main) else { return };
        let result = fetch_to(url, &temp).await;
        match result {
            Ok(size) if size > 16_000 => {
                if std::fs::rename(&temp, CACHE_DIR.join(format!("{main}{ext}"))).is_ok() {
                    let fallback = if hls { "soundcloud" } else { "ytmusic" };
                    let platform = if platform.is_empty() { fallback } else { platform };
                    store::save_track_meta(main, track_meta(main, meta, platform, size, true));
                    store::schedule_lru();
                }
                Ok(())
            }
            other => {
                let _ = std::fs::remove_file(&temp);
                other.map(|_| ())
            }
        }
    };
    if result.is_err() {
        if let Some(id) = [secondary, primary].into_iter().find(|id| looks_like_yt_id(js::trim(id))) {
            download_to_cache(&watch_url(id), if primary.is_empty() { id } else { primary }, platform, meta).await;
        }
    }
}

pub async fn download_to_cache(url: &str, track_id: &str, platform: &str, meta: &Value) {
    let id = clean_id(track_id);
    if store::find_cached(&id).is_some() {
        return;
    }
    let Some(_mark) = Marked::new(&DOWNLOADING, &id) else { return };
    let prefix = format!("{id}.temp");
    let template = CACHE_DIR.join(format!("{prefix}.%(ext)s"));
    let mut args = ytdlp::strings(&[
        "--no-config", "--no-playlist", "--no-check-certificates", "--no-warnings", "-x", "--audio-format", "best",
        "-o", &template.to_string_lossy(),
    ]);
    if platform == "youtube" {
        args.extend(["--extractor-args".into(), ytdlp::extractor_args()]);
    }
    args.push(url.to_string());
    spawn_thumbnail(&id, meta);
    let Ok(_slot) = ytdlp::BACKGROUND.acquire().await else { return };
    let options = ytdlp::Options { no_cookies: true, quiet: false };
    let result = ytdlp::run(&args, 600_000, options).await;
    let leftovers: Vec<_> = std::fs::read_dir(&*CACHE_DIR)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix)))
        .collect();
    if let Err(e) = result {
        let title = meta.at("title").text();
        logger::log("error", &format!("Download failure: {} ({e})", if title.is_empty() { track_id } else { title }));
    } else if let Some(file) = leftovers.iter().find(|p| p.extension().is_some_and(|e| e != "part")) {
        let size = std::fs::metadata(file).map_or(0, |m| m.len());
        let ext = file.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        if size > 60_000 && std::fs::rename(file, CACHE_DIR.join(format!("{id}.{ext}"))).is_ok() {
            let protected = id.starts_with("tt_") || platform == "tiktok";
            let name = if platform.is_empty() { "youtube" } else { platform };
            let mut fields = track_meta(track_id, meta, name, size, !protected);
            if let Some(map) = fields.as_object_mut() {
                map.shift_remove("sourceMeta");
            }
            store::save_track_meta(&id, fields);
            if !protected {
                store::schedule_lru();
            }
        }
    }
    for path in leftovers {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_prefer_exact_artist_and_reject_variants() {
        let hit = json!({ "title": "Fever", "artist": "Buckshot", "duration": 180 });
        assert_eq!(score_candidate("Fever", "Buckshot", 180.0, &hit), 145.0);
        let slowed = json!({ "title": "Fever (Slowed)", "artist": "Buckshot", "duration": 230 });
        assert_eq!(score_candidate("Fever", "Buckshot", 180.0, &slowed), 0.0);
        assert_eq!(score_candidate("Fever", "Buckshot", 180.0, &json!({ "title": "" })), -999.0);
    }

    #[test]
    fn altered_versions_are_not_the_same_song() {
        for (wanted, found, same) in [
            ("Nights", "frank ocean - nights (slowed+reverb)slater", false),
            ("Ivy", "Frank Ocean - Ivy (Captain Planet Bootleg)", false),
            ("Superpower (feat. Frank Ocean)", "Superpower - Beyoncé (feat. Frank Ocean) repeated", false),
            ("C U Girl", "C U GiiiiiiiiRL", false),
            ("Пойдем со мною", "[original speed]:: пойдем со мною — bigpluggssd", false),
            ("Lost", "Lost (sped up)", false),
            ("addiction (Slowed)", "addiction", false),
            ("addiction (Slowed)", "addiction (slowed + reverb)", true),
            ("Lost", "lost - frank ocean", true),
            ("1999 (feat. Harlem)", "Hev Abi - 1999 feat. Harlem", true),
            ("Thugged Out (feat. Kodak Black)", "Thugged Out", true),
            ("Get Lucky (Radio Edit - feat. Pharrell Williams)", "Get Lucky (feat. Pharrell Williams)", true),
            ("Live Forever", "Oasis - Live Forever", true),
        ] {
            assert_eq!(same_song(wanted, found), same, "{wanted} / {found}");
        }
        assert!(trusted("Ivy", "Frank Ocean", "5", &json!({ "id": "5", "title": "Ivy (Bootleg)" })));
        assert!(!trusted("Ivy", "Frank Ocean", "7", &json!({ "id": "5", "title": "Ivy (Bootleg)" })));
        for (title, artist, found, by, fine) in [
            ("Ivy", "Frank Ocean", "Frank Ocean + Wizkid = Ivy", "Duncan Gerow 2", false),
            ("Lost", "Frank Ocean", "lost - frank ocean", "swinstanley06", true),
            ("1999 (feat. Harlem)", "Hev Abi", "Hev Abi - 1999 feat. Harlem", "tristan", true),
            ("Dominga", "La Mave", "La Mave - Dominga Ft. Nateman", "chøwder", true),
            ("Murder on My Mind", "YNW Melly", "YNW MELLY - MURDER ON MY MIND Prod By; SMKEXCLSV", "YNW Melly", true),
            ("Ivy", "Frank Ocean", "Frank Ocean Ivy for my girlfriend", "someone", false),
        ] {
            let cand = json!({ "title": found, "artist": by });
            assert_eq!(faithful_upload(title, artist, &cand), fine, "{found}");
        }
    }

    #[test]
    fn queries_are_unique() {
        assert_eq!(search_queries("A", "B", "B A"), ["A - B", "B A"]);
        assert_eq!(search_queries("", " B  C ", ""), ["B C"]);
    }
}
