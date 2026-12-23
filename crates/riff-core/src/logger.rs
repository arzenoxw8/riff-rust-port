use crate::js;
use crate::paths::DATA_DIR;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_BYTES: u64 = 1024 * 1024;
static LOCK: Mutex<()> = Mutex::new(());

pub fn dir() -> PathBuf {
    DATA_DIR.join("logs")
}

fn path() -> PathBuf {
    dir().join("riff.log")
}

pub fn log(level: &str, message: &str) {
    let _guard = LOCK.lock();
    let path = path();
    let _ = fs::create_dir_all(dir());
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = fs::rename(&path, path.with_extension("log.1"));
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let stamp = js::iso_from_ms(js::now_ms());
        let _ = writeln!(file, "{stamp} [{level}] {}", js::slice(message, 0, 800));
    }
}

pub fn tail(lines: usize) -> Vec<String> {
    let text = fs::read_to_string(path()).unwrap_or_default();
    let all: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
    all[all.len().saturating_sub(lines)..].iter().map(|l| l.to_string()).collect()
}
