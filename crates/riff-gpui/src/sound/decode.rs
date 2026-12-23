use super::dsp::Frame;
use super::source::{playlist, Playlist, Remote};
use riff_core::server::direct;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};
use tokio::runtime::Handle;

const QUEUE_SECONDS: usize = 2;

static CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
    let mut registry = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut registry);
    registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
    registry
});

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    File(PathBuf),
    Api(String),
    Hls(String),
}

#[derive(Default)]
pub struct Queue {
    pub frames: VecDeque<Frame>,
    pub rate: u32,
    pub start: f64,
    pub duration: Option<f64>,
    pub ended: bool,
    pub error: Option<String>,
    seek: Option<f64>,
}

#[derive(Default)]
pub struct Feed {
    queue: Mutex<Queue>,
    changed: Condvar,
    stop: Arc<AtomicBool>,
}

impl Feed {
    pub fn hold(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn seek(&self, to: f64) {
        let mut queue = self.hold();
        queue.seek = Some(to);
        queue.frames.clear();
        queue.start = to;
        queue.ended = false;
        drop(queue);
        self.changed.notify_all();
    }

    pub fn taken(&self) {
        self.changed.notify_all();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

pub struct Deck(Arc<Feed>);

impl Deck {
    pub fn open(input: Input, at: f64, runtime: Handle) -> std::io::Result<Self> {
        let feed = Arc::new(Feed::default());
        feed.hold().start = at;
        let worker = feed.clone();
        std::thread::Builder::new().name("riff-decode".into()).spawn(move || {
            if let Err(error) = run(&worker, &input, at, &runtime) {
                let mut queue = worker.hold();
                queue.error = Some(error);
            }
        })?;
        Ok(Self(feed))
    }
}

impl std::ops::Deref for Deck {
    type Target = Feed;

    fn deref(&self) -> &Feed {
        &self.0
    }
}

impl Drop for Deck {
    fn drop(&mut self) {
        {
            let _queue = self.0.hold();
            self.0.stop.store(true, Ordering::Relaxed);
        }
        self.0.changed.notify_all();
    }
}

struct Reader {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    base: TimeBase,
    origin: Timestamp,
    rate: u32,
    duration: Option<f64>,
}

fn reader(source: Box<dyn MediaSource>, extension: &str) -> Result<Reader, String> {
    probe(MediaSourceStream::new(source, Default::default()), extension)
}

fn probe(stream: MediaSourceStream<'static>, extension: &str) -> Result<Reader, String> {
    let mut hint = Hint::new();
    if !extension.is_empty() {
        hint.with_extension(extension);
    }
    let format = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| e.to_string())?;
    let track = format.default_track(TrackType::Audio).ok_or("no sound in this file")?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("unknown sound format")?;
    let rate = params.sample_rate.ok_or("unknown sample rate")?;
    let base = track.time_base.or(TimeBase::try_from_recip(rate)).ok_or("bad time base")?;
    let duration = track
        .duration
        .and_then(|d| base.calc_duration(d))
        .map(|t| t.as_secs_f64())
        .or(track.num_frames.map(|n| n as f64 / rate as f64))
        .filter(|d| *d > 0.0);
    let decoder = CODECS.make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(|e| e.to_string())?;
    let (id, origin) = (track.id, track.start_ts);
    Ok(Reader { format, decoder, track: id, base, origin, rate, duration })
}

impl Reader {
    fn rewind(self) -> Result<Self, String> {
        let duration = self.duration;
        let mut stream = self.format.into_inner();
        stream.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let mut fresh = probe(stream, "")?;
        fresh.duration = duration;
        Ok(fresh)
    }

    fn seconds(&self, at: Timestamp) -> f64 {
        let zero = self.base.calc_time_saturating(self.origin).as_secs_f64();
        self.base.calc_time_saturating(at).as_secs_f64() - zero
    }

    fn seek(&mut self, to: f64) -> bool {
        let zero = self.base.calc_time_saturating(self.origin).as_secs_f64();
        let Some(time) = Time::try_from_secs_f64((to + zero).max(0.0)) else { return false };
        let moved = self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) }).is_ok();
        self.decoder.reset();
        moved
    }
}

fn hls(target: &str, runtime: &Handle) -> Result<Playlist, String> {
    let text = runtime.block_on(direct::bytes(target)).ok_or("stream list unavailable")?;
    let base = target
        .split_once("url=")
        .and_then(|(_, url)| riff_core::js::decode_component(url.split('&').next().unwrap_or(url)))
        .unwrap_or_else(|| target.into());
    let wrap = |url: &str| format!("/api/audio-proxy?url={}", riff_core::js::encode_component(url));
    playlist(&String::from_utf8_lossy(&text), &base, wrap).ok_or_else(|| "unsupported stream list".into())
}

fn open(input: &Input, list: Option<&Playlist>, at: f64, feed: &Feed, runtime: &Handle) -> Result<(Reader, f64), String> {
    match (input, list) {
        (Input::File(path), _) => {
            let file = File::open(path).map_err(|e| e.to_string())?;
            let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            Ok((reader(Box::new(file), extension)?, 0.0))
        }
        (Input::Hls(_), Some(list)) => {
            let first = list.segments.partition_point(|s| s.starts <= at).saturating_sub(1);
            let parts = list.header.iter().cloned().chain(list.segments[first..].iter().map(|s| s.target.clone()));
            let remote = Remote::join(parts.collect(), runtime.clone(), feed.stop.clone())?;
            let mut reader = reader(Box::new(remote), "")?;
            reader.duration = Some(list.duration);
            Ok((reader, list.segments[first].starts))
        }
        (Input::Api(target) | Input::Hls(target), _) => {
            Ok((reader(Box::new(Remote::open(target, runtime.clone(), feed.stop.clone())?), "")?, 0.0))
        }
    }
}

fn run(feed: &Feed, input: &Input, at: f64, runtime: &Handle) -> Result<(), String> {
    let list = match input {
        Input::Hls(target) => Some(hls(target, runtime)?),
        _ => None,
    };
    let (mut source, mut base) = open(input, list.as_ref(), at, feed, runtime)?;
    {
        let mut queue = feed.hold();
        queue.rate = source.rate;
        queue.duration = source.duration;
        if at > 0.0 && queue.seek.is_none() {
            queue.seek = Some(at);
        }
    }
    let mut samples: Vec<f32> = Vec::new();
    let mut skip_to: Option<f64> = None;
    let (mut broken, mut finished, mut back) = (0, false, 0.0);
    loop {
        let seek = {
            let mut queue = feed.hold();
            let full = |q: &Queue| q.frames.len() >= q.rate as usize * QUEUE_SECONDS || q.ended;
            while queue.seek.is_none() && full(&queue) && !feed.stopped() {
                queue = feed.changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
            }
            queue.seek.take()
        };
        if feed.stopped() {
            return Ok(());
        }
        if let Some(to) = seek {
            if list.is_some() {
                (source, base) = open(input, list.as_ref(), to, feed, runtime)?;
            } else if finished {
                source = source.rewind()?;
                source.seek(to);
            } else if !source.seek(to) {
                (source, base) = open(input, None, 0.0, feed, runtime)?;
            }
            skip_to = Some(to);
            (broken, finished, back) = (0, false, 0.0);
        }
        let packet = match source.format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                finished = true;
                feed.hold().ended = true;
                continue;
            }
            Err(Error::ResetRequired) => {
                source.decoder.reset();
                continue;
            }
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                finished = true;
                feed.hold().ended = true;
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id != source.track {
            continue;
        }
        let time = base + source.seconds(packet.pts);
        if let Some(to) = skip_to.filter(|to| list.is_none() && time > to + 0.12 && back < *to) {
            back = if back == 0.0 { 6.0 } else { back * 3.0 };
            source.seek((to - back).max(0.0));
            continue;
        }
        let (rate, channels) = match source.decoder.decode(&packet) {
            Ok(audio) => {
                samples.clear();
                audio.copy_to_vec_interleaved(&mut samples);
                (audio.spec().rate(), audio.spec().channels().count().max(1))
            }
            Err(Error::DecodeError(_)) if broken < 200 => {
                broken += 1;
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        broken = 0;
        let frames = samples.len() / channels;
        let mut from = 0;
        if let Some(to) = skip_to {
            let late = ((to - time) * rate as f64).round();
            if late >= frames as f64 {
                continue;
            }
            from = late.max(0.0) as usize;
            skip_to = None;
        }
        let mut queue = feed.hold();
        if queue.seek.is_some() {
            continue;
        }
        queue.rate = rate;
        queue.frames.extend(samples[from * channels..].chunks_exact(channels).map(|f| match f {
            [one] => [*one, *one],
            [left, right] => [*left, *right],
            [left, right, centre, _, back_left, back_right, ..] => {
                let mix = |side: f32, back: f32| (side + 0.707 * centre + 0.707 * back) * 0.5;
                [mix(*left, *back_left), mix(*right, *back_right)]
            }
            [left, right, ..] => [*left, *right],
            [] => [0.0; 2],
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn drain(deck: &Deck, seconds: f64) -> Vec<Frame> {
        let until = Instant::now() + Duration::from_secs(20);
        let mut out = Vec::new();
        loop {
            let mut queue = deck.hold();
            assert!(queue.error.is_none(), "{:?} after {}", queue.error, out.len());
            assert!(Instant::now() < until, "stalled");
            out.extend(queue.frames.drain(..));
            let done = queue.ended || (queue.rate > 0 && out.len() as f64 >= seconds * queue.rate as f64);
            drop(queue);
            deck.taken();
            if done {
                return out;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn tone_of(frames: &[Frame], rate: u32) -> f64 {
        let ups = frames.windows(2).filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0).count();
        ups as f64 * rate as f64 / frames.len() as f64
    }

    #[test]
    fn every_format_plays_and_seeks() {
        let Ok(folder) = std::env::var("RIFF_TEST_MUSIC") else { return };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut seen = 0;
        let mut files: Vec<_> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let expected = [440.0, 660.0, 330.0, 550.0, 220.0, 880.0][name[..1].parse::<usize>().unwrap() - 1];
            let deck = Deck::open(Input::File(path.clone()), 0.0, runtime.handle().clone()).unwrap();
            let all = drain(&deck, 100.0);
            let rate = deck.hold().rate;
            let duration = deck.hold().duration;
            let length = all.len() as f64 / rate as f64;
            assert!((length - 12.0).abs() < 0.1, "{name}: {length}");
            assert!(duration.is_none_or(|d| (d - 12.0).abs() < 0.1), "{name}: {duration:?}");
            assert!((tone_of(&all[8000..all.len() - 8000], rate) - expected).abs() < 3.0, "{name}");
            deck.seek(7.5);
            let rest = drain(&deck, 100.0);
            let left = rest.len() as f64 / rate as f64;
            assert!((left - 4.5).abs() < 0.1, "{name}: {left} after seeking");
            seen += 1;
        }
        assert!(seen > 0);
    }

    #[test]
    fn a_missing_file_reports_an_error() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let deck = Deck::open(Input::File("/nope.mp3".into()), 0.0, runtime.handle().clone()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(deck.hold().error.is_some());
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::time::{Duration, Instant};

    fn pull(deck: &Deck, seconds: f64) -> Result<(f64, bool), String> {
        let until = Instant::now() + Duration::from_secs(25);
        let mut got = 0;
        loop {
            let mut queue = deck.hold();
            if let Some(e) = queue.error.take() {
                return Err(e);
            }
            if Instant::now() > until {
                return Err("stalled".into());
            }
            got += queue.frames.len();
            queue.frames.clear();
            let (rate, ended) = (queue.rate.max(1) as f64, queue.ended);
            drop(queue);
            deck.taken();
            if ended || got as f64 / rate >= seconds {
                return Ok((got as f64 / rate, ended));
            }
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    #[test]
    fn songs() {
        let Ok(path) = std::env::var("RIFF_TEST_SONGS") else { return };
        let songs: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let quality = std::env::var("RIFF_TEST_QUALITY").unwrap_or("low".into());
        for t in songs {
            let song: crate::track::Song = crate::track::Track::read(&t).unwrap();
            for attempt in std::env::var("RIFF_TEST_ATTEMPT").ok().and_then(|a| a.parse().ok()).unwrap_or(0)..3 {
            let began = Instant::now();
            let input = match runtime.block_on(crate::player::resolve(song.clone(), quality.clone(), attempt)) {
                Ok(input) => input,
                Err(e) => { println!("{} | attempt {attempt} no link: {e}", song.title); break }
            };
            let deck = Deck::open(input, 0.0, runtime.handle().clone()).unwrap();
            let first = pull(&deck, 4.0);
            let mut line = format!("{} | attempt {attempt} {:.1}s | start {first:?}", song.title, began.elapsed().as_secs_f32());
            if first.is_err() { println!("{line}"); continue }
            let length = deck.hold().duration.unwrap_or(song.duration);
            for part in [0.5, 0.9, 0.2, 0.97] {
                deck.seek(length * part);
                line += &format!(" | {part} {:?}", pull(&deck, 40.0));
            }
            println!("{line}");
            break;
            }
        }
    }
}
