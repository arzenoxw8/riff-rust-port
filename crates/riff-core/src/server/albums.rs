use super::artist::itunes;
use super::covers::upgrade_artwork;
use super::reply::Reply;
use super::request::Query;
use super::text::is_text_explicit;
use super::youtube::{self, or_num, or_str};
use super::{discovery, pace, spotify};
use crate::cache::Memo;
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::{get_json, get_json_with};
use futures_util::future::join_all;
use futures_util::stream::{self, StreamExt};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::LazyLock;

const TTL: i64 = 15 * 60_000;
const ARCHIVE: [(&str, &str); 2] = [("User-Agent", "Riff/1.0.0"), ("Accept", "application/json")];
const GENIUS: [(&str, &str); 1] = [("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")];

static CACHE: LazyLock<Memo<Value>> = LazyLock::new(|| Memo::new(100));
static HOT: LazyLock<Memo<Value>> = LazyLock::new(|| Memo::new(1));

fn big(item: &Value) -> String {
    item.at("artworkUrl100").text().replacen("100x100", "600x600", 1)
}

fn year(date: &Value) -> String {
    js::slice(&date.string_or_empty(), 0, 4)
}

fn album_card(item: &Value) -> Value {
    json!({
        "id": item.at("collectionId").string(),
        "title": item.at("collectionName").string_or_empty(),
        "artist": item.at("artistName").string_or_empty(),
        "year": year(item.at("releaseDate")),
        "trackCount": js::num(item.at("trackCount").number_or_zero()),
        "cover": big(item)
    })
}

fn score(album: &Value, words: &[String], q: &str) -> i32 {
    let title = album.at("title").text().to_lowercase();
    let artist = album.at("artist").text().to_lowercase();
    let full = format!("{title} {artist}");
    let mut score = 0;
    for w in words {
        score += if title.contains(w) { 15 } else if artist.contains(w) { 10 } else { 0 };
    }
    if title == q || full == q {
        score + 50
    } else if full.contains(q) || q.contains(&title) {
        score + 25
    } else {
        score
    }
}

async fn find(q: String) -> (Value, Option<i64>) {
    if let Some(id) = jre!(r"music\.apple\.com\/(?:[a-z]{2}\/)?album\/(?:[^/]+\/)?(\d+)", "i").group(&q, 1) {
        let data = itunes(&format!("https://itunes.apple.com/lookup?id={id}&entity=album")).await;
        let hit = data.at("results").items().iter().find(|r| r.at("wrapperType").text() == "collection");
        if let Some(item) = hit {
            return (json!({ "success": true, "albums": [album_card(item)] }), Some(TTL));
        }
    }
    let clean = jre!(r"\bby\b", "gi").replace_all(&jre!(r"\s+-\s+").replace_all(&q, " "), " ");
    let clean = js::trim(&jre!(r"\s+").replace_all(&clean, " ")).to_lowercase();
    let mut terms = vec![q.clone()];
    if !clean.is_empty() && clean != q.to_lowercase() {
        terms.push(clean.clone());
    }
    let urls = terms.iter().flat_map(|t| {
        let t = encode_component(t);
        ["&entity=album", ""].map(|e| format!("https://itunes.apple.com/search?term={t}{e}&media=music&limit=25"))
    });
    let pages = join_all(urls.map(|u| async move { itunes(&u).await })).await;
    let key = |s: &str| jre!(r"[^\p{L}\p{N}]").replace_all(&s.to_lowercase(), "");
    let mut seen = HashSet::new();
    let mut albums: Vec<Value> = pages
        .iter()
        .flat_map(|p| p.at("results").items())
        .filter(|i| {
            let name = i.at("collectionName").text();
            !i.at("collectionId").is_null()
                && !jre!(r"\s-\s*Single$", "i").test(name)
                && (i.at("trackCount").number_or_zero() >= 4.0 || jre!(r"\s-\s*EP$", "i").test(name))
                && seen.insert(format!("{}:{}", key(name), key(i.at("artistName").text())))
        })
        .map(album_card)
        .collect();
    let words: Vec<String> = jre!(r"[^\p{L}\p{N}\s]")
        .replace_all(&clean, " ")
        .split_whitespace()
        .filter(|w| js::len(w) > 1)
        .map(String::from)
        .collect();
    albums.sort_by_key(|a| std::cmp::Reverse(score(a, &words, &clean)));
    albums.truncate(12);
    let ttl = pages.iter().any(Js::truthy).then_some(TTL);
    (json!({ "success": true, "albums": albums }), ttl)
}

pub async fn search(q: &Query) -> Reply {
    let q = js::trim(q.get("q")).to_string();
    if q.is_empty() {
        return Reply::ok(json!({ "success": true, "albums": [] }));
    }
    let key = format!("search:{}", q.to_lowercase());
    Reply::ok(CACHE.get_or(&key, move || find(q)).await)
}

pub async fn playlists(q: &Query) -> Reply {
    let q = js::trim(q.get("q"));
    if q.is_empty() {
        return Reply::ok(json!({ "success": true, "playlists": [] }));
    }
    let term = encode_component(q);
    let deezer_url = format!("https://api.deezer.com/search/playlist?q={term}&limit=12");
    let spotify_url = format!("https://api.spotify.com/v1/search?type=playlist&limit=10&q={term}");
    let (found, deezer) = tokio::join!(spotify::search(&spotify_url), get_json(&deezer_url, 5000));
    let deezer = deezer.unwrap_or_default();
    let mut list: Vec<Value> = found
        .at("playlists.items")
        .items()
        .iter()
        .filter(|i| i.is_object())
        .map(|i| {
            let id = i.at("id").string();
            json!({
                "id": format!("sppl_{id}"),
                "title": i.at("name").string_or_empty(),
                "author": or_str(i.at("owner.display_name"), "Spotify"),
                "trackCount": js::num(i.at("tracks.total").number_or_zero()),
                "cover": i.at("images.0.url").string_or_empty(),
                "url": or_str(i.at("external_urls.spotify"), format!("https://open.spotify.com/playlist/{id}")),
                "source": "spotify"
            })
        })
        .collect();
    list.extend(deezer.at("data").items().iter().filter(|i| i.is_object()).map(|i| {
        let id = i.at("id").string();
        json!({
            "id": format!("dzpl_{id}"),
            "title": i.at("title").string_or_empty(),
            "author": or_str(i.at("user.name"), "Playlist"),
            "trackCount": js::num(i.at("nb_tracks").number_or_zero()),
            "cover": i.first(&["picture_xl", "picture_big", "picture_medium"]).string_or_empty(),
            "url": or_str(i.at("link"), format!("https://www.deezer.com/playlist/{id}")),
            "source": "deezer"
        })
    }));
    Reply::ok(json!({ "success": true, "playlists": list }))
}

#[derive(Clone)]
struct Wanted {
    id: String,
    title: String,
    artist: String,
}

struct Row<'a> {
    id: String,
    no: f64,
    disc: f64,
    title: &'a str,
    artist: String,
    ms: f64,
    thumb: String,
    explicit: bool,
}

impl Row<'_> {
    fn json(self) -> Value {
        json!({
            "id": self.id,
            "no": js::num(self.no),
            "disc": js::num(self.disc),
            "title": self.title,
            "artist": self.artist,
            "duration": js::num(js::math_round(self.ms / 1000.0)),
            "durationMs": js::num(self.ms),
            "thumbnail": self.thumb,
            "isExplicit": self.explicit || is_text_explicit(self.title)
        })
    }
}

fn in_order(mut tracks: Vec<Value>) -> Vec<Value> {
    let key = |t: &Value| t.at("disc").number_or_zero() * 10_000.0 + t.at("no").number_or_zero();
    tracks.sort_by(|a, b| key(a).total_cmp(&key(b)));
    tracks
}

type Loaded = Option<(Value, Vec<Value>)>;

impl Wanted {
    fn album(&self, title: &str, artist: &str, year: String, count: usize, cover: &str) -> Value {
        let pick = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { a.to_string() };
        json!({
            "id": self.id,
            "title": pick(title, &self.title),
            "artist": pick(artist, &self.artist),
            "year": year,
            "trackCount": count,
            "cover": cover
        })
    }

    async fn genius(&self, id: &str) -> Loaded {
        let base = format!("https://genius.com/api/albums/{}", encode_component(id));
        let list_url = format!("{base}/tracks?per_page=50");
        let (info, list) = tokio::join!(get_json_with(&base, 5000, &GENIUS), get_json_with(&list_url, 5000, &GENIUS));
        let (info, list) = (info.unwrap_or_default(), list.unwrap_or_default());
        let a = info.at("response.album");
        let cover = a.first(&["cover_art_url", "cover_art_thumbnail_url"]).string_or_empty();
        let by = or_str(a.at("artist.name"), self.artist.as_str());
        let rows = list.at("response.tracks").items().iter().enumerate().map(|(i, item)| {
            let s = item.at("song");
            let title = or_str(s.at("title"), format!("Track {}", i + 1));
            let thumb = or_str(s.at("song_art_image_thumbnail_url"), cover.as_str());
            let mut row = Row {
                id: format!("gn_{}", or_str(s.at("id"), i.to_string())),
                no: or_num(item.at("number"), i as f64 + 1.0).number(),
                disc: 1.0,
                title: js::trim(&title),
                artist: or_str(s.at("primary_artist.name"), by.as_str()),
                ms: 180_000.0,
                thumb: thumb.clone(),
                explicit: false,
            }
            .json();
            row["cover"] = json!(thumb);
            row["platform"] = json!("soundcloud");
            row["fromGenius"] = json!(true);
            row
        });
        let tracks: Vec<Value> = rows.collect();
        let year = a.at("release_date_components.year").string_or_empty();
        Some((self.album(a.at("name").text(), &by, year, tracks.len(), &cover), tracks))
    }

    async fn musicbrainz(&self, id: &str) -> Loaded {
        let base = "https://musicbrainz.org/ws/2";
        let safe = encode_component(id);
        let group = get_json_with(&format!("{base}/release-group/{safe}?inc=releases&fmt=json"), 5000, &ARCHIVE).await?;
        let release = encode_component(group.at("releases.0.id").as_str()?);
        let data = get_json_with(&format!("{base}/release/{release}?inc=recordings&fmt=json"), 5000, &ARCHIVE).await?;
        let cover = format!("https://coverartarchive.org/release-group/{id}/front-250");
        let mut tracks = Vec::new();
        for medium in data.at("media").items() {
            for t in medium.at("tracks").items().iter().filter(|t| t.at("title").truthy()) {
                let row = Row {
                    id: format!("mb_{}", t.first(&["id", "position"]).string()),
                    no: or_num(t.at("position"), tracks.len() as f64 + 1.0).number(),
                    disc: or_num(medium.at("position"), 1.0).number(),
                    title: t.at("title").text(),
                    artist: or_str(&json!(self.artist), t.at("artist-credit.0.name").string_or_empty()),
                    ms: or_num(t.at("length"), 180_000.0).number(),
                    thumb: cover.clone(),
                    explicit: false,
                };
                tracks.push(row.json());
            }
        }
        let title = if self.title.is_empty() { group.at("title").text() } else { &self.title };
        Some((self.album(title, &self.artist, year(group.at("first-release-date")), tracks.len(), &cover), tracks))
    }

    async fn archive(&self, id: &str) -> Loaded {
        let url = format!("https://archive.org/metadata/{}/files", encode_component(id));
        let data = get_json_with(&url, 5000, &ARCHIVE).await?;
        let cover = format!("https://archive.org/services/img/{id}");
        let files = data.at("result").items().iter().filter(|f| {
            jre!(r"\.(mp3|m4a|flac|wav|ogg)$", "i").test(f.at("name").text())
                || jre!("audio", "i").test(f.at("format").text())
        });
        let tracks: Vec<Value> = files
            .enumerate()
            .map(|(i, f)| {
                let name = f.first(&["title", "name"]).string_or_empty();
                let title = jre!(r"\.[^/.]+$").replace(&name, "");
                let title = jre!(r"^\d+[\s.-]+").replace(&title, "");
                let fallback = or_str(f.at("name"), format!("Track {}", i + 1));
                let title = if js::trim(&title).is_empty() { fallback.as_str() } else { js::trim(&title) };
                let seconds = js::parse_float(&f.at("length").string_or_empty()).filter(|n| *n > 0.0).unwrap_or(180.0);
                let number = js::parse_int(&f.at("track").string_or_empty()).filter(|n| *n > 0);
                Row {
                    id: format!("ia_{id}_{i}"),
                    no: number.map_or(i as f64 + 1.0, |n| n as f64),
                    disc: 1.0,
                    title,
                    artist: or_str(f.at("creator"), self.artist.as_str()),
                    ms: js::math_round(seconds) * 1000.0,
                    thumb: cover.clone(),
                    explicit: false,
                }
                .json()
            })
            .collect();
        Some((self.album("", "", String::new(), tracks.len(), &cover), tracks))
    }

    fn itunes_rows(&self, data: &Value) -> Vec<Value> {
        let songs = data.at("results").items().iter();
        let songs = songs.filter(|r| r.at("wrapperType").text() == "track" || r.at("kind").text() == "song");
        in_order(
            songs
                .map(|i| {
                    Row {
                        id: i.at("trackId").string_or_empty(),
                        no: or_num(i.at("trackNumber"), 1.0).number(),
                        disc: or_num(i.at("discNumber"), 1.0).number(),
                        title: i.at("trackName").text(),
                        artist: or_str(i.at("artistName"), self.artist.as_str()),
                        ms: i.at("trackTimeMillis").number_or_zero(),
                        thumb: big(i),
                        explicit: i.at("trackExplicitness").text() == "explicit",
                    }
                    .json()
                })
                .collect(),
        )
    }

    async fn itunes(&self) -> Loaded {
        let data = itunes(&format!("https://itunes.apple.com/lookup?id={}&entity=song", encode_component(&self.id))).await;
        let tracks = self.itunes_rows(&data);
        let results = data.at("results").items().iter();
        let a = results
            .into_iter()
            .find(|r| r.at("wrapperType").text() == "collection" || r.at("collectionType").text() == "Album")
            .cloned()
            .unwrap_or_default();
        let count = or_num(a.at("trackCount"), tracks.len() as f64).number() as usize;
        let cover = upgrade_artwork(a.at("artworkUrl100").text());
        let album =
            self.album(a.at("collectionName").text(), a.at("artistName").text(), year(a.at("releaseDate")), count, &cover);
        Some((album, tracks))
    }

    async fn deezer(&self) -> Loaded {
        let url = format!("https://api.deezer.com/album/{}/tracks?limit=50", encode_component(&self.id));
        let data = get_json(&url, 4500).await?;
        let rows = data.at("data").items().iter().enumerate().map(|(i, t)| {
            Row {
                id: t.at("id").string_or_empty(),
                no: or_num(t.at("track_position"), i as f64 + 1.0).number(),
                disc: or_num(t.at("disk_number"), 1.0).number(),
                title: t.at("title").text(),
                artist: or_str(t.at("artist.name"), self.artist.as_str()),
                ms: t.at("duration").number_or_zero() * 1000.0,
                thumb: t.first(&["album.cover_xl", "album.cover_big", "album.cover_medium"]).string_or_empty(),
                explicit: t.at("explicit_lyrics").truthy(),
            }
            .json()
        });
        let tracks = in_order(rows.collect());
        let first = tracks.first()?;
        let title = or_str(&json!(self.title), first.at("title").text());
        let artist = or_str(&json!(self.artist), first.at("artist").text());
        Some((self.album(&title, &artist, String::new(), tracks.len(), ""), tracks))
    }

    async fn by_name(&self) -> Loaded {
        let term = format!("{} {}", self.artist, self.title);
        let term = js::trim(&term);
        if term.is_empty() {
            return None;
        }
        let url = format!("https://itunes.apple.com/search?term={}&entity=song&limit=25", encode_component(term));
        let data = itunes(&url).await;
        let tracks = self.itunes_rows(&data);
        if !tracks.is_empty() {
            let first = data.at("results.0");
            let title = or_str(&json!(self.title), first.at("collectionName").text());
            let artist = or_str(&json!(self.artist), first.at("artistName").text());
            let cover = upgrade_artwork(first.at("artworkUrl100").text());
            let mut album = self.album(&title, &artist, year(first.at("releaseDate")), tracks.len(), &cover);
            album["id"] = json!(or_str(&json!(self.id), first.at("collectionId").string_or_empty()));
            return Some((album, tracks));
        }
        let hits = youtube::vibe_search(&format!("{term} album"), 25).await;
        let rows = hits.iter().enumerate().map(|(i, t)| {
            Row {
                id: or_str(t.at("id"), format!("yt_{i}")),
                no: i as f64 + 1.0,
                disc: 1.0,
                title: t.at("title").text(),
                artist: or_str(t.at("artist"), self.artist.as_str()),
                ms: or_num(t.at("duration"), 180.0).number() * 1000.0,
                thumb: t.at("thumbnail").string_or_empty(),
                explicit: t.at("isExplicit").truthy(),
            }
            .json()
        });
        let tracks: Vec<Value> = rows.collect();
        let cover = tracks.first()?.at("thumbnail").string_or_empty();
        Some((self.album("", "", String::new(), tracks.len(), &cover), tracks))
    }

    async fn load(self) -> (Value, Option<i64>) {
        let has = |l: &Loaded| l.as_ref().is_some_and(|(_, t)| !t.is_empty());
        let archived = self.id.starts_with("mb_") || self.id.starts_with("ia_");
        let mut found = if let Some(id) = self.id.strip_prefix("gn_alb_") {
            self.genius(id).await
        } else if let Some(id) = self.id.strip_prefix("mb_") {
            self.musicbrainz(id).await
        } else if let Some(id) = self.id.strip_prefix("ia_") {
            self.archive(id).await
        } else {
            None
        };
        if !has(&found) && !self.id.is_empty() && !archived {
            found = self.itunes().await;
            if !has(&found) {
                found = self.deezer().await;
            }
        }
        if !has(&found) {
            found = self.by_name().await;
        }
        match found.filter(|(_, t)| !t.is_empty()) {
            Some((album, tracks)) => (json!({ "success": true, "album": album, "tracks": tracks }), Some(TTL)),
            None => (json!({ "success": false, "error": "Failed to load album" }), None),
        }
    }
}

pub async fn tracks(q: &Query) -> Reply {
    let field = |name: &str| js::trim(q.get(name)).to_string();
    let wanted = Wanted { id: field("id"), title: field("title"), artist: field("artist") };
    if wanted.id.is_empty() && wanted.title.is_empty() {
        return Reply::fail(400, "Invalid album id");
    }
    let key = if wanted.id.is_empty() { format!("{}:{}", wanted.artist, wanted.title) } else { wanted.id.clone() };
    let body = CACHE.get_or(&format!("tracks:{key}"), move || wanted.load()).await;
    Reply::json(if body.at("success").truthy() { 200 } else { 404 }, &body)
}

async fn load_hot() -> (Value, Option<i64>) {
    if let Some(saved) = pace::shelf("hot", 12) {
        return (saved, Some(3_600_000));
    }
    let data = itunes("https://api.deezer.com/chart/0/tracks?limit=40").await;
    let candidates: Vec<Value> = data
        .at("data")
        .items()
        .iter()
        .filter(|i| i.at("title").truthy() && i.at("artist.name").truthy())
        .map(|i| {
            let title = i.at("title").text();
            json!({
                "artist": i.at("artist.name"),
                "title": title,
                "duration": js::num(i.at("duration").number_or_zero()),
                "isExplicit": i.at("explicit_lyrics").truthy()
                    || i.at("explicit_content_lyrics").as_i64() == Some(1)
                    || is_text_explicit(title)
            })
        })
        .collect();
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    let mut found = stream::iter(candidates.into_iter().map(|c| async move {
        let track = discovery::resolve(&c).await;
        (c, track)
    }))
    .buffer_unordered(4);
    while let Some((c, track)) = found.next().await {
        let Some(mut track) = track.filter(|t| seen.insert(t.at("id").string())) else { continue };
        if c.at("isExplicit").truthy() {
            track["isExplicit"] = json!(true);
        }
        tracks.push(track);
        if tracks.len() >= 12 {
            break;
        }
    }
    if tracks.is_empty() {
        return (json!({ "success": false }), None);
    }
    let title = format!("Hot picks {}", js::slice(&js::iso_from_ms(js::now_ms()), 0, 4));
    let body = json!({ "success": true, "title": title, "tracks": tracks });
    pace::keep_shelf("hot", &body);
    (body, Some(3_600_000))
}

pub async fn hot(q: &Query) -> Reply {
    let limit = q.int("limit").filter(|n| *n != 0).unwrap_or(12).clamp(1, 25) as usize;
    let mut body = HOT.get_or("hot", || pace::quiet(load_hot())).await;
    if let Some(tracks) = body.get_mut("tracks").and_then(Value::as_array_mut) {
        tracks.truncate(limit);
    }
    Reply::ok(body)
}
