use super::reply::Reply;
use super::request::Query;
use super::store::sha1_hex;
use super::text::strip_topic;
use super::youtube;
use super::ytm::{self, text_of, trimmed_text, COMMUNITY_TTL};
use super::cookies;
use crate::cache::Cache;
use crate::jre;
use crate::js::{self, Js};
use crate::paths::{read_json, DATA_DIR};
use futures_util::future::join_all;
use indexmap::IndexMap;
use rand::seq::SliceRandom;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

static LISTS: LazyLock<Cache<Value>> = LazyLock::new(|| Cache::new(16));

fn is_slop(item: &Value) -> bool {
    let (title, author) = (item.at("title").text(), item.at("author").text());
    title.is_empty()
        || jre!(r"(?:\btop\s*\d+\b|\bтоп\s*\d+\b|\bfor\s+car\b|\bв\s*машин[уе]\b|\bcar\s+(?:music|hits|bass|songs|mix|playlist)\b|\b(?:driving|road\s*trip)\s+(?:hits|music|songs)\b|\bbest\s+.*\b20[12]\d\b|\b20[12]\d\s+(?:old|hits|mix|best|songs|music|chill|phonk|tiktok)\b|\btik\s*tok\s*20[12]\d\b|\b(?:best\s+hits|hits|new\s+songs|viral\s+hits|chart)\s*20\d\d\b|\b(?:новинки|хиты|лучшие\s+песни|лучшие\s+хиты|сборник\s+хитов)\b|\bworkout\b|\bgym\s+(?:music|hits|beats)\b|\bfitness\b|\bтренировк|\bstudy\s+(?:beats|music|lofi)\b|\bfocus\s+music\b|\bдля\s+(?:уч[её]бы|работы|сна)\b|\brelax(?:ing|ation)?\b|\bsleep(?:ing)?\b|\bmeditation\b|\bрелакс\b|\blo-?fi\s+hip\s*hop\s+radio\b|\b24\/7\b|\bnon[\s-]?stop\b|\bmega\s*mix\b|\bbass\s*boosted\b|\bмузыка\s+в\s+машину\b|\bхиты\s+в\s+машину\b|\bclub\s+hits\b|\bparty\s+hits\b|\btik\s*tok\s+hits\b|\bai\s+(?:music|generated|hits)\b)", "i").test(title)
        || jre!(r"(?:\btop\s*\d+\b|\bcar\s+music\b|\bworkout\b|\bstudy\s+beats\b|\brelaxing\b|\bbass\s*boosted\b|\bnon[\s-]?stop\b|\bmega\s*mix\b|\bмузыка\s+в\s+машину\b|\bхиты\s+20\d\d\b)", "i").test(author)
}

fn is_playlist_id(id: &str) -> bool {
    jre!(r"^(?:VL)?PL[a-zA-Z0-9_-]{8,}$").test(id)
}

fn author_avatar(node: &Value, cover: &str) -> String {
    let usable = |list: &Value| {
        let raw = ytm::largest_url(list);
        let url = ytm::upgrade_thumb(&raw, 120);
        (!url.is_empty() && url != cover && raw != cover).then_some(url)
    };
    for path in [
        "authorThumbnail.thumbnails",
        "channelThumbnail.thumbnails",
        "ownerThumbnail.thumbnails",
        "avatar.thumbnails",
        "channelThumbnailSupportedRenderers.channelThumbnailWithLinkRenderer.thumbnail.thumbnails",
    ] {
        if let Some(url) = usable(node.at(path)) {
            return url;
        }
    }
    fn search(node: &Value, depth: usize, usable: &dyn Fn(&Value) -> Option<String>) -> Option<String> {
        if depth > 8 {
            return None;
        }
        match node {
            Value::Array(list) => list.iter().find_map(|v| search(v, depth + 1, usable)),
            Value::Object(map) => map.iter().filter(|(k, _)| *k != "thumbnailRenderer" && *k != "thumbnail").find_map(
                |(k, v)| {
                    let named = jre!("avatar|author|channel|owner", "i").test(k);
                    let list = if v.at("thumbnails").is_array() { v.at("thumbnails") } else { v.at("thumbnail.thumbnails") };
                    named.then(|| usable(list)).flatten().or_else(|| search(v, depth + 1, usable))
                },
            ),
            _ => None,
        }
    }
    search(node, 0, &usable).unwrap_or_default()
}

fn subtitle(runs: &Value) -> (String, String) {
    let mut segments = vec![String::new()];
    for run in runs.items() {
        let text = run.at("text").text();
        if text == " • " || text == " · " {
            segments.push(String::new());
        } else if let Some(last) = segments.last_mut() {
            last.push_str(text);
        }
    }
    let (mut author, mut views) = (String::new(), String::new());
    for s in segments.iter().map(|s| js::trim(s)).filter(|s| !s.is_empty()) {
        if jre!(r"^(?:playlist|community\s+playlist|public\s+playlist|album|ep|single|song|video)$", "i").test(s) {
            continue;
        }
        if jre!(r"\b(?:views?|plays?|listeners?)\b|просмотр|перегляд", "i").test(s) {
            if views.is_empty() {
                views = s.to_string();
            }
        } else if author.is_empty() && !jre!(r"^\d+\s*(?:songs?|tracks?|videos?|трек|пес|піс)", "i").test(s) {
            author = s.to_string();
        }
    }
    (author, views)
}

fn playlist_item(wrap: &Value) -> Option<Value> {
    let two = wrap.at("musicTwoRowItemRenderer");
    let (node, title, (author, views), thumbs) = if two.truthy() {
        let thumbs = two.first(&[
            "thumbnailRenderer.musicThumbnailRenderer.thumbnail.thumbnails",
            "thumbnailRenderer.croppedSquareThumbnailRenderer.thumbnail.thumbnails",
        ]);
        (two, text_of(two.at("title")), subtitle(two.at("subtitle.runs")), thumbs)
    } else {
        let row = wrap.at("musicResponsiveListItemRenderer");
        let thumbs = row.first(&[
            "thumbnail.musicThumbnailRenderer.thumbnail.thumbnails",
            "thumbnail.croppedSquareThumbnailRenderer.thumbnail.thumbnails",
        ]);
        let title = youtube::runs_text(youtube::column_runs(row, 0));
        (row, title, subtitle(youtube::column_runs(row, 1)), thumbs)
    };
    let raw = node
        .first(&["navigationEndpoint.browseEndpoint.browseId", "title.runs.0.navigationEndpoint.browseEndpoint.browseId"])
        .text();
    let title = js::trim(&title);
    if !is_playlist_id(raw) || title.is_empty() {
        return None;
    }
    let id = raw.strip_prefix("VL").unwrap_or(raw);
    let thumb = ytm::thumb(thumbs, 544);
    Some(json!({
        "playlistId": id,
        "browseId": format!("VL{id}"),
        "title": title,
        "author": if author.is_empty() { "Community" } else { &author },
        "authorAvatar": author_avatar(node, &thumb),
        "views": views,
        "thumbnail": thumb,
        "thumbnails": if thumb.is_empty() { vec![] } else { vec![&thumb] }
    }))
}

fn views_count(value: &Value) -> f64 {
    if let Some(n) = value.as_f64() {
        return js::math_round(n).max(0.0);
    }
    let s = jre!(r"[\u00a0\u202f]+").replace_all(value.text(), " ");
    let s = js::trim(&s);
    if let Some(spaced) = jre!(r"^(\d{1,3}(?:[\s,]\d{3})+)\b").group(s, 1) {
        return spaced.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0.0);
    }
    let Some(caps) = jre!(r"(\d+(?:[.,]\d+)?)\s*([kmb]|тыс\.?|тис\.?|млн\.?|млрд\.?)?", "i").captures(s) else {
        return 0.0;
    };
    let number: f64 = caps.str(1).replace(',', ".").parse().unwrap_or(0.0);
    let suffix = caps.str(2).to_lowercase();
    let scale = match suffix.as_str() {
        "k" => 1e3,
        "m" => 1e6,
        "b" => 1e9,
        s if s.starts_with("тыс") || s.starts_with("тис") => 1e3,
        s if s.starts_with("млн") => 1e6,
        s if s.starts_with("млрд") => 1e9,
        _ => 1.0,
    };
    js::math_round(number * scale)
}

fn title_key(title: &str) -> String {
    let lower = title.to_lowercase().replace('ё', "е");
    js::trim(&jre!(r"[^\p{L}\p{N}]+").replace_all(&lower, " ")).to_string()
}

fn filter_and_rank(items: &[Value], artists: &[String], vibes: &[String]) -> Vec<Value> {
    let taste: Vec<String> =
        artists.iter().chain(vibes).map(|s| js::trim(&s.to_lowercase()).to_string()).filter(|s| js::len(s) >= 2).collect();
    let (mut ids, mut titles) = (HashSet::new(), HashSet::new());
    let mut authors: HashMap<String, usize> = HashMap::new();
    let mut groups: [Vec<(f64, u8, Value)>; 3] = Default::default();
    for raw in items {
        let id = raw.at("playlistId").text();
        if id.is_empty() || !raw.at("thumbnail").truthy() || is_slop(raw) || ids.contains(id) {
            continue;
        }
        let key = title_key(raw.at("title").text());
        if key.is_empty() || titles.contains(&key) {
            continue;
        }
        let author = js::trim(raw.at("author").text()).to_string();
        let lower = author.to_lowercase();
        let auto = jre!(r"^(?:youtube\s*music|youtube|various\s*artists|topic)$", "i").test(&author);
        let generic = matches!(lower.as_str(), "" | "community" | "unknown");
        if !generic && !auto {
            let count = authors.entry(lower).or_default();
            if *count >= 2 {
                continue;
            }
            *count += 1;
        }
        ids.insert(id.to_string());
        titles.insert(key);
        let hay = format!("{} {author}", raw.at("title").text()).to_lowercase();
        let mut boost = if taste.iter().any(|t| hay.contains(t)) { 2 } else { 0 };
        boost += u8::from(raw.at("authorAvatar").truthy());
        let count = views_count(raw.first(&["viewCount", "views"]));
        let thumb = ytm::upgrade_thumb(raw.at("thumbnail").text(), 544);
        let mut item = raw.clone();
        item["thumbnail"] = json!(thumb);
        item["thumbnails"] = json!([thumb]);
        item["authorAvatar"] = json!(ytm::upgrade_thumb(raw.at("authorAvatar").text(), 120));
        item["viewCount"] = js::num(count);
        groups[if auto { 2 } else { usize::from(generic) }].push((count, boost, item));
    }
    let [mut pool, generic, auto] = groups;
    pool.extend(generic);
    if pool.len() < 6 {
        pool.extend(auto);
    }
    pool.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    pool.into_iter().take(20).map(|(_, _, item)| item).collect()
}

fn shelf_items(json: &Value) -> Vec<Value> {
    let mut found: IndexMap<String, Value> = IndexMap::new();
    youtube::walk(json, 22, &mut |node| {
        let shelf = ["musicCarouselShelfRenderer", "musicShelfRenderer"].iter().find_map(|k| node.get(*k));
        if let Some(shelf) = shelf {
            let header = shelf.first(&["header.musicCarouselShelfBasicHeaderRenderer.title", "title"]);
            let wanted = r"from\s+the\s+community|community\s+playlists?|от\s+сообщества|плейлисты\s+сообщества|від\s+спільноти";
            if jre!(wanted, "i").test(&trimmed_text(header)) {
                for item in shelf.at("contents").items().iter().filter_map(playlist_item) {
                    found.entry(item.at("playlistId").string()).or_insert(item);
                }
            }
        }
        true
    });
    found.into_values().collect()
}

fn next_token(json: &Value) -> String {
    let direct = json.first(&[
        "contents.singleColumnBrowseResultsRenderer.tabs.0.tabRenderer.content.sectionListRenderer.continuations.0.nextContinuationData.continuation",
        "continuationContents.sectionListContinuation.continuations.0.nextContinuationData.continuation",
    ]);
    if direct.truthy() {
        return direct.string();
    }
    let mut token = String::new();
    youtube::walk(json, 14, &mut |node| {
        if token.is_empty() {
            token = ytm::continuation_of(node).unwrap_or_default();
        }
        token.is_empty()
    });
    token
}

async fn from_home(region: &str) -> Vec<Value> {
    let gl = region.to_uppercase();
    let context = youtube::remix_context(if gl.len() == 2 { &gl } else { "US" });
    let mut found: IndexMap<String, Value> = IndexMap::new();
    let mut body = json!({ "context": context, "browseId": "FEmusic_home" });
    for step in 0..3 {
        let Some(page) = youtube::ytm_browse_authed(&body, if step == 0 { 8000 } else { 7000 }).await else { break };
        for item in shelf_items(&page) {
            found.entry(item.at("playlistId").string()).or_insert(item);
        }
        let token = next_token(&page);
        if found.len() >= 10 || token.is_empty() {
            break;
        }
        body = json!({ "context": context, "continuation": token });
    }
    found.into_values().collect()
}

fn taste_queries(artists: &[String], vibes: &[String]) -> Vec<String> {
    let mut out: IndexMap<String, String> = IndexMap::new();
    for seed in artists.iter().chain(vibes) {
        if out.len() >= 6 {
            break;
        }
        let q = js::trim(&jre!(r"\s+").replace_all(&format!("{seed} playlist"), " ")).to_string();
        out.entry(q.to_lowercase()).or_insert(q);
    }
    if out.is_empty() {
        return ["ONDA ANDAR playlist", "2hollis playlist", "урал гайсин playlist"].map(String::from).to_vec();
    }
    out.into_values().collect()
}

async fn from_queries(queries: &[String]) -> Vec<Value> {
    let pages = join_all(queries.iter().map(|q| youtube::ytm_search(q, Some("EgeKAQQoAEAB"), 7500, 1))).await;
    let buckets: Vec<Vec<Value>> = pages
        .into_iter()
        .map(|page| {
            let mut out: IndexMap<String, Value> = IndexMap::new();
            let Ok(page) = page else { return vec![] };
            youtube::walk(&page, 22, &mut |node| {
                if !node.contains_key("musicResponsiveListItemRenderer") && !node.contains_key("musicTwoRowItemRenderer") {
                    return true;
                }
                if let Some(item) = playlist_item(&Value::Object(node.clone())) {
                    if item.at("thumbnail").truthy() && !is_slop(&item) {
                        out.entry(item.at("playlistId").string()).or_insert(item);
                    }
                }
                false
            });
            out.into_values().take(2).collect()
        })
        .collect();
    let mut merged: IndexMap<String, Value> = IndexMap::new();
    for i in 0..2 {
        for item in buckets.iter().filter_map(|b| b.get(i)) {
            merged.entry(item.at("playlistId").string()).or_insert_with(|| item.clone());
        }
    }
    merged.into_values().collect()
}

fn cache_file() -> std::path::PathBuf {
    DATA_DIR.join("community-playlists-cache.json")
}

fn save(hash: &str, entry: &Value) {
    LISTS.set_for(hash, entry.clone(), COMMUNITY_TTL);
    let mut store = read_json(&cache_file()).filter(|v| v.at("entries").is_object()).unwrap_or(json!({ "entries": {} }));
    if let Some(entries) = store["entries"].as_object_mut() {
        entries.insert(hash.to_string(), entry.clone());
        while entries.len() > 12 {
            let oldest = entries.iter().min_by(|a, b| a.1.at("ts").number_or_zero().total_cmp(&b.1.at("ts").number_or_zero()));
            let Some(key) = oldest.map(|(k, _)| k.clone()) else { break };
            entries.shift_remove(&key);
        }
    }
    let _ = std::fs::write(cache_file(), store.to_string());
}

fn load(hash: &str) -> Option<Value> {
    let store = read_json(&cache_file())?;
    let entry = store.at("entries").at(hash);
    let age = js::now_ms() as f64 - entry.at("ts").number_or_zero();
    (!entry.at("playlists").items().is_empty() && age < COMMUNITY_TTL as f64).then(|| entry.clone())
}

pub async fn handle(q: &Query) -> Reply {
    let page = q.int("page").unwrap_or(0).max(0) as usize;
    let region: String = q.or("region", "us").to_lowercase().chars().filter(char::is_ascii_lowercase).collect();
    let region = if region.is_empty() { "us".into() } else { region };
    let list = |name: &str, max: usize| -> Vec<String> {
        let mut out: Vec<String> = q
            .get(name)
            .split([',', ';', '|'])
            .map(|s| if name == "artists" { strip_topic(s) } else { s.to_string() })
            .map(|s| js::trim(&s).to_string())
            .filter(|s| js::len(s) >= 2 && !jre!(r"^unknown\s+artist$", "i").test(s))
            .collect();
        out.truncate(max);
        out
    };
    let (mut artists, mut vibes) = (list("artists", 6), list("vibes", 4));
    if artists.is_empty() && vibes.is_empty() {
        artists = ["ONDA ANDAR", "2hollis", "урал гайсин"].map(String::from).to_vec();
    }
    for list in [&mut artists, &mut vibes] {
        if !list.is_empty() {
            let by = page % list.len();
            list.rotate_left(by);
        }
    }
    let lower = |l: &[String]| l.iter().map(|s| s.to_lowercase()).collect::<Vec<_>>();
    let seed = json!({ "v": 3, "region": region, "page": page % 4, "artists": lower(&artists), "vibes": lower(&vibes) });
    let hash = sha1_hex(&seed.to_string())[..12].to_string();
    let answer = |list: &Value| Reply::ok(json!({ "success": true, "tasteHash": hash, "playlists": list }));
    if !q.flag("refresh") {
        if let Some(hit) = LISTS.get(&hash) {
            let mut list = hit.at("playlists").items().to_vec();
            list.shuffle(&mut rand::thread_rng());
            return answer(&json!(list));
        }
        if let Some(entry) = load(&hash) {
            LISTS.set_for(hash.clone(), entry.clone(), COMMUNITY_TTL);
            return answer(entry.at("playlists"));
        }
    }
    let logged_in = cookies::has_login();
    let home = if logged_in { from_home(&region).await } else { vec![] };
    let mut playlists = filter_and_rank(&home, &artists, &vibes);
    if playlists.len() < 12 {
        let mut all = home;
        all.extend(from_queries(&taste_queries(&artists, &vibes)).await);
        if !logged_in && all.len() < 10 {
            let mut anonymous = from_home(&region).await;
            anonymous.append(&mut all);
            all = anonymous;
        }
        playlists = filter_and_rank(&all, &artists, &vibes);
    }
    let playlists = json!(playlists);
    if !playlists.items().is_empty() {
        save(&hash, &json!({ "ts": js::now_ms(), "tasteHash": hash, "playlists": playlists }));
    }
    answer(&playlists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_views() {
        for (text, n) in [("1.2M views", 1_200_000.0), ("12 345 просмотров", 12345.0), ("3,5 тыс.", 3500.0), ("", 0.0)] {
            assert_eq!(views_count(&json!(text)), n, "{text}");
        }
    }

    #[test]
    fn ranks_and_drops_slop() {
        let item = |id: &str, title: &str, views: &str| {
            json!({ "playlistId": id, "browseId": format!("VL{id}"), "title": title, "author": id, "views": views, "thumbnail": "https://x/y" })
        };
        let list = [item("PLaaaaaaaaa", "Quiet", "10 views"), item("PLbbbbbbbbb", "Top 50", "9M"), item("PLccccccccc", "Loud", "2K views")];
        let ranked = filter_and_rank(&list, &[], &[]);
        assert_eq!(ranked.iter().map(|r| r.at("title").text()).collect::<Vec<_>>(), ["Loud", "Quiet"]);
    }
}
