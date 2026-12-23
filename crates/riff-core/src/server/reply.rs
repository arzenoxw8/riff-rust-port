use bytes::Bytes;
use futures_util::stream::BoxStream;
use serde_json::{json, Value};

pub type Chunks = BoxStream<'static, Result<Bytes, std::io::Error>>;

pub enum Body {
    Full(Bytes),
    Stream(Chunks),
}

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

impl Reply {
    pub fn new(status: u16, content_type: &str, body: impl Into<Bytes>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), content_type.into())],
            body: Body::Full(body.into()),
        }
    }

    pub fn empty(status: u16) -> Self {
        Self { status, headers: vec![], body: Body::Full(Bytes::new()) }
    }

    pub fn json(status: u16, value: &Value) -> Self {
        Self::new(status, "application/json", value.to_string())
    }

    pub fn ok(value: Value) -> Self {
        Self::json(200, &value)
    }

    pub fn fail(status: u16, error: impl AsRef<str>) -> Self {
        Self::json(status, &json!({ "success": false, "error": error.as_ref() }))
    }

    pub fn stream(status: u16, headers: Vec<(String, String)>, body: Chunks) -> Self {
        Self { status, headers, body: Body::Stream(body) }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}
