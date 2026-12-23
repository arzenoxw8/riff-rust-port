use super::reply::Reply;
use super::request::Query;
use super::store::sha1_hex;
use super::{pace, soundcloud};
use super::text::format_listeners;
use super::youtube::{self, or_num, or_str, watch_url, yt_thumb, SearchOptions};
use crate::cache::{lock, Cache, Memo};
use crate::js::{self, Js};
use crate::jre;
use crate::net::get_json_with;
use crate::paths::{read_json, DATA_DIR};
use futures_util::stream::{self, StreamExt};
use indexmap::IndexMap;
use rand::seq::SliceRandom;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const POOL: [(&str, &str); 14] = [
    ("addiction", "LONOWN"),
    ("type london", "ONDA ANDAR"),
    ("Earrings", "Malcolm Todd"),
    ("LEGACY", "PIXY"),
    ("worry (Slowed)", "LONOWN, riserayss"),
    ("poster boy", "2hollis"),
    ("the kill 2", "Lex Amarni"),
    ("Fever", "Buckshot"),
    ("cachalot", "ONDA ANDAR"),
    ("addiction (Slowed)", "LONOWN"),
    ("red weather", "ONDA ANDAR"),
    ("блюз", "урал гайсин"),
    ("священная война", "урал гайсин"),
    ("KIDSCRY2DAY", "ONDA ANDAR"),
];
const CHART_URL: &str = "https://raw.githubusercontent.com/rootscripts/riffchart/main/index.json";

static TRENDING: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static ENTRIES: LazyLock<Cache<Value>> = LazyLock::new(|| Cache::new(300));
static CHART_JOB: LazyLock<Memo<Chart>> = LazyLock::new(|| Memo::new(1));
static CHART: LazyLock<Mutex<Chart>> = LazyLock::new(|| Mutex::new(load_chart()));

#[derive(Clone, Default)]
struct Chart {
    ts: i64,
    updated: String,
    tracks: Vec<Value>,
}

fn pair_key(title: &str, artist: &str) -> String {
    format!("{}::{}", artist.to_lowercase(), title.to_lowercase())
}

fn track_key(track: &Value) -> String {
    pair_key(track.at("title").text(), track.at("artist").text())
}

async fn resolve_pool(index: usize) -> Option<Value> {
    let (title, artist) = POOL[index];
    let q = format!("{title} {artist}");
    let options = SearchOptions { limit: 4, timeout_ms: 4500, retries: 1, fallback: true };
    let hits = youtube::music_search(&q, options).await;
    let hits: Vec<&Value> = hits.iter().filter(|h| h.at("id").truthy() && h.at("thumbnail").truthy()).collect();
    let slowed = |t: &str| jre!("slowed", "i").test(t);
    if hits.is_empty() {
        let mut found = soundcloud::find_song(title, artist, 0.0).await?;
        found["title"] = json!(title);
        found["artist"] = json!(artist);
        found["cover"] = found["thumbnail"].clone();
        found["searchQuery"] = json!(q);
        return Some(found);
    }
    let hit = hits.iter().find(|h| slowed(h.at("title").text()) == slowed(title)).or(hits.first())?;
    let id = hit.at("id").text();
    Some(json!({
        "id": id,
        "videoId": id,
        "title": title,
        "artist": artist,
        "duration": js::num(hit.at("duration").number_or_zero()),
        "thumbnail": hit.at("thumbnail"),
        "cover": hit.at("thumbnail"),
        "searchQuery": q,
        "url": or_str(hit.at("url"), watch_url(id)),
        "platform": "ytmusic",
        "isExplicit": hit.at("isExplicit").truthy()
    }))
}

pub async fn trending() -> Reply {
    let signature = POOL.map(|(t, a)| format!("{t}|{a}")).join(";;");
    let file = DATA_DIR.join("curated_trending_cache_v1.json");
    let mut known = lock(&TRENDING).clone();
    if known.is_empty() {
        known = read_json(&file)
            .filter(|v| v.at("sig").text() == signature)
            .map(|v| v.at("tracks").items().to_vec())
            .unwrap_or_default();
    }
    let mut map: IndexMap<String, Value> = known
        .into_iter()
        .filter(|t| t.at("id").truthy() && t.at("thumbnail").truthy())
        .map(|t| (track_key(&t), t))
        .collect();
    let held = |i: &usize| map.get(&pair_key(POOL[*i].0, POOL[*i].1));
    let mut missing: Vec<usize> = (0..POOL.len()).filter(|i| held(i).is_none()).collect();
    let elsewhere = |i: &usize| held(i).is_some_and(|t| t.at("platform").text() == "soundcloud");
    missing.extend((0..POOL.len()).filter(elsewhere).take(if youtube::search_paused() { 0 } else { 2 }));
    let found: Vec<Option<Value>> = stream::iter(missing.iter().copied().map(resolve_pool)).buffered(14).collect().await;
    map.extend(found.into_iter().flatten().map(|t| (track_key(&t), t)));
    let mut tracks: Vec<Value> = POOL.iter().filter_map(|(t, a)| map.get(&pair_key(t, a)).cloned()).collect();
    if !tracks.is_empty() {
        *lock(&TRENDING) = tracks.clone();
        if !missing.is_empty() {
            let _ = std::fs::write(file, json!({ "sig": signature, "tracks": tracks }).to_string());
        }
    }
    tracks.shuffle(&mut rand::thread_rng());
    Reply::ok(json!({ "success": true, "tracks": tracks }))
}

fn chart_file() -> PathBuf {
    DATA_DIR.join("github-chart-cache.json")
}

fn load_chart() -> Chart {
    let Some(data) = read_json(&chart_file()) else { return Chart::default() };
    let tracks = data.at("tracks").items().to_vec();
    for t in &tracks {
        if t.at("title").truthy() && t.at("id").truthy() && !t.at("id").string().starts_with("gh_") {
            ENTRIES.set_for(track_key(t), t.clone(), 6 * 3_600_000);
        }
    }
    let ts = data.at("ts").number_or_zero() as i64;
    Chart { ts: if ts == 0 { js::now_ms() } else { ts }, updated: data.at("updatedAt").string_or_empty(), tracks }
}

fn save_chart(updated: &str, tracks: &[Value]) {
    if tracks.is_empty() {
        return;
    }
    let chart = Chart { ts: js::now_ms(), updated: updated.to_string(), tracks: tracks.to_vec() };
    let data = json!({ "ts": chart.ts, "updatedAt": chart.updated, "tracks": chart.tracks });
    let _ = std::fs::write(chart_file(), data.to_string());
    *lock(&CHART) = chart;
}

async fn resolve_entry(entry: &Value) -> Option<Value> {
    let (title, artist) = (entry.at("title").text(), entry.at("artist").text());
    let key = pair_key(title, artist);
    if let Some(hit) = ENTRIES.get(&key) {
        return Some(hit);
    }
    let q = if artist.is_empty() { title.to_string() } else { format!("{artist} - {title}") };
    let raw = js::trim(&entry.first(&["videoId", "id"]).string_or_empty()).to_string();
    let id = if super::text::looks_like_yt_id(&raw) {
        raw
    } else {
        jre!(r"(?:[?&]v=|youtu\.be\/)([a-zA-Z0-9_-]{11})").group(entry.at("url").text(), 1).unwrap_or_default()
    };
    let mut cover = entry.first(&["cover", "thumbnail", "image", "artwork", "artworkUrl"]).string_or_empty();
    if cover.is_empty() && !id.is_empty() {
        cover = yt_thumb(&id);
    }
    let track = |id: &str, title: &str, artist: &str, duration: Value, cover: &str, url: String, platform: &str, explicit: bool| {
        json!({
            "id": id,
            "title": title,
            "artist": if artist.is_empty() { "Unknown artist" } else { artist },
            "duration": duration,
            "thumbnail": cover,
            "cover": cover,
            "searchQuery": q,
            "url": url,
            "platform": platform,
            "isExplicit": explicit
        })
    };
    let duration = or_num(entry.at("duration"), 180.0);
    let explicit = entry.at("isExplicit").truthy();
    if !id.is_empty() {
        let found = track(&id, title, artist, duration, &cover, watch_url(&id), "ytmusic", explicit);
        ENTRIES.set_for(key, found.clone(), 6 * 3_600_000);
        return Some(found);
    }
    let mut hits = youtube::music_search(&q, SearchOptions::quick(1, 3200)).await;
    if hits.is_empty() {
        hits.extend(soundcloud::find_song(title, artist, entry.at("duration").number_or_zero()).await);
    }
    let Some(hit) = hits.first() else {
        let id = format!("gh_{}", &sha1_hex(&key)[..10]);
        return (!cover.is_empty())
            .then(|| track(&id, title, artist, duration, &cover, String::new(), "ytmusic", explicit));
    };
    let id = hit.at("id").text();
    let on_soundcloud = hit.at("platform").text() == "soundcloud";
    let cover = or_str(hit.at("thumbnail"), if cover.is_empty() && !on_soundcloud { yt_thumb(id) } else { cover });
    let found = track(
        id,
        title,
        if artist.is_empty() { hit.at("artist").text() } else { artist },
        or_num(hit.at("duration"), duration.number()),
        &cover,
        or_str(hit.at("url"), watch_url(id)),
        &or_str(hit.at("platform"), "ytmusic"),
        explicit || hit.at("isExplicit").truthy(),
    );
    ENTRIES.set_for(key, found.clone(), if on_soundcloud { 3_600_000 } else { 6 * 3_600_000 });
    Some(found)
}

fn estimated_listeners(track: &Value, index: usize, total: usize) -> f64 {
    let rank = track.at("rank").number_or_zero();
    if rank > 50_000.0 {
        return js::math_round(rank);
    }
    let s = |k: &str| track.at(k).string_or_empty();
    let key = format!("{}:{}:{}:{index}", s("id"), s("title"), s("artist"));
    let hash = key.encode_utf16().fold(0i32, |h, c| (h << 5).wrapping_sub(h).wrapping_add(i32::from(c)));
    let variance = f64::from(hash.unsigned_abs() % 160_000) - 80_000.0;
    let progress = index as f64 / total.saturating_sub(1).max(1) as f64;
    js::math_round(3_200_000.0 - progress * 3_020_000.0 + variance).clamp(180_000.0, 3_200_000.0)
}

fn decorate(tracks: Vec<Value>) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut list: Vec<Value> = tracks
        .into_iter()
        .filter(|t| {
            let title = t.at("title").text();
            if title.is_empty() || title.eq_ignore_ascii_case("untitled") {
                return false;
            }
            let key = format!("{} {}", js::trim(title), js::trim(t.at("artist").text())).to_lowercase();
            seen.insert(jre!(r"[^\p{L}\p{N}]").replace_all(&key, ""))
        })
        .take(50)
        .collect();
    let total = list.len();
    for (index, t) in list.iter_mut().enumerate() {
        if !t.at("listenersText").truthy() {
            let n = estimated_listeners(t, index, total);
            t["listeners"] = js::num(n);
            t["listenersText"] = json!(format_listeners(n));
        }
    }
    list
}

async fn fetch_chart() -> Chart {
    let headers = [("Accept", "application/json"), ("Cache-Control", "no-cache")];
    let payload = get_json_with(CHART_URL, 6500, &headers).await.unwrap_or_default();
    let list = if payload.is_array() { payload.items() } else { payload.at("tracks").items() };
    let updated = payload.at("updatedAt").string_or_empty();
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for item in list.iter().filter(|i| i.is_object()) {
        let title = js::trim(&item.first(&["title", "name"]).string_or_empty()).to_string();
        let artist = js::trim(&item.first(&["artist", "author"]).string_or_empty()).to_string();
        if title.is_empty() || !seen.insert(pair_key(&title, &artist)) {
            continue;
        }
        let mut entry = item.clone();
        entry["title"] = json!(title);
        entry["artist"] = json!(artist);
        entries.push(entry);
        if entries.len() >= 50 {
            break;
        }
    }
    let rest = entries.split_off(entries.len().min(12));
    let first: Vec<Option<Value>> =
        stream::iter(entries.iter().map(resolve_entry)).buffered(12).collect().await;
    let first: Vec<Value> = first.into_iter().flatten().collect();
    let initial = decorate(first.clone());
    save_chart(&updated, &initial);
    if !rest.is_empty() {
        let updated = updated.clone();
        tokio::spawn(pace::quiet(async move {
            let more: Vec<Option<Value>> = stream::iter(rest.iter().map(resolve_entry)).buffered(6).collect().await;
            save_chart(&updated, &decorate(first.into_iter().chain(more.into_iter().flatten()).collect()));
        }));
    }
    Chart { ts: js::now_ms(), updated, tracks: initial }
}

pub fn warm() {
    if lock(&CHART).tracks.len() < 15 {
        tokio::spawn(CHART_JOB.get_or("chart", || async { (pace::quiet(fetch_chart()).await, None) }));
    }
}

pub async fn top(q: &Query) -> Reply {
    let answer = |c: &Chart| Reply::ok(json!({ "success": true, "updatedAt": c.updated, "tracks": c.tracks }));
    let cached = lock(&CHART).clone();
    if !q.flag("force") && !cached.tracks.is_empty() && js::now_ms() - cached.ts < 30 * 60_000 {
        return answer(&cached);
    }
    let job = CHART_JOB.get_or("chart", || async { (pace::quiet(fetch_chart()).await, None) });
    let fresh = tokio::time::timeout(Duration::from_secs(9), job).await.unwrap_or_default();
    if fresh.tracks.is_empty() {
        let mut cached = lock(&CHART).clone();
        cached.ts = js::now_ms();
        lock(&CHART).ts = cached.ts;
        return answer(&cached);
    }
    answer(&fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listeners_match_the_original_hash() {
        let track = json!({ "id": "a", "title": "b", "artist": "c" });
        let n = estimated_listeners(&track, 0, 30);
        assert!((3_120_000.0..=3_200_000.0).contains(&n));
        assert_eq!(estimated_listeners(&json!({ "rank": 60000 }), 3, 30), 60000.0);
    }
}
