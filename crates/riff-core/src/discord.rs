use crate::cache::lock;
use crate::jre;
use crate::js::{self, Js};
use crate::logger;
use serde_json::{json, Value};
use std::io;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::{sleep, timeout};

const CLIENT_ID: &str = "1520100510877749358";
const FALLBACK_COVER: &str = "https://raw.githubusercontent.com/rootscripts/riff/bcb9f99441569741b239965b61a882c4ec2b14a3/github/readme/Frame%2024.png";
const SOUNDCLOUD_ICON: &str = "https://cdn-icons-png.flaticon.com/512/145/145809.png";
const YTMUSIC_ICON: &str = "https://thumb.wikimedia.org/wikipedia/commons/thumb/6/6a/Youtube_Music_icon.svg/1280px-Youtube_Music_icon.svg.png?utm_source=commons.wikimedia.org&utm_campaign=index&utm_content=thumbnail";
const YOUTUBE_ICON: &str = "https://thumb.wikimedia.org/wikipedia/commons/thumb/8/8f/YouTube_social_white_circle_%282024%29.svg/3840px-YouTube_social_white_circle_%282024%29.svg.png?utm_source=commons.wikimedia.org&utm_campaign=index&utm_content=thumbnail";

#[derive(Default)]
struct State {
    enabled: bool,
    connected: bool,
    track: Option<Value>,
}

enum Event {
    Changed,
    Reconnect,
}

static STATE: Mutex<State> = Mutex::new(State { enabled: false, connected: false, track: None });
static EVENTS: LazyLock<UnboundedSender<Event>> = LazyLock::new(|| {
    let (tx, rx) = unbounded_channel();
    tokio::spawn(run(rx));
    tx
});

pub fn update(track: Value) {
    if track.truthy() {
        lock(&STATE).track = Some(track);
        let _ = EVENTS.send(Event::Changed);
    }
}

pub fn clear() {
    lock(&STATE).track = None;
    let _ = EVENTS.send(Event::Changed);
}

pub fn set_enabled(on: bool) {
    lock(&STATE).enabled = on;
    let _ = EVENTS.send(Event::Changed);
}

pub fn enabled() -> bool {
    lock(&STATE).enabled
}

pub fn connected() -> bool {
    lock(&STATE).connected
}

pub fn reconnect() -> bool {
    let on = enabled();
    if on {
        let _ = EVENTS.send(Event::Reconnect);
    }
    on
}

async fn run(mut events: UnboundedReceiver<Event>) {
    let mut delay = 15;
    let mut last_error = String::new();
    loop {
        if !enabled() {
            if events.recv().await.is_none() {
                return;
            }
            delay = 15;
            last_error.clear();
            continue;
        }
        match connect().await {
            Ok((user, socket)) => {
                delay = 15;
                last_error.clear();
                logger::log("info", &format!("[Discord RPC] Connected as {user}"));
                lock(&STATE).connected = true;
                let again = present(socket, &mut events).await;
                lock(&STATE).connected = false;
                if again {
                    continue;
                }
            }
            Err(e) if e.to_string() != last_error => {
                last_error = e.to_string();
                logger::log("warn", &format!("[Discord RPC] Login failed: {last_error}"));
            }
            Err(_) => {}
        }
        let wait = sleep(Duration::from_secs(delay));
        delay = (delay * 2).min(60);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                () = &mut wait => break,
                event = events.recv() => match event {
                    None => return,
                    Some(Event::Reconnect) => { delay = 15; break }
                    Some(Event::Changed) if !enabled() => break,
                    Some(Event::Changed) => {}
                }
            }
        }
    }
}

#[cfg(unix)]
type Socket = tokio::net::UnixStream;
#[cfg(windows)]
type Socket = tokio::net::windows::named_pipe::NamedPipeClient;

#[cfg(unix)]
async fn open(index: usize) -> io::Result<Socket> {
    let base = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    let base = base.unwrap_or_else(|| "/tmp".into());
    Socket::connect(format!("{}/discord-ipc-{index}", base.trim_end_matches('/'))).await
}

#[cfg(windows)]
async fn open(index: usize) -> io::Result<Socket> {
    tokio::net::windows::named_pipe::ClientOptions::new().open(format!(r"\\?\pipe\discord-ipc-{index}"))
}

async fn write(socket: &mut (impl AsyncWrite + Unpin), op: u32, body: &Value) -> io::Result<()> {
    let body = body.to_string();
    let mut frame = Vec::with_capacity(body.len() + 8);
    frame.extend(op.to_le_bytes());
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(body.as_bytes());
    socket.write_all(&frame).await
}

async fn read(socket: &mut (impl AsyncRead + Unpin)) -> io::Result<(u32, Value)> {
    let op = socket.read_u32_le().await?;
    let length = socket.read_u32_le().await?;
    if length > 1 << 20 {
        return Err(io::Error::other("frame too large"));
    }
    let mut body = vec![0; length as usize];
    socket.read_exact(&mut body).await?;
    Ok((op, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

async fn connect() -> io::Result<(String, Socket)> {
    for index in 0..10 {
        let Ok(mut socket) = open(index).await else { continue };
        write(&mut socket, 0, &json!({ "v": 1, "client_id": CLIENT_ID })).await?;
        let (op, hello) = timeout(Duration::from_secs(10), read(&mut socket)).await.map_err(|_| io::Error::other("RPC_CONNECTION_TIMEOUT"))??;
        if op == 2 || hello.at("evt").text() != "READY" {
            return Err(io::Error::other(js::slice(&hello.at("message").string(), 0, 200)));
        }
        let user = hello.at("data.user.username").text();
        return Ok((if user.is_empty() { "unknown".into() } else { user.to_string() }, socket));
    }
    Err(io::Error::other("Could not connect"))
}

fn command(activity: Option<&Value>) -> Value {
    let mut args = json!({ "pid": std::process::id() });
    if let Some(activity) = activity {
        args["activity"] = activity.clone();
    }
    json!({ "cmd": "SET_ACTIVITY", "args": args, "nonce": js::random_base36(20) })
}

async fn present(socket: Socket, events: &mut UnboundedReceiver<Event>) -> bool {
    let (mut input, mut output) = tokio::io::split(socket);
    let (frames, mut incoming) = unbounded_channel();
    let reader = tokio::spawn(async move {
        while let Ok(frame) = read(&mut input).await {
            if frames.send(frame).is_err() {
                break;
            }
        }
    });
    let mut again = false;
    let mut shown = false;
    let mut plain: Option<(String, Value)> = None;
    let mut pending = true;
    loop {
        if std::mem::take(&mut pending) {
            let track = lock(&STATE).track.clone();
            let message = match &track {
                Some(track) => {
                    let base = activity(track);
                    let mut rich = base.clone();
                    if *track.at("artistInStatus") != Value::Bool(false) {
                        rich["status_display_type"] = json!(1);
                    }
                    let message = command(Some(&rich));
                    plain = (rich != base).then(|| (message.at("nonce").string(), base));
                    Some(message)
                }
                None => shown.then(|| command(None)),
            };
            shown = track.is_some();
            if let Some(message) = message {
                if write(&mut output, 1, &message).await.is_err() {
                    break;
                }
            }
        }
        tokio::select! {
            event = events.recv() => match event {
                Some(Event::Changed) if enabled() => pending = true,
                Some(Event::Reconnect) => { again = true; break }
                _ => { again = true; break }
            },
            frame = incoming.recv() => match frame {
                None | Some((2, _)) => break,
                Some((3, ping)) => { let _ = write(&mut output, 4, &ping).await; }
                Some((_, reply)) if reply.at("evt").text() == "ERROR" => {
                    let retry = plain.take().filter(|(nonce, _)| reply.at("nonce").text() == nonce);
                    if let Some((_, base)) = retry {
                        let _ = write(&mut output, 1, &command(Some(&base))).await;
                    } else {
                        logger::log("warn", &format!("[Discord RPC] SET_ACTIVITY error: {}", reply.at("data.message").text()));
                    }
                }
                Some(_) => {}
            }
        }
    }
    if again {
        let _ = write(&mut output, 1, &command(None)).await;
        let _ = write(&mut output, 2, &json!({})).await;
    }
    let _ = output.shutdown().await;
    reader.abort();
    again
}

fn source_icon(track: &Value) -> Option<(&'static str, &'static str)> {
    if *track.at("showSourceIcon") == Value::Bool(false) || track.at("isLocal").truthy() {
        return None;
    }
    let source = js::trim(&track.first(&["source", "platform"]).text().to_lowercase()).to_string();
    let url = track.first(&["trackUrl", "streamUrl", "url"]).text().to_lowercase();
    match source.as_str() {
        "local" => None,
        "soundcloud" | "sc" => Some((SOUNDCLOUD_ICON, "SoundCloud")),
        _ if url.contains("soundcloud.com") => Some((SOUNDCLOUD_ICON, "SoundCloud")),
        "ytmusic" | "youtube_music" | "youtubemusic" | "ytm" => Some((YTMUSIC_ICON, "YouTube Music")),
        _ if url.contains("music.youtube.com") => Some((YTMUSIC_ICON, "YouTube Music")),
        "youtube" | "yt" => Some((YOUTUBE_ICON, "YouTube")),
        _ if url.contains("youtube.com") || url.contains("youtu.be") => Some((YOUTUBE_ICON, "YouTube")),
        _ => None,
    }
}

fn cover(track: &Value) -> String {
    let source = track.first(&["source", "platform"]).text().to_lowercase();
    let url = track.first(&["trackUrl", "streamUrl", "url"]).text().to_lowercase();
    let url = js::trim(&url);
    let local = js::trim(&source) == "local"
        || track.at("isLocal").truthy()
        || track.at("id").string().to_lowercase().starts_with("local_")
        || url.starts_with("file://")
        || url.contains("/api/local-file")
        || url.contains("/api/local-track");
    let image = js::trim(track.first(&["largeImageKey", "thumbnail", "cover"]).text());
    let private = jre!(r"^https?:\/\/(?:127\.0\.0\.1|localhost|0\.0\.0\.0|\[::1\])(?::\d+)?(?:\/|$)|github\.com\/[^/]+\/[^/]+\/blob\/|file:\/\/|\/assets\/|local\.png", "i");
    if local || !jre!(r"^https?:\/\/", "i").test(image) || private.test(image) {
        FALLBACK_COVER.into()
    } else {
        image.into()
    }
}

fn field(text: &str) -> String {
    let mut out = js::slice(text, 0, 128);
    while js::len(&out) < 2 {
        out.push(' ');
    }
    out
}

fn activity(track: &Value) -> Value {
    let named = |key: &str, fallback: &str| {
        let text = track.at(key).string_or_empty();
        if text.is_empty() { fallback.to_string() } else { text }
    };
    let started = track.at("startTimestamp");
    let start = if started.truthy() { started.number() } else { (js::now_ms() / 1000) as f64 };
    let artist = named("artist", "Unknown Artist");
    let plain_artist = *track.at("artistInStatus") != Value::Bool(false);
    let mut assets = json!({ "large_image": cover(track) });
    if let Some((image, text)) = source_icon(track) {
        assets["small_image"] = json!(image);
        assets["small_text"] = json!(text);
    }
    let mut timestamps = json!({ "start": js::num(start) });
    let duration = track.at("duration").number_or_zero();
    if duration > 0.0 {
        timestamps["end"] = js::num(start + duration.floor());
    }
    let mut buttons = Vec::new();
    let url = track.at("url").text();
    if url.starts_with("https://") && js::len(url) <= 512 {
        buttons.push(json!({ "label": "Listen on Riff", "url": url }));
    }
    buttons.push(json!({ "label": "Download Riff", "url": "https://riff.hs.vc" }));
    json!({
        "type": 2,
        "details": field(&named("title", "Unknown Track")),
        "state": field(&if plain_artist { artist } else { format!("by {artist}") }),
        "timestamps": timestamps,
        "assets": assets,
        "instance": false,
        "buttons": buttons
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn activity_fields() {
        let a = activity(&json!({ "title": "x", "artist": "A", "duration": 10.7, "startTimestamp": 100, "url": "https://www.youtube.com/watch?v=1", "thumbnail": "http://127.0.0.1:1/x" }));
        assert_eq!(a.at("details"), &json!("x "));
        assert_eq!(a.at("timestamps"), &json!({ "start": 100, "end": 110 }));
        assert_eq!(a.at("assets.large_image"), &json!(FALLBACK_COVER));
        assert_eq!(a.at("assets.small_text"), &json!("YouTube"));
        assert_eq!(a.at("buttons").items().len(), 2);
        let by = activity(&json!({ "artistInStatus": false, "isLocal": true }));
        assert_eq!(by.at("state"), &json!("by Unknown Artist"));
        assert!(by.at("assets.small_text").is_null());
    }

    #[tokio::test]
    async fn frames_round_trip() {
        let (mut a, mut b) = tokio::io::duplex(4096);
        write(&mut a, 1, &json!({ "é": 1 })).await.unwrap();
        assert_eq!(read(&mut b).await.unwrap(), (1, json!({ "é": 1 })));
    }
}
