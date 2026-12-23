use super::text::*;
use super::youtube::{self, column_runs, row_video_id, watch_url, yt_thumb};
use crate::cache::Cache;
use crate::jre;
use crate::js::{self, Js};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::sync::LazyLock;

pub const COMMUNITY_TTL: i64 = 18 * 3_600_000;

static PLAYLISTS: LazyLock<Cache<Value>> = LazyLock::new(|| Cache::new(40));

pub fn text_of(node: &Value) -> String {
    if let Some(s) = node.as_str() {
        return s.to_string();
    }
    let simple = node.at("simpleText").text();
    if simple.is_empty() { youtube::runs_text(node.at("runs")) } else { simple.to_string() }
}

pub fn trimmed_text(node: &Value) -> String {
    js::trim(&text_of(node)).to_string()
}

fn largest(thumbs: &[&Value]) -> String {
    let area = |t: &Value| t.at("width").number_or_zero() * t.at("height").number_or_zero();
    let Some(mut best) = thumbs.last().copied() else { return String::new() };
    let mut size = area(best);
    for t in thumbs {
        if t.at("url").truthy() && area(t) >= size {
            size = area(t);
            best = t;
        }
    }
    best.at("url").string_or_empty()
}

pub fn upgrade_thumb(raw: &str, size: u32) -> String {
    let mut u = js::trim(raw).to_string();
    if u.is_empty() {
        return u;
    }
    if u.starts_with("//") {
        u.insert_str(0, "https:");
    }
    let wide = format!("=w{size}-h{size}-p-l90-rj");
    let square = |u: &str| {
        let re = jre!(r"=s\d+([^?&#]*)", "i");
        let Some((from, to, _)) = re.find(u) else { return u.to_string() };
        let flags = re.group(u, 1).unwrap_or_default();
        let crop = if jre!(r"(?:^|-)[cp](?:-|$)", "i").test(&flags) { "" } else { "-p" };
        format!("{}=s{size}{crop}{flags}{}", &u[..from], &u[to..])
    };
    if jre!(r"(?:googleusercontent\.com|ggpht\.com)", "i").test(&u) {
        if jre!(r"=w\d+-h\d+", "i").test(&u) {
            u = jre!(r"=w\d+-h\d+[^?&#]*", "i").replace(&u, &wide);
        } else if jre!(r"=s\d+", "i").test(&u) {
            u = square(&u);
        } else if !jre!(r"=[^/?&#]+$").test(&u) {
            u.push_str(&wide);
        }
    } else {
        u = square(&jre!(r"=w\d+-h\d+[^?&#]*", "i").replace(&u, &wide));
    }
    if jre!(r"i\.ytimg\.com\/vi\/[^/]+\/(?:default|sddefault)\.jpg", "i").test(&u) {
        u = jre!(r"\/(?:default|sddefault)\.jpg", "i").replace(&u, "/hqdefault.jpg");
    }
    u
}

pub fn thumb(thumbs: &Value, size: u32) -> String {
    let all: Vec<&Value> = thumbs.items().iter().collect();
    let pick = |keep: &dyn Fn(&Value) -> bool| -> Vec<&Value> {
        all.iter().copied().filter(|t| t.at("url").truthy() && keep(t)).collect()
    };
    let google = pick(&|t| jre!(r"(?:googleusercontent\.com|ggpht\.com)", "i").test(t.at("url").text()));
    if !google.is_empty() {
        return upgrade_thumb(&largest(&google), size);
    }
    let square = pick(&|t| {
        let (w, h) = (t.at("width").number(), t.at("height").number());
        w > 0.0 && h > 0.0 && (w - h).abs() <= 8.0
    });
    upgrade_thumb(&largest(if square.is_empty() { &all } else { &square }), size)
}

pub fn largest_url(thumbs: &Value) -> String {
    largest(&thumbs.items().iter().collect::<Vec<_>>())
}

pub fn split_title(raw_title: &str, raw_artist: &str) -> (String, String) {
    let artist = jre!(r"\s*-\s*Topic$", "i").replace(raw_artist, "");
    let mut artist = js::trim(&jre!(r"\bVEVO$", "i").replace(&artist, "")).to_string();
    let mut title = js::trim(
        &jre!(r"\s*[\(\[]\s*(?:official\s*(?:music\s*)?(?:video|audio|lyric\s*video|visualizer)|lyrics?\s*video|lyrics?|visualizer|hd|hq|4k|remastered\s*\d*|mv|clip\s*officiel|официальный\s*клип|премьера\s*клипа|премьера\s*трека)\s*[\)\]]", "gi")
            .replace_all(js::trim(raw_title), ""),
    )
    .to_string();
    let parts = jre!(r"^(.+?)\s+(?:[-–—]|\/\/)\s+(.+)$")
        .captures(&title)
        .map(|c| (js::trim(c.str(1)).to_string(), js::trim(c.str(2)).to_string()));
    if let Some((left, right)) = parts {
        let (name, uploader) = (left.to_lowercase(), artist.to_lowercase());
        let generic = uploader.is_empty()
            || jre!(r"unknown|various|music|records|channel|archive|vibes|lyrics|topic|sound|audio|prod|beats|ost|ch\.", "i")
                .test(&uploader);
        if (2..=60).contains(&js::len(&left))
            && js::len(&right) >= 2
            && (generic || uploader.contains(&name) || !right.to_lowercase().contains(&uploader))
        {
            artist = left;
            title = right;
        }
    }
    let or = |s: String, f: &str| if s.is_empty() { f.to_string() } else { s };
    (or(title, "untitled"), or(artist, "unknown artist"))
}

pub fn text_segments(runs: &Value) -> Vec<String> {
    youtube::segments(runs).into_iter().filter(|s| !s.is_empty()).collect()
}

pub fn playlist_track(id: &str, title: &str, artist: &str, duration: f64, thumb: &str, explicit: bool) -> Value {
    json!({
        "id": id,
        "title": title,
        "artist": artist,
        "duration": js::num(duration),
        "thumbnail": thumb,
        "cover": thumb,
        "url": watch_url(id),
        "platform": "ytmusic",
        "isExplicit": explicit,
        "isCached": false
    })
}

#[derive(Default)]
pub struct Playlist {
    pub name: String,
    pub cover: String,
    pub author: String,
    pub tracks: Vec<Value>,
    pub continuation: String,
}

pub fn thumb_or_default(thumbs: &Value, id: &str) -> String {
    Some(thumb(thumbs, 544)).filter(|t| !t.is_empty()).unwrap_or_else(|| yt_thumb(id))
}

fn list_row(row: &Value, seen: &mut HashSet<String>) -> Option<Value> {
    let mut id = row_video_id(row);
    if id.is_empty() {
        id = row.at("doubleTapCommand.watchEndpoint.videoId").string_or_empty();
    }
    if !looks_like_yt_id(&id) || !seen.insert(id.clone()) {
        return None;
    }
    let title = js::trim(&youtube::runs_text(column_runs(row, 0))).to_string();
    let mut segments: Vec<String> = text_segments(column_runs(row, 1))
        .into_iter()
        .filter(|s| !jre!(r"^(?:song|video)$", "i").test(s) && !jre!(r"views?|plays?|просмотр", "i").test(s))
        .collect();
    let mut duration =
        ytm_duration(&text_of(row.at("fixedColumns.0.musicResponsiveListItemFixedColumnRenderer.text")));
    if duration == 0.0 {
        if let Some(d) = segments.last().map(|s| ytm_duration(s)).filter(|d| *d > 0.0) {
            duration = d;
            segments.pop();
        }
    }
    let gone = r"^(?:\[?\s*(?:deleted|private|unavailable)\s+video\s*\]?|удаленное\s+видео|личное\s+видео|видео\s+недоступно)$";
    if title.is_empty() || jre!(gone, "i").test(&title) {
        return None;
    }
    let artist = strip_topic(segments.first().map_or("", String::as_str));
    let (title, artist) = split_title(&title, &artist);
    if title.eq_ignore_ascii_case("untitled") && jre!(r"^unknown\s+artist$", "i").test(&artist) {
        return None;
    }
    let explicit = row
        .at("badges")
        .items()
        .iter()
        .any(|b| b.at("musicInlineBadgeRenderer.icon.iconType").text() == "MUSIC_EXPLICIT_BADGE")
        || is_text_explicit(&title);
    let thumb = thumb_or_default(row.at("thumbnail.musicThumbnailRenderer.thumbnail.thumbnails"), &id);
    Some(playlist_track(&id, &title, &artist, duration, &thumb, explicit))
}

pub fn video_row(v: &Value, seen: &mut HashSet<String>) -> Option<Value> {
    let id = v.at("videoId").text();
    if !looks_like_yt_id(id) || !seen.insert(id.to_string()) {
        return None;
    }
    let title = youtube::or_str(&json!(text_of(v.at("title"))), "untitled");
    let artist = strip_topic(&youtube::or_str(&json!(text_of(v.at("shortBylineText"))), "unknown artist"));
    let (title, artist) = split_title(&title, &artist);
    let duration = if v.at("lengthSeconds").truthy() {
        js::parse_int(&v.at("lengthSeconds").string()).unwrap_or(0) as f64
    } else {
        ytm_duration(&text_of(v.at("lengthText")))
    };
    let thumb = thumb_or_default(v.at("thumbnail.thumbnails"), id);
    let explicit = is_text_explicit(&title);
    Some(playlist_track(id, &title, &artist, duration, &thumb, explicit))
}

pub fn continuation_of(node: &Map<String, Value>) -> Option<String> {
    let next = node.get("nextContinuationData").map(|n| n.at("continuation"));
    let item = node.get("continuationItemRenderer").map(|n| n.at("continuationEndpoint.continuationCommand.token"));
    [next, item].into_iter().flatten().find(|v| v.truthy()).map(Js::string)
}

pub fn parse_playlist(json: &Value) -> Playlist {
    let mut out = Playlist::default();
    let mut seen = HashSet::new();
    let fill = |slot: &mut String, value: String| {
        if slot.is_empty() {
            *slot = value;
        }
    };
    youtube::walk(json, 24, &mut |node| {
        if let Some(h) = node.get("musicResponsiveHeaderRenderer") {
            fill(&mut out.name, trimmed_text(h.at("title")));
            fill(&mut out.author, trimmed_text(h.at("straplineTextOne")));
            fill(&mut out.cover, thumb(h.at("thumbnail.musicThumbnailRenderer.thumbnail.thumbnails"), 544));
        }
        if let Some(h) = node.get("musicDetailHeaderRenderer") {
            fill(&mut out.name, trimmed_text(h.at("title")));
            fill(&mut out.cover, thumb(h.at("thumbnail.croppedSquareThumbnailRenderer.thumbnail.thumbnails"), 544));
        }
        if let Some(row) = node.get("musicResponsiveListItemRenderer") {
            out.tracks.extend(list_row(row, &mut seen));
            return false;
        }
        if let Some(row) = node.get("playlistVideoRenderer") {
            out.tracks.extend(video_row(row, &mut seen));
            return false;
        }
        if out.continuation.is_empty() {
            out.continuation = continuation_of(node).unwrap_or_default();
        }
        true
    });
    if out.cover.is_empty() {
        out.cover = out.tracks.first().map(|t| t.at("thumbnail").string_or_empty()).unwrap_or_default();
    }
    out
}

pub async fn playlist_tracks(raw_id: &str) -> Value {
    let list_id = raw_id.strip_prefix("VL").unwrap_or(raw_id).to_string();
    if let Some(hit) = PLAYLISTS.get(&list_id) {
        return hit;
    }
    let context = youtube::remix_context("US");
    let first = youtube::ytm_browse(&json!({ "context": context, "browseId": format!("VL{list_id}") }), 9000).await;
    let mut list = first.map(|j| parse_playlist(&j)).unwrap_or_default();
    if !list.continuation.is_empty() && (1..150).contains(&list.tracks.len()) {
        let body = json!({ "context": context, "continuation": list.continuation });
        if let Some(next) = youtube::ytm_browse(&body, 7000).await {
            let mut seen: HashSet<String> = list.tracks.iter().map(|t| t.at("id").string_or_empty()).collect();
            let more = parse_playlist(&next).tracks;
            list.tracks.extend(more.into_iter().filter(|t| seen.insert(t.at("id").string_or_empty())));
        }
    }
    if list.tracks.is_empty() {
        let fallback = super::imports::youtube_playlist(&list_id, "ytmusic").await;
        if !fallback.at("tracks").items().is_empty() {
            list.tracks = fallback.at("tracks").items().to_vec();
            if list.name.is_empty() {
                list.name = fallback.at("name").string_or_empty();
            }
            if list.cover.is_empty() {
                list.cover = fallback.at("cover").string_or_empty();
            }
        }
    }
    let data = json!({ "name": list.name, "cover": list.cover, "author": list.author, "tracks": list.tracks });
    if !list.tracks.is_empty() {
        PLAYLISTS.set_for(list_id, data.clone(), COMMUNITY_TTL);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbs() {
        assert_eq!(upgrade_thumb("//lh3.googleusercontent.com/a=w60-h60-l90-rj", 544),
            "https://lh3.googleusercontent.com/a=w544-h544-p-l90-rj");
        assert_eq!(upgrade_thumb("https://yt3.ggpht.com/x=s88-c-k", 120), "https://yt3.ggpht.com/x=s120-c-k");
        assert_eq!(upgrade_thumb("https://yt3.ggpht.com/x=s88", 120), "https://yt3.ggpht.com/x=s120-p");
        assert_eq!(upgrade_thumb("https://i.ytimg.com/vi/abc/default.jpg", 544), "https://i.ytimg.com/vi/abc/hqdefault.jpg");
    }

    #[test]
    fn titles() {
        let s = |t: &str, a: &str| split_title(t, a);
        assert_eq!(s("Artist - Song (Official Video)", "Some Records"), ("Song".into(), "Artist".into()));
        assert_eq!(s("Song", "Artist - Topic"), ("Song".into(), "Artist".into()));
        assert_eq!(s("", ""), ("untitled".into(), "unknown artist".into()));
    }
}
