use super::reply::Reply;
use super::request::trimmed;
use super::text::{extract_yt_id, is_spam, strip_topic, ytm_duration};
use super::youtube::{self, or_str, watch_url, yt_thumb, SearchOptions};
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::get_json;
use futures_util::stream::{self, StreamExt};
use serde_json::{json, Value};
use std::collections::HashSet;

pub async fn track(payload: &Value) -> Reply {
    let (seed, artist, title) = (trimmed(payload.at("id")), trimmed(payload.at("artist")), trimmed(payload.at("title")));
    let limit = js::parse_int(&payload.at("limit").string_or_empty()).filter(|n| *n != 0).unwrap_or(25).clamp(5, 50);
    let mut id = extract_yt_id(&payload.first(&["videoId", "resolvedYtId", "id", "url"]).string_or_empty());
    if id.is_empty() && !(artist.is_empty() && title.is_empty()) {
        let query = [artist.as_str(), title.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" - ");
        let hits = youtube::music_search(&query, SearchOptions::quick(1, 8000)).await;
        id = hits.first().map(|h| extract_yt_id(h.at("id").text())).unwrap_or_default();
    }
    if id.is_empty() {
        return Reply::ok(json!({ "success": false, "tracks": [], "error": "No valid track ID" }));
    }
    let body = json!({
        "context": youtube::remix_context("US"),
        "videoId": id,
        "playlistId": format!("RDAMVM{id}"),
        "isAudioOnly": true
    });
    let data = youtube::ytm_next(&body, 8000).await.unwrap_or_default();
    let rows = data
        .at("contents.singleColumnMusicWatchNextResultsRenderer.tabbedRenderer.watchNextTabbedResultsRenderer.tabs.0")
        .at("tabRenderer.content.musicQueueRenderer.content.playlistPanelRenderer.contents");
    let mut ids = HashSet::from([id.clone(), seed]);
    ids.extend(payload.at("avoid.ids").items().iter().map(Js::string));
    let key = |a: &str, t: &str| format!("{}::{}", a.to_lowercase(), t.to_lowercase());
    let mut keys = HashSet::from([key(&artist, &title)]);
    keys.extend(payload.at("avoid.keys").items().iter().map(|k| k.string().to_lowercase()));
    let mut tracks = Vec::new();
    for row in rows.items() {
        let p = row.first(&[
            "playlistPanelVideoRenderer",
            "playlistPanelVideoWrapperRenderer.primaryRenderer.playlistPanelVideoRenderer",
        ]);
        let video = p.at("videoId").text();
        let name = js::trim(p.at("title.runs.0.text").text());
        let by = p.first(&["longBylineText.runs.0.text", "shortBylineText.runs.0.text"]).text();
        let by = js::trim(&strip_topic(by)).to_string();
        let duration = ytm_duration(p.at("lengthText.runs.0.text").text());
        if video.is_empty() || name.is_empty() || ids.contains(video) || is_spam(name, duration, &by) {
            continue;
        }
        if !by.is_empty() && !keys.insert(key(&by, name)) {
            continue;
        }
        ids.insert(video.into());
        let thumb = p.at("thumbnail.thumbnails").items().last().map(|t| t.at("url").string_or_empty());
        let thumb = jre!(r"=w\d+-h\d+[^&]*$").replace(&thumb.unwrap_or_else(|| yt_thumb(video)), "=w544-h544");
        tracks.push(json!({
            "id": video,
            "videoId": video,
            "title": name,
            "artist": or_str(&json!(by), "Unknown Artist"),
            "duration": js::num(duration),
            "thumbnail": thumb,
            "url": watch_url(video),
            "platform": "ytmusic"
        }));
        if tracks.len() as i64 >= limit {
            break;
        }
    }
    Reply::ok(json!({ "success": true, "videoId": id, "tracks": tracks }))
}

fn norm(s: &str) -> String {
    let s = s.to_lowercase().replace('ё', "е");
    js::trim(&jre!(r"[^\p{L}\p{N}]+").replace_all(&s, " ")).to_string()
}

fn available(track: &Value, item: &Value) -> bool {
    let title = norm(&track.at("title").string_or_empty());
    let artist = track.at("artist").string_or_empty();
    let artist = norm(jre!(r"[,;&\/]|feat\.?|ft\.?", "i").split(&artist).first().copied().unwrap_or(""));
    let full = norm(item.at("title").text());
    let by = norm(item.at("artist.name").text());
    let altered = ["slowed", "reverb", "sped up", "remix", "cover"];
    let (a, b) = (track.at("duration").number_or_zero(), item.at("duration").number_or_zero());
    norm(item.first(&["title_short", "title"]).text()) == title
        && !altered.iter().any(|w| full.contains(w) && !title.contains(w))
        && !artist.is_empty()
        && !by.is_empty()
        && (by.contains(&artist) || artist.contains(&by))
        && (a == 0.0 || b == 0.0 || (a - b).abs() <= 6.0)
}

async fn missing(track: Value) -> Option<Value> {
    let q = format!("{} {}", track.at("artist").string_or_empty(), track.at("title").string_or_empty());
    let url = format!("https://api.deezer.com/search?q={}&limit=8", encode_component(&q));
    let data = get_json(&url, 4000).await.unwrap_or_default();
    let found = data.at("data").items().iter().any(|i| available(&track, i));
    (!found && track.at("id").truthy()).then(|| track.at("id").clone())
}

pub async fn unavailable(mut tracks: Vec<Value>) -> Reply {
    tracks.truncate(50);
    tracks.retain(Value::is_object);
    let found: Vec<Option<Value>> = stream::iter(tracks.into_iter().map(missing)).buffered(4).collect().await;
    let ids: Vec<Value> = found.into_iter().flatten().collect();
    Reply::ok(json!({ "success": true, "unavailableIds": ids }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability() {
        let t = json!({ "title": "Song", "artist": "Band feat. X", "duration": 100 });
        assert!(available(&t, &json!({ "title": "Song", "artist": { "name": "Band" }, "duration": 104 })));
        assert!(!available(&t, &json!({ "title": "Song (Remix)", "title_short": "Song", "artist": { "name": "Band" } })));
        assert!(!available(&t, &json!({ "title": "Song", "artist": { "name": "Band" }, "duration": 120 })));
    }
}
