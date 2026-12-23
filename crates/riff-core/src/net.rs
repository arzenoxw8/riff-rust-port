use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method, Proxy};
use serde_json::Value;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

fn builder() -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent("node")
        .pool_max_idle_per_host(4)
        .pool_idle_timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(12))
}

fn build(builder: reqwest::ClientBuilder) -> Client {
    builder.build().unwrap_or_default()
}

static V4: LazyLock<Client> =
    LazyLock::new(|| build(builder().no_proxy().local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))));
static V6: LazyLock<Client> =
    LazyLock::new(|| build(builder().no_proxy().local_address(IpAddr::V6(Ipv6Addr::UNSPECIFIED))));
static PROXIED: RwLock<Option<(String, Client)>> = RwLock::new(None);

pub fn set_proxy(proxy: &str) {
    let proxy = proxy.trim();
    let next = (!proxy.is_empty())
        .then(|| {
            let url = if proxy.contains("://") { proxy.to_string() } else { format!("socks5://{proxy}") };
            Proxy::all(&url).ok().map(|p| (proxy.to_string(), build(builder().proxy(p))))
        })
        .flatten();
    *PROXIED.write().unwrap_or_else(|e| e.into_inner()) = next;
}

pub fn active_proxy() -> String {
    PROXIED.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or_else(String::new, |p| p.0.clone())
}

fn client(v6: bool) -> Client {
    if let Some((_, client)) = PROXIED.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return client.clone();
    }
    if v6 { V6.clone() } else { V4.clone() }
}

pub struct Request {
    method: Method,
    url: String,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
    timeout: Option<Duration>,
    v6: bool,
    direct: bool,
}

impl Request {
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        Self { method, url: url.into(), headers: HeaderMap::new(), body: None, timeout: None, v6: false, direct: false }
    }

    pub fn get(url: impl Into<String>) -> Self {
        Self::new(Method::GET, url)
    }

    pub fn post_json(url: impl Into<String>, body: &Value) -> Self {
        let mut req = Self::new(Method::POST, url).header("Content-Type", "application/json");
        req.body = Some(body.to_string().into_bytes());
        req
    }

    pub fn post_form(url: impl Into<String>, body: String) -> Self {
        let mut req = Self::new(Method::POST, url).header("Content-Type", "application/x-www-form-urlencoded");
        req.body = Some(body.into_bytes());
        req
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) {
            self.headers.insert(name, value);
        }
        self
    }

    pub fn headers(self, list: &[(&str, &str)]) -> Self {
        list.iter().fold(self, |req, (k, v)| req.header(k, v))
    }

    pub fn ua(self, value: &str) -> Self {
        self.header("User-Agent", value)
    }

    pub fn timeout(mut self, ms: u64) -> Self {
        self.timeout = Some(Duration::from_millis(ms));
        self
    }

    pub fn direct(mut self) -> Self {
        self.direct = true;
        self
    }

    pub fn ipv6(mut self, enabled: bool) -> Self {
        self.v6 = enabled;
        self
    }

    pub async fn send(self) -> Result<Response, String> {
        let client = if self.direct { V4.clone() } else { client(self.v6) };
        let mut req = client.request(self.method, &self.url).headers(self.headers);
        if let Some(body) = self.body {
            req = req.body(body);
        }
        if let Some(timeout) = self.timeout {
            req = req.timeout(timeout);
        }
        req.send().await.map(Response).map_err(describe)
    }

    pub async fn json(self) -> Option<Value> {
        let res = self.send().await.ok()?;
        if !res.ok() {
            return None;
        }
        res.json().await.ok()
    }

    pub async fn text(self) -> Option<String> {
        let res = self.send().await.ok()?;
        if !res.ok() {
            return None;
        }
        res.text().await.ok()
    }
}

fn describe(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return "The operation was aborted due to timeout".into();
    }
    let mut text = e.without_url().to_string();
    if text.is_empty() {
        text.push_str("fetch failed");
    }
    text
}

pub struct Response(reqwest::Response);

impl Response {
    pub fn status(&self) -> u16 {
        self.0.status().as_u16()
    }

    pub fn ok(&self) -> bool {
        self.0.status().is_success()
    }

    pub fn url(&self) -> &str {
        self.0.url().as_str()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.0.headers().get(name)?.to_str().ok()
    }

    pub fn content_length(&self) -> Option<u64> {
        self.header("content-length")?.parse().ok()
    }

    pub async fn text(self) -> Result<String, String> {
        self.0.text().await.map_err(describe)
    }

    pub async fn json(self) -> Result<Value, String> {
        let bytes = self.bytes().await?;
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
    }

    pub async fn bytes(self) -> Result<bytes::Bytes, String> {
        self.0.bytes().await.map_err(describe)
    }

    pub async fn limited(mut self, max: usize) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        while let Some(chunk) = self.0.chunk().await.map_err(describe)? {
            if out.len() + chunk.len() > max {
                return Err("response too large".into());
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    pub async fn chunk(&mut self) -> Result<Option<bytes::Bytes>, String> {
        self.0.chunk().await.map_err(describe)
    }
}

pub async fn get_json(url: &str, timeout_ms: u64) -> Option<Value> {
    get_json_with(url, timeout_ms, &[]).await
}

pub async fn get_json_with(url: &str, timeout_ms: u64, headers: &[(&str, &str)]) -> Option<Value> {
    let res = Request::get(url).ua("Riff").headers(headers).timeout(timeout_ms).send().await.ok()?;
    if !res.ok() {
        return None;
    }
    serde_json::from_slice(&res.limited(1024 * 1024).await.ok()?).ok()
}
