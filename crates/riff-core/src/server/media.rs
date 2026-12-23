use super::reply::{Chunks, Reply};
use super::request::{Query, Req};
use super::text::clean_id;
use super::{cookies, downloads, store, streams, youtube};
use crate::cache::Cache;
use crate::js::{self, Js};
use crate::net::{Request, Response};
use crate::paths::{CACHE_DIR, LIBRARY_DIR, THUMBNAILS_DIR};
use crate::{jre, logger};
use bytes::Bytes;
use futures_util::stream::{self, StreamExt};
use hyper::Method;
use std::io::{self, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use url::Url;

const FILE_CHUNK: usize = 64 * 1024;
const VIDEO_CHUNK: u64 = 1536 * 1024;

static REDIRECTS: LazyLock<Cache<String>> = LazyLock::new(|| Cache::new(100));

pub fn byte_range(header: &str, size: u64) -> Option<(u64, u64)> {
    let caps = jre!(r"^bytes=(\d*)-(\d*)$").captures(js::trim(header))?;
    let (start, end) = (caps.str(1), caps.str(2));
    let last = size.checked_sub(1)?;
    let (start, end) = match (start.is_empty(), end.is_empty()) {
        (true, true) => return None,
        (true, false) => {
            let suffix = end.parse::<u64>().ok().filter(|n| *n > 0)?;
            (size.saturating_sub(suffix), last)
        }
        (false, true) => (start.parse().ok()?, last),
        (false, false) => (start.parse().ok()?, end.parse::<u64>().ok()?),
    };
    (start <= end && start < size).then_some((start, end.min(last)))
}

pub fn mime_of(path: &Path) -> &'static str {
    match path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("opus") => "audio/ogg; codecs=opus",
        Some("ogg" | "oga") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("webm" | "weba") => "audio/webm",
        _ => "audio/mpeg",
    }
}

fn file_chunks(file: tokio::fs::File, length: u64) -> Chunks {
    stream::unfold((file, length), |(mut file, left)| async move {
        if left == 0 {
            return None;
        }
        let mut buf = vec![0; FILE_CHUNK.min(left as usize)];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(Bytes::from(buf)), (file, left - n as u64)))
            }
            Err(e) => Some((Err(e), (file, 0))),
        }
    })
    .boxed()
}

pub async fn serve(path: &Path, content_type: &str, range: &str) -> io::Result<Reply> {
    let mut file = tokio::fs::File::open(path).await?;
    let meta = file.metadata().await?;
    if !meta.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let size = meta.len();
    let mut headers =
        vec![("Accept-Ranges".to_string(), "bytes".to_string()), ("Content-Type".into(), content_type.into())];
    if range.is_empty() {
        headers.push(("Content-Length".into(), size.to_string()));
        return Ok(Reply::stream(200, headers, file_chunks(file, size)));
    }
    let Some((start, end)) = byte_range(range, size) else {
        return Ok(Reply::empty(416).header("Content-Range", format!("bytes */{size}")));
    };
    file.seek(SeekFrom::Start(start)).await?;
    let length = end - start + 1;
    headers.push(("Content-Length".into(), length.to_string()));
    headers.push(("Content-Range".into(), format!("bytes {start}-{end}/{size}")));
    Ok(Reply::stream(206, headers, file_chunks(file, length)))
}

pub fn plain(status: u16, text: &'static str) -> Reply {
    Reply { status, headers: vec![], body: super::reply::Body::Full(Bytes::from_static(text.as_bytes())) }
}

fn indexed_file(clean: &str) -> Option<PathBuf> {
    let entries: Vec<(String, String, String)> = store::with_meta(|meta| {
        let list = meta
            .iter()
            .filter(|(id, v)| !id.starts_with("__") && v.is_object())
            .filter(|(id, v)| {
                let is = |field: &str| v.at(field).truthy() && clean_id(&v.at(field).string()) == clean;
                *id == clean || is("id") || is("title")
            })
            .map(|(id, v)| (id.clone(), v.at("title").string_or_empty(), v.at("artist").string_or_empty()))
            .collect();
        (list, false)
    });
    entries.into_iter().find_map(|(id, title, artist)| {
        [".opus", ".webm", ".m4a", ".mp3"]
            .iter()
            .map(|ext| CACHE_DIR.join(format!("{id}{ext}")))
            .find(|p| p.exists())
            .or_else(|| store::find_cached_by_meta(&title, &artist).filter(|_| !title.is_empty()))
    })
}

pub async fn local_track(req: &Req) -> Reply {
    let id = clean_id(req.query.get("id"));
    let (title, artist) = (req.query.get("title"), req.query.get("artist"));
    let found = store::find_cached(&id)
        .or_else(|| store::find_cached_by_meta(title, artist))
        .or_else(|| indexed_file(&id));
    let Some(path) = found else { return plain(404, "File not found in local cache") };
    serve(&path, mime_of(&path), req.header("range"))
        .await
        .unwrap_or_else(|_| plain(500, "Error reading local file"))
}

pub async fn library_file(req: &Req) -> Reply {
    let id = req.query.get("id");
    let file = store::with_library(|lib| (lib.get(id).map(|v| v.at("file").string_or_empty()), false));
    let missing = || plain(404, "File not found in library");
    let Some(file) = file.filter(|f| !f.is_empty()) else { return missing() };
    let path = LIBRARY_DIR.join(file);
    serve(&path, mime_of(&path), req.header("range")).await.unwrap_or_else(|_| missing())
}

pub async fn downloaded_track(req: &Req) -> Reply {
    let missing = || plain(404, "File not found in downloads");
    let Some(name) = Path::new(req.query.get("name")).file_name() else { return missing() };
    let path = downloads::dir().join(name);
    if !downloads::is_audio(&path) {
        return missing();
    }
    serve(&path, mime_of(&path), req.header("range")).await.unwrap_or_else(|_| missing())
}

pub async fn local_thumbnail(q: &Query) -> Reply {
    let path = THUMBNAILS_DIR.join(format!("{}.jpg", clean_id(q.get("id"))));
    match serve(&path, "image/jpeg", "").await {
        Ok(reply) => reply.header("Cache-Control", "public, max-age=31536000"),
        Err(_) => plain(404, "Thumbnail not cached"),
    }
}

fn body_of(res: Response, idle: Duration) -> Chunks {
    stream::unfold(Some(res), move |state| async move {
        let mut res = state?;
        match tokio::time::timeout(idle, res.chunk()).await {
            Ok(Ok(Some(bytes))) => Some((Ok(bytes), Some(res))),
            Ok(Ok(None)) => None,
            Ok(Err(e)) => Some((Err(io::Error::other(e)), None)),
            Err(_) => Some((Err(io::ErrorKind::TimedOut.into()), None)),
        }
    })
    .boxed()
}

fn video_cookie(url: &Url) -> String {
    let client = youtube::param(url, "c").to_uppercase();
    if !(client == "WEB" || client == "WEB_REMIX" || client.starts_with("TVHTML5")) {
        return String::new();
    }
    cookies::auth_headers(youtube::YTM)
        .and_then(|h| h.into_iter().find(|(k, _)| k.eq_ignore_ascii_case("cookie")))
        .map_or_else(String::new, |(_, v)| v)
}

const CORS: [(&str, &str); 2] = [
    ("Access-Control-Allow-Headers", "*"),
    ("Access-Control-Expose-Headers", "Content-Length, Content-Range, Accept-Ranges"),
];

pub async fn audio_proxy(req: &Req) -> Reply {
    let initial = req.query.get("url").to_string();
    if initial.is_empty() {
        return plain(400, "Missing url");
    }
    let target = REDIRECTS.get(&initial).unwrap_or_else(|| initial.clone());
    let Ok(url) = Url::parse(&target) else { return plain(400, "Invalid url") };
    if !matches!(url.scheme(), "http" | "https") {
        return plain(400, "Unsupported protocol");
    }
    let host = url.host_str().unwrap_or("").to_lowercase();
    if matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]") {
        return plain(403, "Blocked target");
    }
    let google = youtube::is_googlevideo(&url);
    let head = req.method == Method::HEAD;
    let mut out = Request::new(if head { Method::HEAD } else { Method::GET }, target.clone())
        .ipv6(youtube::ipv6_bound(&target));
    for name in ["range", "accept", "accept-language"] {
        let value = req.header(name);
        if !value.is_empty() {
            out = out.header(name, value);
        }
    }
    if google {
        if req.header("range").is_empty() {
            out = out.header("range", "bytes=0-");
        }
        if req.header("accept").is_empty() {
            out = out.header("accept", "*/*");
        }
        out = out.ua(youtube::video_ua(&url));
        let cookie = video_cookie(&url);
        if !cookie.is_empty() {
            out = out.header("cookie", &cookie);
        }
    } else {
        let ua = req.header("user-agent");
        out = out.ua(if ua.is_empty() { youtube::UA_WEB } else { ua });
    }
    let sent = tokio::time::timeout(Duration::from_secs(20), out.send()).await;
    let Ok(Ok(res)) = sent else {
        REDIRECTS.remove(&initial);
        return plain(502, "Proxy error");
    };
    if res.url() != target {
        REDIRECTS.set(initial.clone(), res.url().to_string());
    }
    let status = res.status();
    if google && status == 403 {
        return video_chunks(req, &target, &initial).await;
    }
    if status >= 400 {
        let client = youtube::param(&url, "c");
        let client = if client.is_empty() { "none" } else { &client };
        logger::log("warn", &format!("audio-proxy upstream {status} host={host} c={client}"));
        if matches!(status, 403 | 410) {
            streams::evict(&initial);
            streams::evict(&target);
            REDIRECTS.remove(&initial);
        }
        return plain(502, "Upstream error");
    }
    let mut headers: Vec<(String, String)> = CORS.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
    for name in
        ["content-type", "content-length", "content-range", "accept-ranges", "cache-control", "etag", "last-modified", "expires"]
    {
        if let Some(value) = res.header(name) {
            headers.push((name.to_string(), value.to_string()));
        }
    }
    let body = if head { stream::empty().boxed() } else { body_of(res, Duration::from_secs(120)) };
    Reply::stream(status, headers, body)
}

struct Video {
    url: String,
    ua: &'static str,
    cookie: String,
}

impl Video {
    async fn chunk(&mut self, start: u64, end: u64) -> Result<Response, String> {
        for _ in 0..2 {
            for by_query in [false, true] {
                let mut req = if by_query {
                    let Ok(mut url) = Url::parse(&self.url) else { continue };
                    let rest: Vec<(String, String)> =
                        url.query_pairs().filter(|(k, _)| k != "range").map(|(k, v)| (k.into(), v.into())).collect();
                    url.query_pairs_mut().clear().extend_pairs(rest).append_pair("range", &format!("{start}-{end}"));
                    Request::get(url.to_string())
                } else {
                    Request::get(self.url.clone()).header("Range", &format!("bytes={start}-{end}"))
                };
                req = req
                    .ua(self.ua)
                    .headers(&[("Accept", "*/*"), ("Accept-Language", "en-US,en;q=0.9")])
                    .ipv6(youtube::ipv6_bound(&self.url));
                if !self.cookie.is_empty() {
                    req = req.header("Cookie", &self.cookie);
                }
                match tokio::time::timeout(Duration::from_secs(20), req.send()).await {
                    Ok(Ok(res)) if matches!(res.status(), 200 | 206) => return Ok(res),
                    _ => continue,
                }
            }
        }
        Err("chunk refused".into())
    }
}

struct Pump {
    video: Video,
    current: Option<Response>,
    position: u64,
    end: u64,
    asked: u64,
    got: u64,
    sized: bool,
    keys: [String; 2],
}

impl Pump {
    fn fail(&self) {
        self.keys.iter().for_each(|k| streams::evict(k));
    }

    async fn next(&mut self) -> Option<Result<Bytes, io::Error>> {
        loop {
            if let Some(res) = &mut self.current {
                match tokio::time::timeout(Duration::from_secs(20), res.chunk()).await {
                    Ok(Ok(Some(bytes))) => {
                        self.got += bytes.len() as u64;
                        self.position += bytes.len() as u64;
                        return Some(Ok(bytes));
                    }
                    _ => self.current = None,
                }
                if self.got == 0 {
                    self.fail();
                    return None;
                }
                if !self.sized && self.got < self.asked {
                    return None;
                }
            }
            if self.position > self.end {
                return None;
            }
            let end = (self.position + VIDEO_CHUNK - 1).min(self.end);
            (self.asked, self.got) = (end - self.position + 1, 0);
            match self.video.chunk(self.position, end).await {
                Ok(res) => self.current = Some(res),
                Err(e) => {
                    self.fail();
                    self.position = self.end + 1;
                    return Some(Err(io::Error::other(e)));
                }
            }
        }
    }
}

async fn video_chunks(req: &Req, target: &str, initial: &str) -> Reply {
    let Ok(url) = Url::parse(target) else { return plain(400, "Invalid url") };
    let mut video = Video { url: target.into(), ua: youtube::video_ua(&url), cookie: video_cookie(&url) };
    let caps = jre!(r"bytes=(\d*)-(\d*)", "i").captures(req.header("range"));
    let part = |i: usize| caps.as_ref().and_then(|c| c.str(i).parse::<u64>().ok());
    let (start, wanted) = (part(1).unwrap_or(0), part(2));
    let mut total = youtube::param(&url, "clen").parse().ok().or_else(|| youtube::known_length(target)).unwrap_or(0);
    if total == 0 {
        let Ok(res) = video.chunk(start, start + 1).await else {
            streams::evict(initial);
            return plain(502, "Proxy error");
        };
        total = res
            .header("content-range")
            .and_then(|h| jre!(r"\/(\d+)\s*$").group(h, 1))
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
    }
    if total > 0 && start >= total {
        return Reply::empty(416).header("Content-Range", format!("bytes */{total}"));
    }
    let end = match (total, wanted) {
        (0, wanted) => wanted.unwrap_or(start + VIDEO_CHUNK * 64),
        (total, wanted) => wanted.unwrap_or(total - 1).min(total - 1),
    };
    let mime = youtube::param(&url, "mime");
    let mut headers: Vec<(String, String)> = CORS.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
    headers.push(("Content-Type".into(), if mime.is_empty() { "audio/mp4".into() } else { mime }));
    headers.push(("Accept-Ranges".into(), "bytes".into()));
    let mut status = 200;
    if total > 0 {
        headers.push(("Content-Length".into(), (end + 1).saturating_sub(start).to_string()));
        if caps.is_some() {
            headers.push(("Content-Range".into(), format!("bytes {start}-{end}/{total}")));
            status = 206;
        }
    }
    if req.method == Method::HEAD {
        return Reply::stream(status, headers, stream::empty().boxed());
    }
    let pump = Pump {
        video,
        current: None,
        position: start,
        end,
        asked: 0,
        got: 0,
        sized: total > 0,
        keys: [initial.to_string(), target.to_string()],
    };
    let body = stream::unfold(pump, |mut pump| async move { pump.next().await.map(|item| (item, pump)) });
    Reply::stream(status, headers, body.boxed())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(byte_range("bytes=0-", 10), Some((0, 9)));
        assert_eq!(byte_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(byte_range("bytes=2-50", 10), Some((2, 9)));
        assert_eq!(byte_range("bytes=10-", 10), None);
        assert_eq!(byte_range("bytes=5-2", 10), None);
        assert_eq!(byte_range("bytes=-", 10), None);
        assert_eq!(byte_range("items=0-1", 10), None);
    }
}
