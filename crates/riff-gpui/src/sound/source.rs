use riff_core::server::direct;
use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use symphonia::core::io::MediaSource;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

const PIECE: usize = 64 * 1024;
const AHEAD: u64 = 4 * 1024 * 1024;
const BEHIND: u64 = 2 * 1024 * 1024;
const REACH: u64 = 512 * 1024;
const PATIENCE: Duration = Duration::from_secs(40);

#[derive(Default)]
struct Store {
    pieces: BTreeMap<u64, Vec<u8>>,
    total: Option<u64>,
    opened: bool,
    head: u64,
    reader: u64,
    run: u64,
    finished: bool,
    failed: Option<String>,
}

impl Store {
    fn write(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let offset = (self.head % PIECE as u64) as usize;
            let take = data.len().min(PIECE - offset);
            let piece = self.pieces.entry(self.head / PIECE as u64).or_insert_with(|| Vec::with_capacity(PIECE));
            if piece.len() < PIECE {
                piece.truncate(offset);
                piece.extend_from_slice(&data[..take]);
            }
            self.head += take as u64;
            data = &data[take..];
        }
        let keep = self.reader.saturating_sub(BEHIND) / PIECE as u64;
        self.pieces.retain(|index, _| *index == 0 || *index >= keep);
    }

    fn read(&self, position: u64, out: &mut [u8]) -> usize {
        let offset = (position % PIECE as u64) as usize;
        let Some(data) = self.pieces.get(&(position / PIECE as u64)).and_then(|p| p.get(offset..)) else { return 0 };
        let take = data.len().min(out.len());
        out[..take].copy_from_slice(&data[..take]);
        take
    }
}

#[derive(Default)]
struct Shared {
    store: Mutex<Store>,
    changed: Condvar,
    space: Notify,
}

impl Shared {
    fn hold(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, store: MutexGuard<'a, Store>) -> MutexGuard<'a, Store> {
        self.changed.wait_timeout(store, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0
    }

    fn update(&self, run: u64, change: impl FnOnce(&mut Store)) -> bool {
        let mut store = self.hold();
        let current = store.run == run;
        if current {
            change(&mut store);
        }
        drop(store);
        self.changed.notify_all();
        current
    }

    async fn room(&self, run: u64) -> bool {
        loop {
            let freed = self.space.notified();
            {
                let store = self.hold();
                if store.run != run {
                    return false;
                }
                if store.head < store.reader + AHEAD {
                    return true;
                }
            }
            let _ = tokio::time::timeout(Duration::from_secs(5), freed).await;
        }
    }
}

async fn download(target: &str, mut at: u64, run: u64, shared: &Shared, whole: bool) -> Result<u64, String> {
    let base = if whole { 0 } else { at };
    let mut tries = 0;
    loop {
        let result = direct::open(target, at - base).await;
        let mut media = match result {
            Ok(media) => media,
            Err(e) if tries >= 3 => return Err(e),
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(400 << tries)).await;
                tries += 1;
                continue;
            }
        };
        let total = media.total;
        at = base + media.start;
        let begun = shared.update(run, |store| {
            store.head = at;
            store.opened = true;
            if whole {
                store.total = store.total.or(total);
            }
        });
        if !begun {
            return Err("replaced".into());
        }
        let before = at;
        let mut broke = None;
        while let Some(chunk) = media.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(e) => {
                    broke = Some(e.to_string());
                    break;
                }
            };
            if !shared.room(run).await || !shared.update(run, |store| store.write(&chunk)) {
                return Err("replaced".into());
            }
            at += chunk.len() as u64;
        }
        if total.is_none_or(|total| at - base >= total) {
            return Ok(at);
        }
        let why = broke.unwrap_or_else(|| "closed early".into());
        riff_core::logger::log("warn", &format!("stream stopped at {} of {total:?} (from {}): {why}", at - base, before - base));
        tries = if at > before { 0 } else { tries + 1 };
        if tries > 3 || (at == base && tries > 1) {
            return Err("connection lost".into());
        }
        if tries > 0 {
            tokio::time::sleep(Duration::from_millis(200 << tries)).await;
        }
    }
}

async fn fetch(parts: Vec<String>, whole: bool, start: u64, run: u64, shared: Arc<Shared>) {
    let mut at = start;
    for part in &parts {
        match download(part, at, run, &shared, whole).await {
            Ok(end) => at = end,
            Err(e) => {
                shared.update(run, |store| store.failed = Some(e));
                return;
            }
        }
    }
    shared.update(run, |store| {
        store.finished = true;
        store.total = Some(store.total.unwrap_or(at));
    });
}

pub struct Remote {
    parts: Vec<String>,
    whole: bool,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    runtime: Handle,
    position: u64,
    length: Option<u64>,
    job: Option<JoinHandle<()>>,
}

impl Remote {
    pub fn open(target: &str, runtime: Handle, stop: Arc<AtomicBool>) -> Result<Self, String> {
        Self::begin(vec![target.into()], true, runtime, stop)
    }

    pub fn join(parts: Vec<String>, runtime: Handle, stop: Arc<AtomicBool>) -> Result<Self, String> {
        Self::begin(parts, false, runtime, stop)
    }

    fn begin(parts: Vec<String>, whole: bool, runtime: Handle, stop: Arc<AtomicBool>) -> Result<Self, String> {
        let shared = Arc::<Shared>::default();
        let mut remote =
            Self { parts, whole, shared: shared.clone(), stop, runtime, position: 0, length: None, job: None };
        remote.start(0);
        let until = Instant::now() + PATIENCE;
        let mut store = shared.hold();
        while !store.opened || (store.pieces.get(&0).is_none_or(|p| p.len() < 8) && !store.finished) {
            if let Some(error) = store.failed.take() {
                return Err(error);
            }
            if remote.stop.load(Ordering::Relaxed) || Instant::now() > until {
                return Err("timed out".into());
            }
            store = shared.wait(store);
        }
        remote.length = store.total;
        drop(store);
        Ok(remote)
    }

    fn start(&mut self, at: u64) {
        let run = {
            let mut store = self.shared.hold();
            store.run += 1;
            store.reader = at;
            store.head = at / PIECE as u64 * PIECE as u64;
            store.finished = false;
            store.failed = None;
            (store.run, store.head)
        };
        self.shared.space.notify_waiters();
        if let Some(job) = self.job.take() {
            job.abort();
        }
        let job = fetch(self.parts.clone(), self.whole, run.1, run.0, self.shared.clone());
        self.job = Some(self.runtime.spawn(job));
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.shared.hold().run += 1;
        if let Some(job) = self.job.take() {
            job.abort();
        }
    }
}

impl Read for Remote {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.length.is_some_and(|total| self.position >= total) {
            return Ok(0);
        }
        let shared = self.shared.clone();
        let mut until = Instant::now() + PATIENCE;
        let mut restarted = 0;
        let mut store = shared.hold();
        loop {
            store.reader = self.position;
            let got = store.read(self.position, out);
            if got > 0 {
                drop(store);
                shared.space.notify_waiters();
                self.position += got as u64;
                return Ok(got);
            }
            if store.finished && self.position >= store.total.unwrap_or(0) {
                return Ok(0);
            }
            if self.stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let away = self.position < store.head || self.position > store.head + REACH || store.finished;
            if away && self.whole {
                drop(store);
                self.start(self.position);
                store = shared.hold();
            } else if let Some(error) = store.failed.clone() {
                if restarted >= 1 || !self.whole {
                    return Err(io::Error::other(error));
                }
                restarted += 1;
                drop(store);
                self.start(self.position);
                until = Instant::now() + PATIENCE;
                store = shared.hold();
            } else if Instant::now() > until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            store = shared.wait(store);
        }
    }
}

impl Seek for Remote {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(at) => at as i64,
            SeekFrom::Current(by) => self.position as i64 + by,
            SeekFrom::End(by) => self.length.ok_or(io::ErrorKind::Unsupported)? as i64 + by,
        };
        self.position = u64::try_from(target).map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

impl MediaSource for Remote {
    fn is_seekable(&self) -> bool {
        self.whole && self.length.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        let store = self.shared.hold();
        let tagless = store.pieces.get(&0).is_some_and(|p| p.get(4..8) == Some(b"ftyp") || p.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]));
        self.length.filter(|_| !tagless)
    }
}

pub struct Segment {
    pub starts: f64,
    pub target: String,
}

pub struct Playlist {
    pub header: Option<String>,
    pub segments: Vec<Segment>,
    pub duration: f64,
}

pub fn playlist(text: &str, base: &str, wrap: impl Fn(&str) -> String) -> Option<Playlist> {
    let resolve = |path: &str| {
        if path.contains("://") {
            return wrap(path);
        }
        let origin_end = base.find("://").and_then(|i| base[i + 3..].find('/').map(|j| i + 3 + j)).unwrap_or(base.len());
        let plain = base.split(['?', '#']).next().unwrap_or(base);
        let folder = plain.rfind('/').filter(|i| *i >= origin_end).map_or(plain, |i| &plain[..i]);
        wrap(&if path.starts_with('/') { format!("{}{path}", &base[..origin_end]) } else { format!("{folder}/{path}") })
    };
    let mut list = Playlist { header: None, segments: Vec::new(), duration: 0.0 };
    let mut length = 0.0;
    for line in text.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            length = info.split(',').next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        } else if let Some(map) = line.strip_prefix("#EXT-X-MAP:") {
            list.header = map.split("URI=\"").nth(1).and_then(|v| v.split('"').next()).map(&resolve);
        } else if line.starts_with("#EXT-X-KEY") && !line.contains("METHOD=NONE") {
            return None;
        } else if !line.is_empty() && !line.starts_with('#') {
            list.segments.push(Segment { starts: list.duration, target: resolve(line) });
            list.duration += length;
        }
    }
    (list.duration > 0.0).then_some(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_survive_a_second_download() {
        let mut store = Store::default();
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        store.write(&data[..100_000]);
        store.head = 65536;
        store.write(&data[65536..]);
        let mut out = vec![0; 200_000];
        let mut at = 0;
        while at < out.len() {
            let got = store.read(at as u64, &mut out[at..]);
            assert!(got > 0);
            at += got;
        }
        assert_eq!(out, data);
        assert_eq!(store.read(200_000, &mut [0; 4]), 0);
    }

    #[test]
    fn playlists_resolve_their_parts() {
        let text = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4?a=1\"\n#EXTINF:9.9,\n/abs/1.m4s\n#EXTINF:5.1,\nhttps://b.c/2.m4s\n#EXT-X-ENDLIST";
        let list = playlist(text, "https://cdn.x/a/b/list.m3u8?sig=/z", |u| u.to_string()).unwrap();
        assert_eq!(list.header.as_deref(), Some("https://cdn.x/a/b/init.mp4?a=1"));
        assert_eq!(list.segments[0].target, "https://cdn.x/abs/1.m4s");
        assert_eq!(list.segments[1].target, "https://b.c/2.m4s");
        assert_eq!((list.segments[1].starts, list.duration), (9.9, 15.0));
        assert!(playlist("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128\n#EXTINF:3,\na", "https://a/b", |u| u.into()).is_none());
    }
}
