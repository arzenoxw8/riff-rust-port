use crate::net;
use crate::sound::{Blend, Engine, Event, Filter, Hq, Input, Settings, Song as Sound};
use crate::store::{Store, now};
use crate::track::{Song, Track};
use gpui::{Context, Entity, EventEmitter, SharedString, Task};
use riff_core::discord;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::unbounded_channel;

const PREPARE_AFTER: f64 = 5.0;
const TICK: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    Off,
    One,
    All,
}

pub enum Said {
    Song,
    Moved,
    Notice(SharedString),
}

impl EventEmitter<Said> for Player {}

struct Upcoming {
    token: u64,
    index: usize,
    place: usize,
    song: Song,
}

#[derive(Default)]
struct Heard {
    ms: u64,
    saved: u64,
    counted: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sleep {
    At(Instant),
    SongEnd,
}

pub struct Player {
    store: Entity<Store>,
    engine: Option<Engine>,
    pub queue: Vec<Song>,
    pub index: usize,
    pub current: Option<Song>,
    pub context: SharedString,
    pub playing: bool,
    pub loading: bool,
    pub duration: f64,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub volume: f32,
    pub muted: bool,
    pub sound: Settings,
    pub hq: Hq,
    pub hq_on: bool,
    scrobbled: bool,
    parked: Option<f64>,
    order: Vec<usize>,
    place: usize,
    past: Vec<Song>,
    token: u64,
    sounding: u64,
    preparing: bool,
    upcoming: Option<Upcoming>,
    radio: bool,
    filling: bool,
    failures: u32,
    retried: u8,
    heard: Heard,
    last_tick: Instant,
    pub sleep: Option<Sleep>,
    blend: Option<Blend>,
    work: Option<Task<()>>,
    prepare_work: Option<Task<()>>,
}

fn dice(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

pub fn shuffled(queue: &[Song], first: usize, mut seed: u64) -> Vec<usize> {
    seed |= 1;
    let mut left: Vec<usize> = (0..queue.len()).filter(|i| *i != first).collect();
    for i in (1..left.len()).rev() {
        left.swap(i, (dice(&mut seed) % (i as u64 + 1)) as usize);
    }
    let mut order = Vec::with_capacity(queue.len());
    if first < queue.len() {
        order.push(first);
    }
    while !left.is_empty() {
        let last = order.last().map(|i: &usize| queue[*i].artist.clone()).unwrap_or_default();
        let pick = left.iter().take(24).position(|i| queue[*i].artist != last).unwrap_or(0);
        order.push(left.remove(pick));
    }
    order
}

fn stream_target(track: &Track, quality: &str, attempt: u8) -> String {
    let e = net::enc;
    let platform = if track.platform.is_empty() { "ytmusic" } else { &track.platform };
    let search = match track.text("searchQuery") {
        "" if track.artist.is_empty() => track.title.to_string(),
        "" => format!("{} - {}", track.artist, track.title),
        own => own.to_string(),
    };
    let id = if track.text("resolvedYtId").is_empty() { track.id.as_ref() } else { track.text("resolvedYtId") };
    let mut target = format!(
        "/api/stream-info?url={}&id={}&platform={}&title={}&artist={}&duration={}&thumbnail={}&quality={}&q={}",
        e(&track.url), e(id), e(platform), e(&track.title), e(&track.artist), track.duration, e(&track.cover), e(quality), e(&search)
    );
    if attempt > 0 {
        target.push_str(&format!("&bust={}", now()));
    }
    if attempt > 1 {
        target.push_str("&forceYtDlp=1");
    }
    target
}

pub fn input_of(stream: &str, hls: bool) -> Option<Input> {
    if let Some(at) = stream.find("/api/").filter(|_| stream.starts_with("http://127.0.0.1") || stream.starts_with("/api/")) {
        return Some(Input::Api(stream[at..].into()));
    }
    if !stream.starts_with("http") {
        return None;
    }
    let target = format!("/api/audio-proxy?url={}", net::enc(stream));
    Some(if hls || stream.contains(".m3u8") { Input::Hls(target) } else { Input::Api(target) })
}

pub async fn resolve(track: Song, quality: String, attempt: u8) -> Result<Input, String> {
    if track.is_local() {
        let path = if track.text("path").is_empty() { track.url.as_ref() } else { track.text("path") };
        if let Some(path) = path.strip_prefix("file://") {
            return Ok(Input::File(unescape(path).into()));
        }
        if path.starts_with('/') || path.get(1..3) == Some(":\\") {
            return Ok(Input::File(path.into()));
        }
        return Ok(Input::Api(format!("/api/library-file?id={}", net::enc(&track.id))));
    }
    let mut problem = String::from("This song could not be loaded");
    for attempt in attempt..=2 {
        let info = net::get(stream_target(&track, &quality, attempt)).await;
        if info["success"] == true {
            if let Some(input) = input_of(info["streamUrl"].as_str().unwrap_or(""), info["isHls"] == true) {
                return Ok(input);
            }
        }
        if let Some(text) = info["error"].as_str().filter(|e| !e.is_empty()) {
            problem = text.into();
        }
        if info["protected"] == true || info["refused"] == true {
            break;
        }
    }
    Err(problem)
}

pub fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

const SOUND_KEYS: [&str; 7] = ["speed", "speedPitch", "pitch", "reverb", "distortion", "echo", "volume"];

pub fn read_sound(value: &Value) -> Settings {
    let mut sound = Settings::default();
    let number = |v: &Value, normal: f32| v.as_f64().filter(|n| n.is_finite()).map_or(normal, |n| n as f32);
    let slots = [&mut sound.speed, &mut sound.speed_pitch, &mut sound.pitch, &mut sound.reverb, &mut sound.distortion, &mut sound.echo, &mut sound.volume];
    for (slot, key) in slots.into_iter().zip(SOUND_KEYS) {
        *slot = number(&value[key], *slot);
    }
    for (slot, key) in sound.eq.iter_mut().zip(["low", "mid", "high"]) {
        *slot = number(&value["eq"][key], 0.0);
    }
    if let Some(bands) = value["eqBands"].as_array().filter(|b| b.len() == 10) {
        for (slot, band) in sound.bands.iter_mut().zip(bands) {
            *slot = number(band, 0.0);
        }
    }
    sound
}

pub fn write_sound(sound: &Settings) -> Value {
    let round = |n: f32| (n as f64 * 1000.0).round() / 1000.0;
    let values = [sound.speed, sound.speed_pitch, sound.pitch, sound.reverb, sound.distortion, sound.echo, sound.volume];
    let mut out: Value = SOUND_KEYS.iter().zip(values).map(|(k, v)| (k.to_string(), json!(round(v)))).collect();
    out["eq"] = json!({ "low": round(sound.eq[0]), "mid": round(sound.eq[1]), "high": round(sound.eq[2]) });
    out["eqBands"] = sound.bands.iter().map(|b| json!(round(*b))).collect();
    out
}

impl Player {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let (events, mut inbox) = unbounded_channel();
        let engine = Engine::start(net::runtime().handle().clone(), events).ok();
        cx.spawn(async move |this, cx| {
            while let Some(event) = inbox.recv().await {
                if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let s = store.read(cx);
        let last = s.parsed("riff_last_playback_state");
        let mut queue = Track::list(&last["queue"]);
        let current = Track::read(&last["track"]);
        let mut index = last["queueIndex"].as_u64().unwrap_or(0) as usize;
        if let Some(track) = &current {
            if queue.get(index).is_none_or(|q| !q.same(track)) {
                index = queue.iter().position(|q| q.same(track)).unwrap_or_else(|| {
                    queue.insert(0, track.clone());
                    0
                });
            }
        }
        let kept = s.flag("riff_persist_sound_settings", false);
        let hq = if kept { s.parsed("riff_hq_settings") } else { Value::Null };
        let boost = |key: &str| hq[key].as_f64().unwrap_or(0.0).clamp(-50.0, 50.0) as f32;
        let mut player = Self {
            shuffle: s.flag("riff_shuffle", false),
            repeat: match s.text("riff_repeat") {
                "1" => Repeat::One,
                "2" => Repeat::All,
                _ => Repeat::Off,
            },
            volume: s.number("riff_volume").unwrap_or(0.85).clamp(0.0, 1.0) as f32,
            muted: s.flag("riff_muted", false),
            sound: if kept { read_sound(&s.parsed("riff_audio_settings")) } else { Settings::default() },
            hq: Hq { engine: hq["engine"].as_str().unwrap_or("hqmusic-3").into(), vocal: boost("vocal"), air: boost("air"), bass: boost("bass") },
            hq_on: kept && s.flag("riff_hq_enabled", false),
            scrobbled: false,
            parked: current.as_ref().map(|_| last["currentTime"].as_f64().unwrap_or(0.0)),
            duration: current.as_ref().map_or(0.0, |t| t.duration),
            store,
            engine,
            queue,
            index,
            current,
            context: SharedString::default(),
            playing: false,
            loading: false,
            order: Vec::new(),
            place: 0,
            past: Vec::new(),
            token: 0,
            sounding: 0,
            preparing: false,
            upcoming: None,
            radio: false,
            filling: false,
            failures: 0,
            retried: 0,
            heard: Heard::default(),
            last_tick: Instant::now(),
            sleep: None,
            blend: None,
            work: None,
            prepare_work: None,
        };
        player.reshuffle();
        player.apply_volume();
        player.apply_options(cx);
        player.send_sound();
        player
    }

    pub fn engine(&self) -> Option<&Engine> {
        self.engine.as_ref()
    }

    fn send_sound(&self) {
        if let Some(engine) = &self.engine {
            engine.sound(self.sound.clone());
            engine.enhance(self.hq_on.then(|| self.hq.clone()));
        }
    }

    pub fn save_sound(&self, cx: &mut Context<Self>) {
        let (sound, hq, on) = (write_sound(&self.sound), &self.hq, self.hq_on);
        let hq = json!({ "engine": hq.engine, "preset": "studio", "vocal": hq.vocal, "air": hq.air, "bass": hq.bass });
        self.store.update(cx, |s, cx| {
            if s.flag("riff_persist_sound_settings", false) {
                s.set("riff_audio_settings", sound, cx);
                s.set("riff_hq_settings", hq, cx);
                s.set_flag("riff_hq_enabled", on, cx);
            }
        });
    }

    fn use_output(&self, cx: &Context<Self>) {
        let device = self.store.read(cx).text("riff_audio_output_device").to_string();
        if !device.is_empty() && device != "default" {
            net::runtime().spawn(async move {
                if let Err(problem) = riff_core::outputs::select(&device).await {
                    riff_core::logger::log("warn", &format!("Audio output: {problem}"));
                }
            });
        }
    }

    fn scrobble(&self, target: &'static str, cx: &Context<Self>) {
        let store = self.store.read(cx);
        let key = store.text("riff_lastfm_sk");
        let Some(track) = self.current.as_ref().filter(|_| !key.is_empty() && store.flag("riff_lastfm_enabled", true)) else { return };
        let body = json!({
            "sk": key, "apiKey": store.text("riff_lastfm_apikey"), "apiSecret": store.text("riff_lastfm_apisecret"),
            "artist": track.artist.as_ref(), "track": track.title.as_ref(), "album": track.album.as_ref(),
            "duration": self.duration.round(), "timestamp": (now() / 1000).saturating_sub(self.position() as u64)
        });
        cx.spawn(async move |_, _| {
            let reply = net::post(target, body).await;
            if reply["success"] == false {
                riff_core::logger::log("warn", &format!("Last.fm: {}", reply["error"].as_str().unwrap_or("no answer")));
            }
        })
        .detach();
    }

    fn apply_volume(&self) {
        if let Some(engine) = &self.engine {
            engine.volume(self.volume, self.muted);
        }
    }

    pub fn apply_options(&self, cx: &Context<Self>) {
        let Some(engine) = &self.engine else { return };
        let store = self.store.read(cx);
        let fade = store.number("riff_crossfade").unwrap_or(0.0).clamp(0.0, 12.0);
        let once = self.repeat == Repeat::One;
        engine.crossfade(if once { 0.0 } else { fade });
        engine.blend(self.blend.clone().filter(|_| !once));
        engine.normalize(store.flag("riff_audio_normalize", false));
    }

    pub fn choose_next(&mut self, song: &Track, cx: &mut Context<Self>) {
        let Some(at) = self.queue.iter().position(|q| q.same(song)).filter(|at| self.shuffle && *at != self.index) else { return };
        if self.order.get(self.place + 1) == Some(&at) {
            return;
        }
        if let Some(old) = self.order.iter().position(|i| *i == at) {
            self.order.remove(old);
            self.place -= usize::from(old < self.place);
        }
        self.order.insert((self.place + 1).min(self.order.len()), at);
        self.forget_next();
        cx.notify();
    }

    pub fn use_plugins(&mut self, blend: Option<Blend>, filters: Vec<Filter>, cx: &mut Context<Self>) {
        self.blend = blend;
        if let Some(engine) = &self.engine {
            engine.filters(filters);
        }
        self.apply_options(cx);
    }

    pub fn apply_sound(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        change(self);
        self.send_sound();
        cx.notify();
    }

    pub fn position(&self) -> f64 {
        if let Some(at) = self.parked {
            return at;
        }
        let at = self.engine.as_ref().and_then(Engine::position).filter(|(id, _)| *id == self.sounding).map_or(0.0, |(_, at)| at);
        if self.duration > 0.0 { at.min(self.duration) } else { at }
    }

    fn quality(&self, cx: &Context<Self>) -> String {
        match self.store.read(cx).text("riff_audio_quality") {
            "" => "medium".into(),
            own => own.into(),
        }
    }

    pub fn play(&mut self, songs: Vec<Song>, index: usize, context: impl Into<SharedString>, cx: &mut Context<Self>) {
        if songs.is_empty() {
            return;
        }
        self.context = context.into();
        self.radio = self.context == "radio";
        self.queue = songs;
        self.index = index.min(self.queue.len() - 1);
        self.reshuffle();
        self.begin(0.0, true, cx);
    }

    pub fn play_shuffled(&mut self, songs: Vec<Song>, context: impl Into<SharedString>, cx: &mut Context<Self>) {
        if songs.is_empty() {
            return;
        }
        self.shuffle = true;
        self.store.update(cx, |s, cx| s.set_flag("riff_shuffle", true, cx));
        let mut seed = now() | 1;
        let first = (dice(&mut seed) % songs.len() as u64) as usize;
        self.play(songs, first, context, cx);
    }

    pub fn play_wave(&mut self, songs: Vec<Song>, cx: &mut Context<Self>) {
        self.play(songs, 0, "wave", cx);
        self.radio = true;
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn take_over(&mut self, songs: Vec<Song>, index: usize, at: f64, playing: bool, cx: &mut Context<Self>) {
        self.play(songs, index, "device", cx);
        self.seek(at, cx);
        if !playing {
            self.pause(cx);
        }
    }

    pub fn play_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.queue.len() {
            self.index = index;
            self.place = self.order.iter().position(|i| *i == index).unwrap_or(self.place);
            self.begin(0.0, true, cx);
        }
    }

    fn reshuffle(&mut self) {
        self.order = if self.shuffle { shuffled(&self.queue, self.index, now()) } else { Vec::new() };
        self.place = 0;
        self.forget_next();
    }

    fn forget_next(&mut self) {
        self.preparing = false;
        self.prepare_work = None;
        if self.upcoming.take().is_some()
            && let Some(engine) = &self.engine
        {
            engine.next(None);
        }
    }

    fn begin(&mut self, from: f64, remember: bool, cx: &mut Context<Self>) {
        let Some(track) = self.queue.get(self.index).cloned() else { return };
        self.save_heard(cx);
        if remember
            && let Some(old) = self.current.take().filter(|old| !old.same(&track))
        {
            self.past.push(old);
            if self.past.len() > 100 {
                self.past.remove(0);
            }
        }
        self.forget_next();
        self.current = Some(track.clone());
        self.duration = track.duration;
        self.heard = Heard::default();
        self.scrobbled = false;
        self.retried = 0;
        self.parked = Some(from);
        self.playing = true;
        self.store.update(cx, |s, cx| s.played(&track, cx));
        self.load(track, from, 0, cx);
        self.remember(cx);
        cx.emit(Said::Song);
        cx.notify();
    }

    fn load(&mut self, track: Song, from: f64, attempt: u8, cx: &mut Context<Self>) {
        self.token += 1;
        let token = self.token;
        self.loading = true;
        if let Some(engine) = &self.engine {
            engine.stop();
        }
        let quality = self.quality(cx);
        self.work = Some(cx.spawn(async move |this, cx| {
            let input = resolve(track.clone(), quality, attempt).await;
            let _ = this.update(cx, |this, cx| {
                if this.token != token {
                    return;
                }
                match input {
                    Ok(input) => {
                        let sound = this.sound_of(token, &track, input, from, cx);
                        this.sounding = token;
                        if let Some(engine) = &this.engine {
                            engine.play(sound);
                            if !this.playing {
                                engine.pause();
                            }
                        }
                    }
                    Err(problem) => this.failed(problem, cx),
                }
                cx.notify();
            });
        }));
    }

    fn sound_of(&self, id: u64, track: &Track, input: Input, from: f64, cx: &Context<Self>) -> Sound {
        let (start, until) = self.store.read(cx).trim(track);
        Sound { id, input, from: from.max(start), until, length: (track.duration > 0.0).then_some(track.duration) }
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Ready { id, duration } if id == self.token => {
                self.loading = false;
                self.parked = None;
                self.failures = 0;
                if let Some(duration) = duration.filter(|d| *d > 0.0) {
                    self.duration = duration;
                }
                self.presence(cx);
                self.use_output(cx);
                self.scrobble("/api/lastfm/now-playing", cx);
            }
            Event::Switched { id } => {
                if let Some(next) = self.upcoming.take_if(|n| n.token == id) {
                    self.save_heard(cx);
                    if let Some(old) = self.current.take() {
                        self.past.push(old);
                    }
                    self.token = id;
                    self.sounding = id;
                    (self.index, self.place) = (next.index, next.place);
                    self.duration = next.song.duration;
                    self.current = Some(next.song.clone());
                    self.heard = Heard::default();
        self.scrobbled = false;
                    self.preparing = false;
                    self.retried = 0;
                    self.store.update(cx, |s, cx| s.played(&next.song, cx));
                    self.remember(cx);
                    self.presence(cx);
                    self.scrobble("/api/lastfm/now-playing", cx);
                    cx.emit(Said::Song);
                }
            }
            Event::Ended { id } if id == self.token => {
                self.save_heard(cx);
                if self.sleep == Some(Sleep::SongEnd) {
                    self.sleep = None;
                    self.parked = Some(0.0);
                    self.heard = Heard::default();
                    self.pause(cx);
                } else if self.repeat == Repeat::One {
                    self.begin(0.0, false, cx);
                } else {
                    self.advance(cx);
                }
            }
            Event::Failed { id, error } if id == self.token => {
                let at = self.position();
                let title = self.current.as_ref().map(|t| t.title.to_string()).unwrap_or_default();
                riff_core::logger::log("warn", &format!("{title} stopped at {at:.0}s, try {}: {error}", self.retried));
                match self.current.clone().filter(|_| self.retried < 2) {
                    Some(track) => {
                        self.retried += 1;
                        self.parked = Some(at);
                        self.load(track, at, self.retried, cx);
                    }
                    None => self.failed(error, cx),
                }
            }
            Event::Failed { id, error } if self.upcoming.as_ref().is_some_and(|n| n.token == id) => {
                riff_core::logger::log("warn", &format!("next song: {error}"));
                self.forget_next();
                self.preparing = true;
            }
            Event::Buffering(on) => self.loading = on && self.playing,
            _ => return,
        }
        cx.notify();
    }

    fn failed(&mut self, problem: String, cx: &mut Context<Self>) {
        self.loading = false;
        self.failures += 1;
        let title = self.current.as_ref().map(|t| t.title.to_string()).unwrap_or_default();
        cx.emit(Said::Notice(format!("{title}: {problem}").into()));
        if self.failures < 3 && self.queue.len() > 1 && self.playing && self.repeat != Repeat::One {
            self.advance(cx);
        } else {
            self.playing = false;
        }
    }

    fn upcoming_index(&self, cx: &Context<Self>) -> Option<(usize, usize)> {
        let store = self.store.read(cx);
        let allowed = |i: usize| self.queue.get(i).is_some_and(|t| !store.is_blocked(t));
        if self.shuffle {
            let next = (self.place + 1..self.order.len()).find(|p| allowed(self.order[*p])).map(|p| (self.order[p], p));
            return next.or_else(|| {
                (self.repeat == Repeat::All).then(|| self.order.iter().position(|i| allowed(*i))).flatten().map(|p| (self.order[p], p))
            });
        }
        let after = (self.index + 1..self.queue.len()).find(|i| allowed(*i));
        after.or_else(|| (self.repeat == Repeat::All).then(|| (0..self.queue.len()).find(|i| allowed(*i))).flatten()).map(|i| (i, 0))
    }

    fn advance(&mut self, cx: &mut Context<Self>) {
        match self.upcoming_index(cx) {
            Some((index, place)) => {
                (self.index, self.place) = (index, place);
                self.begin(0.0, true, cx);
            }
            None if self.radio || self.store.read(cx).flag("riff_autoplay", true) => {
                self.loading = true;
                self.fill(true, cx);
            }
            None => {
                self.index = self.order.first().copied().unwrap_or(0);
                self.place = 0;
                self.begin(0.0, true, cx);
                self.playing = false;
            }
        }
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        if self.current.is_some() {
            self.playing = true;
            self.failures = 0;
            self.advance(cx);
            cx.notify();
        }
    }

    pub fn previous(&mut self, cx: &mut Context<Self>) {
        if self.position() > 3.0 {
            return self.seek(0.0, cx);
        }
        if let Some(old) = self.past.pop() {
            self.index = self.queue.iter().position(|t| t.same(&old)).unwrap_or_else(|| {
                self.queue.insert(self.index, old);
                self.order.iter_mut().filter(|i| **i >= self.index).for_each(|i| *i += 1);
                self.index
            });
            self.place = self.order.iter().position(|i| *i == self.index).unwrap_or(0);
        } else if self.queue.is_empty() {
            return;
        } else {
            self.index = self.index.checked_sub(1).unwrap_or(self.queue.len() - 1);
        }
        self.begin(0.0, false, cx);
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.playing { self.pause(cx) } else { self.resume(cx) }
    }

    pub fn sleep_in(&mut self, sleep: Option<Sleep>, cx: &mut Context<Self>) {
        self.sleep = sleep;
        if sleep == Some(Sleep::SongEnd) {
            self.forget_next();
        }
        cx.notify();
    }

    pub fn sleep_label(&self) -> Option<String> {
        self.sleep.map(|sleep| match sleep {
            Sleep::SongEnd => "stops when this song ends".into(),
            Sleep::At(end) => {
                let minutes = end.saturating_duration_since(Instant::now()).as_secs().div_ceil(60);
                format!("stops in {minutes} minute{}", if minutes == 1 { "" } else { "s" })
            }
        })
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        let Some(track) = self.current.clone() else { return };
        self.playing = true;
        self.last_tick = Instant::now();
        match self.parked {
            Some(at) if !self.loading => self.load(track, at, 0, cx),
            Some(_) => {}
            None => {
                if let Some(engine) = &self.engine {
                    engine.resume();
                }
            }
        }
        self.presence(cx);
        cx.notify();
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        self.playing = false;
        if let Some(engine) = &self.engine {
            engine.pause();
        }
        self.save_heard(cx);
        self.remember(cx);
        self.presence(cx);
        cx.notify();
    }

    pub fn seek(&mut self, to: f64, cx: &mut Context<Self>) {
        let to = to.clamp(0.0, if self.duration > 0.0 { self.duration } else { f64::MAX });
        if self.parked.is_some() {
            self.parked = Some(to);
            if self.loading
                && let Some(track) = self.current.clone()
            {
                self.load(track, to, 0, cx);
            }
        } else if let Some(engine) = &self.engine {
            engine.seek(to);
        }
        self.presence(cx);
        cx.emit(Said::Moved);
        cx.notify();
    }

    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume.clamp(0.0, 1.0);
        self.muted = false;
        self.save_volume(cx);
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.save_volume(cx);
    }

    fn save_volume(&mut self, cx: &mut Context<Self>) {
        self.apply_volume();
        let (volume, muted) = ((self.volume as f64 * 1000.0).round() / 1000.0, self.muted);
        self.store.update(cx, |s, cx| {
            s.set("riff_volume", volume, cx);
            s.set_flag("riff_muted", muted, cx);
        });
        cx.notify();
    }

    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        self.shuffle = !self.shuffle;
        self.reshuffle();
        let on = self.shuffle;
        self.store.update(cx, |s, cx| s.set_flag("riff_shuffle", on, cx));
        cx.notify();
    }

    pub fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        let (repeat, saved) = match self.repeat {
            Repeat::Off => (Repeat::All, "2"),
            Repeat::All => (Repeat::One, "1"),
            Repeat::One => (Repeat::Off, "0"),
        };
        self.repeat = repeat;
        self.forget_next();
        self.store.update(cx, |s, cx| s.set("riff_repeat", saved, cx));
        self.apply_options(cx);
        cx.notify();
    }

    pub fn play_next(&mut self, track: Song, cx: &mut Context<Self>) {
        if self.current.is_none() {
            return self.play(vec![track], 0, "queue", cx);
        }
        let at = (self.index + 1).min(self.queue.len());
        self.queue.insert(at, track);
        self.order.iter_mut().filter(|i| **i >= at).for_each(|i| *i += 1);
        if self.shuffle {
            self.order.insert((self.place + 1).min(self.order.len()), at);
        }
        self.forget_next();
        cx.notify();
    }

    pub fn enqueue(&mut self, tracks: Vec<Song>, cx: &mut Context<Self>) {
        if self.current.is_none() {
            return self.play(tracks, 0, "queue", cx);
        }
        for track in tracks {
            if self.shuffle {
                self.order.push(self.queue.len());
            }
            self.queue.push(track);
        }
        self.forget_next();
        cx.notify();
    }

    pub fn remove(&mut self, at: usize, cx: &mut Context<Self>) {
        if at >= self.queue.len() || at == self.index {
            return;
        }
        self.queue.remove(at);
        if at < self.index {
            self.index -= 1;
        }
        if let Some(p) = self.order.iter().position(|i| *i == at) {
            self.order.remove(p);
            if p < self.place {
                self.place -= 1;
            }
        }
        self.order.iter_mut().filter(|i| **i > at).for_each(|i| *i -= 1);
        self.forget_next();
        cx.notify();
    }

    pub fn move_song(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.queue.len() || to >= self.queue.len() {
            return;
        }
        let track = self.queue.remove(from);
        self.queue.insert(to, track);
        let shift = |i: usize| match i {
            i if i == from => to,
            i if from < i && i <= to => i - 1,
            i if to <= i && i < from => i + 1,
            i => i,
        };
        self.index = shift(self.index);
        self.order.iter_mut().for_each(|i| *i = shift(*i));
        self.forget_next();
        cx.notify();
    }

    pub fn clear_queue(&mut self, cx: &mut Context<Self>) {
        self.queue = self.current.iter().cloned().collect();
        self.index = 0;
        self.reshuffle();
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let passed = self.last_tick.elapsed();
        self.last_tick = Instant::now();
        if matches!(self.sleep, Some(Sleep::At(end)) if Instant::now() >= end) {
            self.sleep = None;
            if self.playing {
                self.pause(cx);
            }
            cx.notify();
        }
        if !self.playing || self.loading || self.parked.is_some() {
            return;
        }
        if passed < Duration::from_secs(5) {
            self.heard.ms += passed.as_millis() as u64;
        }
        if !self.scrobbled && self.duration > 30.0 && self.heard.ms as f64 >= (self.duration * 500.0).min(240_000.0) {
            self.scrobbled = true;
            self.scrobble("/api/lastfm/scrobble", cx);
        }
        let needed = if self.duration > 0.0 && self.duration < 40.0 { (self.duration * 600.0).max(8000.0) as u64 } else { 25000 };
        if (!self.heard.counted && self.heard.ms >= needed) || (self.heard.counted && self.heard.ms - self.heard.saved >= 10000) {
            self.save_heard(cx);
        }
        if self.position() > PREPARE_AFTER.min(self.duration * 0.3) {
            self.prepare(cx);
        }
    }

    fn save_heard(&mut self, cx: &mut Context<Self>) {
        let Some(track) = self.current.clone() else { return };
        let needed = if self.duration > 0.0 && self.duration < 40.0 { (self.duration * 600.0).max(8000.0) as u64 } else { 25000 };
        let first = !self.heard.counted && self.heard.ms >= needed;
        let fresh = self.heard.ms - self.heard.saved;
        if first || (self.heard.counted && fresh >= 1000) {
            self.heard.counted = true;
            self.heard.saved = self.heard.ms;
            self.store.update(cx, |s, cx| s.listened(&track, first, fresh, cx));
        }
    }

    fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.preparing || self.upcoming.is_some() || self.sleep == Some(Sleep::SongEnd) {
            return;
        }
        let next = if self.repeat == Repeat::One { Some((self.index, self.place)) } else { self.upcoming_index(cx) };
        let Some((index, place)) = next else {
            if self.radio || self.store.read(cx).flag("riff_autoplay", true) {
                self.preparing = true;
                self.fill(false, cx);
            }
            return;
        };
        let Some(song) = self.queue.get(index).cloned() else { return };
        self.preparing = true;
        let (token, quality) = (self.token, self.quality(cx));
        self.prepare_work = Some(cx.spawn(async move |this, cx| {
            let Ok(input) = resolve(song.clone(), quality, 0).await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.token != token {
                    return;
                }
                let sound = this.sound_of(token + 1, &song, input, 0.0, cx);
                this.upcoming = Some(Upcoming { token: token + 1, index, place, song });
                if let Some(engine) = &this.engine {
                    engine.next(Some(sound));
                }
            });
        }));
    }

    fn fill(&mut self, play: bool, cx: &mut Context<Self>) {
        if self.filling && !play {
            return;
        }
        let Some(current) = self.current.clone() else { return };
        self.filling = true;
        let token = self.token;
        let store = self.store.read(cx);
        let recent: Vec<Song> = self.queue.iter().rev().take(60).chain(store.history.iter().take(35)).cloned().collect();
        let blocked = store.parsed("riff_blocked_artists");
        let artist = current.artists().into_iter().next().unwrap_or_default();
        let mut seeds: Vec<&Song> = vec![&current];
        seeds.extend(self.queue.iter().rev().filter(|t| !t.same(&current)).take(2));
        let body = json!({
            "platform": "youtube", "limit": 15, "refresh": true, "history": [], "favorites": [],
            "seeds": seeds.iter().map(|t| json!({ "artist": t.artist.as_ref(), "title": t.title.as_ref(), "id": t.id.as_ref(), "weight": 3 })).collect::<Value>(),
            "avoid": {
                "ids": recent.iter().map(|t| Value::from(t.key())).collect::<Value>(),
                "keys": recent.iter().map(|t| Value::from(t.name_key())).collect::<Value>(),
                "artists": if blocked.is_array() { blocked } else { json!([]) }
            }
        });
        let task = cx.spawn(async move |this, cx| {
            let similar = net::post("/api/vibe", body);
            let own = net::get(format!("/api/artist?name={}", net::enc(&artist)));
            let (similar, own) = tokio::join!(similar, own);
            let own = Track::list(&own["artist"]["tracks"]);
            let mut found: Vec<Song> = own.iter().take(12).cloned().collect();
            let mut mixed: Vec<Song> = Vec::new();
            let mut used: HashSet<String> = recent.iter().flat_map(|t| [t.id.to_string(), t.name_key()]).filter(|k| !k.is_empty()).collect();
            let mut fresh = |t: &Song| {
                let (id, name) = (t.id.to_string(), t.name_key());
                let new = !used.contains(&id) && !used.contains(&name);
                used.extend([id, name].into_iter().filter(|k| !k.is_empty()));
                new
            };
            found.retain(&mut fresh);
            found.truncate(3);
            let similar: Vec<Song> = Track::list(&similar["tracks"]).into_iter().filter(&mut fresh).collect();
            let rest = found.split_off(found.len().min(2));
            mixed.extend(found);
            mixed.extend(similar);
            mixed.extend(rest);
            let _ = this.update(cx, |this, cx| {
                this.filling = false;
                if this.token != token {
                    return;
                }
                this.preparing = false;
                if mixed.is_empty() {
                    this.preparing = !play;
                    if play {
                        this.loading = false;
                        this.playing = false;
                        cx.emit(Said::Notice("No similar songs were found to continue with".into()));
                    }
                } else {
                    let at = this.queue.len();
                    this.order.extend(if this.shuffle { at..at + mixed.len() } else { 0..0 });
                    this.queue.extend(mixed);
                    if play {
                        this.advance(cx);
                    }
                }
                cx.notify();
            });
        });
        task.detach();
    }

    pub fn start_radio(&mut self, seed: Song, cx: &mut Context<Self>) {
        self.play(vec![seed.clone()], 0, "radio", cx);
        let token = self.token;
        let body = json!({
            "id": seed.id.as_ref(), "videoId": seed.id.as_ref(), "resolvedYtId": seed.text("resolvedYtId"), "url": seed.url.as_ref(),
            "title": seed.title.as_ref(), "artist": seed.artist.as_ref(), "limit": 25, "avoid": { "ids": [seed.id.as_ref()], "keys": [seed.name_key()] }
        });
        cx.spawn(async move |this, cx| {
            let tracks = Track::list(&net::post("/api/track-radio", body).await["tracks"]);
            let _ = this.update(cx, |this, cx| {
                if this.token == token {
                    let tracks: Vec<Song> = tracks.into_iter().filter(|t| !t.same(&seed)).collect();
                    this.enqueue(tracks, cx);
                }
            });
        })
        .detach();
    }

    pub fn remember(&mut self, cx: &mut Context<Self>) {
        let Some(track) = &self.current else { return };
        let start = self.index.saturating_sub(5);
        let state = json!({
            "track": track.write(),
            "currentTime": self.position(),
            "queue": self.queue.iter().skip(start).take(40).map(|t| t.write()).collect::<Value>(),
            "queueIndex": self.index - start
        });
        self.store.update(cx, |s, cx| s.set("riff_last_playback_state", state, cx));
    }

    pub fn presence(&self, cx: &Context<Self>) {
        let _guard = net::runtime().enter();
        if !discord::enabled() {
            return;
        }
        let Some(track) = self.current.as_ref().filter(|_| self.playing) else { return discord::clear() };
        let store = self.store.read(cx);
        let cover = track.cover();
        let source = if track.platform.is_empty() { "ytmusic" } else { track.platform.as_ref() };
        discord::update(json!({
            "title": track.title.as_ref(), "artist": track.artist.as_ref(), "duration": self.duration,
            "artistInStatus": store.flag("riff_discord_artist_status", true), "showSourceIcon": store.flag("riff_discord_rpc_source_icon", true),
            "thumbnail": if cover.starts_with("http") { cover.as_ref() } else { "" },
            "url": track.url.as_ref(), "trackUrl": track.url.as_ref(), "isLocal": track.is_local(), "source": source, "platform": source,
            "startTimestamp": (now() / 1000).saturating_sub(self.position() as u64)
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(artists: &[&str]) -> Vec<Song> {
        artists.iter().enumerate().filter_map(|(i, a)| Track::read(&json!({ "id": i.to_string(), "title": format!("T{i}"), "artist": a }))).collect()
    }

    #[test]
    fn shuffle_plays_every_song_once_and_spreads_artists() {
        let queue = songs(&["a", "a", "a", "a", "b", "c", "d", "e", "f", "g"]);
        for seed in 1..200u64 {
            let order = shuffled(&queue, 3, seed * 7919);
            let mut seen = order.clone();
            seen.sort_unstable();
            assert_eq!((order[0], seen), (3, (0..10).collect()));
            assert_ne!(queue[order[1]].artist, "a");
        }
        assert!(shuffled(&[], 0, 1).is_empty());
    }

    #[test]
    fn stream_answers_become_the_right_input() {
        assert_eq!(input_of("http://127.0.0.1:38472/api/local-track?id=a", false), Some(Input::Api("/api/local-track?id=a".into())));
        assert_eq!(input_of("https://x.y/a.m3u8?k=1", true), Some(Input::Hls("/api/audio-proxy?url=https%3A%2F%2Fx.y%2Fa.m3u8%3Fk%3D1".into())));
        assert_eq!(input_of("", false), None);
    }

    #[test]
    fn sound_settings_survive_saving() {
        let sound = Settings { speed_pitch: 0.82, reverb: 65.0, echo: 15.0, eq: [1.0, -2.0, 3.0], bands: [4.0; 10], ..Settings::default() };
        assert_eq!(read_sound(&write_sound(&sound)), sound);
        assert_eq!(read_sound(&Value::Null), Settings::default());
    }

    #[test]
    fn file_addresses_are_read_back() {
        assert_eq!(unescape("/a%20b/%C3%A9%.mp3"), "/a b/é%.mp3");
    }
}
