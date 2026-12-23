use super::lyric_sources::{self as sources, has_times, is_instrumental, provider_name, Found};
use super::reply::Reply;
use super::request::{BodyError, Query, Req};
use super::store::lyrics_key;
use super::text::is_lyrics_explicit;
use super::words::{to_lrc, Timed};
use super::youtube::or_str;
use crate::cache::{lock, Memo};
use crate::js::{self, encode_component, Js};
use crate::net::get_json_with;
use crate::paths::{CUSTOM_LYRICS_DIR, LYRICS_DIR};
use crate::jre;
use futures_util::future::{join_all, BoxFuture, FutureExt};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use tokio::fs;

#[derive(Clone, Default)]
struct Entry {
    text: String,
    provider: String,
    custom: bool,
    instrumental: bool,
}

impl Entry {
    fn new(text: impl Into<String>, provider: impl Into<String>) -> Self {
        Self { text: text.into(), provider: provider.into(), ..Self::default() }
    }

    fn reply(&self) -> Reply {
        if self.instrumental {
            return Reply::ok(json!({
                "success": true, "instrumental": true, "syncedLyrics": "", "plainLyrics": "", "provider": ""
            }));
        }
        let provider = provider_name(&self.provider);
        Reply::ok(json!({
            "success": true,
            "lyrics": self.text,
            "isCustom": self.custom,
            "provider": if provider.is_empty() && self.custom { "local" } else { &provider },
            "isExplicit": is_lyrics_explicit(&self.text)
        }))
    }
}

static CACHE: LazyLock<Memo<Entry>> = LazyLock::new(|| Memo::new(60));
static KEYS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn cache_key(title: &str, artist: &str, source: &str) -> String {
    format!("{artist}:{title}:{source}").to_lowercase()
}

fn forget(title: &str, artist: &str) {
    let prefix = cache_key(title, artist, "");
    lock(&KEYS).retain(|k| {
        let ours = k.starts_with(&prefix);
        if ours {
            CACHE.remove(k);
        }
        !ours
    });
}

fn custom_path(title: &str, artist: &str) -> PathBuf {
    CUSTOM_LYRICS_DIR.join(format!("{}.lrc", lyrics_key(title, artist)))
}

fn legacy_path(title: &str, artist: &str) -> PathBuf {
    let safe = |s: &str, f: &str| jre!(r"[^\w\s-]").replace_all(if s.is_empty() { f } else { s }, "_");
    let name = format!("{}_{}.lrc", safe(artist, "unknown"), safe(title, "untitled")).to_lowercase();
    CUSTOM_LYRICS_DIR.join(jre!(r"\s+").replace_all(&name, "_"))
}

fn fetched_path(title: &str, artist: &str, source: &str) -> PathBuf {
    let kind = if source == "genius" { "genius" } else { "lrc" };
    LYRICS_DIR.join(format!("{}_strict_v2_{kind}.lrc", lyrics_key(title, artist)))
}

fn side_file(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".provider");
    name.into()
}

async fn stored_provider(path: &Path) -> String {
    provider_name(&fs::read_to_string(side_file(path)).await.unwrap_or_default())
}

async fn remove(path: &Path) {
    let _ = fs::remove_file(path).await;
    let _ = fs::remove_file(side_file(path)).await;
}

async fn from_disk(title: &str, artist: &str, source: &str) -> Option<Entry> {
    let mut path = custom_path(title, artist);
    if !path.exists() && title.is_ascii() && artist.is_ascii() {
        path = legacy_path(title, artist);
    }
    if let Ok(text) = fs::read_to_string(&path).await {
        return Some(Entry { custom: true, ..Entry::new(text, or_str(&json!(stored_provider(&path).await), "local")) });
    }
    if is_instrumental(title, artist) {
        return Some(Entry { instrumental: true, ..Entry::default() });
    }
    let path = fetched_path(title, artist, source);
    let text = String::from_utf8_lossy(&fs::read(&path).await.ok()?).into_owned();
    if text.contains('\u{FFFD}') {
        remove(&path).await;
        return None;
    }
    let mut provider = stored_provider(&path).await;
    if provider.is_empty() {
        provider = if source == "auto" { "lrclib".into() } else { provider_name(source) };
    }
    Some(Entry::new(text, provider))
}

fn from_words(found: Option<Timed>, fallback: &str) -> Entry {
    found.map_or_else(|| Entry::new("", fallback), |t| Entry::new(to_lrc(&t.lines), t.provider))
}

async fn automatic(title: &str, artist: &str, duration: f64) -> Entry {
    let lrc = tokio::spawn({
        let (title, artist) = (title.to_string(), artist.to_string());
        async move { sources::lrclib(&title, &artist).await }
    });
    if let Some(found) = sources::tier_one(title, artist, duration).await {
        lrc.abort();
        return from_words(Some(found), "");
    }
    let (second, lrc) = tokio::join!(sources::tier_two(title, artist, duration), lrc);
    let lrc = lrc.ok().flatten();
    if second.is_some() {
        return from_words(second, "");
    }
    if lrc.as_ref().is_some_and(|l| l.instrumental) {
        return Entry { instrumental: true, ..Entry::default() };
    }
    let mut plain = Entry::default();
    let mut timed = |found: Option<Found>, provider: &str| {
        let found = found?;
        if has_times(&found.synced) || (provider == "lrclib" && has_times(found.best())) {
            return Some(Entry::new(found.best(), provider));
        }
        let text = if provider == "lrclib" { found.best() } else { &found.plain };
        if plain.text.is_empty() && !text.is_empty() {
            plain = Entry::new(text, provider);
        }
        None
    };
    if let Some(entry) = timed(lrc, "lrclib") {
        return entry;
    }
    if let Some(entry) = timed(sources::musixmatch(title, artist).await, "musixmatch") {
        return entry;
    }
    if let Some(entry) = timed(sources::kugou(title, artist, duration).await, "kugou") {
        return entry;
    }
    if let Some(entry) = timed(sources::netease(title, artist, duration).await, "netease") {
        return entry;
    }
    let genius = sources::genius(title, artist).await;
    if genius.is_empty() { plain } else { Entry::new(genius, "genius") }
}

async fn online(title: &str, artist: &str, source: &str, duration: f64) -> Entry {
    let text = |found: Option<Found>| found.map(|f| f.best().to_string()).unwrap_or_default();
    match source {
        "lyricsplus" => from_words(sources::lyricsplus(title, artist, duration).await, source),
        "apple-music" => from_words(sources::apple_words(title, artist, duration).await, source),
        "qqmusic" => from_words(sources::qq_words(title, artist, duration).await, source),
        "musixmatch" => match sources::richsync(title, artist, duration).await {
            Some(found) => from_words(Some(found), source),
            None => Entry::new(text(sources::musixmatch(title, artist).await), source),
        },
        "kugou" => match sources::kugou_words(title, artist, duration).await {
            Some(found) => from_words(Some(found), source),
            None => Entry::new(text(sources::kugou(title, artist, duration).await), source),
        },
        "netease" => match sources::netease_words(title, artist, duration).await {
            Some(lines) => Entry::new(to_lrc(&lines), source),
            None => Entry::new(text(sources::netease(title, artist, duration).await), source),
        },
        "genius" => Entry::new(sources::genius(title, artist).await, source),
        "lrclib" => match sources::lrclib(title, artist).await {
            Some(found) if found.instrumental => Entry { instrumental: true, ..Entry::default() },
            found => Entry::new(text(found), source),
        },
        _ => automatic(title, artist, duration).await,
    }
}

async fn load(title: String, artist: String, source: String, duration: f64, allow_online: bool) -> (Entry, Option<i64>) {
    let forever = Some(i64::from(i32::MAX));
    if let Some(entry) = from_disk(&title, &artist, &source).await {
        return (entry, forever);
    }
    if !allow_online {
        return (Entry::default(), None);
    }
    let entry = online(&title, &artist, &source, duration).await;
    if entry.instrumental {
        return (entry, forever);
    }
    if js::trim(&entry.text).is_empty() || entry.text.contains('\u{FFFD}') {
        return (Entry::default(), None);
    }
    let path = fetched_path(&title, &artist, &source);
    let _ = fs::write(&path, &entry.text).await;
    let _ = fs::write(side_file(&path), provider_name(&entry.provider)).await;
    (entry, forever)
}

pub async fn handle(q: &Query) -> Reply {
    let (title, artist) = (q.get("title").to_string(), q.get("artist").to_string());
    let source = q.or("source", "auto").to_string();
    let duration = q.float("duration");
    let allow_online = q.get("online") != "0";
    if q.flag("bust") {
        forget(&title, &artist);
        remove(&fetched_path(&title, &artist, &source)).await;
    }
    let mut key = cache_key(&title, &artist, &source);
    if !allow_online && CACHE.peek(&key).is_none() {
        key.push_str(":offline");
    }
    {
        let mut keys = lock(&KEYS);
        if !keys.contains(&key) {
            keys.push(key.clone());
            let extra = keys.len().saturating_sub(120);
            keys.drain(..extra);
        }
    }
    CACHE.get_or(&key, move || load(title, artist, source, duration, allow_online)).await.reply()
}

fn wrote(result: std::io::Result<()>) -> Reply {
    match result {
        Ok(()) => Reply::ok(json!({ "success": true })),
        Err(e) => Reply::fail(500, e.to_string()),
    }
}

pub fn save_custom(req: &mut Req) -> BoxFuture<'_, Result<Reply, BodyError>> {
    store_custom(req).boxed()
}

async fn store_custom(req: &mut Req) -> Result<Reply, BodyError> {
    let payload = match req.strict_payload().await? {
        Ok(p) => p,
        Err(e) => return Ok(Reply::fail(500, e)),
    };
    let Some(lyrics) = payload.at("lyrics").as_str() else { return Ok(Reply::fail(400, "No lyrics provided")) };
    let (title, artist) = (req.query.get("title"), req.query.get("artist"));
    let path = custom_path(title, artist);
    let written = fs::write(&path, lyrics).await;
    if js::trim(lyrics).is_empty() {
        let _ = fs::remove_file(side_file(&path)).await;
    } else {
        let mut provider = provider_name(payload.at("provider").text());
        for file in [path.clone(), fetched_path(title, artist, "auto"), fetched_path(title, artist, "genius")] {
            if provider.is_empty() {
                provider = stored_provider(&file).await;
            }
        }
        let _ = fs::write(side_file(&path), if provider.is_empty() { "local" } else { &provider }).await;
    }
    CACHE.clear();
    Ok(wrote(written))
}

pub async fn save_fetched(req: &mut Req) -> Result<Reply, BodyError> {
    let payload = match req.strict_payload().await? {
        Ok(p) => p,
        Err(e) => return Ok(Reply::fail(500, e)),
    };
    let (title, artist) = (payload.at("title").string_or_empty(), payload.at("artist").string_or_empty());
    let Some(lyrics) = payload.at("lyrics").as_str().filter(|_| !title.is_empty()) else {
        return Ok(Reply::fail(400, "Invalid parameters"));
    };
    let source = or_str(&json!(provider_name(payload.at("source").text())), "lrclib");
    let path = fetched_path(&title, &artist, &source);
    let written = fs::write(&path, lyrics).await;
    let _ = fs::write(side_file(&path), &source).await;
    forget(&title, &artist);
    Ok(wrote(written))
}

pub async fn clear(q: &Query) -> Reply {
    let (title, artist) = (q.get("title"), q.get("artist"));
    forget(title, artist);
    remove(&fetched_path(title, artist, "lrclib")).await;
    remove(&fetched_path(title, artist, "genius")).await;
    Reply::ok(json!({ "success": true }))
}

pub async fn word_lines(q: &Query) -> Reply {
    match sources::word_level(q.get("title"), q.get("artist"), q.float("duration")).await {
        Some(t) => Reply::ok(json!({ "success": true, "lines": t.to_json(), "provider": provider_name(&t.provider) })),
        None => Reply::ok(json!({ "success": false, "lines": [], "provider": "" })),
    }
}

fn lrclib_candidate(item: &Value) -> Value {
    let id = item.at("id");
    let tagged = |sep: &str| if id.truthy() { json!(format!("lrclib{sep}{}", id.string())) } else { Value::Null };
    json!({
        "id": tagged("_"),
        "provider": "lrclib",
        "providerKey": tagged(":"),
        "trackName": item.first(&["trackName", "name"]).string_or_empty(),
        "artistName": item.at("artistName").string_or_empty(),
        "duration": js::num(item.at("duration").number_or_zero()),
        "syncedLyrics": item.at("syncedLyrics").string_or_empty(),
        "plainLyrics": item.at("plainLyrics").string_or_empty(),
        "instrumental": false
    })
}

pub fn candidates(q: &Query) -> BoxFuture<'_, Reply> {
    Box::pin(async move {
        let (title, artist) = (q.get("title"), q.get("artist"));
        let (clean_title, clean_artist) = (q.or("cleanTitle", title), q.or("cleanArtist", artist));
        let duration = q.float("duration");
        let differs = clean_title != title || clean_artist != artist;
        let key = lyrics_key(clean_title, clean_artist);
        let own = |provider: &str, synced: &str, plain: &str| {
            json!({
                "id": format!("{provider}_{key}"),
                "provider": provider,
                "providerKey": format!("{provider}:{key}"),
                "trackName": clean_title,
                "artistName": clean_artist,
                "duration": js::num(duration),
                "syncedLyrics": synced,
                "plainLyrics": plain,
                "instrumental": false
            })
        };
        let names = |t: &str, a: &str| format!("track_name={}&artist_name={}", encode_component(t), encode_component(a));
        let words = |t: &str, a: &str| format!("q={}", encode_component(js::trim(&format!("{a} {t}"))));
        let mut urls = vec![
            (format!("search?{}", names(clean_title, clean_artist)), 5000),
            (format!("search?{}", words(clean_title, clean_artist)), 5000),
        ];
        if differs {
            urls.push((format!("search?{}", names(title, artist)), 5000));
            urls.push((format!("search?{}", words(title, artist)), 5000));
        }
        urls.push((format!("get?{}", names(clean_title, clean_artist)), 4000));
        let mut tasks: Vec<BoxFuture<Vec<Value>>> = Vec::new();
        for (path, timeout) in urls {
            tasks.push(
                async move {
                    let url = format!("https://lrclib.net/api/{path}");
                    let data = get_json_with(&url, timeout, &[("User-Agent", "devsize/2.0")]).await.unwrap_or_default();
                    let list = if data.is_array() { data.items() } else { std::slice::from_ref(&data) };
                    list.iter().filter(|i| i.is_object() && !i.at("instrumental").truthy()).map(lrclib_candidate).collect()
                }
                .boxed(),
            );
        }
        tasks.push(
            async {
                let found = sources::genius_candidates(title, artist, duration).await;
                if found.is_empty() && differs {
                    return sources::genius_candidates(clean_title, clean_artist, duration).await;
                }
                found
            }
            .boxed(),
        );
        tasks.push(
            async {
                let found = sources::word_level(clean_title, clean_artist, duration).await;
                found
                    .map(|t| own(&or_str(&json!(provider_name(&t.provider)), "lyricsplus"), &to_lrc(&t.lines), ""))
                    .into_iter()
                    .collect()
            }
            .boxed(),
        );
        tasks.push(
            async {
                let found = sources::musixmatch(clean_title, clean_artist).await;
                found.map(|f| own("musixmatch", &f.synced, &f.plain)).into_iter().collect()
            }
            .boxed(),
        );
        let mut seen = HashSet::new();
        let mut found: Vec<Value> = join_all(tasks).await.into_iter().flatten().collect();
        found.retain(|c| {
            let text = c.first(&["syncedLyrics", "plainLyrics"]).text();
            let id = c.at("id").string_or_empty();
            !js::trim(text).is_empty() && seen.insert(format!("{id}:{}", js::slice(text, 0, 100)))
        });
        Reply::ok(json!({ "success": true, "candidates": found }))
    })
}
