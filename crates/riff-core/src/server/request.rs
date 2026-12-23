use crate::js::{self, Js};
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::BodyExt;
use hyper::{HeaderMap, Method};
use serde_json::Value;

pub const MAX_BODY: usize = 2 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct Query(Vec<(String, String)>);

impl Query {
    pub fn parse(raw: &str) -> Self {
        Self(url::form_urlencoded::parse(raw.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
    }

    pub fn get(&self, name: &str) -> &str {
        self.0.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v)
    }

    pub fn or<'a>(&'a self, name: &str, fallback: &'a str) -> &'a str {
        Some(self.get(name)).filter(|v| !v.is_empty()).unwrap_or(fallback)
    }

    pub fn flag(&self, name: &str) -> bool {
        matches!(self.get(name), "1" | "true")
    }

    pub fn float(&self, name: &str) -> f64 {
        js::parse_float(self.get(name)).unwrap_or(0.0)
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        js::parse_int(self.get(name))
    }
}

pub type Incoming = BoxBody<Bytes, hyper::Error>;

pub struct Req {
    pub method: Method,
    pub path: String,
    pub query: Query,
    pub headers: HeaderMap,
    pub body: Option<Incoming>,
}

pub enum BodyError {
    TooLarge,
    Broken,
}

impl Req {
    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
    }

    pub fn is_post(&self) -> bool {
        self.method == Method::POST
    }

    pub async fn bytes(&mut self, max: usize) -> Result<Vec<u8>, BodyError> {
        let mut out = Vec::new();
        let Some(mut body) = self.body.take() else { return Ok(out) };
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame.map_err(|_| BodyError::Broken)?.into_data() {
                if out.len() + data.len() > max {
                    return Err(BodyError::TooLarge);
                }
                out.extend_from_slice(&data);
            }
        }
        Ok(out)
    }

    pub async fn payload(&mut self) -> Result<Value, BodyError> {
        let bytes = self.bytes(MAX_BODY).await?;
        Ok(serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object).unwrap_or_else(|| Value::Object(Default::default())))
    }

    pub async fn strict_payload(&mut self) -> Result<Result<Value, String>, BodyError> {
        let bytes = self.bytes(MAX_BODY).await?;
        if bytes.is_empty() {
            return Ok(Ok(Value::Object(Default::default())));
        }
        Ok(serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
    }
}

pub fn trimmed(value: &Value) -> String {
    js::trim(&value.string_or_empty()).to_string()
}
