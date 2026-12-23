use super::reply::{Body, Chunks, Reply};
use super::request::{Query, Req};
use super::{guarded, token};
use bytes::Bytes;
use futures_util::StreamExt;
use http_body_util::{BodyExt, Full};
use hyper::header::{HeaderMap, HeaderValue, RANGE};
use hyper::Method;
use serde_json::{json, Value};

pub struct Media {
    pub status: u16,
    pub total: Option<u64>,
    pub start: u64,
    chunks: Chunks,
}

impl Media {
    pub async fn next(&mut self) -> Option<Result<Bytes, std::io::Error>> {
        self.chunks.next().await
    }
}

fn request(target: &str, body: Option<&Value>) -> Req {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(token()) {
        headers.insert("x-riff-token", value);
    }
    Req {
        method: if body.is_some() { Method::POST } else { Method::GET },
        path: path.into(),
        query: Query::parse(query),
        headers,
        body: body.map(|b| Full::new(Bytes::from(b.to_string())).map_err(|never| match never {}).boxed()),
    }
}

async fn collect(reply: Reply) -> (u16, Bytes) {
    let bytes = match reply.body {
        Body::Full(bytes) => bytes,
        Body::Stream(mut chunks) => {
            let mut out = Vec::new();
            while let Some(Ok(chunk)) = chunks.next().await {
                out.extend_from_slice(&chunk);
            }
            out.into()
        }
    };
    (reply.status, bytes)
}

pub async fn bytes(target: &str) -> Option<Bytes> {
    let (status, bytes) = collect(guarded(&mut request(target, None)).await).await;
    (status < 400 && !bytes.is_empty()).then_some(bytes)
}

async fn json_of(mut req: Req) -> Value {
    let (status, bytes) = collect(guarded(&mut req).await).await;
    serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "success": status < 400 && status != 0, "status": status }))
}

pub async fn get(target: &str) -> Value {
    json_of(request(target, None)).await
}

pub async fn post(target: &str, body: &Value) -> Value {
    json_of(request(target, Some(body))).await
}

pub async fn open(target: &str, start: u64) -> Result<Media, String> {
    let mut req = request(target, None);
    if let Ok(value) = HeaderValue::from_str(&format!("bytes={start}-")) {
        req.headers.insert(RANGE, value);
    }
    let reply = guarded(&mut req).await;
    let header = |name: &str| reply.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
    let status = reply.status;
    if status >= 400 {
        return Err(format!("status {status}"));
    }
    let total = header("content-range").and_then(|v| v.rsplit('/').next()).and_then(|v| v.trim().parse().ok());
    let length = header("content-length").and_then(|v| v.parse().ok());
    let partial = status == 206;
    let chunks = match reply.body {
        Body::Full(bytes) => futures_util::stream::iter([Ok(bytes)]).boxed(),
        Body::Stream(chunks) => chunks,
    };
    Ok(Media { status, total: total.or(length.filter(|_| !partial)), start: if partial { start } else { 0 }, chunks })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn answers_without_a_socket() {
        assert_eq!(get("/api/nothing").await["success"], json!(false));
        assert!(get("/api/cache-limit").await["limitGb"].is_number());
        assert_eq!(get("/api/artist").await["error"], json!("Missing artist name"));
        assert!(open("/api/library-file?id=none", 0).await.is_err());
    }

    #[tokio::test]
    async fn carries_a_body() {
        let reply = post("/api/library-remove", &json!({ "id": "" })).await;
        assert!(reply.is_object());
        assert_ne!(reply["error"], json!("Not found"));
    }
}
