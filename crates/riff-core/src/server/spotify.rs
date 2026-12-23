use futures_util::future::BoxFuture;
use super::reply::Reply;
use super::request::Query;
use super::store::hex;
use super::youtube::or_str;
use crate::cache::lock;
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::{Request, Response};
use crate::paths::DATA_DIR;
use crate::{logger, secrets};
use base64::prelude::{Engine, BASE64_URL_SAFE_NO_PAD};
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

const CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:125.0) Gecko/20100101 Firefox/125.0";
const SCOPES: &str = "user-library-read playlist-read-private playlist-read-collaborative";
const PLAYLIST_HASH: &str = "8964e8eafb21aa992a7d951d256d83285c04be2105d209262901de70cb97584a";
const API: &str = "https://api.spotify.com/v1";
const UNSAVED: &str = "Spotify login could not be saved securely; reconnect after restarting Riff.";

#[derive(Clone)]
struct Auth {
    session: u64,
    verifier: String,
    state: String,
    client_id: String,
    token: String,
    refresh: String,
    expires: i64,
    error: String,
    loaded: bool,
}

static AUTH: Mutex<Auth> = Mutex::new(EMPTY);
static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Failure {
    status: u16,
    message: String,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self { status: 500, message }
    }
}

struct Page {
    status: u16,
    retry_after: f64,
    body: Value,
}

impl Page {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn failure(&self, endpoint: &str) -> Failure {
        let detail = or_str(self.body.at("error.message"), self.body.at("error").text());
        let detail = if detail.is_empty() { detail } else { format!(": {detail}") };
        let message = if self.status == 429 {
            "Spotify rate limited the request. Try again later.".to_string()
        } else {
            format!("Spotify {endpoint} returned HTTP {}{detail}", self.status)
        };
        Failure { status: self.status, message }
    }
}

fn file() -> PathBuf {
    DATA_DIR.join("spotify-auth.enc")
}

fn snapshot() -> Auth {
    lock(&AUTH).clone()
}

fn update(session: u64, change: impl FnOnce(&mut Auth)) -> bool {
    let mut auth = lock(&AUTH);
    let current = auth.session == session;
    if current {
        change(&mut auth);
    }
    current
}

async fn load() {
    if lock(&AUTH).loaded {
        return;
    }
    let sealed = tokio::fs::read(file()).await.ok();
    let saved = match &sealed {
        Some(bytes) => secrets::open(bytes).await.and_then(|t| serde_json::from_str::<Value>(&t).ok()),
        None => None,
    };
    let mut auth = lock(&AUTH);
    if auth.loaded {
        return;
    }
    auth.loaded = true;
    match saved {
        Some(saved) if jre!("^[a-f0-9]{32}$", "i").test(saved.at("clientId").text()) => {
            auth.client_id = saved.at("clientId").text().into();
            auth.refresh = saved.at("refreshToken").text().into();
        }
        None if sealed.is_some() => auth.error = "Stored Spotify login could not be read. Please connect again.".into(),
        _ => {}
    }
}

async fn save(auth: &Auth) -> bool {
    let text = json!({ "clientId": auth.client_id, "refreshToken": auth.refresh }).to_string();
    let Some(sealed) = secrets::seal(&text).await else { return false };
    let _ = tokio::fs::create_dir_all(&*DATA_DIR).await;
    secrets::write_private(&file(), &sealed).is_ok()
}

fn forget_file() -> std::io::Result<()> {
    match std::fs::remove_file(file()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

async fn token_request(params: &[(&str, &str)]) -> Result<(u16, Value), String> {
    let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(params).finish();
    let res = Request::post_form("https://accounts.spotify.com/api/token", body).timeout(15_000).send().await?;
    Ok((res.status(), res.json().await.unwrap_or_default()))
}

async fn access_token(stale: Option<&str>) -> Result<String, String> {
    load().await;
    let usable = |a: &Auth| {
        let fresh = a.expires == 0 || js::now_ms() < a.expires - 60_000;
        (!a.token.is_empty() && fresh && stale != Some(a.token.as_str())).then(|| a.token.clone())
    };
    if let Some(token) = usable(&snapshot()) {
        return Ok(token);
    }
    let _turn = REFRESH.lock().await;
    let mut auth = snapshot();
    if let Some(token) = usable(&auth) {
        return Ok(token);
    }
    if auth.refresh.is_empty() {
        return Err("Spotify session expired. Connect your account again.".into());
    }
    let mut attempt = 0;
    let (status, data) = loop {
        let params = [("grant_type", "refresh_token"), ("refresh_token", &auth.refresh), ("client_id", &auth.client_id)];
        match token_request(&params).await {
            Ok(done) if attempt == 2 || (done.0 != 429 && done.0 < 500) => break done,
            Err(e) if attempt == 2 => return Err(e),
            _ => {}
        }
        attempt += 1;
        tokio::time::sleep(Duration::from_millis(250 * attempt)).await;
    };
    let changed = || "Spotify session changed. Try again.".to_string();
    if data.at("error").text() == "invalid_grant" {
        let ours = update(auth.session, |a| {
            a.token.clear();
            a.refresh.clear();
            a.expires = 0;
        });
        if !ours {
            return Err(changed());
        }
        let _ = forget_file();
        return Err("Spotify login expired. Connect your account again.".into());
    }
    let (token, lifetime) = (data.at("access_token").text(), data.at("expires_in").as_f64().unwrap_or(0.0));
    if status != 200 || token.is_empty() || lifetime <= 0.0 {
        return Err(format!("Spotify token refresh failed (HTTP {status}). Try again later."));
    }
    auth.token = token.into();
    auth.expires = js::now_ms() + (lifetime * 1000.0) as i64;
    auth.error.clear();
    let rotated = data.at("refresh_token").text();
    if !rotated.is_empty() {
        auth.refresh = rotated.into();
    }
    let session = auth.session;
    if !update(session, |a| *a = auth.clone()) {
        return Err(changed());
    }
    if !rotated.is_empty() && !save(&auth).await {
        update(session, |a| a.error = UNSAVED.into());
    }
    Ok(auth.token)
}

async fn fetch(url: &str, token: &str, timeout_ms: u64) -> Result<Page, String> {
    if !url.starts_with("https://api.spotify.com/") {
        return Err("Invalid Spotify API URL".into());
    }
    let request = Request::get(url).header("Authorization", &format!("Bearer {token}")).ua(CHROME).timeout(timeout_ms);
    let res: Response = request.send().await?;
    let retry_after = res.header("retry-after").map(js::to_number).filter(|n| *n >= 0.0).unwrap_or(1.0);
    Ok(Page { status: res.status(), retry_after, body: res.json().await.unwrap_or_default() })
}

async fn get(url: &str, timeout_ms: u64, deadline: i64) -> Result<Page, String> {
    let mut token = access_token(None).await?;
    let mut page = fetch(url, &token, timeout_ms).await?;
    if page.status == 401 && !snapshot().refresh.is_empty() {
        token = access_token(Some(&token)).await?;
        page = fetch(url, &token, timeout_ms).await?;
    }
    for _ in 0..3 {
        let wait = (page.retry_after * 1000.0) as i64;
        if page.status != 429 || wait > 15_000 || (deadline > 0 && js::now_ms() + wait >= deadline) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(wait as u64)).await;
        page = fetch(url, &token, timeout_ms).await?;
    }
    Ok(page)
}

async fn connected() -> bool {
    load().await;
    let auth = snapshot();
    !auth.token.is_empty() || !auth.refresh.is_empty()
}

pub async fn search(url: &str) -> Value {
    if !connected().await {
        return Value::Null;
    }
    get(url, 7000, 0).await.ok().filter(Page::ok).map(|p| p.body).unwrap_or_default()
}

fn redirect_uri() -> String {
    format!("http://127.0.0.1:{}/api/spotify-callback", super::active_port())
}

pub async fn start(q: &Query) -> Reply {
    load().await;
    let client_id = q.get("clientId");
    if !jre!("^[a-f0-9]{32}$", "i").test(client_id) {
        return Reply::fail(400, "Invalid Client ID");
    }
    let (mut secret, mut state) = ([0u8; 48], [0u8; 16]);
    rand::thread_rng().fill_bytes(&mut secret);
    rand::thread_rng().fill_bytes(&mut state);
    let verifier = BASE64_URL_SAFE_NO_PAD.encode(secret);
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = hex(&state);
    {
        let mut auth = lock(&AUTH);
        *auth = Auth {
            session: auth.session + 1,
            verifier,
            state: state.clone(),
            client_id: client_id.into(),
            token: String::new(),
            refresh: String::new(),
            expires: 0,
            error: String::new(),
            loaded: true,
        };
    }
    let redirect = redirect_uri();
    let url = format!(
        "https://accounts.spotify.com/authorize?response_type=code&client_id={client_id}&scope={}&redirect_uri={}&state={state}&code_challenge_method=S256&code_challenge={challenge}",
        encode_component(SCOPES),
        encode_component(&redirect)
    );
    Reply::ok(json!({ "success": true, "url": url, "redirectUri": redirect }))
}

fn page(status: u16, text: &str) -> Reply {
    let html = format!("<!DOCTYPE html><html><body><p>{text}</p></body></html>");
    Reply::new(status, "text/html; charset=utf-8", html)
}

pub fn callback(q: &Query) -> BoxFuture<'_, Reply> {
    Box::pin(async move {
        const FAILED: &str = "Spotify login failed. Return to Riff for details.";
        let auth = snapshot();
        let (code, state) = (q.get("code"), q.get("state"));
        if auth.state.is_empty() || state != auth.state {
            return page(400, "Invalid Spotify login session.");
        }
        let fail = |status: u16, error: String| {
            update(auth.session, |a| {
                a.state.clear();
                a.error = error;
            });
            page(status, FAILED)
        };
        if !q.get("error").is_empty() || code.is_empty() {
            let denied = q.get("error") == "access_denied";
            let reason = if denied {
                "Spotify authorization was denied."
            } else {
                "Spotify login failed. Check the Client ID, allowed account and redirect URI."
            };
            return fail(400, reason.into());
        }
        let redirect = redirect_uri();
        let params = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &redirect),
            ("client_id", &auth.client_id),
            ("code_verifier", &auth.verifier),
        ];
        let (status, data) = match token_request(&params).await {
            Ok(done) => done,
            Err(e) => return fail(500, format!("Could not reach Spotify: {e}")),
        };
        let token = data.at("access_token").text();
        if !(200..300).contains(&status) || token.is_empty() {
            let reason = or_str(data.first(&["error_description", "error"]), format!("HTTP {status}"));
            return fail(400, format!("Spotify token exchange failed: {reason}"));
        }
        let lifetime = data.at("expires_in").as_f64().filter(|n| *n > 0.0).unwrap_or(3600.0);
        let mut fresh = auth.clone();
        fresh.state.clear();
        fresh.token = token.into();
        fresh.refresh = data.at("refresh_token").text().into();
        fresh.expires = js::now_ms() + (lifetime * 1000.0) as i64;
        if !update(auth.session, |a| *a = fresh.clone()) {
            return page(409, "Spotify login session changed. Return to Riff and try again.");
        }
        let error = if fresh.refresh.is_empty() {
            "Spotify did not provide a refresh token; reconnect when this session expires."
        } else if !save(&fresh).await {
            UNSAVED
        } else {
            ""
        };
        update(auth.session, |a| a.error = error.into());
        page(200, "Riff is connected to Spotify. You can close this tab.")
    })
}

pub async fn status() -> Reply {
    load().await;
    if !snapshot().refresh.is_empty() {
        if let Err(e) = access_token(None).await {
            lock(&AUTH).error = e;
        }
    }
    let auth = snapshot();
    let live = !auth.token.is_empty() && (auth.expires == 0 || js::now_ms() < auth.expires);
    Reply::ok(json!({ "connected": live, "error": auth.error }))
}

pub async fn logout() -> Reply {
    if forget_file().is_err() {
        return Reply::fail(500, "Could not remove saved Spotify login");
    }
    let mut auth = lock(&AUTH);
    let session = auth.session + 1;
    *auth = Auth { session, loaded: true, ..EMPTY };
    Reply::ok(json!({ "success": true }))
}

const EMPTY: Auth = Auth {
    session: 0,
    verifier: String::new(),
    state: String::new(),
    client_id: String::new(),
    token: String::new(),
    refresh: String::new(),
    expires: 0,
    error: String::new(),
    loaded: false,
};

fn library_tracks(items: &Value, out: &mut Vec<Value>) {
    for item in items.items() {
        let t = item.first(&["item", "track"]);
        let title = t.at("name").text();
        if title.is_empty() || t.at("is_local").truthy() || t.at("type").text() == "episode" {
            continue;
        }
        let mut track = json!({ "title": title, "artist": t.at("artists.0.name").string_or_empty() });
        let ms = t.at("duration_ms").number_or_zero();
        if ms > 0.0 {
            track["duration"] = js::num(js::math_round(ms / 1000.0));
        }
        out.push(track);
    }
}

fn items_of(page: &Page, what: &str) -> Result<(), Failure> {
    if page.body.at("items").is_array() { Ok(()) } else { Err(format!("Invalid Spotify {what} response").into()) }
}

async fn library_playlist(id: &str, name: &str, deadline: i64, skipped: &mut Vec<Value>) -> Result<Option<Vec<Value>>, Failure> {
    let what = format!("playlist items ({name})");
    let mut skip = |error: String| skipped.push(json!({ "name": name, "error": error }));
    if js::now_ms() >= deadline {
        skip("Import time limit reached; playlist deferred.".into());
        return Ok(None);
    }
    let base = format!("{API}/playlists/{}", encode_component(id));
    let mut page = get(&format!("{base}/items?limit=50"), 6000, deadline).await?;
    if matches!(page.status, 400 | 404) {
        page = get(&format!("{base}/tracks?limit=50"), 6000, deadline).await?;
    }
    if !page.ok() {
        skip(page.failure(&what).message);
        return Ok(None);
    }
    let mut tracks = Vec::new();
    let mut seen = HashSet::new();
    loop {
        items_of(&page, &what)?;
        library_tracks(page.body.at("items"), &mut tracks);
        let next = page.body.at("next").text().to_string();
        if next.is_empty() || tracks.len() >= 1000 || !seen.insert(next.clone()) {
            break;
        }
        if js::now_ms() >= deadline {
            skip("Import time limit reached; partial tracks loaded.".into());
            break;
        }
        page = get(&next, 6000, deadline).await?;
        if !page.ok() {
            skip(page.failure(&what).message);
            if page.status == 403 {
                return Ok(None);
            }
            break;
        }
    }
    Ok(Some(tracks))
}

async fn read_library(want_likes: bool, want_playlists: bool) -> Result<Value, Failure> {
    let deadline = js::now_ms() + 20_000;
    let (mut likes, mut playlists, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    if want_likes {
        let mut next = format!("{API}/me/tracks?limit=50");
        let mut seen = HashSet::new();
        while !next.is_empty() && likes.len() < 5000 && seen.insert(next.clone()) && js::now_ms() < deadline {
            let page = get(&next, 6000, deadline).await?;
            if !page.ok() {
                if likes.is_empty() {
                    return Err(page.failure("saved tracks"));
                }
                break;
            }
            items_of(&page, "saved tracks")?;
            library_tracks(page.body.at("items"), &mut likes);
            next = page.body.at("next").text().to_string();
        }
        likes.truncate(5000);
    }
    if want_playlists {
        let mut own: Vec<(String, String)> = Vec::new();
        let mut next = format!("{API}/me/playlists?limit=50");
        let mut seen = HashSet::new();
        while !next.is_empty() && own.len() < 200 && seen.insert(next.clone()) && js::now_ms() < deadline {
            let page = get(&next, 6000, deadline).await?;
            if !page.ok() {
                if own.is_empty() {
                    return Err(page.failure("playlists"));
                }
                break;
            }
            items_of(&page, "playlists")?;
            let named = page.body.at("items").items().iter().filter(|p| p.at("id").truthy() && p.at("name").truthy());
            own.extend(named.map(|p| (p.at("id").string(), p.at("name").string())));
            next = page.body.at("next").text().to_string();
        }
        for (id, name) in own {
            if let Some(tracks) = library_playlist(&id, &name, deadline, &mut skipped).await? {
                playlists.push(json!({ "name": name, "tracks": tracks }));
            }
        }
    }
    Ok(json!({
        "success": true, "partial": !skipped.is_empty(), "likes": likes, "playlists": playlists,
        "skippedPlaylists": skipped
    }))
}

pub async fn library(q: &Query) -> Reply {
    if !connected().await {
        return Reply::fail(401, "Unauthorized");
    }
    match read_library(q.flag("likes"), q.flag("playlists")).await {
        Ok(body) => Reply::ok(body),
        Err(e) => Reply::fail(if matches!(e.status, 403 | 429) { e.status } else { 500 }, e.message),
    }
}

fn unavailable(t: &Value) -> bool {
    ["playability.playable", "isPlayable", "is_playable"].iter().any(|p| t.at(p).as_bool() == Some(false))
}

fn names(list: &Value, path: &str) -> String {
    let all: Vec<&str> = list.items().iter().map(|a| a.at(path).text()).filter(|n| !n.is_empty()).collect();
    all.join(", ")
}

async fn own_playlist(id: &str) -> Option<Value> {
    if !connected().await {
        return None;
    }
    let page = get(&format!("{API}/playlists/{id}"), 7000, 0).await.ok().filter(Page::ok)?;
    let list = page.body.first(&["items", "tracks"]);
    let mut items = list.at("items").as_array()?.clone();
    let mut next = list.at("next").text().to_string();
    for _ in 0..100 {
        if next.is_empty() {
            break;
        }
        let more = get(&next, 7000, 0).await.ok().filter(Page::ok)?.body;
        items.extend(more.at("items").as_array().filter(|l| !l.is_empty())?.iter().cloned());
        next = more.at("next").text().to_string();
    }
    if !next.is_empty() || list.at("total").as_u64().is_some_and(|n| (items.len() as u64) < n) {
        return None;
    }
    let tracks: Vec<Value> = items
        .iter()
        .map(|i| if i.first(&["item", "track"]).truthy() { i.first(&["item", "track"]) } else { i })
        .filter(|t| t.at("name").truthy())
        .map(|t| {
            let cover = t.at("album.images.0.url").string_or_empty();
            let mut track = json!({ "title": t.at("name"), "artist": names(t.at("artists"), "name") });
            let ms = t.at("duration_ms").number_or_zero();
            if ms > 0.0 {
                track["duration"] = js::num(js::math_round(ms / 1000.0));
            }
            track["cover"] = json!(cover);
            track["thumbnail"] = json!(cover);
            track["isUnavailable"] = json!(unavailable(t));
            track
        })
        .collect();
    (!tracks.is_empty()).then(|| {
        json!({
            "success": true,
            "name": or_str(page.body.at("name"), "Spotify Playlist"),
            "cover": page.body.at("images.0.url").string_or_empty(),
            "tracks": tracks,
            "total": tracks.len()
        })
    })
}

async fn pathfinder(token: &str, id: &str, offset: usize) -> Result<Value, String> {
    let body = json!({
        "variables": {
            "uri": format!("spotify:playlist:{id}"), "offset": offset, "limit": 100, "enableWatchFeedEntrypoint": true
        },
        "operationName": "fetchPlaylist",
        "extensions": { "persistedQuery": { "version": 1, "sha256Hash": PLAYLIST_HASH } }
    });
    let res = Request::post_json("https://api-partner.spotify.com/pathfinder/v1/query", &body)
        .header("Authorization", &format!("Bearer {token}"))
        .header("Accept", "text/html,application/json")
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Referer", "https://open.spotify.com/")
        .ua(CHROME)
        .timeout(15_000)
        .send()
        .await?;
    if res.status() != 200 {
        logger::log("error", &format!("api-partner.spotify.com status {}", res.status()));
        return Err(format!("Pathfinder status {}", res.status()));
    }
    Ok(res.json().await?.at("data.playlistV2.content").clone())
}

async fn full_playlist(id: &str, token: &str) -> Result<(Vec<Value>, usize), String> {
    let first = pathfinder(token, id, 0).await?;
    let mut items = first.at("items").as_array().cloned().unwrap_or_default();
    let total = first.at("totalCount").as_u64().map_or(items.len(), |n| n as usize);
    while items.len() < total && items.len() <= 10_000 {
        let page = pathfinder(token, id, items.len()).await?;
        let more = page.at("items").items();
        if more.is_empty() {
            break;
        }
        items.extend_from_slice(more);
    }
    if items.len() < total {
        return Err("Incomplete Pathfinder playlist".into());
    }
    let tracks = items.iter().map(|i| i.first(&["itemV2.data", "item.data"])).filter_map(|t| {
        let title = js::trim(t.at("name").text());
        let ms = t.first(&["trackDuration.totalMilliseconds", "duration.totalMilliseconds", "duration_ms"]);
        let cover = t.at("albumOfTrack.coverArt.sources").items().last().map_or("", |s| s.at("url").text());
        (!title.is_empty()).then(|| {
            json!({
                "title": title,
                "artist": names(t.at("albumOfTrack.artists.items"), "profile.name"),
                "duration": js::num(js::math_round(ms.as_f64().unwrap_or(0.0) / 1000.0)),
                "cover": cover,
                "thumbnail": cover,
                "isUnavailable": unavailable(t)
            })
        })
    });
    Ok((tracks.collect(), total))
}

fn listed(entity: &Value) -> Vec<Value> {
    let track = |t: &Value| {
        let title = js::trim(t.first(&["title", "name"]).text()).to_string();
        let ms = t.at("duration").as_f64().or(t.at("duration_ms").as_f64()).unwrap_or(0.0);
        let cover = t.first(&["image", "coverArt.sources.0.url"]).string_or_empty();
        (!title.is_empty()).then(|| {
            json!({
                "title": title,
                "artist": js::trim(t.first(&["subtitle", "artist"]).text()),
                "duration": js::num(js::math_round(ms / 1000.0)),
                "thumbnail": cover,
                "cover": cover,
                "isUnavailable": unavailable(t)
            })
        })
    };
    entity.at("trackList").items().iter().take(100).filter_map(track).collect()
}

fn scan(node: &Value, seen: &mut HashSet<String>, out: &mut Vec<Value>) {
    if let Some(list) = node.as_array() {
        list.iter().for_each(|v| scan(v, seen, out));
        return;
    }
    let Some(map) = node.as_object() else { return };
    let is_track = node.at("uri").text().starts_with("spotify:track:");
    let title = node.first(&["title", "name"]).text();
    let artist = [
        node.first(&["subtitle", "artist"]).text().to_string(),
        node.at("artists").items().iter().map(|a| or_str(a.first(&["name", "profile.name"]), a.text())).collect::<Vec<_>>().join(", "),
        names(node.at("albumOfTrack.artists.items"), "profile.name"),
    ];
    let artist = artist.into_iter().find(|s| !s.is_empty()).unwrap_or_default();
    let ms = node.first(&["duration.totalMilliseconds", "trackDuration.totalMilliseconds", "duration_ms", "duration"]);
    let length = ms.as_f64().unwrap_or(0.0);
    if !title.is_empty()
        && (is_track || (!artist.is_empty() && (node.at("entityType").text() == "track" || length > 0.0)))
    {
        if seen.insert(format!("{title}__{artist}")) {
            let cover = node.first(&["image", "coverArt.sources.0.url"]).text();
            out.push(json!({
                "title": js::trim(title),
                "artist": js::trim(&artist),
                "duration": js::num(js::math_round(if length > 1000.0 { length / 1000.0 } else { length })),
                "thumbnail": cover,
                "cover": cover
            }));
        }
        return;
    }
    map.values().for_each(|v| scan(v, seen, out));
}

fn coded(status: u16, code: &str, error: impl AsRef<str>) -> Reply {
    Reply::json(status, &json!({ "success": false, "code": format!("spotify_{code}"), "error": error.as_ref() }))
}

async fn embed(id: &str, ua: &str) -> Result<(u16, String), String> {
    let res = Request::get(format!("https://open.spotify.com/embed/playlist/{id}"))
        .ua(ua)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Accept", "text/html,application/json")
        .header("Referer", "https://open.spotify.com/")
        .timeout(10_000)
        .send()
        .await?;
    let status = res.status();
    if status != 200 {
        logger::log("error", &format!("open.spotify.com status {status}"));
    }
    Ok((status, res.text().await?))
}

pub async fn import(input: &str) -> Reply {
    let link = jre!(r"^(?:(?:https:\/\/)?open\.spotify\.com\/(?:embed\/)?playlist\/|spotify:playlist:)([a-zA-Z0-9]{22})(?:[/?#]|$)");
    let Some(id) = link.group(input, 1) else { return coded(400, "error", "Invalid Spotify playlist URL") };
    if let Some(found) = own_playlist(&id).await {
        return Reply::ok(found);
    }
    let mut res = embed(&id, CHROME).await;
    if matches!(res, Ok((403 | 429, _))) {
        tokio::time::sleep(Duration::from_millis(800)).await;
        res = embed(&id, FIREFOX).await;
    }
    let body = match res {
        Ok((200, body)) => body,
        Ok((404, _)) => return coded(404, "not_found", "Playlist not found"),
        Ok((403, _)) => return coded(403, "forbidden", "Spotify refused request (403)"),
        Ok((429, _)) => return coded(429, "rate_limited", "Spotify rate limited (429)"),
        Ok((status, _)) => return coded(status, "error", format!("Spotify returned status {status}")),
        Err(e) => {
            logger::log("error", &format!("open.spotify.com error: {e}"));
            return coded(500, "error", "Network error connecting to Spotify");
        }
    };
    let private = |fallback: &str| {
        if body.to_lowercase().contains("private") {
            coded(403, "forbidden", "Private playlist")
        } else {
            coded(403, "error", fallback)
        }
    };
    let Some(raw) = jre!(r#"<script id="__NEXT_DATA__"[^>]*>([\s\S]*?)<\/script>"#).group(&body, 1) else {
        return private("Could not parse playlist");
    };
    let Ok(data) = serde_json::from_str::<Value>(&raw) else { return coded(500, "error", "Internal server error") };
    let props = data.at("props.pageProps");
    if props.at("status").as_i64() == Some(404) {
        return coded(404, "not_found", "Playlist not found");
    }
    let entity = props.at("state.data.entity");
    let og = jre!(r#"<meta\s+(?:property|name)=["'](?:og:image|twitter:image)["']\s+content=["']([^"']+)["']"#, "i");
    let cover = or_str(
        entity.first(&["images.0.url", "coverArt.sources.0.url", "image"]),
        or_str(props.at("metadata.image"), og.group(&body, 1).unwrap_or_default()),
    );
    let token = props.at("state.settings.session.accessToken").text();
    let (mut tracks, mut total) = (Vec::new(), 0);
    if !token.is_empty() {
        match full_playlist(&id, token).await {
            Ok(full) => (tracks, total) = full,
            Err(e) => logger::log("warn", &format!("Spotify pathfinder error: {e}, falling back to embed trackList")),
        }
    }
    let limited = tracks.is_empty();
    if limited {
        tracks = listed(entity);
        if tracks.is_empty() {
            scan(&data, &mut HashSet::new(), &mut tracks);
            tracks.truncate(100);
        }
        total = 0;
    }
    if tracks.is_empty() {
        return private("Could not read tracks");
    }
    let shown = entity.at("trackList").items().len();
    let count = entity.at("totalCount").as_u64().map(|n| n as usize);
    if limited && (shown == 0 || shown > 100 || count.is_none_or(|n| n > shown)) {
        let text = "Spotify exposed only part of this playlist. Connect your account or use Export files.";
        return coded(409, "incomplete", text);
    }
    if total == 0 {
        total = count.filter(|n| *n > 0).unwrap_or(if shown > 0 { shown } else { tracks.len() });
    }
    Reply::ok(json!({
        "success": true,
        "name": or_str(entity.at("name"), or_str(props.at("title"), "Spotify Playlist")),
        "cover": cover,
        "tracks": tracks,
        "hasMore": false,
        "total": total,
        "limited": limited
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_nested_tracks() {
        let data = json!({ "a": [{ "uri": "spotify:track:1", "title": " One ", "subtitle": "X", "duration": 61000 }],
            "b": { "name": "Two", "artists": [{ "name": "Y" }, "Z"], "duration_ms": 90000 } });
        let mut out = Vec::new();
        scan(&data, &mut HashSet::new(), &mut out);
        assert_eq!(out[0], json!({ "title": "One", "artist": "X", "duration": 61, "thumbnail": "", "cover": "" }));
        assert_eq!(out[1].at("artist").text(), "Y, Z");
    }

    #[test]
    fn library_skips_episodes() {
        let mut out = Vec::new();
        let items = json!([{ "track": { "name": "A", "duration_ms": 1500, "artists": [{ "name": "B" }] } },
            { "track": { "name": "C", "type": "episode" } }, { "track": null }]);
        library_tracks(&items, &mut out);
        assert_eq!(out, vec![json!({ "title": "A", "artist": "B", "duration": 2 })]);
    }
}
