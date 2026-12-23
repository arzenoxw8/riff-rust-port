use futures_util::future::BoxFuture;
use super::store::sha1_hex;
use super::text::{artist_name, title_for_matching};
use super::youtube::or_str;
use crate::cache::Cache;
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::{get_json, Request};
use crate::paths::THUMBNAILS_DIR;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::LazyLock;

static CREDITS: LazyLock<Cache<Value>> = LazyLock::new(|| Cache::new(500));

pub fn upgrade_artwork(url: &str) -> String {
    let u = jre!(r"\/(\d{2,3})x(\d{2,3})(bb|cc|sr)?\.(jpg|png|webp)", "i").replace(url, "/1200x1200bb.$4");
    let u = jre!(r"\/picture\/([^/]+)\/\d+x\d+-", "i").replace(&u, "/picture/$1/1000x1000-");
    let u = jre!(r"=w\d+-h\d+[^&?]*", "i").replace(&u, "=w1400-h1400-l90-rj");
    jre!(r"-(?:large|t500x500|crop)\.(jpg|png)", "i").replace(&u, "-t1080x1080.$1")
}

fn itunes_search(term: &str, limit: u32) -> String {
    format!("https://itunes.apple.com/search?term={}&entity=song&limit={limit}", encode_component(term))
}

async fn image(url: &str, timeout_ms: u64) -> Option<bytes::Bytes> {
    let res = Request::get(url).timeout(timeout_ms).send().await.ok().filter(|r| r.ok())?;
    res.bytes().await.ok().filter(|b| b.len() >= 500)
}

pub async fn lookup(artist: &str, title: &str) -> Option<PathBuf> {
    let key = &sha1_hex(&format!("{artist}\0{title}").to_lowercase())[..16];
    let dest = THUMBNAILS_DIR.join(format!("cover-{key}.jpg"));
    if dest.exists() {
        return Some(dest);
    }
    let data = Request::get(itunes_search(&format!("{artist} {title}"), 5)).timeout(8000).json().await?;
    let art = data.at("results.0.artworkUrl100").text();
    if art.is_empty() {
        return None;
    }
    let bytes = image(&art.replacen("100x100", "600x600", 1), 8000).await?;
    tokio::fs::write(&dest, bytes).await.ok()?;
    Some(dest)
}

pub async fn cover_url(artist: &str, title: &str) -> String {
    if artist.is_empty() && title.is_empty() {
        return String::new();
    }
    let term = js::trim(&format!("{artist} {title}")).to_string();
    let itunes = Request::get(itunes_search(&term, 1)).timeout(6000).json().await.unwrap_or_default();
    let art = itunes.at("results.0.artworkUrl100").text();
    if !art.is_empty() {
        return art.replacen("100x100", "600x600", 1);
    }
    let url = format!("https://api.deezer.com/search?q={}&limit=1", encode_component(&term));
    let dz = Request::get(url).timeout(6000).json().await.unwrap_or_default();
    super::discovery::dz_cover(dz.at("data.0")).to_string()
}

fn push(list: &mut Vec<String>, name: &str) {
    if !name.is_empty() && !list.iter().any(|n| n == name) {
        list.push(name.to_string());
    }
}

fn names(list: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for item in list.items() {
        push(&mut out, js::trim(item.at("name").text()));
    }
    out
}

pub fn credits<'a>(artist: &'a str, title: &'a str) -> BoxFuture<'a, Value> {
    Box::pin(async move {
        let (artist, title) = (js::trim(artist), js::trim(title));
        let key = format!("{}___{}", artist.to_lowercase(), title.to_lowercase());
        if let Some(hit) = CREDITS.get(&key) {
            return hit;
        }
        let (mut writers, mut composers, mut producers) = (vec![], vec![], vec![]);
        let mut performers: Vec<String> = if artist.is_empty() { vec![] } else { vec![artist.to_string()] };
        let mut release = String::new();
        let mut album = Value::Null;
        let lead = js::trim(jre!(r"[,;&\/]|feat\.?|ft\.?", "i").split(artist).first().copied().unwrap_or("")).to_string();
        let main_artist = if lead.is_empty() { artist } else { &lead };
        let wanted = title_for_matching(title);
        let target = Some(artist_name(&lead)).filter(|s| !s.is_empty()).unwrap_or_else(|| artist_name(artist));
        let matches = |name: &Value, item_title: &Value| {
            let n = artist_name(name.text());
            !wanted.is_empty()
                && title_for_matching(item_title.text()) == wanted
                && !n.is_empty()
                && !target.is_empty()
                && (n.contains(&target) || target.contains(&n))
        };
        let q = js::trim(&format!("{artist} {title}")).to_string();
        if !q.is_empty() {
            let dz_url = format!("https://api.deezer.com/search?q={}&limit=10", encode_component(&q));
            let it_url = itunes_search(js::trim(&format!("{main_artist} {title}")), 10);
            let (dz, itunes) = tokio::join!(get_json(&dz_url, 6000), get_json(&it_url, 6000));
            let (dz, itunes) = (dz.unwrap_or_default(), itunes.unwrap_or_default());
            let found = dz
                .at("data")
                .items()
                .iter()
                .find(|i| matches(i.at("artist.name"), i.first(&["title_short", "title"])));
            let mut dz_track = Value::Null;
            if let Some(id) = found.map(|f| f.at("id")).filter(|id| id.truthy()) {
                let url = format!("https://api.deezer.com/track/{}", id.string());
                dz_track = get_json(&url, 6000).await.unwrap_or_default();
                release = dz_track.at("release_date").string_or_empty();
                for c in dz_track.at("contributors").items() {
                    let name = js::trim(c.at("name").text());
                    let role = c.at("role").text().to_lowercase();
                    let has = |words: &[&str]| words.iter().any(|w| role.contains(w));
                    if has(&["composer"]) {
                        push(&mut composers, name);
                    } else if has(&["lyricist", "author", "writer"]) {
                        push(&mut writers, name);
                    } else if has(&["producer"]) {
                        push(&mut producers, name);
                    } else if has(&["main", "artist"]) {
                        push(&mut performers, name);
                    }
                }
            }
            let hits: Vec<&Value> = itunes
                .at("results")
                .items()
                .iter()
                .filter(|i| matches(i.at("artistName"), i.at("trackName")))
                .collect();
            let single = jre!(r"\s*-\s*Single$", "i");
            let it = hits
                .iter()
                .find(|i| !single.test(i.at("collectionName").text()) || i.at("trackCount").number() >= 2.0)
                .or_else(|| hits.first())
                .map_or(Value::Null, |v| (*v).clone());
            if release.is_empty() {
                release = it.at("releaseDate").string_or_empty();
            }
            let name = or_str(it.at("collectionName"), dz_track.at("album.title").string_or_empty());
            let name = js::trim(&single.replace(&name, "")).to_string();
            if !name.is_empty() {
                let art = or_str(it.at("artworkUrl100"), dz_track.at("album.cover_medium").string_or_empty());
                let year = or_str(it.at("releaseDate"), dz_track.at("release_date").string_or_empty());
                album = json!({
                    "id": or_str(it.at("collectionId"), dz_track.at("album.id").string_or_empty()),
                    "title": name,
                    "artist": main_artist,
                    "cover": upgrade_artwork(&art),
                    "year": js::slice(&year, 0, 4)
                });
            }
            if writers.is_empty() && producers.is_empty() {
                let url = format!("https://genius.com/api/search/song?q={}", encode_component(&q));
                let data = get_json(&url, 6000).await.unwrap_or_default();
                let hits = data.first(&["response.sections.0.hits", "response.hits"]);
                let id = hits.at("0.result.id");
                if id.truthy() {
                    let url = format!("https://genius.com/api/songs/{}", id.string());
                    let data = get_json(&url, 6000).await.unwrap_or_default();
                    let song = data.at("response.song");
                    if release.is_empty() {
                        release = song.at("release_date").string_or_empty();
                    }
                    writers = names(song.at("writer_artists"));
                    producers = names(song.at("producer_artists"));
                }
            }
        }
        let result = json!({
            "writers": writers,
            "composers": composers,
            "producers": producers,
            "performers": performers,
            "releaseDate": release,
            "album": album
        });
        CREDITS.set(key, result.clone());
        result
    })
}

pub fn content_type(buf: &[u8]) -> &'static str {
    match buf {
        [0xff, 0xd8, _, _, ..] => "image/jpeg",
        [0x89, 0x50, ..] if buf.len() > 8 => "image/png",
        _ if buf.len() > 12 && buf.starts_with(b"RIFF") && &buf[8..12] == b"WEBP" => "image/webp",
        _ if buf.len() > 6 && buf.starts_with(b"GIF") => "image/gif",
        _ => "image/jpeg",
    }
}

pub async fn cache_thumbnail(id: String, url: String) {
    if id.is_empty() || !url.starts_with("http") {
        return;
    }
    let dest = THUMBNAILS_DIR.join(format!("{id}.jpg"));
    if dest.exists() {
        return;
    }
    if let Some(bytes) = image(&url, 30_000).await {
        let _ = tokio::fs::write(dest, bytes).await;
    }
}
