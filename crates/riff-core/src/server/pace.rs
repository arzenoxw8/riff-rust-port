use super::store::sha1_hex;
use crate::cache::lock;
use crate::js::{self, Js};
use crate::logger;
use crate::paths::DATA_DIR;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const MINUTE: i64 = 60_000;
const WINDOW: i64 = 10 * MINUTE;
const QUIET_LIMIT: usize = 15;
const FRESH: i64 = 3 * 24 * 60 * MINUTE;
const KEEP_FILES: usize = 800;

tokio::task_local! {
    static QUIET: ();
}

static PACE: LazyLock<Mutex<Pace>> = LazyLock::new(|| Mutex::new(Pace::load()));
static SENT: AtomicU32 = AtomicU32::new(0);
static REUSED: AtomicU32 = AtomicU32::new(0);
static WRITES: AtomicU32 = AtomicU32::new(0);

pub async fn quiet<T>(work: impl Future<Output = T>) -> T {
    QUIET.scope((), work).await
}

pub fn is_quiet() -> bool {
    QUIET.try_with(|()| ()).is_ok()
}

#[derive(Default)]
struct Pace {
    until: i64,
    strikes: u32,
    probe: i64,
    last: i64,
    last_asked: i64,
    asked: VecDeque<i64>,
    quiet: VecDeque<i64>,
}

impl Pace {
    fn load() -> Self {
        let saved = std::fs::read(pause_file()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or_default();
        let until = (saved.at("until").number_or_zero() as i64).min(js::now_ms() + 60 * MINUTE);
        Self { until, strikes: saved.at("strikes").number_or_zero() as u32, ..Self::default() }
    }

    fn slot(&mut self, now: i64, quiet: bool) -> Option<i64> {
        if now < self.until {
            if quiet || now - self.probe < 90_000 {
                return None;
            }
            self.probe = now;
            return Some(0);
        }
        let recent = |list: &mut VecDeque<i64>, span: i64| {
            while list.front().is_some_and(|t| now - t > span) {
                list.pop_front();
            }
            list.len()
        };
        if quiet {
            let at = now.max(self.last + 2000);
            if recent(&mut self.quiet, WINDOW) >= QUIET_LIMIT || at - now > 3000 {
                return None;
            }
            self.last = at;
            self.quiet.push_back(at);
            return Some(at - now);
        }
        let gap = if recent(&mut self.asked, 10_000) >= 6 { 1200 } else { 250 };
        let at = now.max(self.last_asked + gap);
        if at - now > 8000 {
            return None;
        }
        self.last_asked = at;
        self.last = self.last.max(at);
        self.asked.push_back(at);
        Some(at - now)
    }

    fn refused(&mut self, now: i64) -> Option<i64> {
        if now < self.until {
            return None;
        }
        if now - self.until > 36 * WINDOW {
            self.strikes = 0;
        }
        let minutes = (10 << self.strikes.min(3)).min(60);
        self.strikes += 1;
        self.pause(now, minutes);
        Some(minutes)
    }

    fn pause(&mut self, now: i64, minutes: i64) {
        self.until = self.until.max(now + minutes * MINUTE);
        self.probe = now;
    }

    fn answered(&mut self) -> bool {
        let changed = self.until != 0 || self.strikes != 0;
        (self.until, self.strikes) = (0, 0);
        changed
    }

    fn save(&self) {
        let _ = std::fs::write(pause_file(), json!({ "until": self.until, "strikes": self.strikes }).to_string());
    }
}

fn pause_file() -> PathBuf {
    DATA_DIR.join("youtube-pause.json")
}

pub fn paused() -> bool {
    js::now_ms() < lock(&PACE).until
}

pub async fn turn() -> bool {
    let quiet = is_quiet();
    let Some(wait) = lock(&PACE).slot(js::now_ms(), quiet) else { return false };
    if wait > 0 {
        tokio::time::sleep(Duration::from_millis(wait as u64)).await;
        if paused() {
            return false;
        }
    }
    SENT.fetch_add(1, Ordering::Relaxed);
    true
}

pub fn refused() {
    let mut pace = lock(&PACE);
    if let Some(minutes) = pace.refused(js::now_ms()) {
        logger::log("warn", &format!("youtube search refused, pausing it for {minutes} min"));
        pace.save();
    }
}

pub fn stalled() {
    let mut pace = lock(&PACE);
    pace.pause(js::now_ms(), 3);
    logger::log("warn", "youtube search stalled, pausing it for 3 min");
}

pub fn answered() {
    let mut pace = lock(&PACE);
    if pace.answered() {
        pace.save();
    }
}

pub fn resume() {
    let mut pace = lock(&PACE);
    pace.until = 0;
    pace.save();
}

pub fn status() -> Value {
    let left = (lock(&PACE).until - js::now_ms()).max(0);
    json!({
        "success": true,
        "paused": left > 0,
        "minutes": (left + MINUTE - 1) / MINUTE,
        "sent": SENT.load(Ordering::Relaxed),
        "reused": REUSED.load(Ordering::Relaxed)
    })
}

fn answers() -> PathBuf {
    DATA_DIR.join("youtube-answers")
}

fn answer_file(kind: &str, query: &str) -> PathBuf {
    let key = format!("{kind}|{}", js::trim(query).to_lowercase());
    answers().join(format!("{}.json", sha1_hex(&key)))
}

pub fn recall(kind: &str, query: &str, any_age: bool) -> Option<Value> {
    let mut found: Value = serde_json::from_slice(&std::fs::read(answer_file(kind, query)).ok()?).ok()?;
    if !any_age && js::now_ms() - found.at("ts").number_or_zero() as i64 > FRESH {
        return None;
    }
    REUSED.fetch_add(1, Ordering::Relaxed);
    Some(found["answer"].take())
}

pub fn keep(kind: &str, query: &str, answer: &Value) {
    let dir = answers();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(answer_file(kind, query), json!({ "ts": js::now_ms(), "answer": answer }).to_string());
    if WRITES.fetch_add(1, Ordering::Relaxed) % 50 == 0 {
        prune(&dir);
    }
}

fn prune(dir: &std::path::Path) {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries.filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if files.len() > KEEP_FILES {
        files.sort();
        for (_, path) in &files[..files.len() - KEEP_FILES] {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub fn shelf(name: &str, hours: i64) -> Option<Value> {
    let mut saved: Value = serde_json::from_slice(&std::fs::read(DATA_DIR.join(format!("home-{name}.json"))).ok()?).ok()?;
    (js::now_ms() - (saved.at("ts").number_or_zero() as i64) < hours * 60 * MINUTE).then(|| saved["body"].take())
}

pub fn keep_shelf(name: &str, body: &Value) {
    let _ = std::fs::write(DATA_DIR.join(format!("home-{name}.json")), json!({ "ts": js::now_ms(), "body": body }).to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000_000;

    #[test]
    fn background_searches_trickle_and_stop() {
        let mut pace = Pace::default();
        assert_eq!(pace.slot(NOW, true), Some(0));
        assert_eq!(pace.slot(NOW, true), Some(2000));
        assert_eq!(pace.slot(NOW, true), None);
        let sent = (1..200).filter(|i| pace.slot(NOW + i * 2500, true).is_some()).count();
        assert!(sent <= QUIET_LIMIT + 1, "{sent}");
    }

    #[test]
    fn a_click_does_not_wait_for_the_background() {
        let mut pace = Pace::default();
        pace.slot(NOW, true);
        pace.slot(NOW, true);
        assert_eq!(pace.slot(NOW, false), Some(0));
        assert_eq!(pace.slot(NOW, false), Some(250));
    }

    #[test]
    fn a_refusal_rests_longer_each_time() {
        let mut pace = Pace::default();
        assert_eq!(pace.refused(NOW), Some(10));
        assert_eq!(pace.refused(NOW + 5), None);
        assert_eq!(pace.slot(NOW + 1000, true), None);
        assert_eq!(pace.slot(NOW + 1000, false), None);
        assert_eq!(pace.slot(NOW + 100_000, false), Some(0));
        assert_eq!(pace.slot(NOW + 100_001, false), None);
        let later = NOW + 11 * MINUTE;
        assert_eq!(pace.refused(later), Some(20));
        assert!(pace.answered());
        assert_eq!(pace.refused(later + 1), Some(10));
    }
}
