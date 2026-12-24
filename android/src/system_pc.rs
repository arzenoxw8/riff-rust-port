use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    Pause,
    Play,
    Next,
    Previous,
    Seek(f64),
    Like,
    Hidden,
    MusicAllowed(bool),
    Keyboard(f32),
}

#[derive(Clone, PartialEq, Default)]
pub struct Shown {
    pub title: String,
    pub artist: String,
    pub duration: i64,
    pub playing: bool,
    pub liked: bool,
}

pub fn device() -> (bool, bool) {
    (std::env::var_os("RIFF_PHONE").is_none(), std::env::var_os("RIFF_WEAK").is_some())
}

pub fn listen() -> UnboundedReceiver<Ask> {
    unbounded_channel().1
}

pub fn show(_: &Shown, _: i64) {}

pub fn picture(_: &[u8]) {}

pub fn may_read_music() -> bool {
    false
}

pub fn phone_music() -> Value {
    Value::Null
}

pub fn save(name: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(std::env::temp_dir().join(name), bytes).map_err(|e| e.to_string())
}

pub fn bright(_: bool) {}

pub fn hear(_: bool) {}
