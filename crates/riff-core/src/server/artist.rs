use super::covers::upgrade_artwork;
use super::discovery::{dz_cover, one_or_many, LASTFM_KEY};
use super::text::*;
use super::youtube::{or_num, or_str, UA_WEB};
use super::ytm::split_title;
use super::{html, soundcloud, youtube};
use crate::cache::{Cache, Memo};
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::{get_json, get_json_with, Request};
use futures_util::future::join_all;
use indexmap::IndexSet;
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::LazyLock;
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

const BLANK_PHOTO: &str = "2a96cbd8b46e442fc41c2b86b821562f";
const GENIUS_UA: [(&str, &str); 1] = [("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")];

static GENIUS_ART: LazyLock<Cache<Value>> = LazyLock::new(|| Cache::new(50));
static BANNERS: LazyLock<Cache<(Vec<String>, String)>> = LazyLock::new(|| Cache::new(120));
static ARTISTS: LazyLock<Memo<Value>> = LazyLock::new(|| Memo::new(35));

async fn genius(path: &str, timeout_ms: u64) -> Value {
    get_json_with(&format!("https://genius.com/api/{path}"), timeout_ms, &GENIUS_UA).await.unwrap_or_default()
}

async fn lastfm(method: &str, artist: &str, limit: u32, timeout_ms: u64) -> Value {
    let limit = if limit > 0 { format!("&limit={limit}") } else { String::new() };
    let url = format!(
        "https://ws.audioscrobbler.com/2.0/?method={method}&artist={}&api_key={LASTFM_KEY}&format=json{limit}",
        encode_component(artist)
    );
    get_json(&url, timeout_ms).await.unwrap_or_default()
}

pub async fn itunes(url: &str) -> Value {
    Request::get(url).ua(UA_WEB).timeout(8000).json().await.unwrap_or_default()
}

fn real_image(url: &Value) -> String {
    let url = url.text();
    if jre!(r"default_avatar|default_cover|assets\.genius\.com", "i").test(url) { String::new() } else { url.into() }
}

fn channel_name(name: &str) -> String {
    js::trim(&jre!(" - Topic|VEVO|Official|Records", "gi").replace_all(name, "")).to_string()
}

fn sections<'a>(data: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> {
    data.at("response.sections").items().iter().find(|s| s.at("type").text() == kind).into_iter().flat_map(|s| s.at("hits").items())
}

fn titles_match(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a.contains(b) || b.contains(a))
}

pub async fn genius_art(name: &str, hint: &str) -> Option<Value> {
    let clean = channel_name(name);
    let hint = js::trim(hint);
    let target = artist_name(&clean);
    if clean.is_empty() || target.is_empty() {
        return None;
    }
    let key = format!("{clean}::{hint}").to_lowercase();
    if let Some(hit) = GENIUS_ART.get(&key) {
        return Some(hit);
    }
    let is_target = |a: &Value| artist_name(a.at("name").text()) == target;
    let mut found = None;
    if !hint.is_empty() {
        let data = genius(&format!("search/multi?q={}", encode_component(&format!("{clean} {hint}"))), 5000).await;
        let wanted = title_for_matching(hint);
        found = ["top_hit", "song"]
            .iter()
            .flat_map(|kind| sections(&data, kind))
            .map(|h| h.at("result"))
            .find(|r| {
                let title = title_for_matching(r.first(&["title", "name"]).text());
                is_target(r.at("primary_artist")) && titles_match(&title, &wanted)
            })
            .map(|r| r.at("primary_artist").clone());
    }
    if found.is_none() {
        let data = genius(&format!("search/multi?q={}", encode_component(&clean)), 5000).await;
        found = sections(&data, "artist").map(|h| h.at("result")).find(|r| is_target(r)).cloned().or_else(|| {
            ["top_hit", "song"]
                .iter()
                .flat_map(|kind| sections(&data, kind))
                .map(|h| {
                    let artist = h.at("result._type").text() == "artist" || h.at("type").text() == "artist";
                    h.at(if artist { "result" } else { "result.primary_artist" })
                })
                .find(|a| is_target(a))
                .cloned()
        });
    }
    let artist = found?;
    let mut banner = real_image(artist.at("header_image_url"));
    let mut avatar = real_image(artist.at("image_url"));
    if artist.at("id").truthy() && banner.is_empty() {
        let data = genius(&format!("artists/{}?text_format=plain", artist.at("id").string()), 5000).await;
        let a = data.at("response.artist");
        banner = real_image(a.at("header_image_url"));
        if avatar.is_empty() {
            avatar = real_image(a.at("image_url"));
        }
    }
    let art = json!({ "banner": banner, "avatar": avatar, "name": artist.at("name"), "id": artist.at("id") });
    GENIUS_ART.set(key, art.clone());
    Some(art)
}

fn clean_bio(info: &Value) -> Option<String> {
    let raw = info.first(&["artist.bio.summary", "artist.bio.content"]).text();
    let text = jre!(r"<[^>]*>").replace_all(raw, "");
    let text = js::trim(&jre!(r"\s*Read more on Last\.fm.*", "i").replace(&text, "")).to_string();
    (js::len(&text) > 20).then_some(text)
}

fn dom_text(node: &Value) -> String {
    match node {
        Value::String(s) => s.clone(),
        Value::Array(list) => list.iter().map(dom_text).collect(),
        Value::Object(_) => dom_text(node.at("children")),
        _ => String::new(),
    }
}

async fn genius_bio(id: &Value) -> Option<String> {
    let data = genius(&format!("artists/{}?text_format=plain", id.string()), 5000).await;
    let about = data.at("response.artist.description");
    let plain = or_str(about.at("plain"), dom_text(about.at("dom")));
    let tail = r"\n\s*(?:Дискография|Discography|Альбомы|Albums|Треки|Tracks|Официальный сайт|Сообщество ВКонтакте|Страница ВКонтакте|Телеграм-канал|YouTube|TikTok|SoundCloud|Twitch|Instagram|Twitter|VK|Ссылки|Contacts)[\s\S]*$";
    let text = jre!(tail, "i").replace(&plain, "");
    let text = js::trim(&jre!(r"<[^>]*>").replace_all(&text, "")).to_string();
    (js::len(&text) > 30).then_some(text)
}

pub async fn bio(name: &str) -> String {
    let name = js::trim(name);
    if name.is_empty() {
        return String::new();
    }
    if let Some(text) = clean_bio(&lastfm("artist.getinfo", name, 0, 3500).await) {
        return text;
    }
    match genius_art(name, "").await.map(|a| a.at("id").clone()).filter(|id| id.truthy()) {
        Some(id) => genius_bio(&id).await.unwrap_or_default(),
        None => String::new(),
    }
}

pub async fn genius_albums(name: &str, id: &Value) -> Vec<Value> {
    let clean = channel_name(name);
    if clean.is_empty() {
        return vec![];
    }
    let target = artist_name(&clean);
    let mut id = id.clone();
    if !id.truthy() {
        id = genius_art(&clean, "").await.map(|a| a.at("id").clone()).unwrap_or_default();
    }
    let by_id = async {
        if id.truthy() { genius(&format!("artists/{}/albums?per_page=50", id.string()), 5000).await } else { Value::Null }
    };
    let query = format!("search/album?q={}", encode_component(&clean));
    let (own, search) = tokio::join!(by_id, genius(&query, 5000));
    let hits = search.first(&["response.sections.0.hits", "response.hits"]).items().iter().map(|h| h.at("result"));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for album in own.at("response.albums").items().iter().chain(hits) {
        let title = album.at("name").text();
        let artist = album.at("artist.name").text();
        if title.is_empty()
            || !album.at("id").truthy()
            || (!artist.is_empty() && !artist_name(artist).contains(&target))
        {
            continue;
        }
        let key = title_for_matching(title);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        let cover = Some(real_image(album.at("cover_art_url")))
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| real_image(album.at("cover_art_thumbnail_url")));
        let shown = album.at("release_date_for_display").string_or_empty();
        let tail: String = shown.chars().skip(shown.chars().count().saturating_sub(4)).collect();
        let year = or_str(album.at("release_date_components.year"), tail);
        out.push(json!({
            "id": format!("gn_alb_{}", album.at("id").string()),
            "title": js::trim(title),
            "artist": if artist.is_empty() { &clean } else { artist },
            "cover": cover,
            "year": if year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()) { year } else { String::new() },
            "trackCount": 0,
            "recordType": "album",
            "source": "genius"
        }));
    }
    out
}

fn compact(s: &str) -> String {
    jre!("[^a-z0-9а-яё]", "gi").replace_all(&s.to_lowercase(), "")
}

fn year_of(date: &Value) -> String {
    js::slice(&date.string_or_empty(), 0, 4)
}

async fn archived_albums(name: &str) -> Vec<Value> {
    let target = compact(name);
    let q = encode_component(name);
    let headers = [("User-Agent", "Riff/1.0.0"), ("Accept", "application/json")];
    let mb_url = format!("https://musicbrainz.org/ws/2/release-group?query=artist:%22{q}%22+AND+(type:album+OR+type:ep)&fmt=json&limit=50");
    let ia_url = format!("https://archive.org/advancedsearch.php?q=creator:(%22{q}%22)%20AND%20mediatype:(audio)&fl[]=identifier,title,year,publicdate,creator&rows=25&output=json");
    let it_url = format!("https://itunes.apple.com/search?term={q}&entity=album&limit=25");
    let (mb, ia, it) =
        tokio::join!(get_json_with(&mb_url, 5000, &headers), get_json_with(&ia_url, 4500, &headers), itunes(&it_url));
    let (mb, ia) = (mb.unwrap_or_default(), ia.unwrap_or_default());
    let mut seen = HashSet::new();
    let mut fresh = |title: &str| {
        let key = compact(title);
        !key.is_empty() && seen.insert(key)
    };
    let mut out = Vec::new();
    let mut push = |id: String, title: &str, cover: String, year: String, count: &Value, kind: String, source: &str, archived: bool| {
        out.push(json!({
            "id": id,
            "title": title,
            "artist": name,
            "cover": cover,
            "year": year,
            "trackCount": js::num(count.number_or_zero()),
            "recordType": kind,
            "source": source,
            "isArchived": archived
        }));
    };
    for rg in mb.at("release-groups").items() {
        let (title, id) = (rg.at("title").text(), rg.at("id").text());
        let credits = rg.at("artist-credit").items();
        let ours = credits.is_empty()
            || credits.iter().any(|c| compact(c.at("name").text()) == target || compact(c.at("artist.name").text()) == target);
        if id.is_empty() || !ours || !fresh(title) {
            continue;
        }
        let kind = or_str(rg.at("primary-type"), "album").to_lowercase();
        let cover = format!("https://coverartarchive.org/release-group/{id}/front-250");
        push(format!("mb_{id}"), title, cover, year_of(rg.at("first-release-date")), rg.at("count"), kind, "musicbrainz-archive", true);
    }
    for doc in ia.at("response.docs").items() {
        let (title, id) = (doc.at("title").text(), doc.at("identifier").text());
        let prefix = title.get(..name.len()).filter(|p| p.eq_ignore_ascii_case(name)).map(|p| &title[p.len()..]);
        let title = prefix
            .and_then(|rest| js::trim(rest).strip_prefix(['-', '–', '—', ':']))
            .map_or(js::trim(title), js::trim);
        if id.is_empty() || !fresh(title) {
            continue;
        }
        let year = or_str(doc.at("year"), year_of(doc.at("publicdate")));
        let cover = format!("https://archive.org/services/img/{id}");
        push(format!("ia_{id}"), title, cover, year, &Value::Null, "album".into(), "internet-archive", true);
    }
    for album in it.at("results").items() {
        let title = album.at("collectionName").text();
        if !album.at("collectionId").truthy() || !compact(album.at("artistName").text()).contains(&target) || !fresh(title) {
            continue;
        }
        let cover = album.at("artworkUrl100").text().replacen("100x100", "600x600", 1);
        push(album.at("collectionId").string(), title, cover, year_of(album.at("releaseDate")), album.at("trackCount"), "album".into(), "itunes", false);
    }
    out
}

async fn lastfm_photos(name: &str) -> Vec<String> {
    let slug = encode_component(name).replace("%20", "+");
    let page = html::fetch(&format!("https://www.last.fm/music/{slug}/+images"), 6000).await.unwrap_or_default();
    let re = jre!(r"(?:lastfm\.freetls\.fastly\.net\/i\/u\/(?:avatar170s|300x300|ar0|770x0|300x300)\/|\/\+images\/)([a-f0-9]{32})", "gi");
    let hashes: IndexSet<String> =
        re.all(&page.body).iter().map(|m| m.str(1).to_lowercase()).filter(|h| h != BLANK_PHOTO).collect();
    hashes.iter().take(8).map(|h| format!("https://lastfm.freetls.fastly.net/i/u/770x0/{h}.jpg")).collect()
}

fn latin(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        match c {
            'а' => out.push('a'),
            'б' => out.push('b'),
            'в' => out.push('v'),
            'г' | 'ґ' => out.push('g'),
            'д' => out.push('d'),
            'е' | 'ё' | 'э' => out.push('e'),
            'ж' => out.push_str("zh"),
            'з' => out.push('z'),
            'и' | 'і' => out.push('i'),
            'й' | 'ы' => out.push('y'),
            'к' => out.push('k'),
            'л' => out.push('l'),
            'м' => out.push('m'),
            'н' => out.push('n'),
            'о' => out.push('o'),
            'п' => out.push('p'),
            'р' => out.push('r'),
            'с' => out.push('s'),
            'т' => out.push('t'),
            'у' => out.push('u'),
            'ф' => out.push('f'),
            'х' => out.push('h'),
            'ц' => out.push_str("ts"),
            'ч' => out.push_str("ch"),
            'ш' => out.push_str("sh"),
            'щ' => out.push_str("sch"),
            'ъ' | 'ь' => {}
            'ю' => out.push_str("yu"),
            'я' => out.push_str("ya"),
            'ї' => out.push_str("yi"),
            'є' => out.push_str("ye"),
            c => out.push(c),
        }
    }
    let plain: String = out.nfd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).collect();
    js::trim(&jre!("[^a-z0-9 ]+").replace_all(&plain, " ").split_whitespace().collect::<Vec<_>>().join(" ")).to_string()
}

#[derive(Clone)]
struct Target {
    name: String,
    lower: String,
    latin: String,
}

impl Target {
    fn new(name: &str) -> Self {
        Self { name: name.into(), lower: js::trim(&name.to_lowercase()).into(), latin: latin(name) }
    }

    fn is(&self, other: &str) -> bool {
        js::trim(&other.to_lowercase()) == self.lower || latin(other) == self.latin
    }

    fn matches(&self, artist: &str, title: &str) -> bool {
        let tokens = jre!(r"[,;&\/]|\b(?:feat\.?|ft\.?)\b", "i");
        if !tokens.split(js::trim(artist)).into_iter().map(js::trim).any(|t| !t.is_empty() && self.is(t)) {
            return false;
        }
        let variant = jre!(r"\b(remix|bootleg|mashup|nightcore|karaoke|tribute|cover|8d|reworked)\b", "i").test(title);
        !variant || js::trim(&artist.to_lowercase()) == self.lower
    }
}

async fn deezer_artist(target: &Target, hint: &str) -> Option<Value> {
    let wanted = title_for_matching(hint);
    if !wanted.is_empty() {
        let q = encode_component(&format!("{} {hint}", target.name));
        let data = get_json(&format!("https://api.deezer.com/search?q={q}&limit=15"), 3200).await.unwrap_or_default();
        let hit = data.at("data").items().iter().find(|i| {
            let title = title_for_matching(i.first(&["title_short", "title"]).text());
            i.at("artist.id").truthy() && titles_match(&title, &wanted) && target.is(i.at("artist.name").text())
        });
        if let Some(hit) = hit {
            let url = format!("https://api.deezer.com/artist/{}", hit.at("artist.id").string());
            let full = get_json(&url, 2800).await.filter(|a| a.at("id").truthy());
            return Some(full.unwrap_or_else(|| hit.at("artist").clone()));
        }
    }
    let url = format!("https://api.deezer.com/search/artist?q={}&limit=20", encode_component(&target.name));
    let data = get_json(&url, 3200).await.unwrap_or_default();
    let list = data.at("data").items();
    let exact: Vec<&Value> =
        list.iter().filter(|c| js::trim(&c.at("name").text().to_lowercase()) == target.lower).collect();
    let found: Vec<&Value> = if exact.is_empty() {
        list.iter().filter(|c| latin(c.at("name").text()) == target.latin).collect()
    } else {
        exact
    };
    if hint.is_empty() {
        return found.first().map(|v| (*v).clone());
    }
    let checks = join_all(found.iter().take(3).map(|cand| {
        let wanted = &wanted;
        async move {
            let url = format!("https://api.deezer.com/artist/{}/top?limit=25", cand.at("id").string());
            let top = get_json(&url, 2600).await.unwrap_or_default();
            let hit = top.at("data").items().iter().any(|t| titles_match(&title_for_matching(t.at("title").text()), wanted));
            hit.then(|| (*cand).clone())
        }
    }));
    checks.await.into_iter().flatten().next()
}

async fn limited<T: Default>(ms: u64, work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_millis(ms), work).await.unwrap_or_default()
}

fn grouped(n: f64) -> String {
    let digits = format!("{n:.0}");
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

struct Song<'a> {
    id: String,
    title: &'a str,
    artist: &'a str,
    duration: f64,
    cover: &'a str,
    plays: f64,
    url: String,
    query: String,
    platform: &'a str,
}

impl Song<'_> {
    fn track(self, explicit: bool) -> Value {
        let mut track = json!({
            "id": self.id,
            "title": self.title,
            "artist": self.artist,
            "duration": js::num(self.duration),
            "durationMs": js::num(self.duration * 1000.0),
            "thumbnail": self.cover,
            "url": self.url,
            "searchQuery": self.query,
            "platform": self.platform,
            "isCached": false,
            "isExplicit": explicit || is_text_explicit(self.title)
        });
        if self.platform == "soundcloud" {
            track["cover"] = json!(self.cover);
        }
        if self.plays > 0.0 {
            track["playCount"] = js::num(self.plays);
            track["playsText"] = json!(grouped(self.plays));
        }
        track
    }
}

fn youtube_results(artist: &str, title: &str) -> (String, String) {
    let q = format!("{artist} - {title} official audio");
    (format!("https://www.youtube.com/results?search_query={}", encode_component(&q)), q)
}

async fn deezer_catalogue(artist: &Value, name: &str, avatar: &str, target: &Target) -> (Vec<Value>, Vec<Value>) {
    let id = artist.at("id").string();
    let (top_url, album_url) = (
        format!("https://api.deezer.com/artist/{id}/top?limit=100"),
        format!("https://api.deezer.com/artist/{id}/albums?limit=40"),
    );
    let (top, list) = tokio::join!(get_json(&top_url, 3200), get_json(&album_url, 3200));
    let (top, list) = (top.unwrap_or_default(), list.unwrap_or_default());
    let own = |a: &Value| a.at("id").truthy() && a.at("id") == artist.at("id");
    let mut tracks: Vec<Value> = top
        .at("data")
        .items()
        .iter()
        .filter(|t| own(t.at("artist")) || t.at("contributors").items().iter().any(own))
        .map(|t| {
            let title = or_str(t.at("title"), "untitled");
            let by = or_str(t.at("artist.name"), name);
            let (url, query) = youtube_results(&by, t.at("title").text());
            let cover = Some(dz_cover(t)).filter(|c| !c.is_empty()).unwrap_or(avatar);
            Song {
                id: format!("dz_{}", t.at("id").string()),
                title: &title,
                artist: &by,
                duration: or_num(t.at("duration"), 180.0).number(),
                cover,
                plays: 0.0,
                url,
                query,
                platform: "youtube",
            }
            .track(t.at("explicit_lyrics").truthy() || t.at("explicit_content_lyrics").truthy())
        })
        .collect();
    let mut titles: HashSet<String> = tracks.iter().map(|t| title_for_matching(t.at("title").text())).collect();
    let mut albums = Vec::new();
    for a in list.at("data").items() {
        let title = a.at("title").text();
        let by = or_str(a.at("artist.name"), artist.at("name").text());
        if title.is_empty() || !(own(a.at("artist")) || js::trim(&by.to_lowercase()) == target.lower) {
            continue;
        }
        let count = a.at("nb_tracks").number_or_zero();
        let cover = a.first(&["cover_xl", "cover_big", "cover_medium"]).text();
        let kind = a.at("record_type").text();
        if count == 1.0 || (kind == "single" && count <= 1.0) {
            let key = title_for_matching(title);
            if !key.is_empty() && titles.insert(key) {
                let cover = upgrade_artwork(if cover.is_empty() { avatar } else { cover });
                let song = Song {
                    id: format!("dz_s_{}", a.at("id").string()),
                    title,
                    artist: name,
                    duration: 180.0,
                    cover: &cover,
                    plays: 0.0,
                    url: String::new(),
                    query: format!("{name} - {title}"),
                    platform: "ytmusic",
                };
                tracks.push(song.track(a.at("explicit_lyrics").truthy()));
            }
            continue;
        }
        albums.push(json!({
            "id": a.at("id").string(),
            "title": title,
            "artist": artist.at("name"),
            "cover": upgrade_artwork(cover),
            "year": year_of(a.at("release_date")),
            "trackCount": js::num(count),
            "recordType": if kind.is_empty() { "album" } else { kind },
            "source": "deezer"
        }));
    }
    (tracks, albums)
}

async fn unlisted_tracks(target: &Target) -> Vec<Value> {
    let found: Vec<Value> = youtube::vibe_search(&target.name, 25)
        .await
        .into_iter()
        .filter(|t| target.matches(t.at("artist").text(), t.at("title").text()))
        .collect();
    if found.len() >= 4 {
        return found;
    }
    let url = format!("https://itunes.apple.com/search?term={}&entity=song&limit=30", encode_component(&target.name));
    let songs: Vec<Value> = itunes(&url)
        .await
        .at("results")
        .items()
        .iter()
        .filter(|i| i.at("wrapperType").text() == "track" && target.matches(i.at("artistName").text(), i.at("trackName").text()))
        .map(|i| {
            let by = or_str(i.at("artistName"), target.name.as_str());
            let title = or_str(i.at("trackName"), "untitled");
            let (url, query) = youtube_results(&by, i.at("trackName").text());
            Song {
                id: format!("it_{}", i.at("trackId").string()),
                title: &title,
                artist: &by,
                duration: js::math_round(i.at("trackTimeMillis").number_or_zero() / 1000.0),
                cover: &i.at("artworkUrl100").text().replacen("100x100", "600x600", 1),
                plays: 0.0,
                url,
                query,
                platform: "youtube",
            }
            .track(i.at("trackExplicitness").text() == "explicit")
        })
        .collect();
    if songs.is_empty() { found } else { songs }
}

async fn soundcloud_raw(name: &str) -> Vec<Value> {
    let cid = soundcloud::client_id(false).await;
    let url = format!(
        "https://api-v2.soundcloud.com/search/tracks?q={}&limit=35&client_id={cid}",
        encode_component(name)
    );
    let data = Request::get(url).ua("Mozilla/5.0").timeout(4500).json().await.unwrap_or_default();
    data.at("collection").items().to_vec()
}

struct Extra<'a> {
    target: &'a Target,
    name: &'a str,
    avatar: &'a str,
    genius_id: &'a Value,
    top: &'a Value,
}

impl Extra<'_> {
    async fn add(&self, tracks: &mut Vec<Value>) {
        let mut titles: HashSet<String> = tracks.iter().map(|t| title_for_matching(t.at("title").text())).collect();
        let path = if self.genius_id.truthy() {
            format!("artists/{}/songs?sort=popularity&per_page=30", self.genius_id.string())
        } else {
            format!("search/song?q={}", encode_component(&self.target.name))
        };
        let (clean, raw, songs) = tokio::join!(
            soundcloud::search(&self.target.name, 35, 12_000, false),
            soundcloud_raw(&self.target.name),
            genius(&path, 4500)
        );
        let find = |title: &str| {
            let key = title_for_matching(title);
            let hit = |list: &[Value]| {
                list.iter().find(|x| !key.is_empty() && title_for_matching(x.at("title").text()).contains(&key)).cloned()
            };
            (hit(&raw).unwrap_or_default(), hit(&clean).unwrap_or_default())
        };
        let big = |raw: &Value| raw.at("artwork_url").text().replacen("-large", "-t500x500", 1);
        let first = |list: &[String]| list.iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
        let songs: Vec<&Value> = if self.genius_id.truthy() {
            songs.at("response.songs").items().iter().collect()
        } else {
            songs.first(&["response.sections.0.hits", "response.hits"]).items().iter().map(|h| h.at("result")).collect()
        };
        for s in songs {
            let title = js::trim(s.at("title").text());
            let key = title_for_matching(title);
            if !self.target.matches(s.first(&["primary_artist.name", "artist_names"]).text(), title)
                || key.is_empty()
                || !titles.insert(key)
            {
                continue;
            }
            let (sc, found) = find(title);
            let cover = first(&[
                real_image(s.at("song_art_image_thumbnail_url")),
                real_image(s.at("song_art_image_url")),
                big(&sc),
                found.at("thumbnail").string_or_empty(),
                self.avatar.into(),
            ]);
            let by = or_str(s.at("primary_artist.name"), self.name);
            let length = js::math_round(sc.at("duration").number_or_zero() / 1000.0);
            let song = Song {
                id: or_str(found.at("id"), format!("gn_{}", s.at("id").string())),
                title,
                artist: &by,
                duration: or_num(found.at("duration"), if length > 0.0 { length } else { 160.0 }).number(),
                cover: &cover,
                plays: sc.at("playback_count").number_or_zero().max(s.at("stats.pageviews").number_or_zero()),
                url: or_str(found.at("url"), sc.at("permalink_url").string_or_empty()),
                query: format!("{by} - {title}"),
                platform: "soundcloud",
            };
            let mut track = song.track(false);
            track["fromGenius"] = json!(true);
            tracks.push(track);
        }
        for sc in &raw {
            let by = sc.first(&["user.username", "user.name"]).text();
            let raw_title = sc.at("title").text();
            let (title, artist) = split_title(raw_title, by);
            let key = title_for_matching(&title);
            if raw_title.is_empty()
                || !(self.target.matches(&artist, &title) || self.target.matches(by, raw_title))
                || key.is_empty()
                || !titles.insert(key)
            {
                continue;
            }
            let song = Song {
                id: sc.at("id").string(),
                title: &title,
                artist: self.name,
                duration: js::math_round(or_num(sc.at("duration"), 160_000.0).number() / 1000.0),
                cover: &first(&[big(sc), self.avatar.into()]),
                plays: sc.at("playback_count").number_or_zero(),
                url: soundcloud_url(sc.at("permalink_url").text()),
                query: format!("{} - {title}", self.name),
                platform: "soundcloud",
            };
            tracks.push(song.track(false));
        }
        if tracks.len() >= 10 {
            return;
        }
        for item in one_or_many(self.top.at("toptracks.track")).into_iter().take(25) {
            let title = js::trim(item.at("name").text());
            let by = or_str(item.at("artist.name"), self.name);
            let key = title_for_matching(title);
            if !self.target.matches(&by, title) || key.is_empty() || !titles.insert(key) {
                continue;
            }
            let (sc, found) = find(title);
            let images = item.at("image").items();
            let image = images.iter().find(|x| x.at("size").text() == "extralarge").or(images.last());
            let image = image.map(|i| i.at("#text").string_or_empty()).filter(|i| !i.contains(BLANK_PHOTO));
            let digest = super::store::hex(&Md5::digest(format!("{by}::{title}").as_bytes()));
            let song = Song {
                id: or_str(found.at("id"), format!("lfm_{}", &digest[..10])),
                title,
                artist: &by,
                duration: or_num(found.at("duration"), or_num(item.at("duration"), 180.0).number()).number(),
                cover: &first(&[image.unwrap_or_default(), big(&sc), self.avatar.into()]),
                plays: sc.at("playback_count").number_or_zero().max(item.at("playcount").number_or_zero()),
                url: or_str(found.at("url"), sc.at("permalink_url").string_or_empty()),
                query: format!("{by} - {title}"),
                platform: "soundcloud",
            };
            tracks.push(song.track(false));
        }
    }
}

async fn hinted_albums(target: &Target, name: &str, hint: &str) -> Vec<Value> {
    let wanted = title_for_matching(hint);
    let q = encode_component(&format!("{} {hint}", target.name));
    let songs = itunes(&format!("https://itunes.apple.com/search?term={q}&entity=song&limit=15")).await;
    let hit = songs.at("results").items().iter().find(|r| {
        r.at("artistId").truthy()
            && titles_match(&title_for_matching(r.at("trackName").text()), &wanted)
            && target.is(r.at("artistName").text())
    });
    let Some(id) = hit.map(|h| h.at("artistId").string()) else { return vec![] };
    let list = itunes(&format!("https://itunes.apple.com/lookup?id={id}&entity=album&limit=40")).await;
    list.at("results")
        .items()
        .iter()
        .filter(|c| {
            let title = c.at("collectionName").text();
            c.at("wrapperType").text() == "collection"
                && !title.is_empty()
                && c.at("trackCount").number_or_zero() >= 2.0
                && !jre!(r"\s-\s*Single$", "i").test(title)
        })
        .map(|c| {
            json!({
                "id": c.at("collectionId").string(),
                "title": c.at("collectionName"),
                "artist": or_str(c.at("artistName"), name),
                "cover": upgrade_artwork(c.at("artworkUrl100").text()),
                "year": year_of(c.at("releaseDate")),
                "trackCount": c.at("trackCount"),
                "recordType": "album",
                "source": "itunes"
            })
        })
        .collect()
}

fn apply_play_counts(tracks: &mut Vec<Value>, top: &Value) {
    let mut plays: HashMap<String, f64> = HashMap::new();
    for item in one_or_many(top.at("toptracks.track")) {
        let key = title_for_matching(item.at("name").text());
        let count = js::parse_int(&item.at("playcount").string_or_empty()).unwrap_or(0) as f64;
        if !key.is_empty() && count > 0.0 {
            let slot = plays.entry(key).or_default();
            *slot = slot.max(count);
        }
    }
    for (index, t) in tracks.iter_mut().enumerate() {
        let known = plays.get(&title_for_matching(t.at("title").text())).copied().unwrap_or(0.0);
        let best = t.first(&["playCount", "plays", "listeners"]).number_or_zero().max(known);
        if best > 0.0 {
            t["playCount"] = js::num(best);
            t["playsText"] = json!(grouped(best));
        } else {
            t["_origOrder"] = json!(index);
        }
    }
    let count = |t: &Value| t.first(&["playCount", "plays", "listeners"]).number_or_zero();
    tracks.sort_by(|a, b| {
        let order = |t: &Value| t.at("_origOrder").number_or_zero();
        count(b).total_cmp(&count(a)).then(order(a).total_cmp(&order(b)))
    });
}

pub async fn info(name: &str, hint: &str) -> Value {
    let clean = js::trim(&jre!(" - Topic|VEVO", "gi").replace_all(name, "")).to_string();
    if clean.is_empty() {
        return json!({
            "name": "", "bio": "", "avatar": "", "banner": "", "albums": [], "isVerified": false,
            "isKnownArtist": false, "fans": 0, "monthlyListeners": "", "tracks": []
        });
    }
    let hint = hint.to_string();
    let key = format!("v4::{clean}::{hint}").to_lowercase();
    ARTISTS.get_or(&key, move || async move { (build(clean, hint).await, Some(i64::from(i32::MAX))) }).await
}

async fn build(clean: String, hint: String) -> Value {
    let target = Target::new(&clean);
    let banner_key = clean.to_lowercase();
    let cached = BANNERS.get(&banner_key);
    let (match_, art, info, top, photos) = tokio::join!(
        deezer_artist(&target, &hint),
        async { if cached.is_some() { None } else { limited(2800, genius_art(&clean, &hint)).await } },
        lastfm("artist.getinfo", &clean, 0, 4000),
        lastfm("artist.gettoptracks", &clean, 50, 4000),
        async {
            match &cached {
                Some((photos, _)) => photos.clone(),
                None => limited(2800, lastfm_photos(&clean)).await,
            }
        }
    );
    let art = art.unwrap_or_default();
    let mut avatar = cached.map(|c| c.1).filter(|a| !a.is_empty()).unwrap_or_else(|| art.at("avatar").string_or_empty());
    let listeners = listener_count(info.at("artist.stats.listeners"));
    let mut fans = listeners;
    let monthly = if listeners > 0.0 { format!("{} monthly listeners", grouped(listeners)) } else { String::new() };
    let (mut known, mut verified) = (false, false);
    let mut resolved = clean.clone();
    let mut tracks;
    let mut albums = vec![];
    if let Some(artist) = match_.filter(|a| a.at("id").truthy()) {
        resolved = or_str(artist.at("name"), clean.as_str());
        let picture = upgrade_artwork(artist.first(&["picture_xl", "picture_big", "picture_medium"]).text());
        if !picture.is_empty() {
            avatar = picture;
        }
        fans = fans.max(listener_count(artist.at("nb_fan")));
        known = true;
        verified = fans > 30_000.0;
        (tracks, albums) = deezer_catalogue(&artist, &resolved, &avatar, &target).await;
    } else {
        tracks = unlisted_tracks(&target).await;
    }
    if tracks.len() < 5 {
        let extra = Extra { target: &target, name: &resolved, avatar: &avatar, genius_id: art.at("id"), top: &top };
        extra.add(&mut tracks).await;
    }
    if fans > 12_000.0 || tracks.len() >= 5 {
        known = true;
        verified = true;
    }
    let bio = async {
        match clean_bio(&info) {
            Some(text) => text,
            None if art.at("id").truthy() => genius_bio(art.at("id")).await.unwrap_or_default(),
            None => bio(&clean).await,
        }
    };
    let from_genius = async {
        if hint.is_empty() || art.at("id").truthy() { genius_albums(&resolved, art.at("id")).await } else { vec![] }
    };
    let others = async {
        if !hint.is_empty() {
            hinted_albums(&target, &resolved, &hint).await
        } else if albums.is_empty() {
            archived_albums(&resolved).await
        } else {
            vec![]
        }
    };
    let (bio, from_genius, others) = tokio::join!(bio, from_genius, others);
    let mut titles: HashSet<String> = albums.iter().map(|a| compact(a.at("title").text())).collect();
    for album in others.into_iter().chain(from_genius) {
        let key = compact(album.at("title").text());
        if !key.is_empty() && titles.insert(key) {
            albums.push(album);
        }
    }
    apply_play_counts(&mut tracks, &top);
    if avatar.is_empty() {
        avatar = photos.first().cloned().unwrap_or_default();
    }
    if avatar.is_empty() {
        let url = format!("https://api.deezer.com/search/artist?q={}&limit=5", encode_component(&clean));
        let data = get_json(&url, 3500).await.unwrap_or_default();
        avatar = data
            .at("data")
            .items()
            .iter()
            .map(|a| a.first(&["picture_xl", "picture_big"]).text())
            .find(|p| !p.is_empty() && !jre!(r"\/images\/artist\/\/|default", "i").test(p))
            .map(upgrade_artwork)
            .unwrap_or_default();
    }
    let banners = if photos.is_empty() {
        let single = or_str(art.at("banner"), avatar.as_str());
        if single.is_empty() { vec![] } else { vec![single] }
    } else {
        photos
    };
    if !banners.is_empty() {
        BANNERS.set_for(banner_key, (banners.clone(), avatar.clone()), 3_600_000);
    }
    tracks.truncate(100);
    json!({
        "name": resolved,
        "bio": js::trim(&bio),
        "avatar": avatar,
        "banner": banners.first().cloned().unwrap_or_default(),
        "banners": banners,
        "albums": albums,
        "isVerified": verified,
        "isKnownArtist": known,
        "fans": js::num(fans),
        "monthlyListeners": monthly,
        "tracks": tracks
    })
}

async fn deezer_by_name(name: &str) -> Value {
    let url = format!("https://api.deezer.com/search/artist?q={}&limit=6", encode_component(name));
    let data = get_json(&url, 4000).await.unwrap_or_default();
    let list = data.at("data").items();
    let target = artist_name(name);
    list.iter().find(|a| artist_name(a.at("name").text()) == target).or(list.first()).cloned().unwrap_or_default()
}

pub async fn meta(name: &str) -> Value {
    let (dz, art, bio) = tokio::join!(deezer_by_name(name), genius_art(name, ""), bio(name));
    let art = art.unwrap_or_default();
    let big = dz.first(&["picture_xl", "picture_big"]).text();
    let mut seen = HashSet::new();
    let banners: Vec<&str> = [art.at("banner").text(), big, art.at("avatar").text()]
        .into_iter()
        .map(js::trim)
        .filter(|u| !u.is_empty() && seen.insert(u.split('?').next().unwrap_or("").to_lowercase()))
        .collect();
    let first = banners.first().copied().unwrap_or("");
    let avatar = [big, dz.at("picture_medium").text(), art.at("avatar").text(), first];
    let avatar = avatar.into_iter().find(|s| !s.is_empty()).unwrap_or("");
    let fans = js::num(dz.at("nb_fan").number_or_zero());
    json!({
        "name": or_str(dz.at("name"), or_str(art.at("name"), name)),
        "avatar": avatar,
        "banner": if first.is_empty() { avatar } else { first },
        "banners": banners,
        "bio": bio,
        "fans": fans,
        "nb_fan": fans
    })
}

pub async fn albums(name: &str) -> Vec<Value> {
    let deezer = async {
        let artist = deezer_by_name(name).await;
        if !artist.at("id").truthy() {
            return vec![];
        }
        let url = format!("https://api.deezer.com/artist/{}/albums?limit=50", artist.at("id").string());
        let data = get_json(&url, 4500).await.unwrap_or_default();
        data.at("data")
            .items()
            .iter()
            .filter(|a| {
                let count = a.at("nb_tracks").number_or_zero();
                a.at("title").truthy() && a.at("record_type").text() != "single" && (count == 0.0 || count > 1.0)
            })
            .map(|a| {
                json!({
                    "id": a.at("id").string(),
                    "title": js::trim(a.at("title").text()),
                    "artist": or_str(artist.at("name"), name),
                    "cover": a.first(&["cover_xl", "cover_big", "cover_medium"]).string_or_empty(),
                    "year": year_of(a.at("release_date")),
                    "trackCount": js::num(a.at("nb_tracks").number_or_zero()),
                    "recordType": or_str(a.at("record_type"), "album"),
                    "source": "deezer"
                })
            })
            .collect()
    };
    let (deezer, genius) = tokio::join!(deezer, genius_albums(name, &Value::Null));
    let mut seen = HashSet::new();
    deezer
        .into_iter()
        .chain(genius)
        .filter(|a| {
            let key = title_for_matching(a.at("title").text());
            !key.is_empty() && seen.insert(key)
        })
        .collect()
}

pub async fn similar(name: &str) -> Vec<Value> {
    let related = async {
        let artist = deezer_by_name(name).await;
        if !artist.at("id").truthy() {
            return Value::Null;
        }
        let url = format!("https://api.deezer.com/artist/{}/related?limit=14", artist.at("id").string());
        get_json(&url, 4500).await.unwrap_or_default()
    };
    let (dz, lfm) = tokio::join!(related, lastfm("artist.getsimilar", name, 12, 4000));
    let mut seen = HashSet::from([artist_name(name)]);
    let mut out: Vec<Value> = Vec::new();
    let mut add = |out: &mut Vec<Value>, a: &Value| {
        let label = js::trim(a.at("name").text());
        let key = artist_name(label);
        if !key.is_empty() && seen.insert(key) {
            out.push(json!({
                "name": label,
                "avatar": a.first(&["picture_big", "picture_medium", "picture_xl"]).string_or_empty(),
                "fans": js::num(a.at("nb_fan").number_or_zero())
            }));
        }
    };
    dz.at("data").items().iter().for_each(|a| add(&mut out, a));
    if out.len() < 8 {
        lfm.at("similarartists.artist").items().iter().for_each(|a| add(&mut out, a));
    }
    out.truncate(14);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_matching() {
        let t = Target::new("Урал Гайсин");
        assert!(t.is("ural gaysin"));
        assert!(t.matches("Someone feat. урал гайсин", "x"));
        assert!(!t.matches("Someone, урал гайсин", "x remix"));
        assert_eq!(grouped(1234567.0), "1,234,567");
    }
}
