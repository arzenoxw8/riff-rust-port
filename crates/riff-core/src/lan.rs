use crate::cache::lock;
use crate::jre;
use crate::js::{self, Js};
use crate::net::Request;
use crate::{Emit, VERSION};
use bytes::Bytes;
use futures_util::future::join_all;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Method, Response};
use hyper_util::rt::TokioIo;
use indexmap::IndexMap;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::{BTreeSet, HashMap};
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const HTTP_PORT: u16 = 48321;
const UDP_PORT: u16 = 48322;
const MAX_BODY: usize = 20 * 1024 * 1024;
const DEVICE_TTL: i64 = 90_000;

static HOST: LazyLock<String> = LazyLock::new(|| gethostname::gethostname().to_string_lossy().into_owned());
static DEVICE_ID: LazyLock<String> = LazyLock::new(|| {
    let platform = if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    };
    let hash = Sha1::digest(format!("{}-{platform}-{arch}", *HOST));
    hash.iter().take(6).map(|b| format!("{b:02x}")).collect()
});
static EMIT: OnceLock<Emit> = OnceLock::new();
static DEVICES: LazyLock<Mutex<IndexMap<String, Value>>> = LazyLock::new(Default::default);
static WAITING: LazyLock<Mutex<HashMap<String, oneshot::Sender<Value>>>> = LazyLock::new(Default::default);
static PLAYBACK: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({ "queue": [], "queueIndex": -1, "updatedAt": 0 })));
static SOCKET: Mutex<Option<Arc<UdpSocket>>> = Mutex::new(None);
static JOBS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());
static LISTENING: Mutex<bool> = Mutex::new(false);

struct Interface {
    ip: Ipv4Addr,
    broadcast: Ipv4Addr,
}

fn interfaces() -> Vec<Interface> {
    let mut list: Vec<Interface> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) if !a.ip.is_link_local() => {
                Some(Interface { ip: a.ip, broadcast: Ipv4Addr::from(u32::from(a.ip) | !u32::from(a.netmask)) })
            }
            _ => None,
        })
        .collect();
    list.sort_by_key(|i| match i.ip.octets() {
        [192, 168, ..] => 0,
        [10, ..] => 1,
        [172, 16..=31, ..] => 2,
        _ => 3,
    });
    list
}

fn addresses() -> Vec<String> {
    interfaces().iter().map(|i| i.ip.to_string()).collect()
}

fn primary_ip() -> String {
    addresses().into_iter().next().unwrap_or_else(|| "127.0.0.1".into())
}

fn or<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if a.truthy() { a } else { b }
}

fn port_of(value: &Value) -> u16 {
    Some(value.number()).filter(|n| (1.0..65536.0).contains(n)).map_or(HTTP_PORT, |n| n as u16)
}

fn list_of(value: &Value) -> Value {
    if value.is_array() { value.clone() } else { json!([]) }
}

fn index_of(value: &Value, fallback: i64) -> Value {
    if value.is_number() { value.clone() } else { json!(fallback) }
}

fn estimated_time(state: &Value) -> f64 {
    let base = state.at("currentTime").number_or_zero();
    let updated = state.at("updatedAt").number_or_zero();
    if !state.at("isPlaying").truthy() || updated == 0.0 {
        return base;
    }
    let next = base + ((js::now_ms() as f64 - updated) / 1000.0).max(0.0);
    let length = state.at("track.duration").number_or_zero();
    if length > 0.0 { next.min(length) } else { next }
}

fn normalized(state: &Value) -> Value {
    json!({
        "track": or(state.at("track"), &Value::Null),
        "currentTime": js::num(state.at("currentTime").number_or_zero()),
        "isPlaying": state.at("isPlaying").truthy(),
        "queue": list_of(state.at("queue")),
        "queueIndex": index_of(state.at("queueIndex"), -1),
        "updatedAt": if state.at("updatedAt").number_or_zero() > 0.0 { state.at("updatedAt").clone() } else { json!(js::now_ms()) }
    })
}

fn parse_target(raw: &str) -> Option<(String, u16)> {
    let clean = jre!(r"^https?:\/\/", "i").replace(js::trim(raw), "");
    let clean = js::trim(clean.split('/').next()?).to_string();
    let (mut host, mut port) = (clean.as_str(), HTTP_PORT);
    if let Some((left, right)) = clean.rsplit_once(':').filter(|(l, _)| !l.is_empty()) {
        if let Some(p) = js::parse_int(right).filter(|p| (1..=65535).contains(p)) {
            host = left;
            port = p as u16;
        }
    }
    jre!("^[a-zA-Z0-9._-]+$").test(host).then(|| (host.to_string(), port))
}

fn target_of(payload: &Value) -> Option<(String, u16)> {
    let ip = payload.at("ip").string_or_empty();
    let port = payload.at("port");
    parse_target(&if port.truthy() { format!("{ip}:{}", port.string()) } else { ip })
}

fn upsert(info: &Value) -> Option<Value> {
    let ip = info.at("ip").string_or_empty();
    let port = port_of(info.at("port"));
    if ip.is_empty() || info.at("id").text() == *DEVICE_ID {
        return None;
    }
    if port == HTTP_PORT && (ip == "127.0.0.1" || addresses().contains(&ip)) {
        return None;
    }
    let key = format!("{ip}:{port}");
    let mut devices = lock(&DEVICES);
    let prev = devices.get(&key).cloned().unwrap_or(Value::Null);
    let pick = |keys: &[&str], old: &str, fallback: &str| {
        let value = or(info.first(keys), prev.at(old)).clone();
        if value.truthy() { value } else { json!(fallback) }
    };
    let device = json!({
        "id": pick(&["id"], "id", &key),
        "name": pick(&["name", "deviceName"], "name", &ip),
        "ip": ip,
        "port": port,
        "platform": pick(&["platform"], "platform", "mobile"),
        "version": pick(&["version"], "version", ""),
        "status": or(info.at("status"), &json!("online")),
        "nowPlaying": info.get("nowPlaying").unwrap_or_else(|| prev.at("nowPlaying")),
        "manual": info.at("manual").truthy() || prev.at("manual").truthy(),
        "lastSeen": js::now_ms()
    });
    devices.insert(key, device.clone());
    Some(device)
}

fn device_list() -> Value {
    let now = js::now_ms();
    let mut devices = lock(&DEVICES);
    devices.retain(|_, d| d.at("manual").truthy() || now - d.at("lastSeen").number_or_zero() as i64 <= DEVICE_TTL);
    let mut list: Vec<Value> = devices.values().cloned().collect();
    drop(devices);
    list.sort_by_key(|d| -(d.at("lastSeen").number_or_zero() as i64));
    for device in &mut list {
        if let Some(map) = device.as_object_mut() {
            map.shift_remove("manual");
        }
    }
    Value::Array(list)
}

async fn call(target: &(String, u16), path: &str, body: Option<&Value>, timeout_ms: u64) -> Result<Value, String> {
    let url = format!("http://{}:{}{path}", target.0, target.1);
    let req = match body {
        Some(body) => Request::post_json(url, body),
        None => Request::get(url),
    };
    let res = req.direct().header("Accept", "application/json").timeout(timeout_ms).send().await.map_err(|e| {
        if e.contains("timeout") { "Connection timed out".to_string() } else { e }
    })?;
    let (ok, status) = (res.ok(), res.status());
    let raw = res.limited(MAX_BODY).await.map_err(|_| "Response too large")?;
    let parsed: Option<Value> = if raw.is_empty() { Some(json!({})) } else { serde_json::from_slice(&raw).ok() };
    match parsed {
        Some(data) if ok => Ok(data),
        data => Err(data
            .map(|d| d.at("error").string_or_empty())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| format!("HTTP {status}"))),
    }
}

fn identity() -> Value {
    json!({ "id": *DEVICE_ID, "deviceName": *HOST, "platform": "desktop" })
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Value::Object(extra)) = (base.as_object_mut(), extra) {
        base.extend(extra);
    }
    base
}

fn hello(kind: &str) -> Vec<u8> {
    let head = json!({ "type": kind, "app": "riff", "name": *HOST, "version": VERSION, "port": HTTP_PORT });
    with(head, identity()).to_string().into_bytes()
}

async fn broadcast() {
    let Some(socket) = lock(&SOCKET).clone() else { return };
    let mut targets = BTreeSet::from([Ipv4Addr::BROADCAST]);
    targets.extend(interfaces().iter().map(|i| i.broadcast));
    let message = hello("RIFF_SYNC_DISCOVER");
    for target in targets {
        let _ = socket.send_to(&message, (target, UDP_PORT)).await;
    }
}

async fn heard(socket: &UdpSocket, raw: &[u8], from: SocketAddr) {
    let text = String::from_utf8_lossy(raw);
    let text = js::trim(&text);
    let message = if text == "RIFF_SYNC_DISCOVER" || text == "RIFF_SYNC_HELLO" {
        json!({ "type": text, "app": "riff" })
    } else {
        serde_json::from_str::<Value>(text).unwrap_or(Value::Null)
    };
    let app = message.at("app");
    if !message.is_object() || (app.truthy() && app.text() != "riff") || message.at("id").text() == *DEVICE_ID {
        return;
    }
    let ip = from.ip().to_string();
    let kind = message.at("type").text();
    if (addresses().contains(&ip) && port_of(message.at("port")) == HTTP_PORT) || !kind.starts_with("RIFF_SYNC_") {
        return;
    }
    if kind == "RIFF_SYNC_DISCOVER" || kind == "RIFF_SYNC_HELLO" {
        let mut info = message.clone();
        info["ip"] = json!(ip);
        info["status"] = json!("online");
        if let Some(map) = info.as_object_mut() {
            map.shift_remove("nowPlaying");
            map.shift_remove("manual");
            if !map.get("id").is_some_and(Js::truthy) {
                map.insert("id".into(), json!(ip));
            }
        }
        upsert(&info);
    }
    if kind == "RIFF_SYNC_DISCOVER" {
        let _ = socket.send_to(&hello("RIFF_SYNC_HELLO"), from).await;
    }
}

async fn discover(socket: Arc<UdpSocket>) {
    let mut buffer = vec![0; 65_535];
    loop {
        match socket.recv_from(&mut buffer).await {
            Ok((size, from)) => heard(&socket, &buffer[..size], from).await,
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

async fn open_socket() {
    if lock(&SOCKET).is_some() {
        return;
    }
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, UDP_PORT)).await else { return };
    let _ = socket.set_broadcast(true);
    let socket = Arc::new(socket);
    *lock(&SOCKET) = Some(socket.clone());
    lock(&JOBS).push(tokio::spawn(discover(socket)));
    broadcast().await;
}

fn ask(channel: &str, prefix: &str, mut payload: Value) -> Option<(String, oneshot::Receiver<Value>)> {
    let emit = EMIT.get()?;
    let id = format!("{prefix}_{}_{}", js::to_base36(js::now_ms() as u64), js::random_base36(5));
    let (tx, rx) = oneshot::channel();
    lock(&WAITING).insert(id.clone(), tx);
    payload["requestId"] = json!(id);
    emit(channel, payload);
    Some((id, rx))
}

async fn live_state() -> Value {
    let known = lock(&PLAYBACK).clone();
    let mut fallback = normalized(&known);
    fallback["currentTime"] = js::num(estimated_time(&known));
    let Some((id, reply)) = ask("lanSync:stateRequest", "st", json!({})) else { return fallback };
    let reply = tokio::time::timeout(Duration::from_millis(450), reply).await;
    lock(&WAITING).remove(&id);
    match reply {
        Ok(Ok(state)) if state.is_object() => {
            let state = normalized(&state);
            *lock(&PLAYBACK) = state.clone();
            state
        }
        _ => fallback,
    }
}

async fn renderer_merge(body: &Value, ip: &str) -> Result<Value, String> {
    let request = json!({
        "favorites": list_of(body.at("favorites")),
        "playlists": list_of(body.at("playlists")),
        "sourceDevice": {
            "id": body.at("id").string_or_empty(),
            "name": body.first(&["deviceName", "name"]).string_or_empty(),
            "ip": ip,
            "port": port_of(body.at("port")),
            "platform": or(body.at("platform"), &json!("mobile"))
        }
    });
    let (id, reply) = ask("lanSync:mergeRequest", "mg", request).ok_or("Desktop window unavailable")?;
    let reply = tokio::time::timeout(Duration::from_secs(12), reply).await;
    lock(&WAITING).remove(&id);
    match reply {
        Ok(Ok(result)) if result.is_object() => Ok(result),
        Ok(_) => Err("Invalid merge response".into()),
        Err(_) => Err("Merge request timed out".into()),
    }
}

fn merged(result: &Value) -> Value {
    json!({
        "ok": true,
        "favorites": list_of(result.at("favorites")),
        "playlists": list_of(result.at("playlists")),
        "addedTracks": js::num(result.at("addedTracks").number_or_zero()),
        "addedPlaylists": js::num(result.at("addedPlaylists").number_or_zero())
    })
}

async fn body_of(body: Incoming) -> Result<Value, String> {
    let raw = Limited::new(body, MAX_BODY).collect().await.map_err(|_| "Payload too large")?.to_bytes();
    let text = String::from_utf8_lossy(&raw);
    if js::trim(&text).is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&text).map_err(|_| "Invalid JSON payload".into())
}

fn sender(body: &Value, from: IpAddr) -> String {
    let given = js::trim(body.at("ip").text());
    let ip = if given.is_empty() { from.to_canonical().to_string() } else { given.to_string() };
    upsert(&json!({
        "id": or(body.at("id"), &json!(ip)),
        "name": or(body.first(&["deviceName", "name"]), &json!(ip)),
        "ip": ip,
        "port": port_of(body.at("port")),
        "platform": or(body.at("platform"), &json!("mobile"))
    }));
    ip
}

fn failed(e: impl Into<String>) -> Value {
    json!({ "ok": false, "error": e.into() })
}

async fn answer(method: Method, path: &str, body: Incoming, from: IpAddr) -> (u16, Value) {
    match (method, path) {
        (Method::GET, "/riff-sync/ping") => {
            let state = lock(&PLAYBACK).clone();
            let track = state.at("track");
            let playing = track.truthy().then(|| {
                json!({
                    "id": track.at("id").string_or_empty(),
                    "title": track.at("title").string_or_empty(),
                    "artist": track.at("artist").string_or_empty(),
                    "thumbnail": track.first(&["thumbnail", "cover"]).string_or_empty(),
                    "isPlaying": state.at("isPlaying").truthy(),
                    "currentTime": js::num(estimated_time(&state))
                })
            });
            let about = json!({ "version": VERSION, "ip": primary_ip(), "port": HTTP_PORT, "nowPlaying": playing });
            (200, with(with(json!({ "app": "riff" }), identity()), about))
        }
        (Method::GET, "/riff-sync/state") => {
            (200, with(with(json!({ "app": "riff" }), identity()), live_state().await))
        }
        (Method::POST, "/riff-sync/handoff") => match body_of(body).await {
            Ok(body) => {
                let ip = sender(&body, from);
                if body.at("track").truthy() {
                    let mut state = body.clone();
                    state["isPlaying"] = json!(*body.at("isPlaying") != Value::Bool(false));
                    if !body.at("queue").is_array() {
                        state["queue"] = json!([body.at("track")]);
                    }
                    state["queueIndex"] = index_of(body.at("queueIndex"), 0);
                    state["updatedAt"] = json!(js::now_ms());
                    *lock(&PLAYBACK) = normalized(&state);
                }
                if let Some(emit) = EMIT.get() {
                    emit("lanSync:remoteHandoff", with(body.clone(), json!({ "ip": ip, "port": port_of(body.at("port")) })));
                }
                (200, with(json!({ "ok": true }), identity()))
            }
            Err(e) => (400, failed(e)),
        },
        (Method::POST, "/riff-sync/merge-account") => {
            let result = async {
                let body = body_of(body).await?;
                let ip = sender(&body, from);
                renderer_merge(&body, &ip).await
            };
            match result.await {
                Ok(result) => (200, merged(&result)),
                Err(e) => (500, failed(e)),
            }
        }
        (Method::OPTIONS, _) => (204, Value::Null),
        _ => (404, failed("Not found")),
    }
}

async fn listen(listener: TcpListener) {
    loop {
        let Ok((socket, from)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let service = service_fn(move |req: hyper::Request<Incoming>| async move {
            let (parts, body) = req.into_parts();
            let (status, data) = answer(parts.method, parts.uri.path(), body, from.ip()).await;
            let text = if data.is_null() { String::new() } else { data.to_string() };
            let mut res = Response::new(Full::new(Bytes::from(text)));
            *res.status_mut() = hyper::StatusCode::from_u16(status).unwrap_or_default();
            let headers = res.headers_mut();
            headers.insert("Cache-Control", hyper::header::HeaderValue::from_static("no-store"));
            headers.insert("Content-Type", hyper::header::HeaderValue::from_static("application/json; charset=utf-8"));
            Ok::<_, Infallible>(res)
        });
        tokio::spawn(async move {
            let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(socket), service).await;
        });
    }
}

pub async fn start(emit: Emit) {
    let _ = EMIT.set(emit);
    if let Ok(listener) = TcpListener::bind((Ipv4Addr::UNSPECIFIED, HTTP_PORT)).await {
        *lock(&LISTENING) = true;
        lock(&JOBS).push(tokio::spawn(listen(listener)));
    }
    open_socket().await;
}

pub fn stop() {
    lock(&JOBS).drain(..).for_each(|job| job.abort());
    *lock(&SOCKET) = None;
    *lock(&LISTENING) = false;
}

async fn ping(target: &(String, u16), manual: bool) -> Result<Option<Value>, String> {
    let mut data = call(target, "/riff-sync/ping", None, 3000).await?;
    if data.at("app").text() != "riff" {
        return Err("Not a Riff device".into());
    }
    if !data.at("port").truthy() {
        data["port"] = json!(target.1);
    }
    data["name"] = or(data.first(&["deviceName", "name"]), &json!(target.0)).clone();
    let playing = data.at("nowPlaying").clone();
    Ok(upsert(&with(data, json!({ "ip": target.0, "status": "online", "nowPlaying": playing, "manual": manual }))))
}

fn known() -> Vec<(String, (String, u16), Value)> {
    let devices = lock(&DEVICES);
    devices.iter().map(|(k, d)| (k.clone(), (d.at("ip").string(), port_of(d.at("port"))), d.clone())).collect()
}

pub fn info() -> Value {
    json!({
        "id": *DEVICE_ID,
        "name": *HOST,
        "ip": primary_ip(),
        "ips": addresses(),
        "port": HTTP_PORT,
        "udpPort": UDP_PORT,
        "running": *lock(&LISTENING),
        "devices": device_list()
    })
}

pub async fn scan() -> Value {
    open_socket().await;
    broadcast().await;
    let refresh = known().into_iter().map(|(key, target, device)| async move {
        let manual = device.at("manual").truthy();
        if ping(&target, manual).await.is_err() {
            let mut devices = lock(&DEVICES);
            if manual {
                if let Some(d) = devices.get_mut(&key) {
                    d["status"] = json!("offline");
                }
            } else {
                devices.shift_remove(&key);
            }
        }
    });
    tokio::join!(
        join_all(refresh),
        tokio::time::sleep(Duration::from_millis(1100)),
        async {
            tokio::time::sleep(Duration::from_millis(420)).await;
            broadcast().await;
        }
    );
    let fresh = known().into_iter().filter(|(_, _, d)| !d.at("nowPlaying").truthy() && d.at("status").text() == "online");
    join_all(fresh.map(|(_, target, d)| async move { ping(&target, d.at("manual").truthy()).await })).await;
    json!({ "ok": true, "localIp": primary_ip(), "port": HTTP_PORT, "devices": device_list() })
}

pub async fn connect(raw: &str) -> Value {
    let Some(target) = parse_target(raw) else { return failed("Invalid IP address") };
    match ping(&target, true).await {
        Ok(Some(device)) => json!({ "ok": true, "device": device, "devices": device_list() }),
        Ok(None) => failed("Cannot connect to this device"),
        Err(e) => failed(e),
    }
}

pub async fn handoff(p: &Value) -> Value {
    let Some(target) = target_of(p) else { return failed("Invalid target device") };
    let body = with(identity(), json!({
        "ip": primary_ip(),
        "port": HTTP_PORT,
        "track": or(p.at("track"), &Value::Null),
        "currentTime": js::num(p.at("currentTime").number_or_zero()),
        "isPlaying": *p.at("isPlaying") != Value::Bool(false),
        "queue": list_of(p.at("queue")),
        "queueIndex": index_of(p.at("queueIndex"), 0),
        "action": or(p.at("action"), &json!("handoff")),
        "updatedAt": js::now_ms()
    }));
    match call(&target, "/riff-sync/handoff", Some(&body), 6000).await {
        Ok(data) => json!({ "ok": true, "data": data }),
        Err(e) => failed(e),
    }
}

pub async fn pull(p: &Value) -> Value {
    let Some(target) = target_of(p) else { return failed("Invalid target device") };
    match call(&target, "/riff-sync/state", None, 5000).await {
        Ok(state) => json!({ "ok": true, "state": state }),
        Err(e) => failed(e),
    }
}

pub async fn merge(p: &Value) -> Value {
    let Some(target) = target_of(p) else { return failed("Invalid target device") };
    let body = with(identity(), json!({
        "ip": primary_ip(),
        "port": HTTP_PORT,
        "favorites": list_of(p.at("favorites")),
        "playlists": list_of(p.at("playlists"))
    }));
    match call(&target, "/riff-sync/merge-account", Some(&body), 15_000).await {
        Ok(result) => merged(&result),
        Err(e) => failed(e),
    }
}

pub fn set_playback(state: &Value) {
    if state.is_object() {
        *lock(&PLAYBACK) = normalized(state);
    }
}

pub fn reply(payload: &Value, key: &str) {
    let waiting = lock(&WAITING).remove(payload.at("requestId").text());
    if let Some(waiting) = waiting {
        let _ = waiting.send(payload.at(key).clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        assert_eq!(parse_target("http://192.168.1.5:5000/x"), Some(("192.168.1.5".into(), 5000)));
        assert_eq!(parse_target(" phone.local "), Some(("phone.local".into(), HTTP_PORT)));
        assert_eq!(parse_target("bad host"), None);
        assert_eq!(parse_target(""), None);
    }

    #[test]
    fn time_is_estimated_only_while_playing() {
        let past = js::now_ms() - 5000;
        let state = json!({ "currentTime": 10, "isPlaying": true, "updatedAt": past, "track": { "duration": 12 } });
        assert_eq!(estimated_time(&state), 12.0);
        let paused = json!({ "currentTime": 10, "isPlaying": false, "updatedAt": past });
        assert_eq!(estimated_time(&paused), 10.0);
    }

    #[test]
    fn own_device_is_ignored() {
        assert!(upsert(&json!({ "ip": "10.99.99.9", "id": *DEVICE_ID })).is_none());
        let found = upsert(&json!({ "ip": "10.99.99.9", "port": 7000, "name": "phone" })).unwrap();
        assert_eq!(found.at("platform"), &json!("mobile"));
    }
}
