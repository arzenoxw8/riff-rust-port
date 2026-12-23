use super::{pace, soundcloud};
use super::streams::score_candidate;
use super::text::*;
use super::youtube::{self, or_num, or_str, vibe_search, watch_url, yt_thumb};
use crate::cache::{lock, Cache, Memo};
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::get_json;
use futures_util::future::join_all;
use indexmap::{IndexMap, IndexSet};
use rand::seq::SliceRandom;
use rand::Rng;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

pub const LASTFM_KEY: &str = "4cb074e4b8ec4ee9ad3eb37d6f7eb240";

static DZ_ARTISTS: LazyLock<Memo<String>> = LazyLock::new(|| Memo::new(500));
static MIXES: LazyLock<Memo<Vec<Value>>> = LazyLock::new(|| Memo::new(60));
static RESOLVED: LazyLock<Cache<Value>> = LazyLock::new(|| Cache::new(200));
static VIBES: LazyLock<Cache<Vec<Value>>> = LazyLock::new(|| Cache::new(60));
static RECENT_IDS: LazyLock<Mutex<IndexSet<String>>> = LazyLock::new(Mutex::default);
static RECENT_KEYS: LazyLock<Mutex<IndexSet<String>>> = LazyLock::new(Mutex::default);

fn shuffled(list: &[Value], take: usize) -> Vec<Value> {
    let mut out = list.to_vec();
    out.shuffle(&mut rand::thread_rng());
    out.truncate(take);
    out
}

pub fn dz_cover(item: &Value) -> &str {
    item.first(&["album.cover_xl", "album.cover_big", "album.cover_medium"]).text()
}

pub async fn dz_artist_id(name: &str) -> Option<String> {
    let trimmed = js::trim(name).to_string();
    if trimmed.is_empty() {
        return None;
    }
    let clean = artist_name(&trimmed);
    let lower = trimmed.to_lowercase();
    let key = if clean.is_empty() { lower.clone() } else { clean.clone() };
    let id = DZ_ARTISTS
        .get_or(&key, move || async move {
            let url = format!("https://api.deezer.com/search/artist?q={}&limit=5", encode_component(&trimmed));
            let data = get_json(&url, 6000).await.unwrap_or_default();
            let list = data.at("data").items();
            let name_of = |a: &Value| a.at("name").string_or_empty();
            let found = if clean.is_empty() {
                list.iter().find(|a| name_of(a).to_lowercase().contains(&lower))
            } else {
                list.iter()
                    .find(|a| artist_name(&name_of(a)) == clean)
                    .or_else(|| list.first().filter(|a| artist_name(&name_of(a)).contains(&clean)))
            };
            (found.map_or_else(String::new, |a| a.at("id").string_or_empty()), Some(24 * 3_600_000))
        })
        .await;
    (!id.is_empty()).then_some(id)
}

fn dz_track(item: &Value, fallback_artist: &str, score: f64) -> Option<Value> {
    let artist = or_str(item.at("artist.name"), fallback_artist);
    if is_spam(item.at("title").text(), item.at("duration").number_or_zero(), &artist) {
        return None;
    }
    Some(json!({
        "artist": if artist.is_empty() { "unknown artist" } else { &artist },
        "title": or_str(item.at("title"), "untitled"),
        "duration": js::num(item.at("duration").number_or_zero()),
        "thumbnail": dz_cover(item),
        "match": score,
        "source": "deezer"
    }))
}

async fn dz_related(artist: &str) -> Vec<Value> {
    let Some(id) = dz_artist_id(artist).await else { return vec![] };
    let url = format!("https://api.deezer.com/artist/{}/related?limit=25", encode_component(&id));
    let data = get_json(&url, 6000).await.unwrap_or_default();
    let related = shuffled(data.at("data").items(), 6);
    let jobs = related.iter().enumerate().map(|(index, artist)| async move {
        let id = artist.at("id").string_or_empty();
        if id.is_empty() {
            return vec![];
        }
        let url = format!("https://api.deezer.com/artist/{}/top?limit=15", encode_component(&id));
        let top = get_json(&url, 6000).await.unwrap_or_default();
        let score = 1.0 - (index as f64 / 12.0) * 0.6;
        shuffled(top.at("data").items(), 4)
            .iter()
            .filter_map(|t| dz_track(t, artist.at("name").text(), score))
            .collect::<Vec<_>>()
    });
    join_all(jobs).await.concat()
}

async fn dz_radio(artist: &str) -> Vec<Value> {
    let Some(id) = dz_artist_id(artist).await else { return vec![] };
    let url = format!("https://api.deezer.com/artist/{}/radio?limit=40", encode_component(&id));
    let data = get_json(&url, 6000).await.unwrap_or_default();
    shuffled(data.at("data").items(), 25).iter().filter_map(|t| dz_track(t, "", 0.7)).collect()
}

fn mix_from_next(data: &Value, seed_id: &str, vid: &str, fallback_artist: &str) -> Vec<Value> {
    let rows = data
        .at("contents.singleColumnMusicWatchNextResultsRenderer.tabbedRenderer.watchNextTabbedResultsRenderer.tabs.0.tabRenderer.content.musicQueueRenderer.content.playlistPanelRenderer.contents")
        .items();
    let mut out = Vec::new();
    for (index, wrap) in rows.iter().enumerate() {
        let p = wrap.at("playlistPanelVideoRenderer");
        let id = p.at("videoId").text();
        let title = p.at("title.runs.0.text").text();
        if id.is_empty() || id == seed_id || id == vid || title.is_empty() {
            continue;
        }
        let artist = strip_topic(p.first(&["longBylineText.runs.0.text", "shortBylineText.runs.0.text"]).text());
        let duration = ytm_duration(p.at("lengthText.runs.0.text").text());
        if is_spam(title, duration, &artist) {
            continue;
        }
        out.push(json!({
            "id": id,
            "title": title,
            "artist": if artist.is_empty() { fallback_artist } else { &artist },
            "duration": js::num(duration),
            "thumbnail": youtube::big_thumb(p.at("thumbnail.thumbnails"), id),
            "url": watch_url(id),
            "platform": "youtube",
            "isCached": false,
            "match": 1.0 - (index as f64 / 40.0) * 0.4,
            "source": "ytmix",
            "playable": true
        }));
    }
    out
}

pub fn one_or_many(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(list) => list.iter().collect(),
        Value::Object(_) => vec![value],
        _ => vec![],
    }
}

fn mix_from_lastfm(data: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for item in one_or_many(data.at("similartracks.track")) {
        let title = item.first(&["name", "title"]).text();
        let artist = if item.at("artist").is_string() { item.at("artist") } else { item.at("artist.name") }.text();
        let duration = item.at("duration").number_or_zero();
        if title.is_empty() || artist.is_empty() || is_spam(title, duration, artist) {
            continue;
        }
        let images = item.at("image").items();
        let image = images.iter().find(|x| x.at("size").text() == "extralarge").or_else(|| images.last());
        out.push(json!({
            "title": title,
            "artist": artist,
            "duration": js::num(duration),
            "thumbnail": image.map_or("", |i| i.at("#text").text()),
            "match": or_num(item.at("match"), 0.7),
            "source": "ytmix",
            "playable": true
        }));
    }
    out
}

async fn mix_tracks(seed: &Value) -> Vec<Value> {
    let artist = js::trim(&strip_topic(seed.at("artist").text())).to_string();
    let title = js::trim(&seed.at("title").string_or_empty()).to_string();
    if artist.is_empty() && title.is_empty() {
        return vec![];
    }
    let key = format!("{artist}::{title}").to_lowercase();
    let seed_id = seed.at("id").string_or_empty();
    MIXES
        .get_or(&key, move || async move {
            let mut vid = extract_yt_id(&seed_id);
            if vid.is_empty() {
                let query = match (artist.is_empty(), title.is_empty()) {
                    (false, false) => format!("{artist} - {title}"),
                    (false, true) => artist.clone(),
                    _ => title.clone(),
                };
                if let Some(hit) = vibe_search(&query, 1).await.first() {
                    vid = extract_yt_id(hit.at("id").text());
                }
            }
            let next = async {
                if vid.is_empty() {
                    return None;
                }
                let body = json!({
                    "context": youtube::remix_context("US"),
                    "videoId": vid,
                    "playlistId": format!("RDAMVM{vid}"),
                    "isAudioOnly": true
                });
                youtube::ytm_next(&body, 5000).await
            };
            let similar = async {
                if artist.is_empty() || title.is_empty() {
                    return None;
                }
                let url = format!(
                    "https://ws.audioscrobbler.com/2.0/?method=track.getsimilar&artist={}&track={}&api_key={LASTFM_KEY}&format=json&limit=12",
                    encode_component(&artist),
                    encode_component(&title)
                );
                get_json(&url, 4000).await
            };
            let (next, similar) = tokio::join!(next, similar);
            let mut found = next.map(|d| mix_from_next(&d, &seed_id, &vid, &artist)).unwrap_or_default();
            found.extend(similar.map(|d| mix_from_lastfm(&d)).unwrap_or_default());
            let mut kept = vec![Identity::new(&artist, &title)];
            found.retain(|t| {
                let id = Identity::of(t);
                let fresh = !kept.iter().any(|k| id.same(k));
                if fresh {
                    kept.push(id);
                }
                fresh
            });
            (found, Some(30 * 60_000))
        })
        .await
}

fn set(track: &mut Value, key: &str, value: Value) {
    track[key] = value;
}

async fn gather(seeds: &[Value]) -> Vec<Value> {
    let jobs = seeds.iter().take(4).map(|seed| async move {
        let weight = or_num(seed.at("weight"), 1.0);
        let artist = seed.at("artist").text();
        let (mix, related, radio) = tokio::join!(mix_tracks(seed), dz_related(artist), dz_radio(artist));
        let mut out = Vec::new();
        for mut t in mix {
            let score = or_num(t.at("match"), 0.7).number() * 1.3;
            set(&mut t, "match", json!(score));
            set(&mut t, "seedWeight", weight.clone());
            out.push(t);
        }
        for (list, source) in [(related, "related"), (radio, "dzradio")] {
            for mut t in list {
                set(&mut t, "source", json!(source));
                set(&mut t, "seedWeight", weight.clone());
                out.push(t);
            }
        }
        out
    });
    join_all(jobs).await.concat()
}

struct Avoid {
    keys: HashSet<String>,
    artists: HashSet<String>,
    ids: HashSet<String>,
    signature: String,
}

struct Heard {
    ids: HashSet<String>,
    keys: HashSet<String>,
    identities: Vec<Identity>,
}

struct Profile {
    top_artists: Vec<String>,
    seed_artists: Vec<String>,
    cyrillic: bool,
}

fn overlaps(a: &str, b: &str) -> bool {
    a.contains(b) || b.contains(a)
}

fn artist_match(candidate: &str, raw: &str, list: &[String]) -> bool {
    list.iter().any(|a| {
        let name = artist_name(a);
        if !candidate.is_empty() && !name.is_empty() {
            return overlaps(candidate, &name);
        }
        !raw.is_empty() && !a.is_empty() && raw.to_lowercase().contains(&a.to_lowercase())
    })
}

fn is_recent(id: &str, key: &str) -> bool {
    lock(&RECENT_IDS).contains(id) || lock(&RECENT_KEYS).contains(key)
}

fn score_discovery(track: &Value, profile: &Profile, heard: &Heard, avoid: &Avoid) -> Option<Value> {
    let mut t = normalize_track(track)?;
    let id = t.at("id").text().to_string();
    let artist = t.at("artist").text().to_string();
    let title = t.at("title").text().to_string();
    let key = track_key(&artist, &title);
    if !looks_like_yt_id(&id) || heard.ids.contains(&id) || heard.keys.contains(&key) {
        return None;
    }
    let identity = Identity::of(&t);
    if heard.identities.iter().any(|h| identity.same(h)) || is_recent(&id, &key) {
        return None;
    }
    let candidate = artist_name(&artist);
    if avoid.ids.contains(&id) || avoid.keys.contains(&key) || avoid.artists.contains(&candidate) {
        return None;
    }
    let duration = t.at("duration").number_or_zero();
    if duration <= 0.0 || duration > 720.0 || is_spam(&title, duration, &artist) {
        return None;
    }
    if !t.at("thumbnail").truthy() {
        set(&mut t, "thumbnail", json!(yt_thumb(&id)));
    }
    if !t.at("url").truthy() {
        set(&mut t, "url", json!(watch_url(&id)));
    }
    let source = track.at("source");
    let mut score = 1.0
        + match source.text() {
            "ytmix" => 5.0,
            "related" | "deezer" => 3.5,
            "dzradio" => 2.0,
            _ => 0.0,
        };
    if artist_match(&candidate, &artist, &profile.top_artists) {
        score += 4.0;
    }
    if artist_match(&candidate, &artist, &profile.seed_artists) {
        score += 3.0;
    }
    score += rand::thread_rng().gen::<f64>() * 0.15;
    if !source.is_null() {
        set(&mut t, "source", source.clone());
    }
    set(&mut t, "score", json!(score));
    Some(t)
}

struct Group {
    title: String,
    artist: String,
    score: f64,
    best: Value,
}

fn rank(candidates: Vec<Value>, profile: &Profile, heard: &Heard, avoid: &Avoid, limit: usize) -> Vec<Value> {
    let mut groups: IndexMap<String, Group> = IndexMap::new();
    for mut c in candidates {
        let platform = c.at("platform").text();
        if platform.is_empty() || platform == "youtube" || c.at("source").text() == "ytmix" {
            let artist = strip_topic(c.at("artist").text());
            set(&mut c, "artist", json!(artist));
        }
        let (artist, title) = (c.at("artist").text().to_string(), c.at("title").text().to_string());
        let key = track_key(&artist, &title);
        let norm = artist_name(&artist);
        let id = c.at("id").text();
        if heard.keys.contains(&key)
            || (!id.is_empty() && avoid.ids.contains(id))
            || lock(&RECENT_KEYS).contains(&key)
            || avoid.keys.contains(&key)
            || avoid.artists.contains(&norm)
        {
            continue;
        }
        let identity = Identity::of(&c);
        if heard.identities.iter().any(|h| identity.same(h)) {
            continue;
        }
        let base = match c.at("source").text() {
            "ytmix" => 8.0,
            "related" | "deezer" => 6.0,
            "dzradio" => 4.0,
            _ => 1.0,
        };
        let score = (base + or_num(c.at("match"), 0.5).number()) * or_num(c.at("seedWeight"), 1.0).number();
        match groups.get_mut(&key) {
            Some(g) => {
                g.score += score;
                if c.at("playable").truthy() && !g.best.at("playable").truthy() {
                    g.best = c;
                }
            }
            None => {
                groups.insert(key, Group { title, artist: norm, score, best: c });
            }
        }
    }
    let top: HashSet<String> = profile.top_artists.iter().map(|a| artist_name(a)).collect();
    let mut rng = rand::thread_rng();
    let mut ranked: Vec<(f64, Group)> = groups
        .into_values()
        .map(|g| {
            let mut score = g.score;
            if top.iter().any(|a| overlaps(&g.artist, a)) {
                score += 3.0;
            }
            if profile.cyrillic && jre!(r"[\u0400-\u04FF]").test(&g.title) {
                score += 0.3;
            }
            (score + rng.gen::<f64>() * 0.1, g)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut kept: Vec<Identity> = Vec::new();
    let mut out = Vec::new();
    for (_, group) in ranked {
        let name = if group.artist.is_empty() { group.best.at("artist").text().to_lowercase() } else { group.artist };
        let count = counts.entry(name).or_default();
        let identity = Identity::of(&group.best);
        if *count >= 2 || kept.iter().any(|k| identity.same(k)) {
            continue;
        }
        *count += 1;
        kept.push(identity);
        out.push(group.best);
        if out.len() >= limit * 2 {
            break;
        }
    }
    out
}

pub async fn resolve(c: &Value) -> Option<Value> {
    let mut out = c.clone();
    let id = c.at("id").text();
    if looks_like_yt_id(id) {
        set(&mut out, "duration", or_num(c.at("duration"), 180.0));
        set(&mut out, "thumbnail", json!(or_str(c.at("thumbnail"), yt_thumb(id))));
        set(&mut out, "url", json!(watch_url(id)));
        set(&mut out, "platform", json!("youtube"));
        return Some(out);
    }
    let (artist, title) = (c.at("artist").text(), c.at("title").text());
    let key = track_key(artist, title);
    let hit = match RESOLVED.get(&key) {
        Some(hit) => hit,
        None => {
            let mut best: Option<(f64, Value)> = None;
            for h in vibe_search(&format!("{artist} - {title}"), 5).await {
                if !looks_like_yt_id(h.at("id").text()) {
                    continue;
                }
                let score = score_candidate(title, artist, c.at("duration").number_or_zero(), &h);
                if score >= 45.0 && best.as_ref().is_none_or(|b| score > b.0) {
                    best = Some((score, h));
                }
            }
            if best.is_none() && (pace::is_quiet() || youtube::search_paused()) {
                let found = soundcloud::find_song(title, artist, c.at("duration").number_or_zero()).await?;
                for field in ["id", "duration", "thumbnail", "url", "platform"] {
                    set(&mut out, field, found.at(field).clone());
                }
                return Some(out);
            }
            let hit = best?.1;
            RESOLVED.set(key, hit.clone());
            hit
        }
    };
    let id = hit.at("id").text();
    let duration = or_num(hit.at("duration"), or_num(c.at("duration"), 180.0).number());
    let thumb = hit.at("thumbnail").text();
    let thumb = if thumb.is_empty() { or_str(c.at("thumbnail"), yt_thumb(id)) } else { thumb.to_string() };
    set(&mut out, "id", json!(id));
    set(&mut out, "duration", duration);
    set(&mut out, "thumbnail", json!(thumb));
    set(&mut out, "url", json!(watch_url(id)));
    set(&mut out, "platform", json!("youtube"));
    Some(out)
}

fn pick_seeds(mut pool: Vec<Value>, count: usize) -> Vec<Value> {
    let mut rng = rand::thread_rng();
    let mut out = Vec::new();
    while out.len() < count && !pool.is_empty() {
        let weights: Vec<f64> = pool.iter().map(|s| or_num(s.at("weight"), 1.0).number()).collect();
        let mut r = rng.gen::<f64>() * weights.iter().sum::<f64>();
        let index = weights
            .iter()
            .position(|w| {
                r -= w;
                r <= 0.0
            })
            .unwrap_or(0);
        out.push(pool.remove(index));
    }
    out
}

fn names(value: &Value) -> Vec<String> {
    value
        .items()
        .iter()
        .map(|a| if a.is_string() { a.text() } else { a.at("name").text() }.to_string())
        .filter(|a| !a.is_empty())
        .collect()
}

fn avoid_from(extra: &Value) -> Avoid {
    let avoid = extra.at("avoid");
    let ids = if avoid.at("ids").is_array() {
        avoid.at("ids")
    } else if avoid.is_array() {
        avoid
    } else {
        extra.at("ids")
    };
    let ids: HashSet<String> = ids
        .items()
        .iter()
        .map(|id| if id.is_string() { id.text().to_string() } else { id.at("id").string_or_empty() })
        .map(|id| js::trim(&id).to_string())
        .filter(|id| !id.is_empty())
        .collect();
    let strings = |v: &Value| v.items().iter().map(Js::string_or_empty).collect::<Vec<_>>();
    let (keys, artists) = (strings(avoid.at("keys")), strings(avoid.at("artists")));
    let signature = format!("{}:{}:{}", keys.len(), artists.len(), ids.len());
    Avoid {
        keys: keys.into_iter().collect(),
        artists: artists.iter().map(|a| artist_name(a)).filter(|a| !a.is_empty()).collect(),
        ids,
        signature,
    }
}

struct Picks {
    limit: usize,
    tracks: Vec<Value>,
}

impl Picks {
    fn offer(&mut self, track: Value) {
        if self.tracks.len() >= self.limit {
            return;
        }
        let name = artist_name(track.at("artist").text());
        if self.tracks.iter().filter(|t| artist_name(t.at("artist").text()) == name).count() >= 2 {
            return;
        }
        let (key, identity) = (key_of(&track), Identity::of(&track));
        if !self.tracks.iter().any(|t| key_of(t) == key || Identity::of(t).same(&identity)) {
            self.tracks.push(track);
        }
    }

    fn full(&self) -> bool {
        self.tracks.len() >= self.limit
    }
}

fn best_by_key(
    results: Vec<Vec<Value>>,
    picks: &Picks,
    allowed: Option<&[String]>,
    score: impl Fn(&Value) -> Option<Value>,
) -> Vec<Value> {
    let mut best: IndexMap<String, Value> = IndexMap::new();
    for track in results.iter().flatten() {
        if track.at("duration").number_or_zero() <= 0.0 {
            continue;
        }
        let artist = track.at("artist").text();
        if allowed.is_some_and(|list| {
            let lower = artist.to_lowercase();
            !artist_match(&artist_name(artist), artist, list) && !list.iter().any(|a| a.to_lowercase().contains(&lower))
        }) {
            continue;
        }
        let Some(scored) = score(track) else { continue };
        let key = key_of(&scored);
        if picks.tracks.iter().any(|t| key_of(t) == key) {
            continue;
        }
        let better = best.get(&key).is_none_or(|b| b.at("score").number() < scored.at("score").number());
        if better {
            best.insert(key, scored);
        }
    }
    let mut out: Vec<Value> = best.into_values().collect();
    out.sort_by(|a, b| b.at("score").number().total_cmp(&a.at("score").number()));
    out
}

pub async fn recommend(history: &[Value], favorites: &[Value], limit: usize, client: &Value, extra: &Value) -> Value {
    let refresh = extra.at("refresh").truthy();
    if refresh {
        VIBES.clear();
        MIXES.clear();
        lock(&RECENT_IDS).clear();
        lock(&RECENT_KEYS).clear();
    }
    let history: Vec<Value> = history.iter().filter_map(normalize_track).collect();
    let favorites: Vec<Value> = favorites.iter().filter_map(normalize_track).collect();
    let total = history.len() + favorites.len();
    let mut heard = Heard { ids: HashSet::new(), keys: HashSet::new(), identities: vec![] };
    for t in history.iter().chain(&favorites) {
        heard.ids.insert(t.at("id").text().to_string());
        let key = key_of(t);
        if !heard.keys.contains(&key) {
            heard.identities.extend(Identity::from_key(&key));
            heard.keys.insert(key);
        }
    }
    let mut counts: IndexMap<String, usize> = IndexMap::new();
    let mut cyrillic = 0;
    let mut durations = Vec::new();
    for t in favorites.iter().chain(&history) {
        *counts.entry(artist_name(t.at("artist").text())).or_default() += 1;
        cyrillic += usize::from(jre!(r"[\u0400-\u04FF]").test(t.at("title").text()));
        let d = t.at("duration").number_or_zero();
        if d > 0.0 {
            durations.push(d);
        }
    }
    let mut order: Vec<(String, usize)> = counts.into_iter().collect();
    order.sort_by(|a, b| b.1.cmp(&a.1));
    let top = client.at("topArtists");
    let top = if top.items().is_empty() {
        json!(order.iter().take(5).map(|e| &e.0).collect::<Vec<_>>())
    } else {
        top.clone()
    };
    let script = if cyrillic as f64 > total as f64 * 0.35 { "Cyrillic" } else { "Latin" };
    let average = if durations.is_empty() {
        210.0
    } else {
        js::math_round(durations.iter().sum::<f64>() / durations.len() as f64)
    };
    let mut shown = json!({
        "topArtists": top,
        "dominantScript": or_str(client.at("dominantScript"), script),
        "typicalDuration": if client.at("avgDuration").truthy() { client.at("avgDuration").clone() } else { js::num(average) },
        "trackCount": total
    });
    let given = extra.at("seeds").items();
    if total == 0 && given.is_empty() {
        return json!({ "profile": shown, "tracks": [] });
    }
    let seed = |t: &Value, weight: Value| {
        json!({
            "artist": t.at("artist").string_or_empty(),
            "title": t.at("title").string_or_empty(),
            "id": t.at("id").string_or_empty(),
            "platform": or_str(t.at("platform"), "youtube"),
            "weight": weight
        })
    };
    let candidates: Vec<Value> = if given.is_empty() {
        let mut map: IndexMap<String, Value> = IndexMap::new();
        for (list, weight) in [(&favorites, 3), (&history, 1)] {
            for t in list {
                map.entry(key_of(t)).or_insert_with(|| seed(t, json!(weight)));
            }
        }
        map.into_values().take(8).collect()
    } else {
        given.iter().map(|s| seed(s, or_num(s.at("weight"), 1.0))).collect()
    };
    let seeds = pick_seeds(candidates, 4);
    let seed_artists: Vec<String> =
        seeds.iter().map(|s| s.at("artist").text().to_string()).filter(|a| !a.is_empty()).collect();
    shown["seedArtists"] = json!(seed_artists);
    let profile = Profile {
        top_artists: names(&top),
        seed_artists,
        cyrillic: shown.at("dominantScript").text() == "Cyrillic",
    };
    let avoid = avoid_from(extra);
    let mut seed_keys: Vec<String> = seeds.iter().map(key_of).collect();
    seed_keys.sort();
    let cache_key = format!("{}#avoid:{}", seed_keys.join("|"), avoid.signature);
    if !refresh {
        if let Some(cached) = VIBES.get(&cache_key) {
            let fresh: Vec<Value> =
                cached.into_iter().filter(|t| !is_recent(t.at("id").text(), &key_of(t))).take(limit).collect();
            if fresh.len() >= limit {
                return json!({ "profile": shown, "tracks": fresh });
            }
        }
    }

    let ranked = rank(gather(&seeds).await, &profile, &heard, &avoid, limit);
    let picks = Mutex::new(Picks { limit, tracks: vec![] });
    let next = AtomicUsize::new(0);
    let worker = || async {
        while !lock(&picks).full() {
            let Some(c) = ranked.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
            if let Some(track) = resolve(c).await {
                if let Some(scored) = score_discovery(&track, &profile, &heard, &avoid) {
                    lock(&picks).offer(scored);
                }
            }
        }
    };
    tokio::join!(worker(), worker(), worker(), worker());
    let mut picks = picks.into_inner().unwrap_or_else(|e| e.into_inner());

    if !picks.full() {
        let mut queries: Vec<String> =
            profile.top_artists.iter().chain(&profile.seed_artists).cloned().collect::<IndexSet<_>>().into_iter().collect();
        queries.shuffle(&mut rand::thread_rng());
        queries.truncate(4);
        let allowed: Vec<String> = profile.top_artists.iter().chain(&profile.seed_artists).cloned().collect();
        let results = join_all(queries.iter().map(|q| vibe_search(q, 16))).await;
        let found = best_by_key(results, &picks, Some(&allowed), |t| score_discovery(t, &profile, &heard, &avoid));
        for track in found {
            picks.offer(track);
        }
    }

    let tracks = picks.tracks;
    for t in &tracks {
        for (set, value) in [(&RECENT_IDS, t.at("id").text().to_string()), (&RECENT_KEYS, key_of(t))] {
            let mut set = lock(set);
            set.insert(value);
            if set.len() > 100 {
                set.shift_remove_index(0);
            }
        }
    }
    if !tracks.is_empty() {
        VIBES.set_for(cache_key, tracks.clone(), 20 * 60_000);
    }
    json!({ "profile": shown, "tracks": tracks })
}

pub async fn vibe_reply(payload: &Value) -> Value {
    if !payload.at("shelf").truthy() {
        return vibe(payload).await;
    }
    if let Some(saved) = pace::shelf("vibe", 6) {
        return saved;
    }
    let reply = vibe(payload).await;
    if reply.at("tracks").items().len() >= 4 {
        pace::keep_shelf("vibe", &reply);
        return reply;
    }
    pace::shelf("vibe", 24 * 30).unwrap_or(reply)
}

async fn vibe(payload: &Value) -> Value {
    let limit = payload.at("limit");
    let limit = if limit.truthy() { js::parse_int(&limit.string()).filter(|n| *n != 0).unwrap_or(10) } else { 10 };
    let limit = limit.clamp(4, 16) as usize;
    let extra = json!({ "seeds": payload.at("seeds"), "avoid": payload.at("avoid"), "refresh": payload.at("refresh") });
    let work = recommend(
        payload.at("history").items(),
        payload.at("favorites").items(),
        limit,
        payload.at("clientProfile"),
        &extra,
    );
    match tokio::time::timeout(Duration::from_secs(7), work).await {
        Ok(result) => json!({ "success": true, "profile": result.at("profile"), "tracks": result.at("tracks") }),
        Err(_) => json!({ "success": false, "tracks": [], "error": "Vibe recommendation timeout" }),
    }
}

pub fn warm() {
    tokio::spawn(youtube::visitor_data(false));
    tokio::spawn(soundcloud::client_id(false));
}
