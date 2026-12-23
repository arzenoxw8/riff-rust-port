use super::discovery::{dz_cover, one_or_many, LASTFM_KEY};
use super::text::*;
use super::youtube::{self, or_num, or_str, SearchOptions};
use super::{pace, soundcloud, store, streams};
use crate::cache::Cache;
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::get_json;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

type Plays = Arc<HashMap<String, f64>>;

#[derive(Clone)]
struct DzInfo {
    rank: f64,
    album: String,
    explicit: bool,
}

struct Pool {
    raw: Vec<Value>,
    artist: String,
    artist_query: bool,
    dz: HashMap<String, DzInfo>,
}

static PLAYS: LazyLock<Cache<Plays>> = LazyLock::new(|| Cache::new(50));
static POOLS: LazyLock<Cache<Arc<Pool>>> = LazyLock::new(|| Cache::new(20));

pub fn platform_name(platform: &str) -> &'static str {
    match js::trim(&platform.to_lowercase()) {
        "soundcloud" | "sc" => "soundcloud",
        "youtube" | "yt" => "youtube",
        "ytmusic" | "ytm" => "ytmusic",
        _ => "rifflibrary",
    }
}

fn top_artist(json: &Value) -> Option<(String, bool)> {
    for section in youtube::search_sections(json) {
        let card = section.at("musicCardShelfRenderer");
        if !card.truthy() {
            continue;
        }
        let title = js::trim(&youtube::runs_text(card.at("title.runs"))).to_string();
        let runs: Vec<&str> =
            card.at("subtitle.runs").items().iter().map(|r| r.at("text").text()).filter(|t| !t.is_empty()).collect();
        if !title.is_empty() && jre!(r"\bartist\b|исполнитель|виконавець", "i").test(&runs.concat()) {
            return Some((strip_topic(&title), true));
        }
        if runs.len() >= 2 && jre!(r"\bsong\b|\bvideo\b|песня|трек", "i").test(runs[0]) {
            if let Some(name) = runs[1..].iter().find(|x| **x != " • " && !x.starts_with(|c: char| c.is_ascii_digit())) {
                return Some((strip_topic(js::trim(name)), false));
            }
        }
    }
    None
}

async fn lastfm_plays(artist: String) {
    let key = fold(&artist);
    if key.is_empty() || PLAYS.has(&key) {
        return;
    }
    let url = format!(
        "https://ws.audioscrobbler.com/2.0/?method=artist.gettoptracks&artist={}&api_key={LASTFM_KEY}&format=json&limit=50",
        encode_component(&artist)
    );
    let Some(data) = get_json(&url, 1800).await else { return };
    let mut map: HashMap<String, f64> = HashMap::new();
    for item in one_or_many(data.at("toptracks.track")) {
        let title = fold(&title_for_matching(item.at("name").text()));
        let count = js::parse_int(&item.at("playcount").string_or_empty()).unwrap_or(0) as f64;
        if !title.is_empty() && count > 0.0 {
            let slot = map.entry(title).or_default();
            *slot = slot.max(count);
        }
    }
    if !map.is_empty() {
        PLAYS.set_for(key, Arc::new(map), 30 * 60_000);
    }
}

fn merge(tracks: &[Value]) -> Vec<Value> {
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Value> = Vec::new();
    for raw in tracks {
        let title = raw.at("title").text();
        if title.is_empty() || is_long_mix(title) {
            continue;
        }
        let mut t = raw.clone();
        t["artist"] = json!(strip_topic(&or_str(raw.at("artist"), "Unknown Artist")));
        let id = t.at("id").string_or_empty();
        let id_key = if id.is_empty() { id } else { format!("{}:{id}", or_str(t.at("platform"), "ytmusic")) };
        let print = key_of(&t);
        let existing = by_id.get(&id_key).filter(|_| !id_key.is_empty()).or_else(|| by_key.get(&print)).copied();
        let Some(index) = existing else {
            if !id_key.is_empty() {
                by_id.insert(id_key, out.len());
            }
            by_key.insert(print, out.len());
            out.push(t);
            continue;
        };
        let kept = &mut out[index];
        let incoming = t.at("playCount").number_or_zero();
        let plays = kept.at("playCount").number_or_zero().max(incoming);
        kept["playCount"] = js::num(plays);
        if plays > 0.0 {
            kept["playsText"] = json!(format_listeners(plays));
        }
        if kept.at("platform").text() == "soundcloud"
            && t.at("platform").text() != "soundcloud"
            && incoming >= plays * 0.25
        {
            if let (Some(kept), Value::Object(fields)) = (kept.as_object_mut(), t) {
                kept.extend(fields);
                kept.insert("playCount".into(), js::num(plays));
                let text = if plays > 0.0 { format_listeners(plays) } else { String::new() };
                kept.insert("playsText".into(), json!(text));
            }
        }
    }
    out
}

struct Ranked {
    track: Value,
    rel: f64,
    plays: f64,
    canon: bool,
    score: f64,
}

fn rank(pool: &Pool, query: &str, by_plays: bool, plays_map: Option<&Plays>) -> Vec<Value> {
    let bad = jre!(r"\b(slowed|reverb|sped\s*up|speed\s*up|nightcore|8d|type\s*beat|karaoke|instrumental|tribute|cover|bass\s*boosted|phonk\s*remix)\b", "i");
    let folded = fold(query);
    let words: Vec<&str> = folded.split(' ').filter(|w| w.len() > 1).collect();
    let query_is_variant = bad.test(query);
    let canon_name = pool.artist.as_str();
    let mut list: Vec<Ranked> = merge(&pool.raw)
        .into_iter()
        .enumerate()
        .map(|(index, mut t)| {
            let artist = t.at("artist").text().to_string();
            let title = t.at("title").text().to_string();
            let platform = t.at("platform").text().to_string();
            let mut plays = t.at("playCount").number_or_zero();
            let key = fold(&title_for_matching(&title));
            let canon = !canon_name.is_empty() && artist_has(&artist, canon_name);
            if let Some(count) = plays_map.filter(|_| canon_name.is_empty() || canon).and_then(|m| m.get(&key)) {
                plays = plays.max(*count);
            }
            let lead = jre!(r"[,;&\/]|feat\.?|ft\.?", "i").split(&artist).first().map_or("", |s| s).to_string();
            let dz = pool
                .dz
                .get(&format!("{}::{key}", fold(&lead)))
                .or_else(|| canon.then(|| pool.dz.get(&format!("::{key}")))?);
            if let Some(dz) = dz {
                if plays == 0.0 && dz.rank > 0.0 {
                    plays = js::math_round(dz.rank * 3.0);
                }
                if !t.at("album").truthy() && !dz.album.is_empty() {
                    t["album"] = json!(dz.album);
                }
                if dz.explicit {
                    t["isExplicit"] = json!(true);
                }
            }
            t["playCount"] = js::num(plays);
            let text = if plays > 0.0 { format_listeners(plays) } else { t.at("playsText").string_or_empty() };
            t["playsText"] = json!(text);
            let (fa, ft) = (fold(&artist), fold(&title));
            let full = format!("{fa} {ft}");
            let by_query = artist_has(&artist, query);
            let exact = !folded.is_empty() && ft == folded;
            let ratio = if words.is_empty() {
                0.0
            } else {
                words.iter().filter(|w| full.contains(**w)).count() as f64 / words.len() as f64
            };
            let mut rel: f64 = 0.0;
            if pool.artist_query {
                rel += if canon || by_query {
                    160.0
                } else if !folded.is_empty() && fa.contains(&folded) {
                    40.0
                } else {
                    -130.0
                };
            } else {
                if exact {
                    rel += 170.0;
                } else if !folded.is_empty() && ft.contains(&folded) {
                    rel += 110.0;
                }
                if canon || by_query {
                    rel += 100.0;
                }
                rel += js::math_round(ratio * 90.0);
            }
            if dz.is_some() {
                rel += 45.0;
            }
            if platform != "soundcloud" {
                rel += 18.0;
            }
            if !query_is_variant && bad.test(&title) {
                rel -= 110.0;
            }
            if plays > 0.0 && plays < 1000.0 && !canon && !exact {
                rel -= 140.0;
            }
            if plays == 0.0 && !canon && dz.is_none() && platform == "soundcloud" {
                rel -= 120.0;
            }
            let boost = if plays > 0.0 {
                (plays + 1.0).log10() * 22.0
            } else if dz.is_some() {
                55.0
            } else {
                0.0
            };
            let score = rel + boost - index.min(30) as f64 * 0.4;
            Ranked { track: t, rel, plays, canon: canon || by_query, score }
        })
        .collect();
    let focused = pool.artist_query && list.iter().filter(|x| x.canon).count() >= 4;
    if focused {
        list.retain(|x| x.canon || x.plays >= 50_000.0);
    } else {
        let good = |x: &Ranked| x.rel >= 20.0 || x.plays >= 5000.0;
        if list.iter().filter(|x| good(x)).count() >= 6 {
            list.retain(good);
        }
    }
    list.sort_by(|a, b| {
        let by_score = b.score.total_cmp(&a.score);
        if !by_plays {
            return by_score;
        }
        let canon = if focused { b.canon.cmp(&a.canon) } else { std::cmp::Ordering::Equal };
        canon.then(b.plays.total_cmp(&a.plays)).then(by_score)
    });
    list.into_iter().map(|x| x.track).collect()
}

fn tagged(tracks: impl IntoIterator<Item = Value>, platform: &str) -> Vec<Value> {
    tracks
        .into_iter()
        .map(|mut t| {
            t["platform"] = json!(platform);
            t
        })
        .collect()
}

async fn everything(query: &str) -> Option<Value> {
    if let Some(saved) = pace::recall("all", query, false) {
        return Some(saved);
    }
    let Ok(page) = youtube::ytm_search(query, None, 1600, 0).await else { return pace::recall("all", query, true) };
    let (artist, exact) = top_artist(&page).unwrap_or_default();
    let found = json!({ "songs": youtube::parse_songs(&page), "artist": artist, "exact": exact });
    if found.at("songs").truthy() && !found.at("songs").items().is_empty() {
        pace::keep("all", query, &found);
    }
    Some(found)
}

async fn build(query: &str, platform: &str) -> Pool {
    let library = platform == "rifflibrary";
    let (want_sc, want_ytm) = (library || platform == "soundcloud", library || platform == "ytmusic");
    let songs = async {
        if want_ytm { youtube::music_search(query, SearchOptions::quick(0, 1800)).await } else { vec![] }
    };
    let general = async {
        if want_ytm { everything(query).await } else { None }
    };
    let direct = async {
        if platform == "youtube" { youtube::web_search(query, false, 30).await } else { vec![] }
    };
    let cloud = async {
        match (want_sc, library) {
            (false, _) => vec![],
            (_, true) => soundcloud::search(query, 20, 750, true).await,
            _ => soundcloud::search(query, 25, 3500, false).await,
        }
    };
    let dz_url = format!("https://api.deezer.com/search?q={}&limit=15", encode_component(query));
    let (mut songs, general, direct, cloud, dz) = tokio::join!(songs, general, direct, cloud, get_json(&dz_url, 550));
    if platform == "ytmusic" && songs.is_empty() && general.is_none() && !youtube::search_paused() {
        songs = youtube::music_search(query, SearchOptions { limit: 0, timeout_ms: 9000, retries: 0, fallback: true }).await;
    }
    let dz_data = dz.unwrap_or_default();
    let dz_items = dz_data.at("data").items();
    let mut dz_map = HashMap::new();
    for item in dz_items.iter().filter(|i| i.at("title").truthy()) {
        let title = fold(&title_for_matching(item.first(&["title_short", "title"]).text()));
        let artist = fold(item.at("artist.name").text());
        if title.is_empty() {
            continue;
        }
        let info = DzInfo {
            rank: item.at("rank").number_or_zero(),
            album: item.at("album.title").string_or_empty(),
            explicit: item.at("explicit_lyrics").truthy(),
        };
        if !artist.is_empty() {
            dz_map.insert(format!("{artist}::{title}"), info.clone());
        }
        dz_map.entry(format!("::{title}")).or_insert(info);
    }
    let general_songs: Vec<Value> = general
        .as_ref()
        .map(|g| g.at("songs").items().iter().map(|s| youtube::song_track(s, "ytmusic")).collect())
        .unwrap_or_default();
    let (mut artist, mut artist_query) = general
        .as_ref()
        .filter(|g| g.at("artist").truthy())
        .map(|g| (g.at("artist").string(), g.at("exact").truthy()))
        .unwrap_or_default();
    if artist.is_empty() {
        let mut counts: indexmap::IndexMap<String, (String, usize)> = indexmap::IndexMap::new();
        for t in songs.iter().take(5).chain(general_songs.iter().take(5)) {
            let lead = jre!(r"[,;&\/×]|feat\.?|ft\.?", "i").split(t.at("artist").text()).first().map_or("", |s| s).to_string();
            let name = js::trim(&strip_topic(&lead)).to_string();
            let key = fold(&name);
            if !key.is_empty() {
                let slot = counts.entry(key).or_default();
                *slot = (name, slot.1 + 1);
            }
        }
        let mut order: Vec<(String, usize)> = counts.into_values().collect();
        order.sort_by(|a, b| b.1.cmp(&a.1));
        if let Some((name, n)) = order.into_iter().next() {
            let same = same_name(&name, query);
            if n >= 2 || same {
                artist_query |= same || n >= 3;
                artist = name;
            }
        }
    }
    if artist.is_empty() && dz_items.len() >= 2 {
        let first = dz_items[0].at("artist.name").text();
        let repeated = || dz_items.iter().take(4).filter(|x| same_name(x.at("artist.name").text(), first)).count() >= 3;
        if !first.is_empty() && (same_name(first, query) || repeated()) {
            artist = first.to_string();
            artist_query = true;
        }
    }
    artist_query |= !artist.is_empty() && same_name(&artist, query);
    let extra = if want_ytm && songs.len() < 12 && !artist.is_empty() && fold(&artist) != fold(query) {
        youtube::music_search(&artist, SearchOptions::quick(25, 750)).await
    } else {
        vec![]
    };
    if !artist.is_empty() && !PLAYS.has(&fold(&artist)) {
        tokio::spawn(lastfm_plays(artist.clone()));
    }
    let music = || tagged(songs.iter().chain(&general_songs).chain(&extra).cloned(), "ytmusic");
    let mut raw = match platform {
        "soundcloud" => tagged(cloud, "soundcloud"),
        "youtube" => tagged(direct, "youtube"),
        "ytmusic" => music(),
        _ => {
            let mut all = music();
            all.extend(tagged(cloud, "soundcloud"));
            if all.is_empty() {
                all = youtube::web_search(query, false, 30).await;
            }
            all
        }
    };
    if library && raw.is_empty() {
        raw = metadata_search(query, 30).await;
    }
    Pool { raw, artist, artist_query, dz: dz_map }
}

async fn metadata_search(query: &str, limit: usize) -> Vec<Value> {
    let q = encode_component(query);
    let dz = get_json(&format!("https://api.deezer.com/search?q={q}&limit={limit}"), 5000).await.unwrap_or_default();
    let found: Vec<Value> = dz
        .at("data")
        .items()
        .iter()
        .filter(|i| i.at("title").truthy())
        .map(|i| {
            let artist = strip_topic(&or_str(i.at("artist.name"), "Unknown Artist"));
            let title = i.at("title").text();
            json!({
                "id": format!("dz_{}", i.at("id").string()),
                "title": title,
                "artist": artist,
                "album": i.at("album.title").string_or_empty(),
                "duration": or_num(i.at("duration"), 180.0),
                "thumbnail": dz_cover(i),
                "cover": dz_cover(i),
                "url": "",
                "searchQuery": format!("{artist} - {title}"),
                "platform": "ytmusic",
                "isExplicit": i.at("explicit_lyrics").truthy() || i.at("explicit_content_lyrics") == &json!(1)
            })
        })
        .collect();
    if !found.is_empty() {
        return found;
    }
    let url = format!("https://itunes.apple.com/search?term={q}&entity=song&limit={limit}");
    let data = get_json(&url, 5000).await.unwrap_or_default();
    data.at("results")
        .items()
        .iter()
        .filter(|i| i.at("trackName").truthy())
        .map(|i| {
            let artist = or_str(i.at("artistName"), "Unknown Artist");
            let title = i.at("trackName").text();
            let cover = i.at("artworkUrl100").text().replacen("100x100", "600x600", 1);
            json!({
                "id": format!("it_{}", i.at("trackId").string()),
                "title": title,
                "artist": artist,
                "album": i.at("collectionName").string_or_empty(),
                "duration": js::num(js::math_round(or_num(i.at("trackTimeMillis"), 180_000.0).number() / 1000.0)),
                "thumbnail": cover,
                "cover": cover,
                "url": "",
                "searchQuery": format!("{artist} - {title}"),
                "platform": "ytmusic",
                "isExplicit": i.at("trackExplicitness").text() == "explicit"
            })
        })
        .collect()
}

pub async fn search(query: &str, platform: &str, limit: usize, offset: usize, by_plays: bool) -> Value {
    let platform = platform_name(platform);
    let query = js::trim(query);
    if query.is_empty() {
        return json!({ "success": true, "tracks": [], "hasMore": false, "serverRanked": true, "platform": platform });
    }
    let key = format!("{platform}:{}", query.to_lowercase());
    let pool = match POOLS.get(&key) {
        Some(pool) => pool,
        None => {
            let pool = Arc::new(build(query, platform).await);
            if !pool.raw.is_empty() {
                POOLS.set_for(key, pool.clone(), 300_000);
            }
            pool
        }
    };
    let plays = PLAYS.get(&fold(&pool.artist)).filter(|_| !pool.artist.is_empty());
    let mut list = rank(&pool, query, by_plays, plays.as_ref());
    if platform != "rifflibrary" {
        list.retain(|t| t.at("platform").text() == platform);
    }
    let total = list.len();
    let mut page: Vec<Value> = list.into_iter().skip(offset).take(limit).collect();
    for t in &mut page {
        let id = t.at("id").string_or_empty();
        if t.get("isCached").is_none() && !id.is_empty() {
            t["isCached"] = json!(store::find_cached(&id).is_some());
        }
    }
    if let Some(first) = page.first().filter(|t| offset == 0 && t.at("url").truthy()) {
        let (url, id) = (first.at("url").text().to_string(), first.at("id").text().to_string());
        let source = or_str(first.at("platform"), "youtube");
        tokio::spawn(async move { streams::prefetch(&url, &id, &source).await });
    }
    let refused = total == 0 && platform != "soundcloud" && youtube::search_paused();
    let mut reply = json!({
        "success": true,
        "tracks": page,
        "hasMore": offset + limit < total,
        "serverRanked": true,
        "platform": platform
    });
    if refused {
        reply["paused"] = json!(true);
    }
    reply
}
