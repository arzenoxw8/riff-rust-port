use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::Request;
use crate::paths::{cookie_jar_has_yt_login, read_json, DATA_DIR};
use crate::secrets;
use crate::server::cookies::{self, YT_COOKIES};
use crate::server::youtube::{account_profile, find_key};
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

fn data_file(name: &str) -> PathBuf {
    DATA_DIR.join(name)
}

pub fn logged_in() -> bool {
    fs::read_to_string(&*YT_COOKIES).is_ok_and(|t| cookie_jar_has_yt_login(&t))
}

fn cached_profile() -> Value {
    read_json(&data_file("yt_profile.json")).filter(|p| p.first(&["name", "handle", "avatar"]).truthy()).unwrap_or(Value::Null)
}

pub async fn status() -> Value {
    if !logged_in() {
        return json!({ "loggedIn": false });
    }
    json!({ "loggedIn": true, "user": profile().await })
}

pub async fn profile() -> Value {
    match cached_profile() {
        Value::Null => account_profile().await,
        found => found,
    }
}

pub fn allow_login() {
    let _ = fs::remove_file(data_file(".yt-logged-out"));
}

pub struct Cookie {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    pub secure: bool,
    pub http_only: bool,
    pub expires: i64,
}

fn google_domain(domain: &str) -> bool {
    let host = domain.trim_start_matches('.').to_lowercase();
    ["youtube.com", "google.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

pub fn has_auth(cookies: &[Cookie]) -> bool {
    cookies.iter().any(|c| {
        c.domain.contains("youtube.com")
            && ["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID", "LOGIN_INFO"].contains(&c.name.as_str())
    })
}

pub fn save_session(cookies: &[Cookie]) -> Result<(), &'static str> {
    let wanted: Vec<&Cookie> = cookies.iter().filter(|c| google_domain(&c.domain) && !c.name.is_empty()).collect();
    let auth = ["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID", "LOGIN_INFO", "SID"];
    if !wanted.iter().any(|c| auth.contains(&c.name.as_str())) {
        return Err("YouTube sign-in was not detected. Finish signing in, then close the window.");
    }
    let flag = |on: bool| if on { "TRUE" } else { "FALSE" };
    let mut text = String::from("# Netscape HTTP Cookie File\n");
    for c in wanted {
        let path = if c.path.is_empty() { "/" } else { &c.path };
        text.push_str(&format!(
            "{}{}\t{}\t{path}\t{}\t{}\t{}\t{}\n",
            if c.http_only { "#HttpOnly_" } else { "" },
            c.domain,
            flag(c.domain.starts_with('.')),
            flag(c.secure),
            c.expires.max(0),
            c.name,
            c.value
        ));
    }
    let failed = "The YouTube session could not be saved.";
    fs::create_dir_all(&*DATA_DIR).map_err(|_| failed)?;
    secrets::write_private(&YT_COOKIES, text.as_bytes()).map_err(|_| failed)?;
    allow_login();
    cookies::invalidate();
    if !logged_in() {
        let _ = fs::remove_file(&*YT_COOKIES);
        return Err(failed);
    }
    Ok(())
}

fn forget() -> std::io::Result<()> {
    fs::create_dir_all(&*DATA_DIR)?;
    fs::write(data_file(".yt-logged-out"), "1")?;
    match fs::remove_file(&*YT_COOKIES) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    cookies::invalidate();
    Ok(())
}

pub fn playback_logout() -> Value {
    match forget() {
        Ok(()) => json!({ "success": true, "loggedIn": false }),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

pub async fn logout() -> Value {
    let sealed_path = data_file("google-oauth.enc");
    let sealed = fs::read(&sealed_path).ok();
    if let Err(e) = forget() {
        return json!({ "success": false, "error": e.to_string() });
    }
    let _ = fs::remove_file(sealed_path);
    let _ = fs::remove_file(data_file("yt_profile.json"));
    let token = match sealed {
        Some(sealed) => secrets::open(&sealed).await.and_then(|t| serde_json::from_str::<Value>(&t).ok()),
        None => return json!({ "success": true, "warning": "" }),
    };
    let Some(token) = token.map(|t| t.at("refreshToken").string_or_empty()).filter(|t| !t.is_empty()) else {
        return json!({ "success": true, "warning": "Could not read the saved Google account" });
    };
    let request = Request::post_form("https://oauth2.googleapis.com/revoke", format!("token={}", encode_component(&token)));
    let warning = match request.timeout(10_000).send().await {
        Ok(res) if res.ok() => "",
        Ok(_) => "Signed out locally, but Google did not confirm token revocation.",
        Err(_) => "Signed out locally, but Google could not be reached to revoke the token.",
    };
    json!({ "success": true, "warning": warning })
}

struct Service {
    origin: &'static str,
    client: &'static str,
    version: &'static str,
}

impl Service {
    async fn browse(&self, id: &str, token: Option<&str>) -> Result<Value, String> {
        let auth = cookies::auth_headers(self.origin).ok_or("YouTube import requires an active YouTube browser session.")?;
        let mut body = json!({ "context": { "client": { "clientName": self.client, "clientVersion": self.version, "hl": "en" } } });
        let mut url = format!("{}/youtubei/v1/browse?prettyPrint=false", self.origin);
        match token {
            Some(token) => {
                body["continuation"] = json!(token);
                url.push_str(&format!("&continuation={}", encode_component(token)));
            }
            None => body["browseId"] = json!(id),
        }
        let request = Request::post_json(url, &body).header("Referer", &format!("{}/", self.origin)).timeout(30_000);
        let res = auth.iter().fold(request, |r, (k, v)| r.header(k, v)).send().await?;
        if !res.ok() {
            return Err(format!("Innertube request failed: {}", res.status()));
        }
        res.json().await
    }

    fn all<'a>(&'a self, id: &'a str, pages: usize, extract: fn(&Value) -> Vec<Value>) -> BoxFuture<'a, Result<Vec<Value>, String>> {
        Box::pin(async move {
            let first = self.browse(id, None).await?;
            let mut out = extract(&first);
            let mut token = continuation(&first);
            for _ in 0..pages {
                let Some(current) = token.take() else { break };
                let page = self.browse(id, Some(&current)).await?;
                let found = extract(&page);
                if found.is_empty() {
                    break;
                }
                out.extend(found);
                token = continuation(&page).filter(|t| *t != current);
            }
            Ok(out)
        })
    }
}

fn continuation(node: &Value) -> Option<String> {
    let own = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    match node {
        Value::Object(map) => own(node.at("continuation"))
            .or_else(|| own(node.at("token")))
            .or_else(|| own(node.at("continuationCommand.token")))
            .or_else(|| own(node.at("nextContinuationData.continuation")))
            .or_else(|| map.values().find_map(continuation)),
        Value::Array(list) => list.iter().find_map(continuation),
        _ => None,
    }
}

fn label(node: &Value) -> String {
    if let Some(s) = node.as_str().or_else(|| node.at("simpleText").as_str()) {
        return s.to_string();
    }
    node.at("runs").items().iter().map(|r| r.at("text").text()).collect()
}

fn seconds(text: &str) -> i64 {
    let text = js::trim(text);
    match jre!(r"(?:(\d+):)?(\d+):(\d+)").captures(text) {
        Some(c) => {
            let n = |i: usize| c.get(i).and_then(js::parse_int).unwrap_or(0);
            n(1) * 3600 + n(2) * 60 + n(3)
        }
        None => js::parse_int(text).unwrap_or(0),
    }
}

fn largest(list: &Value) -> Value {
    json!(list.items().last().map(|t| t.at("url").string_or_empty()).unwrap_or_default())
}

fn run_duration(node: &Value) -> Option<i64> {
    let own = node.at("runs").items().iter().map(|r| js::trim(r.at("text").text()));
    let mut own = own.filter(|t| jre!(r"^\d+:\d+(:\d+)?$").test(t));
    own.next().map(seconds).or_else(|| match node {
        Value::Object(map) => map.values().find_map(run_duration),
        Value::Array(list) => list.iter().find_map(run_duration),
        _ => None,
    })
}

fn music_row(r: &Value) -> Option<Value> {
    let id = match r.at("playlistItemData.videoId").as_str().filter(|s| !s.is_empty()) {
        Some(id) => id,
        None => find_key(r, "watchEndpoint")?.at("videoId").as_str()?,
    };
    let column = |i: usize| r.at("flexColumns").at(&i.to_string()).at("musicResponsiveListItemFlexColumnRenderer.text");
    let title = label(column(0));
    let artist = match column(1).at("runs").items().first() {
        Some(run) => run.at("text").string_or_empty(),
        None => label(column(1)),
    };
    Some(json!({
        "videoId": id,
        "title": if title.is_empty() { "untitled".into() } else { title },
        "artist": artist,
        "duration": run_duration(r).unwrap_or(0),
        "cover": largest(r.at("thumbnail.musicThumbnailRenderer.thumbnail.thumbnails"))
    }))
}

fn video_row(r: &Value) -> Option<Value> {
    let id = r.at("videoId").as_str().filter(|s| !s.is_empty())?;
    let title = label(r.at("title"));
    let artist = label(r.at("shortBylineText"));
    let length = r.at("lengthSeconds");
    Some(json!({
        "videoId": id,
        "title": if title.is_empty() { "untitled".into() } else { title },
        "artist": if artist.is_empty() { label(r.at("ownerText")) } else { artist },
        "duration": if length.truthy() { js::parse_int(&length.string()).unwrap_or(0) } else { seconds(&label(r.at("lengthText"))) },
        "cover": largest(r.first(&["thumbnail.thumbnails", "thumbnails.0.thumbnails"]))
    }))
}

fn collect(node: &Value, seen: &mut HashSet<String>, key: &str, row: &dyn Fn(&Value) -> Option<Value>, out: &mut Vec<Value>) {
    if let Some(found) = row(node).filter(|f| seen.insert(f.at(key).string())) {
        out.push(found);
    }
    match node {
        Value::Object(map) => map.values().for_each(|v| collect(v, seen, key, row, out)),
        Value::Array(list) => list.iter().for_each(|v| collect(v, seen, key, row, out)),
        _ => {}
    }
}

fn tracks(root: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let row = |node: &Value| match node.at("musicResponsiveListItemRenderer") {
        Value::Null => {
            let r = node.first(&["playlistVideoRenderer", "videoRenderer", "compactVideoRenderer"]);
            if r.is_object() { video_row(r) } else { None }
        }
        r => music_row(r),
    };
    collect(root, &mut HashSet::new(), "videoId", &row, &mut out);
    out
}

fn playlist_card(node: &Value) -> Option<Value> {
    let named = |title: String| if title.is_empty() { "Playlist".to_string() } else { title };
    let r = node.at("musicTwoRowItemRenderer");
    if r.is_object() {
        let id = match r.at("navigationEndpoint.browseEndpoint.browseId").as_str().filter(|s| !s.is_empty()) {
            Some(id) => id,
            None => find_key(r, "browseEndpoint")?.at("browseId").as_str()?,
        };
        let known = ["VL", "PL", "MPREb_", "RD"].iter().any(|p| id.starts_with(p)) || id.contains("playlist");
        let cover = largest(r.at("thumbnailRenderer.musicThumbnailRenderer.thumbnail.thumbnails"));
        return known.then(|| json!({ "id": id, "name": named(label(r.at("title"))), "cover": cover }));
    }
    let r = node.first(&["gridPlaylistRenderer", "playlistRenderer", "compactPlaylistRenderer"]);
    let id = r.first(&["playlistId", "navigationEndpoint.browseEndpoint.browseId"]).as_str()?;
    let cover = largest(r.first(&["thumbnail.thumbnails", "thumbnails.0.thumbnails"]));
    Some(json!({ "id": id, "name": named(label(r.at("title"))), "cover": cover }))
}

fn playlists(root: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    collect(root, &mut HashSet::new(), "id", &playlist_card, &mut out);
    out
}

fn shape(list: Vec<Value>, platform: &str) -> Value {
    let track = |t: &Value| {
        json!({
            "title": t.at("title"),
            "artist": t.at("artist"),
            "duration": t.at("duration"),
            "id": t.at("videoId"),
            "url": format!("https://www.youtube.com/watch?v={}", t.at("videoId").text()),
            "platform": platform,
            "thumbnail": t.at("cover"),
            "cover": t.at("cover")
        })
    };
    list.iter().map(track).collect()
}

pub async fn import_library(opts: Value) -> Value {
    let music = opts.at("platform").text() == "ytmusic";
    let platform = if music { "ytmusic" } else { "youtube" };
    let service = if music {
        Service { origin: "https://music.youtube.com", client: "WEB_REMIX", version: "1.20240401.01.00" }
    } else {
        Service { origin: "https://www.youtube.com", client: "WEB", version: "2.20240401.01.00" }
    };
    if cookies::auth_headers(service.origin).is_none() {
        return json!({ "success": false, "error": "YouTube import requires an active YouTube browser session." });
    }
    let wants = |key: &str| *opts.at(key) != Value::Bool(false);
    let mut likes = json!([]);
    if wants("doLikes") {
        match service.all(if music { "VLLM" } else { "VLLL" }, 30, tracks).await {
            Ok(list) => likes = shape(list, platform),
            Err(e) => return json!({ "success": false, "error": e }),
        }
    }
    let mut lists = Vec::new();
    if wants("doPlaylists") {
        let found = match service.all(if music { "FEmusic_liked_playlists" } else { "FEplaylist_aggregation" }, 20, playlists).await {
            Ok(found) => found,
            Err(e) => return json!({ "success": false, "error": e }),
        };
        for mut playlist in found {
            let id = playlist.at("id").string();
            let id = if id.starts_with("VL") { id } else { format!("VL{id}") };
            playlist["tracks"] = shape(service.all(&id, 30, tracks).await.unwrap_or_default(), platform);
            lists.push(playlist);
        }
    }
    json!({ "success": true, "likes": likes, "playlists": lists })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_music_rows() {
        let page = json!({ "contents": [{ "musicResponsiveListItemRenderer": {
            "playlistItemData": { "videoId": "abc" },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song" }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Band" }, { "text": " • " }] } } }
            ],
            "fixedColumns": [{ "x": { "text": { "runs": [{ "text": "3:05" }] } } }],
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "s" }, { "url": "l" }] } } }
        } }, { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "next" } } } }] });
        let found = tracks(&page);
        assert_eq!(found, vec![json!({ "videoId": "abc", "title": "Song", "artist": "Band", "duration": 185, "cover": "l" })]);
        assert_eq!(continuation(&page).as_deref(), Some("next"));
    }

    #[test]
    fn reads_playlists_once() {
        let card = json!({ "gridPlaylistRenderer": { "playlistId": "PL1", "title": { "simpleText": "Mix" }, "thumbnail": { "thumbnails": [{ "url": "u" }] } } });
        assert_eq!(playlists(&json!([card, card])), vec![json!({ "id": "PL1", "name": "Mix", "cover": "u" })]);
        assert_eq!(seconds("1:02:03"), 3723);
    }
}
