use riff_core::server::direct;
use serde_json::Value;
use std::future::Future;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::runtime::{Builder, Runtime};

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

pub fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .worker_threads(3)
            .thread_name("riff-net")
            .thread_keep_alive(Duration::from_secs(5))
            .enable_all()
            .build()
            .expect("Riff could not start its network threads")
    })
}

pub async fn run<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Option<T> {
    runtime().spawn(work).await.ok()
}

async fn within(seconds: u64, work: impl Future<Output = Value> + Send + 'static) -> Value {
    run(async move { tokio::time::timeout(Duration::from_secs(seconds), work).await.unwrap_or(Value::Null) }).await.unwrap_or(Value::Null)
}

pub async fn get(target: String) -> Value {
    within(45, async move { direct::get(&target).await }).await
}

pub async fn post(target: &'static str, body: Value) -> Value {
    within(60, async move { direct::post(target, &body).await }).await
}

pub async fn long(target: String) -> Value {
    within(600, async move { direct::get(&target).await }).await
}

pub async fn long_post(target: &'static str, body: Value) -> Value {
    within(180, async move { direct::post(target, &body).await }).await
}

pub fn enc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
