pub mod account;
pub mod audio_output;
pub mod cache;
pub mod converter;
pub mod discord;
pub mod fonts;
pub mod google;
pub mod js;
pub mod lan;
pub mod launcher;
pub mod legacy;
pub mod local_media;
pub mod logger;
pub mod memory;
pub mod net;
pub mod outputs;
pub mod paths;
pub mod plugins;
pub mod process;
pub mod search_text;
pub mod secrets;
pub mod server;
pub mod storage;
pub mod themes;

use serde_json::Value;
use std::sync::Arc;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub type Emit = Arc<dyn Fn(&str, Value) + Send + Sync>;
