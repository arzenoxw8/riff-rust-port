use super::cookies::{self, YT_COOKIES};
use super::reply::Reply;
use super::store::sha1_hex;
use super::text::{is_yt_id, strip_topic, ytm_duration};
use super::youtube::{column_runs, or_str, watch_url, YTM};
use super::ytm::{split_title, text_of, text_segments, thumb_or_default};
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::Request;
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};

type Headers = Vec<(String, String)>;

fn auth_headers(origin: &str) -> Option<Headers> {
    let raw = std::fs::read_to_string(&*YT_COOKIES).ok()?;
    let mut jar: IndexMap<String, String> = IndexMap::new();
    for line in raw.lines().map(js::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split('\t').collect();
        let [domain, _, _, _, _, name, value, ..] = parts[..] else { continue };
        let youtube = domain.contains("youtube.com");
        if youtube || (domain.contains("google.com") && !jar.contains_key(name)) {
            jar.insert(name.into(), value.into());
        }
    }
    let of = |name: &str| jar.get(name).cloned().filter(|v| !v.is_empty());
    let (one, three) = (of("__Secure-1PAPISID"), of("__Secure-3PAPISID"));
    let Some(base) = of("SAPISID").or_else(|| three.clone()).or_else(|| one.clone()) else {
        return cookies::auth_headers(origin);
    };
    let ts = js::now_ms() / 1000;
    let hash = |id: &str| format!("{ts}_{}", sha1_hex(&format!("{ts} {id} {origin}")));
    let auth = format!(
        "SAPISIDHASH {} SAPISID1PHASH {} SAPISID3PHASH {}",
        hash(&base),
        hash(one.as_ref().unwrap_or(&base)),
        hash(three.as_ref().unwrap_or(&base))
    );
    let cookie: Vec<String> = jar.iter().map(|(k, v)| format!("{k}={v}")).collect();
    Some(vec![
        ("Cookie".into(), cookie.join("; ")),
        ("Authorization".into(), auth),
        ("Origin".into(), origin.into()),
        ("X-Origin".into(), origin.into()),
        ("X-Goog-AuthUser".into(), "0".into()),
    ])
}

fn watch_id(node: &Value, depth: usize) -> String {
    if depth > 16 {
        return String::new();
    }
    for path in ["watchEndpoint.videoId", "playlistItemData.videoId"] {
        let id = node.at(path).text();
        if is_yt_id(id) {
            return id.to_string();
        }
    }
    let nested = |v: &Value| Some(watch_id(v, depth + 1)).filter(|id| !id.is_empty());
    match node {
        Value::Object(map) => {
            let useful = map.iter().filter(|(k, _)| !matches!(k.as_str(), "menu" | "badges" | "thumbnail"));
            useful.map(|(_, v)| v).find_map(nested).unwrap_or_default()
        }
        Value::Array(list) => list.iter().find_map(nested).unwrap_or_default(),
        _ => String::new(),
    }
}

#[derive(Default)]
struct Liked {
    tracks: Vec<Value>,
    seen: HashSet<String>,
    used: HashSet<String>,
}

impl Liked {
    fn add(&mut self, id: String, title: String, artist: &str, duration: f64, thumbs: &Value, split: bool) {
        if !is_yt_id(&id) || !self.seen.insert(id.clone()) {
            return;
        }
        let title = or_str(&json!(title), "Untitled");
        let artist = or_str(&json!(js::trim(&strip_topic(artist))), "Unknown Artist");
        let (title, artist) = if split { split_title(&title, &artist) } else { (title, artist) };
        let thumb = thumb_or_default(thumbs, &id);
        self.tracks.push(json!({
            "id": id, "title": title, "artist": artist, "duration": js::num(duration), "thumbnail": thumb,
            "cover": thumb, "url": watch_url(&id), "platform": "ytmusic", "isExplicit": false, "isCached": false
        }));
    }

    fn row(&mut self, r: &Value) {
        let title = text_of(&json!({ "runs": column_runs(r, 0) }));
        let columns = r.at("flexColumns").items().len();
        let mut parts: Vec<String> = (1..columns).flat_map(|i| text_segments(column_runs(r, i))).collect();
        parts.retain(|s| {
            !jre!("^(?:song|video|песня|видео|трек)$", "i").test(s) && !jre!("views?|plays?|просмотр|likes?", "i").test(s)
        });
        let fixed = r.at("fixedColumns.0.musicResponsiveListItemFixedColumnRenderer.text");
        let mut duration = ytm_duration(js::trim(&text_of(fixed)));
        if duration == 0.0 {
            if let Some(d) = parts.last().map(|l| ytm_duration(l)).filter(|d| *d > 0.0) {
                duration = d;
                parts.pop();
            }
        }
        let artist = parts.into_iter().next().unwrap_or_default();
        let thumbs = r.at("thumbnail.musicThumbnailRenderer.thumbnail.thumbnails");
        self.add(watch_id(r, 0), js::trim(&title).into(), &artist, duration, thumbs, true);
    }

    fn walk(&mut self, node: &Value, depth: usize, next: &mut VecDeque<String>) {
        if depth > 34 {
            return;
        }
        if let Some(list) = node.as_array() {
            list.iter().for_each(|v| self.walk(v, depth + 1, next));
            return;
        }
        let Some(map) = node.as_object() else { return };
        for path in ["nextContinuationData.continuation", "continuationCommand.token"] {
            let token = node.at(path).text();
            if token.len() > 8 && !self.used.contains(token) && !next.iter().any(|t| t == token) {
                next.push_back(token.into());
            }
        }
        if let Some(r) = map.get("musicResponsiveListItemRenderer") {
            return self.row(r);
        }
        if let Some(v) = map.get("playlistVideoRenderer") {
            let id = v.at("videoId").text();
            let id = if is_yt_id(id) { id.to_string() } else { watch_id(v, 0) };
            let seconds = v.at("lengthSeconds").number_or_zero();
            let duration = if seconds > 0.0 { seconds } else { ytm_duration(js::trim(&text_of(v.at("lengthText")))) };
            let title = js::trim(&text_of(v.at("title"))).to_string();
            return self.add(id, title, &text_of(v.at("shortBylineText")), duration, v.at("thumbnail.thumbnails"), true);
        }
        if let Some(m) = map.get("musicTwoRowItemRenderer") {
            let sub = text_of(m.at("subtitle"));
            let mut parts = sub.split('•').map(js::trim);
            let artist = parts.find(|s| !s.is_empty() && !jre!("^(?:song|video)$", "i").test(s)).unwrap_or("");
            let thumbs = m.at("thumbnailRenderer.musicThumbnailRenderer.thumbnail.thumbnails");
            let title = js::trim(&text_of(m.at("title"))).to_string();
            return self.add(watch_id(m, 0), title, artist, 0.0, thumbs, false);
        }
        map.values().for_each(|v| self.walk(v, depth + 1, next));
    }

    async fn load(&mut self, site: &Site, headers: &Headers, id: &str) {
        let Some(first) = site.browse(headers, json!({ "browseId": id }), "").await else { return };
        let mut queue = VecDeque::new();
        self.walk(&first, 0, &mut queue);
        let mut pages = 0;
        while pages < 25 && self.tracks.len() < 2500 {
            let Some(token) = queue.pop_front() else { break };
            if !self.used.insert(token.clone()) {
                continue;
            }
            pages += 1;
            let before = self.tracks.len();
            let Some(page) = site.browse(headers, json!({ "continuation": token }), &token).await else { continue };
            let mut found = queue.clone();
            self.walk(&page, 0, &mut found);
            if self.tracks.len() > before {
                queue = found;
            }
        }
    }
}

struct Site {
    origin: &'static str,
    client: &'static str,
    number: &'static str,
    version: &'static str,
}

const MUSIC: Site = Site { origin: YTM, client: "WEB_REMIX", number: "67", version: "1.20241118.01.00" };
const WEB: Site =
    Site { origin: "https://www.youtube.com", client: "WEB", number: "1", version: "2.20241118.01.00" };

impl Site {
    async fn browse(&self, headers: &Headers, mut body: Value, token: &str) -> Option<Value> {
        body["context"] =
            json!({ "client": { "clientName": self.client, "clientVersion": self.version, "hl": "en", "gl": "US" } });
        let more = if token.is_empty() {
            String::new()
        } else {
            let t = encode_component(token);
            format!("ctoken={t}&continuation={t}&type=next&")
        };
        let request = Request::post_json(format!("{}/youtubei/v1/browse?{more}prettyPrint=false", self.origin), &body)
            .header("Referer", &format!("{}/", self.origin))
            .header("X-Youtube-Client-Name", self.number)
            .header("X-Youtube-Client-Version", self.version)
            .ua(super::youtube::UA_WEB)
            .timeout(10_000);
        headers.iter().fold(request, |r, (k, v)| r.header(k, v)).json().await
    }
}

pub async fn songs() -> Reply {
    if !cookies::has_login() {
        return Reply::ok(json!({
            "success": false, "needAuth": true, "tracks": [], "error": "Not logged into YouTube"
        }));
    }
    let mut liked = Liked::default();
    for (site, ids, enough) in [(MUSIC, ["VLLM", "FEmusic_liked_videos"], 25), (WEB, ["VLLM", "FElibrary"], 15)] {
        let Some(headers) = auth_headers(site.origin).filter(|_| liked.tracks.len() < enough) else { continue };
        for id in ids {
            if liked.tracks.len() < 25 {
                liked.load(&site, &headers, id).await;
            }
        }
    }
    Reply::ok(json!({
        "success": true, "name": "Liked Songs", "cover": "../../assets/likedytm.png", "tracks": liked.tracks
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rows_and_tokens() {
        let page = json!({ "contents": [
            { "playlistVideoRenderer": { "videoId": "abcdefghijk", "title": { "runs": [{ "text": "Song" }] },
                "shortBylineText": { "runs": [{ "text": "Band - Topic" }] }, "lengthSeconds": "61" } },
            { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "0123456789" } } } }
        ] });
        let mut liked = Liked::default();
        let mut next = VecDeque::new();
        liked.walk(&page, 0, &mut next);
        assert_eq!(liked.tracks[0].at("artist").text(), "Band");
        assert_eq!(liked.tracks[0].at("duration").as_i64(), Some(61));
        assert_eq!(next, ["0123456789"]);
    }
}
