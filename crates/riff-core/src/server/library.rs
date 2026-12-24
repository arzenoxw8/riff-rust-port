use super::reply::Reply;
use super::request::{trimmed, BodyError, Query, Req};
use super::store::{self, find_cached, find_cached_by_meta, meta_cache_id, meta_of, save_track_meta, sha1_hex, with_library, with_meta};
use super::text::clean_id;
use super::youtube::or_str;
use super::{active_port, covers, streams};
use crate::cache::Cache;
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::Request;
use crate::paths::{CACHE_DIR, LIBRARY_DIR, THUMBNAILS_DIR};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

static DEAD_HOSTS: LazyLock<Cache<()>> = LazyLock::new(|| Cache::new(500));
static GONE: LazyLock<Cache<()>> = LazyLock::new(|| Cache::new(2000));

fn done() -> Reply {
    Reply::ok(json!({ "success": true }))
}

macro_rules! body {
    ($req:expr) => {
        match $req.strict_payload().await? {
            Ok(payload) => payload,
            Err(e) => return Ok(Reply::fail(400, e)),
        }
    };
}

pub async fn add(req: &mut Req) -> Result<Reply, BodyError> {
    let payload = body!(req);
    let mut count = 0;
    with_library(|library| {
        for item in payload.at("items").items() {
            let (id, file) = (item.at("id").string_or_empty(), item.at("file").text());
            if id.is_empty()
                || !jre!(r"^local_[a-f0-9]{12}\.[a-z0-9]+$").test(file)
                || !LIBRARY_DIR.join(file).exists()
            {
                continue;
            }
            let raw = trimmed(item.at("name"));
            let clean = jre!(r"^\d+(?:[.\s-]+)\s*").replace(&raw, "");
            let clean = [js::trim(&clean), &raw, "Untitled"].into_iter().find(|s| !s.is_empty()).unwrap_or("");
            let (artist, title) = clean.split_once(" - ").unwrap_or(("", clean));
            let pick = |s: &str, f: &str| or_str(&json!(js::trim(s)), f);
            let ext = file.rsplit('.').next().unwrap_or("").to_lowercase();
            let entry = json!({
                "id": id,
                "file": file,
                "ext": or_str(item.at("ext"), ext),
                "title": pick(title, clean),
                "artist": pick(artist, "Unknown artist"),
                "duration": 0,
                "addedAt": js::now_ms()
            });
            library.insert(id, entry);
            count += 1;
        }
        ((), true)
    });
    Ok(Reply::ok(json!({ "success": true, "count": count })))
}

pub async fn update(req: &mut Req) -> Result<Reply, BodyError> {
    let payload = body!(req);
    if let Some(duration) = payload.at("duration").as_f64() {
        with_library(|library| {
            let entry = library.get_mut(payload.at("id").text()).and_then(Value::as_object_mut);
            let known = entry.is_some();
            if let Some(entry) = entry {
                entry.insert("duration".into(), js::num(duration));
            }
            ((), known)
        });
    }
    Ok(done())
}

fn drop_item(library: &mut Map<String, Value>, id: &str) -> bool {
    let Some(item) = library.shift_remove(id) else { return false };
    let file = item.at("file").text();
    if !file.is_empty() && !file.contains(['/', '\\']) {
        let _ = fs::remove_file(LIBRARY_DIR.join(file));
    }
    true
}

pub async fn remove(req: &mut Req) -> Result<Reply, BodyError> {
    let payload = body!(req);
    let single = or_str(payload.at("id"), req.query.get("id"));
    with_library(|library| {
        if payload.at("clearAll").truthy() {
            clear_dir(&LIBRARY_DIR, |_| true);
            library.clear();
            return ((), true);
        }
        if let Some(ids) = payload.at("ids").as_array() {
            let mut any = false;
            for id in ids {
                any |= drop_item(library, id.text());
            }
            return ((), any);
        }
        ((), drop_item(library, &single))
    });
    Ok(done())
}

pub fn list() -> Reply {
    let mut items: Vec<Value> = with_library(|library| (library.values().cloned().collect(), false));
    items.sort_by(|a, b| b.at("addedAt").number_or_zero().total_cmp(&a.at("addedAt").number_or_zero()));
    let rows = items.iter().map(|i| {
        json!({
            "id": i.at("id"),
            "platform": "local",
            "title": i.at("title"),
            "artist": i.at("artist"),
            "duration": js::num(i.at("duration").number_or_zero()),
            "thumbnail": ""
        })
    });
    Reply::ok(rows.collect())
}

fn clear_dir(dir: &Path, wanted: impl Fn(&str) -> bool) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if wanted(&entry.file_name().to_string_lossy()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn is_track(name: &str) -> bool {
    jre!(r"\.(opus|webm|m4a|mp3)$", "i").test(name)
}

pub fn offline() -> Reply {
    let mut tracks = Vec::new();
    let mut total = 0;
    for entry in fs::read_dir(&*CACHE_DIR).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(stat) = entry.metadata() else { continue };
        if !is_track(&name) || name.contains(".temp.") {
            continue;
        }
        let id = &name[..name.rfind('.').unwrap_or(name.len())];
        let meta = meta_of(id);
        total += stat.len();
        let thumb = meta.at("thumbnail").string_or_empty();
        let local = if THUMBNAILS_DIR.join(format!("{id}.jpg")).exists() {
            format!("http://127.0.0.1:{}/api/local-thumbnail?id={id}", active_port())
        } else {
            thumb.clone()
        };
        let played = Some(meta.at("lastPlayed")).filter(|v| v.truthy()).cloned();
        tracks.push(json!({
            "id": or_str(meta.at("id"), id),
            "cleanId": id,
            "title": or_str(meta.at("title"), id),
            "artist": or_str(meta.at("artist"), "Unknown artist"),
            "duration": js::num(meta.at("duration").number_or_zero()),
            "thumbnail": thumb,
            "localThumbnail": local,
            "platform": or_str(meta.at("platform"), "youtube"),
            "fileSize": stat.len(),
            "lastPlayed": played.unwrap_or_else(|| js::num(store::mtime_ms(&stat))),
            "analysis": meta.at("analysis")
        }));
    }
    Reply::ok(json!({ "success": true, "count": tracks.len(), "totalBytes": total, "tracks": tracks }))
}

pub async fn analysis(req: &mut Req) -> Result<Reply, BodyError> {
    if !req.is_post() {
        let meta = meta_of(&clean_id(req.query.get("id")));
        return Ok(Reply::ok(json!({ "success": true, "analysis": meta.at("analysis") })));
    }
    let payload = body!(req);
    if payload.at("analysis").truthy() {
        save_track_meta(&clean_id(payload.at("id").text()), json!({ "analysis": payload.at("analysis") }));
    }
    Ok(done())
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn check(q: &Query) -> Reply {
    let id = clean_id(q.get("id"));
    let (title, artist) = (q.get("title"), q.get("artist"));
    let mut file = find_cached(&id);
    if file.is_none() && !(title.is_empty() && artist.is_empty()) {
        file = find_cached_by_meta(title, artist);
    }
    let cached = file.as_deref().map_or(id, stem);
    let url = file.is_some().then(|| {
        format!("http://127.0.0.1:{}/api/local-track?id={}", active_port(), encode_component(&cached))
    });
    Reply::ok(json!({ "cached": url.is_some(), "cachedId": cached, "streamUrl": url }))
}

pub async fn cache_track(payload: &Value) -> Reply {
    let field = |name: &str| trimmed(payload.at(name));
    let (title, artist) = (field("title"), field("artist"));
    let (id, resolved) = (clean_id(&field("id")), clean_id(&field("resolvedId")));
    let meta = meta_cache_id(&artist, &title);
    let mut file = [&id, &resolved, &meta].into_iter().find_map(|c| find_cached(c));
    if file.is_none() && !(title.is_empty() && artist.is_empty()) {
        file = find_cached_by_meta(&title, &artist);
    }
    if let Some(file) = file {
        let found = stem(&file);
        save_track_meta(&found, json!({}));
        if let Ok(f) = fs::File::options().append(true).open(&file) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Reply::ok(json!({ "success": true, "cached": true, "id": found }));
    }
    let url = field("rawStreamUrl");
    let first = |list: [&String; 3]| list.into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
    let (primary, secondary) = (first([&id, &meta, &resolved]), first([&resolved, &meta, &id]));
    if !payload.at("shouldCache").truthy() || !streams::is_http(&url) || primary.is_empty() {
        return Reply::ok(json!({ "success": true, "queued": false }));
    }
    let source = Some(payload.at("sourceMeta")).filter(|v| v.is_object()).cloned().unwrap_or_default();
    let platform = or_str(source.at("platform"), or_str(payload.at("platform"), "ytmusic"));
    let details = json!({
        "title": title,
        "artist": artist,
        "duration": js::num(payload.at("duration").number_or_zero()),
        "thumbnail": field("thumbnail"),
        "sourceMeta": source,
        "lastPlayed": js::now_ms()
    });
    let reply = Reply::ok(json!({ "success": true, "queued": true, "id": primary }));
    tokio::spawn(async move { streams::cache_stream(&url, &primary, &secondary, &platform, &details).await });
    reply
}

pub fn save_source(payload: &Value) -> Reply {
    let (artist, title) = (payload.at("artist").string_or_empty(), payload.at("title").string_or_empty());
    let source = json!({
        "resolvedId": payload.at("resolvedId").string_or_empty(),
        "url": payload.at("url").string_or_empty(),
        "platform": or_str(payload.at("platform"), "ytmusic"),
        "sourceMeta": Some(payload.at("sourceMeta")).filter(|v| v.truthy())
    });
    store::save_source(&artist, &title, &source);
    streams::clear_urls();
    done()
}

pub fn delete_offline(q: &Query) -> Reply {
    let id = clean_id(q.get("id"));
    let (title, artist) = (q.get("title"), q.get("artist"));
    let ids = [id.clone(), meta_cache_id(artist, title)];
    for file in ids.iter().filter(|i| !i.is_empty()).filter_map(|i| find_cached(i)) {
        let _ = fs::remove_file(file);
    }
    let named = !(title.is_empty() && artist.is_empty());
    if named {
        if let Some(file) = find_cached_by_meta(title, artist) {
            let _ = fs::remove_file(file);
        }
        store::delete_source(artist, title);
    }
    with_meta(|meta| {
        meta.retain(|k, v| {
            let same = named && v.at("title").text() == title && v.at("artist").text() == artist;
            k.starts_with("__") || !(ids.contains(k) || same)
        });
        ((), true)
    });
    if !id.is_empty() {
        let _ = fs::remove_file(THUMBNAILS_DIR.join(format!("{id}.jpg")));
    }
    streams::clear_urls();
    done()
}

pub fn clear_offline() -> Reply {
    clear_dir(&CACHE_DIR, is_track);
    clear_dir(&THUMBNAILS_DIR, |_| true);
    with_meta(|meta| {
        meta.clear();
        ((), true)
    });
    done()
}

pub async fn image(q: &Query) -> Reply {
    let target = q.get("url");
    if !streams::is_http(target) {
        return Reply::empty(400);
    }
    let path = THUMBNAILS_DIR.join(format!("proxy-{}.img", sha1_hex(target)));
    let host = url::Url::parse(target).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let mut image = tokio::fs::read(&path).await.ok();
    if image.is_none() && !DEAD_HOSTS.has(&host) && !GONE.has(target) {
        let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/120 Safari/537.36";
        let res = Request::get(target).ua(ua).timeout(6000).send().await;
        match res {
            Ok(res) if res.ok() => {
                image = res.limited(32 * 1024 * 1024).await.ok().filter(|b| b.len() >= 500);
                if let Some(bytes) = &image {
                    let _ = tokio::fs::write(&path, bytes).await;
                }
            }
            Ok(res) if matches!(res.status(), 400..=428) => GONE.set_for(target, (), 600_000),
            Ok(_) => {}
            Err(_) => DEAD_HOSTS.set_for(host, (), 3_000),
        }
    }
    let (artist, title) = (q.get("artist"), q.get("title"));
    if image.is_none() && !artist.is_empty() && !title.is_empty() {
        if let Some(file) = covers::lookup(artist, title).await {
            image = tokio::fs::read(file).await.ok();
        }
    }
    match image {
        Some(bytes) => {
            Reply::new(200, covers::content_type(&bytes), bytes).header("Cache-Control", "public, max-age=31536000")
        }
        None => Reply::empty(302).header("Location", target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn one_missing_cover_does_not_hide_the_others() {
        let site = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let home = format!("http://{}", site.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut guest, _)) = site.accept().await {
                let mut asked = [0; 1024];
                let count = guest.read(&mut asked).await.unwrap_or(0);
                let good = asked[..count].starts_with(b"GET /good");
                let head = if good { "200 OK" } else { "404 Not Found" };
                let body = if good { vec![7u8; 900] } else { Vec::new() };
                let _ = guest.write_all(format!("HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await;
                let _ = guest.write_all(&body).await;
            }
        });
        let ask = |name: &str| Query::parse(&format!("url={}", encode_component(&format!("{home}/{name}"))));
        assert_eq!(image(&ask("missing")).await.status, 302);
        assert!(GONE.has(&format!("{home}/missing")));
        let good = image(&ask("good")).await.status;
        let _ = fs::remove_file(THUMBNAILS_DIR.join(format!("proxy-{}.img", sha1_hex(&format!("{home}/good")))));
        assert_eq!(good, 200);
    }
}
