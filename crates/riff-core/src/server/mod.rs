mod albums;
mod artist;
mod charts;
mod community;
pub mod cookies;
mod covers;
pub mod direct;
mod discovery;
pub mod downloads;
mod html;
mod imports;
mod lastfm;
mod library;
mod liked;
mod lyric_sources;
mod lyrics;
mod media;
mod pace;
mod radio;
mod reply;
mod request;
mod search;
pub mod settings;
mod soundcloud;
mod spotify;
pub mod store;
mod streams;
pub mod text;
pub mod tools;
mod translate;
mod words;
pub mod youtube;
pub mod ytdlp;
mod ytm;

use crate::cache::lock;
use crate::js::{self, Js};
use crate::{audio_output, logger};
use bytes::Bytes;
use futures_util::future::BoxFuture;
use futures_util::{stream, StreamExt, TryStreamExt};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper::{Method, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use rand::RngCore;
use reply::{Body, Reply};
use request::{BodyError, Query, Req};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

pub const PORT: u16 = 38472;

type Sent = Response<UnsyncBoxBody<Bytes, std::io::Error>>;

static ACTIVE_PORT: AtomicU16 = AtomicU16::new(PORT);
static STATE: Mutex<Value> = Mutex::new(Value::Null);
static STATES: LazyLock<broadcast::Sender<Bytes>> = LazyLock::new(|| broadcast::channel(32).0);
static RUNNING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());
static TOKEN: LazyLock<String> = LazyLock::new(|| {
    let mut raw = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut raw);
    store::hex(&raw)
});

const PROTECTED: &[&str] = &[
    "/api/yt-cookies-from-browser", "/api/save-track-source", "/api/save-default-settings", "/api/state",
    "/api/translate", "/api/i18n-batch", "/api/vibe", "/api/track-radio", "/api/search", "/api/artist",
    "/api/artist/meta", "/api/artist/tracks", "/api/artist/albums", "/api/artist/similar", "/api/lyrics",
    "/api/download", "/api/spotify-import", "/api/spotify-auth-start", "/api/spotify-status", "/api/spotify-library",
    "/api/spotify-logout", "/api/prefetch", "/api/check-cache", "/api/cache-track", "/api/stream-info",
    "/api/track-analysis", "/api/tools-status", "/api/tools-install", "/api/tools-cancel", "/api/tools/status",
    "/api/tools/install", "/api/tools/cancel", "/api/library", "/api/library-add", "/api/library-update",
    "/api/library-remove", "/api/offline-library", "/api/offline-delete", "/api/clear-offline-library",
    "/api/save-custom-lyrics", "/api/encode", "/api/yandex-import", "/api/tiktok-import", "/api/vk-import",
    "/api/check-playlist-unavailable",
];
const LONG_LIVED: &[&str] = &[
    "/api/audio-proxy", "/api/lyrics-stream", "/api/local-track", "/api/downloaded-track", "/api/library-file",
    "/api/download", "/api/encode", "/api/playlist-import", "/api/spotify-import", "/api/spotify-library",
    "/api/apple-import", "/api/yandex-import", "/api/tiktok-import", "/api/vk-import", "/api/ytm-liked-songs",
];

pub fn active_port() -> u16 {
    ACTIVE_PORT.load(Ordering::Relaxed)
}

pub fn token() -> &'static str {
    &TOKEN
}

fn token_matches(given: &str) -> bool {
    given.len() == TOKEN.len() && given.bytes().zip(TOKEN.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

fn is_local(host: &str) -> bool {
    matches!(host.trim_matches(['[', ']']), "127.0.0.1" | "localhost" | "::1")
}

fn allowed(req: &Req) -> bool {
    let origin = req.header("origin");
    let origin_ok = origin.is_empty()
        || origin == "null"
        || url::Url::parse(origin).is_ok_and(|u| u.scheme() == "file" || u.host_str().is_some_and(is_local));
    let host = req.header("host");
    let host = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    origin_ok && (host.is_empty() || is_local(host))
}

fn event(state: &Value) -> Bytes {
    format!("data: {state}\n\n").into()
}

fn state_stream() -> Reply {
    let receiver = STATES.subscribe();
    let first = stream::iter([Ok(event(&lock(&STATE)))]);
    let rest = stream::unfold(receiver, |mut receiver| async {
        loop {
            match receiver.recv().await {
                Ok(message) => return Some((Ok(message), receiver)),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    let headers = vec![
        ("Content-Type".into(), "text/event-stream".into()),
        ("Cache-Control".into(), "no-cache".into()),
    ];
    Reply::stream(200, headers, first.chain(rest).boxed())
}

fn missing_name() -> Reply {
    Reply::fail(400, "Missing artist name")
}

async fn route(req: &mut Req) -> Result<Reply, BodyError> {
    let path = req.path.clone();
    let post = req.is_post();
    let q = req.query.clone();
    let q = &q;
    if path.starts_with("/api/lastfm/") {
        return Ok(lastfm::handle(req).await);
    }
    if PROTECTED.contains(&path.as_str()) && !token_matches(req.header("x-riff-token")) {
        return Ok(Reply::fail(403, "forbidden"));
    }
    let name = js::trim(q.get("name"));
    Ok(match path.as_str() {
        "/api/default-settings" if !post => settings::defaults(),
        "/api/save-default-settings" if post => settings::save_defaults(&req.payload().await?),
        "/api/audio-output-info" if !post => Reply::ok(audio_output::info().await),
        "/api/check-playlist-unavailable" if post => radio::unavailable(req.payload().await?.at("tracks").items().to_vec()).await,
        "/api/devsize-memes" if !post => settings::memes(),
        "/api/translate" if post => translate::translate(&req.payload().await?).await,
        "/api/i18n-batch" if post => translate::batch(&req.payload().await?).await,
        "/api/state" if post => match serde_json::from_slice::<Value>(&req.bytes(request::MAX_BODY).await?) {
            Ok(state) => {
                let _ = STATES.send(event(&state));
                *lock(&STATE) = state;
                Reply::ok(json!({ "success": true }))
            }
            Err(_) => Reply::empty(400),
        },
        "/api/proxy-config" if post => settings::proxy(&req.payload().await?).await,
        "/api/proxy-test" if post => settings::proxy_test(&req.payload().await?).await,
        "/api/lyrics-stream" => state_stream(),
        "/api/download" => downloads::download(q).await,
        "/api/tmp-file" => downloads::tmp_file(q).await,
        "/api/encode" if post => downloads::encode_upload(req).await,
        "/api/brand-icon" => imports::brand_icon(q.get("name")).await,
        "/api/spotify-import" => spotify::import(q.get("url")).await,
        "/api/apple-import" => imports::apple(q.get("url")).await,
        "/api/yandex-import" => imports::yandex(q.get("url")).await,
        "/api/playlist-import" => imports::playlist(q.get("url")).await,
        "/api/tiktok-import" => {
            let payload = if post { req.payload().await? } else { Value::Null };
            imports::tiktok(&youtube::or_str(payload.at("url"), q.get("url"))).await
        }
        "/api/vk-import" if post => {
            let p = req.payload().await?;
            imports::vk(p.at("text").text(), p.at("url").text(), p.at("name").text()).await
        }
        "/api/vk-import" => imports::vk(q.get("text"), q.get("url"), "").await,
        "/api/track-cover" => {
            let cover = covers::cover_url(q.get("artist"), q.get("title")).await;
            Reply::ok(json!({ "success": !cover.is_empty(), "cover": cover }))
        }
        "/api/track-credits" => {
            let credits = covers::credits(q.get("artist"), q.get("title")).await;
            Reply::ok(json!({ "success": true, "credits": credits }))
        }
        "/api/albums/search" => albums::search(q).await,
        "/api/playlists/search" => albums::playlists(q).await,
        "/api/albums/tracks" | "/api/album" | "/api/album-tracks" => albums::tracks(q).await,
        "/api/hot" => pace::quiet(albums::hot(q)).await,
        "/api/spotify-auth-start" => spotify::start(q).await,
        "/api/spotify-callback" => spotify::callback(q).await,
        "/api/spotify-status" => spotify::status().await,
        "/api/spotify-logout" => spotify::logout().await,
        "/api/spotify-library" => spotify::library(q).await,
        "/api/search" => {
            let limit = q.int("limit").unwrap_or(12).max(0) as usize;
            let offset = q.int("offset").unwrap_or(0).max(0) as usize;
            let by_plays = q.or("sort", "relevance") == "plays";
            Reply::ok(search::search(q.get("q"), q.or("platform", "ytmusic"), limit, offset, by_plays).await)
        }
        "/api/vibe" if post => {
            let payload = req.payload().await?;
            Reply::ok(pace::quiet(discovery::vibe_reply(&payload)).await)
        },
        "/api/track-radio" if post => radio::track(&req.payload().await?).await,
        "/api/net-check" => Reply::ok(json!({ "online": youtube::online().await })),
        "/api/youtube-pace" => {
            if q.flag("resume") {
                youtube::resume_search();
            }
            Reply::ok(pace::status())
        }
        "/api/trending" => pace::quiet(charts::trending()).await,
        "/api/top-chart" => charts::top(q).await,
        "/api/community-playlists" => pace::quiet(community::handle(q)).await,
        "/api/community-playlist-tracks" => {
            Reply::ok(ytm::playlist_tracks(q.or("id", q.or("browseId", q.get("playlistId")))).await)
        }
        "/api/ytm-liked-songs" => liked::songs().await,
        "/api/youtube-account-info" => settings::account().await,
        "/api/yt-cookies-from-browser" if post => settings::browser_cookies().await,
        "/api/artist/meta" | "/api/artist/albums" | "/api/artist/similar" if name.is_empty() => missing_name(),
        "/api/artist/tracks" | "/api/artist" if name.is_empty() => missing_name(),
        "/api/artist/meta" => Reply::ok(json!({ "success": true, "meta": artist::meta(name).await })),
        "/api/artist/albums" => Reply::ok(json!({ "success": true, "albums": artist::albums(name).await })),
        "/api/artist/similar" => Reply::ok(json!({ "success": true, "artists": artist::similar(name).await })),
        "/api/artist/tracks" => {
            let info = artist::info(name, q.get("hintTrack")).await;
            let tracks = info.at("tracks").items().to_vec();
            Reply::ok(json!({ "success": true, "artist": info, "tracks": tracks }))
        }
        "/api/artist" => {
            Reply::ok(json!({ "success": true, "artist": artist::info(name, q.get("hintTrack")).await }))
        }
        "/api/prefetch" => {
            let (url, id) = (q.get("url").to_string(), q.get("id").to_string());
            let platform = q.or("platform", "ytmusic").to_string();
            tokio::spawn(async move { streams::prefetch(&url, &id, &platform).await });
            Reply::ok(json!({ "success": true }))
        }
        "/api/check-cache" => library::check(q),
        "/api/tools-status" | "/api/tools/status" => Reply::ok(tools::status()),
        "/api/tools-install" | "/api/tools/install" => {
            tools::ensure();
            Reply::ok(json!({ "started": true }))
        }
        "/api/tools-cancel" | "/api/tools/cancel" => {
            let mut status = tools::cancel();
            status["cancelled"] = json!(true);
            Reply::ok(status)
        }
        "/api/stream-info" => streams::info(q).await,
        "/api/local-track" => media::local_track(req).await,
        "/api/downloaded-track" => media::downloaded_track(req).await,
        "/api/library-add" if post => library::add(req).await?,
        "/api/library-update" if post => library::update(req).await?,
        "/api/library-remove" if post => library::remove(req).await?,
        "/api/library" => library::list(),
        "/api/library-file" => media::library_file(req).await,
        "/api/image-proxy" => library::image(q).await,
        "/api/local-thumbnail" => media::local_thumbnail(q).await,
        "/api/offline-library" => library::offline(),
        "/api/track-analysis" => library::analysis(req).await?,
        "/api/cache-track" if post => library::cache_track(&req.payload().await?).await,
        "/api/save-track-source" if post => library::save_source(&req.payload().await?),
        "/api/offline-delete" if post => library::delete_offline(q),
        "/api/clear-offline-library" if post => library::clear_offline(),
        "/api/cache-limit" if post => match serde_json::from_slice::<Value>(&req.bytes(4096).await?) {
            Ok(payload) => {
                let limit = store::set_cache_limit_gb(payload.at("limitGb"));
                store::enforce_lru();
                Reply::ok(json!({ "success": true, "limitGb": limit }))
            }
            Err(e) => Reply::fail(400, e.to_string()),
        },
        "/api/cache-limit" => Reply::ok(json!({ "success": true, "limitGb": store::cache_limit_gb() })),
        "/api/audio-proxy" => media::audio_proxy(req).await,
        "/api/save-custom-lyrics" if post => lyrics::save_custom(req).await?,
        "/api/save-fetched-lyrics" if post => lyrics::save_fetched(req).await?,
        "/api/lyrics-words" => lyrics::word_lines(q).await,
        "/api/clear-lyrics-cache" => lyrics::clear(q).await,
        "/api/lyrics-candidates" => lyrics::candidates(q).await,
        "/api/lyrics" => lyrics::handle(q).await,
        _ => Reply::new(404, "text/plain", "Not found"),
    })
}

async fn guarded(req: &mut Req) -> Reply {
    if !allowed(req) {
        return Reply::fail(403, "forbidden");
    }
    if req.method == Method::OPTIONS {
        return Reply::empty(204);
    }
    let path = req.path.clone();
    let work: BoxFuture<Result<Reply, BodyError>> = Box::pin(route(req));
    let done = if LONG_LIVED.contains(&path.as_str()) {
        Some(work.await)
    } else {
        tokio::time::timeout(Duration::from_secs(25), work).await.ok()
    };
    match done {
        Some(Ok(reply)) => reply,
        Some(Err(BodyError::TooLarge)) => Reply::fail(413, "payload too large"),
        Some(Err(BodyError::Broken)) => Reply::fail(400, "request aborted"),
        None => {
            logger::log("error", &format!("Watchdog 504: {path} did not respond in 25s"));
            Reply::fail(504, "server timeout")
        }
    }
}

fn send(reply: Reply) -> Sent {
    let body = match reply.body {
        Body::Full(bytes) => Full::new(bytes).map_err(|never| match never {}).boxed_unsync(),
        Body::Stream(chunks) => StreamBody::new(chunks.map_ok(Frame::data)).boxed_unsync(),
    };
    let mut builder = Response::builder()
        .status(reply.status)
        .header("Access-Control-Allow-Origin", "*")
        .header("Access-Control-Allow-Headers", "*")
        .header("Access-Control-Allow-Methods", "GET, POST, OPTIONS");
    for (name, value) in reply.headers {
        if !name.eq_ignore_ascii_case("access-control-allow-origin") {
            builder = builder.header(name, value);
        }
    }
    builder.body(body).unwrap_or_else(|_| {
        let mut res = Response::new(Full::new(Bytes::new()).map_err(|never| match never {}).boxed_unsync());
        *res.status_mut() = hyper::StatusCode::INTERNAL_SERVER_ERROR;
        res
    })
}

async fn serve(req: hyper::Request<Incoming>) -> Result<Sent, Infallible> {
    let (parts, body) = req.into_parts();
    let mut req = Req {
        method: parts.method,
        path: parts.uri.path().to_string(),
        query: Query::parse(parts.uri.query().unwrap_or("")),
        headers: parts.headers,
        body: Some(body.boxed()),
    };
    let path = req.path.clone();
    let job = tokio::spawn(async move { guarded(&mut req).await });
    let guard = AbortOnDrop(job);
    Ok(send(guard.finish().await.unwrap_or_else(|e| {
        logger::log("error", &format!("Request failed: {path} - {e}"));
        Reply::fail(500, "internal error")
    })))
}

struct AbortOnDrop(JoinHandle<Reply>);

impl AbortOnDrop {
    async fn finish(mut self) -> Result<Reply, tokio::task::JoinError> {
        (&mut self.0).await
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn accept(listener: TcpListener) {
    loop {
        let Ok((socket, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let _ = socket.set_nodelay(true);
        tokio::spawn(async move {
            let mut server = hyper::server::conn::http1::Builder::new();
            server.timer(TokioTimer::new());
            let _ = server.serve_connection(TokioIo::new(socket), service_fn(serve)).await;
        });
    }
}

async fn maintain() {
    loop {
        tokio::time::sleep(Duration::from_secs(300)).await;
        streams::trim_caches();
    }
}

pub async fn start(port: u16) -> std::io::Result<u16> {
    store::prepare_dirs();
    translate::prepare();
    let listener = match TcpListener::bind(("127.0.0.1", port)).await {
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            logger::log("warn", &format!("port {port} busy, using a free port"));
            TcpListener::bind(("127.0.0.1", 0)).await?
        }
        other => other?,
    };
    let port = listener.local_addr()?.port();
    ACTIVE_PORT.store(port, Ordering::Relaxed);
    logger::log("info", &format!("server listening on {port}"));
    lock(&RUNNING).extend([tokio::spawn(accept(listener)), tokio::spawn(maintain())]);
    tokio::spawn(youtube::visitor_data(false));
    tokio::spawn(soundcloud::client_id(false));
    tokio::task::spawn_blocking(store::prune_disk_cache);
    ytdlp::schedule_update(Duration::from_secs(4));
    discovery::warm();
    charts::warm();
    Ok(port)
}

pub fn stop() {
    lock(&RUNNING).drain(..).for_each(|job| job.abort());
}
