use super::blend::{Blend, Ending, Filter, Mix};
use super::decode::{Deck, Input};
use super::dsp::{db, distort, harmonics, Biquad, Compressor, Echo, Frame, Pitch, Resampler, Reverb, Shape, Smooth, BLOCK};
use super::output::{Output, Ring};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;

const AHEAD: f32 = 0.2;
const PREROLL: f32 = 0.25;
const SLEEP_AFTER: Duration = Duration::from_secs(5);
const BANDS: [f32; 10] = [32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub speed: f32,
    pub speed_pitch: f32,
    pub pitch: f32,
    pub reverb: f32,
    pub distortion: f32,
    pub echo: f32,
    pub volume: f32,
    pub eq: [f32; 3],
    pub bands: [f32; 10],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            speed: 1.0,
            speed_pitch: 1.0,
            pitch: 0.0,
            reverb: 0.0,
            distortion: 0.0,
            echo: 0.0,
            volume: 1.0,
            eq: [0.0; 3],
            bands: [0.0; 10],
        }
    }
}

impl Settings {
    fn motion(&self) -> (f64, bool) {
        if self.speed_pitch != 1.0 || self.pitch != 0.0 {
            ((self.speed_pitch as f64 * 2f64.powf(self.pitch as f64 / 12.0)).clamp(0.1, 8.0), false)
        } else {
            ((self.speed as f64).clamp(0.1, 8.0), self.speed != 1.0)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hq {
    pub engine: String,
    pub vocal: f32,
    pub air: f32,
    pub bass: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Ready { id: u64, duration: Option<f64> },
    Switched { id: u64 },
    Ended { id: u64 },
    Failed { id: u64, error: String },
    Buffering(bool),
}

#[derive(Clone, Debug)]
pub struct Song {
    pub id: u64,
    pub input: Input,
    pub from: f64,
    pub until: Option<f64>,
    pub length: Option<f64>,
}

enum Command {
    Play(Song),
    Next(Option<Song>),
    Resume,
    Pause,
    Seek(f64),
    Stop,
    Sound(Settings),
    Enhance(Option<Hq>),
    Normalize(bool),
    Crossfade(f64),
    Blend(Option<Blend>),
    Filters(Vec<Filter>),
}

#[derive(Clone, Copy)]
struct Mark {
    head: u64,
    id: u64,
    position: f64,
    speed: f64,
}

struct Shared {
    ring: Arc<Ring>,
    marks: Mutex<(VecDeque<Mark>, f64)>,
}

pub struct Engine {
    commands: Sender<Command>,
    shared: Arc<Shared>,
}

impl Engine {
    pub fn start(runtime: Handle, events: UnboundedSender<Event>) -> std::io::Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let ring = Arc::new(Ring::new());
        let shared = Arc::new(Shared { ring, marks: Mutex::new((VecDeque::new(), 48000.0)) });
        let worker = shared.clone();
        std::thread::Builder::new().name("riff-sound".into()).spawn(move || Mixer::new(worker, runtime, events).run(&inbox))?;
        Ok(Self { commands, shared })
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    pub fn play(&self, song: Song) {
        self.send(Command::Play(song));
    }

    pub fn next(&self, song: Option<Song>) {
        self.send(Command::Next(song));
    }

    pub fn resume(&self) {
        self.send(Command::Resume);
    }

    pub fn pause(&self) {
        self.shared.ring.playing.store(false, Ordering::Relaxed);
        self.send(Command::Pause);
    }

    pub fn seek(&self, to: f64) {
        self.send(Command::Seek(to));
    }

    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    pub fn sound(&self, settings: Settings) {
        self.send(Command::Sound(settings));
    }

    pub fn enhance(&self, hq: Option<Hq>) {
        self.send(Command::Enhance(hq));
    }

    pub fn normalize(&self, on: bool) {
        self.send(Command::Normalize(on));
    }

    pub fn crossfade(&self, seconds: f64) {
        self.send(Command::Crossfade(seconds));
    }

    pub fn blend(&self, blend: Option<Blend>) {
        self.send(Command::Blend(blend));
    }

    pub fn filters(&self, filters: Vec<Filter>) {
        self.send(Command::Filters(filters));
    }

    pub fn volume(&self, level: f32, muted: bool) {
        let level = if muted { 0.0 } else { level.clamp(0.0, 1.0) };
        self.shared.ring.set_volume(level * level);
    }

    pub fn position(&self) -> Option<(u64, f64)> {
        let tail = self.shared.ring.tail();
        let guard = self.shared.marks.lock().unwrap_or_else(PoisonError::into_inner);
        let (marks, rate) = &*guard;
        let mark = marks.iter().rev().find(|m| m.head <= tail).or(marks.front())?;
        let since = tail.saturating_sub(mark.head).min(BLOCK as u64) as f64 / rate;
        Some((mark.id, mark.position + since * mark.speed))
    }

    pub fn recent(&self, out: &mut [f32]) {
        self.shared.ring.recent(out);
    }
}

struct Voice {
    song: Song,
    deck: Deck,
    resampler: Resampler,
    pitch: Pitch,
    position: f64,
    fade: Option<(f64, f64, bool)>,
    primed: bool,
    drained: bool,
    announced: bool,
}

impl Voice {
    fn open(song: Song, runtime: &Handle) -> std::io::Result<Self> {
        Ok(Self {
            deck: Deck::open(song.input.clone(), song.from, runtime.clone())?,
            position: song.from,
            song,
            resampler: Resampler::new(),
            pitch: Pitch::new(),
            fade: None,
            primed: false,
            drained: false,
            announced: false,
        })
    }

    fn seek(&mut self, to: f64) {
        self.deck.seek(to);
        self.position = to;
        self.resampler.reset();
        self.pitch.clear();
        (self.primed, self.drained, self.fade) = (false, false, None);
    }

    fn ready(&mut self) -> bool {
        if !self.primed {
            let queue = self.deck.hold();
            self.primed = queue.ended || queue.rate > 0 && queue.frames.len() as f32 >= PREROLL * queue.rate as f32;
        }
        self.primed
    }

    fn end(&self) -> Option<f64> {
        self.song.until.or(self.deck.hold().duration).or(self.song.length)
    }

    fn left(&self, speed: f64) -> f64 {
        self.end().map_or(0.0, |end| (end - self.position) / speed)
    }

    fn render(&mut self, block: &mut [Frame; BLOCK], out_rate: f64, speed: f64, keep: bool) -> bool {
        if !self.ready() {
            return false;
        }
        {
            let mut queue = self.deck.hold();
            if queue.rate == 0 {
                self.drained = queue.ended;
                block.fill([0.0; 2]);
                return self.drained;
            }
            let ratio = queue.rate as f64 / out_rate * speed;
            let need = self.resampler.needs(BLOCK, ratio);
            if queue.frames.len() < need && !queue.ended {
                self.primed = false;
                return false;
            }
            let have = need.min(queue.frames.len());
            self.resampler.feed(queue.frames.drain(..have));
            self.drained = queue.ended && queue.frames.is_empty();
            drop(queue);
            self.deck.taken();
            self.resampler.feed(std::iter::repeat_n([0.0; 2], need - have));
            self.resampler.run(block, ratio);
        }
        if keep {
            self.pitch.run(block, 1.0 / speed);
        }
        if let Some((done, total, rising)) = &mut self.fade {
            for frame in block.iter_mut() {
                let angle = (*done / *total).min(1.0) as f32 * std::f32::consts::FRAC_PI_2;
                let gain = if *rising { angle.sin() } else { angle.cos() };
                *frame = frame.map(|v| v * gain);
                *done += 1.0;
            }
            if *done >= *total {
                self.drained |= !*rising;
                if *rising {
                    self.fade = None;
                }
            }
        }
        self.position += BLOCK as f64 / out_rate * speed;
        self.drained |= self.song.until.is_some_and(|until| self.position >= until);
        true
    }
}

struct Chain {
    rate: f32,
    settings: Settings,
    hq: Option<Hq>,
    compressor: Compressor,
    tone: [Biquad; 3],
    limiter: Compressor,
    saturation: f32,
    eq: [Biquad; 3],
    bands: [Biquad; 10],
    extra: Vec<Biquad>,
    filters: Vec<Filter>,
    echo: Echo,
    reverb: Option<Reverb>,
    wet: [Smooth; 3],
    dry: Smooth,
    master: Smooth,
    normal: Smooth,
    normalize: bool,
    level: f32,
    heard: Vec<f32>,
    guard: Compressor,
}

impl Chain {
    fn new(rate: f32) -> Self {
        let filter = |shape, frequency| Biquad::new(shape, frequency, rate);
        let quick = |value| Smooth::new(value, 0.015, rate);
        Self {
            rate,
            settings: Settings::default(),
            hq: None,
            compressor: Compressor::new(-12.0, 10.0, 1.5, 0.01, 0.1, rate),
            tone: [filter(Shape::Low, 80.0), filter(Shape::Peak(1.2), 2500.0), filter(Shape::High, 9000.0)],
            limiter: Compressor::new(-1.0, 0.0, 20.0, 0.005, 0.05, rate),
            saturation: 0.0,
            eq: [filter(Shape::Low, 200.0), filter(Shape::Peak(0.9), 1000.0), filter(Shape::High, 4000.0)],
            bands: BANDS.map(|f| filter(Shape::Peak(1.1), f)),
            extra: Vec::new(),
            filters: Vec::new(),
            echo: Echo::new(rate),
            reverb: None,
            wet: [quick(0.0), quick(0.0), quick(0.0)],
            dry: quick(1.0),
            master: quick(1.0),
            normal: Smooth::new(1.0, 0.8, rate),
            normalize: false,
            level: -120.0,
            heard: Vec::new(),
            guard: Compressor::new(-2.0, 0.0, 20.0, 0.003, 0.1, rate),
        }
    }

    fn sound(&mut self, settings: Settings) {
        self.eq.iter_mut().zip(settings.eq).for_each(|(f, gain)| f.set(gain.clamp(-12.0, 12.0)));
        self.bands.iter_mut().zip(settings.bands).for_each(|(f, gain)| f.set(gain.clamp(-12.0, 12.0)));
        let bent = settings.distortion / 100.0;
        self.wet[0].set(bent * 0.75);
        self.wet[1].set(settings.echo / 100.0);
        self.wet[2].set(settings.reverb / 100.0);
        self.dry.set(1.0 - bent * 0.4);
        self.master.set(settings.volume);
        if settings.reverb > 0.0 && self.reverb.is_none() {
            self.reverb = Some(Reverb::new(self.rate));
        }
        self.settings = settings;
    }

    fn filters(&mut self, filters: Vec<Filter>) {
        let make = |f: &Filter| {
            let mut filter = Biquad::new(f.shape, f.hz, self.rate);
            filter.set(f.db);
            filter
        };
        self.extra = filters.iter().map(make).collect();
        self.filters = filters;
    }

    fn enhance(&mut self, hq: Option<Hq>) {
        let (mut ratio, mut base) = (1.5, [0.0; 3]);
        let extra = hq.as_ref().map_or([0.0; 3], |h| [h.bass, h.vocal, h.air]);
        self.saturation = 0.2;
        match hq.as_ref().map(|h| h.engine.as_str()) {
            Some("glyphs-7B") => base[2] = 2.5,
            Some("fyro1.1") => (base[0], ratio) = (3.0, 2.0),
            _ => self.saturation = 0.5,
        }
        self.compressor.set_ratio(ratio);
        for ((filter, base), extra) in self.tone.iter_mut().zip(base).zip(extra) {
            filter.set(if hq.is_some() { (base + extra * 0.08).clamp(-4.0, 4.0) } else { 0.0 });
        }
        self.hq = hq;
    }

    fn clear(&mut self) {
        self.echo.clear();
        if let Some(reverb) = &mut self.reverb {
            reverb.clear();
        }
        (self.level, self.heard) = (-120.0, Vec::new());
        self.normal.set(1.0);
    }

    fn measure(&mut self, block: &[Frame]) {
        self.heard.extend(block.iter().map(|f| (f[0] + f[1]) * 0.5));
        if self.heard.len() < (self.rate * 0.1) as usize {
            return;
        }
        let recent = &self.heard[self.heard.len().saturating_sub(2048)..];
        let power = recent.iter().map(|v| v * v).sum::<f32>() / recent.len() as f32;
        self.heard.clear();
        let level = if power > 0.0 { 10.0 * power.log10() } else { -120.0 };
        if level > -50.0 {
            self.level = if self.level <= -120.0 { level } else { self.level + (level - self.level) * 0.05 };
            self.normal.set(db((-17.0 - self.level).clamp(-9.0, 9.0)));
        }
    }

    fn run(&mut self, block: &mut [Frame; BLOCK]) {
        if self.hq.is_some() {
            self.compressor.run(block);
            self.tone.iter_mut().for_each(|f| f.run(block));
            let amount = self.saturation;
            block.iter_mut().for_each(|f| *f = f.map(|v| harmonics(v, amount)));
            self.limiter.run(block);
        }
        self.eq.iter_mut().for_each(|f| f.run(block));
        if self.normalize {
            self.measure(block);
        }
        self.bands.iter_mut().chain(&mut self.extra).for_each(|f| f.run(block));
        let active = self.wet.each_ref().map(|w| !w.idle(0.0));
        if active != [false; 3] || !self.dry.idle(1.0) {
            let mut hall = [[0.0; 2]; BLOCK];
            if let Some(reverb) = self.reverb.as_mut().filter(|_| active[2]) {
                reverb.run(block, &mut hall);
            }
            let amount = self.settings.distortion;
            for (frame, hall) in block.iter_mut().zip(hall) {
                let input = *frame;
                let (dry, bent, echo, space) = (self.dry.next(), self.wet[0].next(), self.wet[1].next(), self.wet[2].next());
                let late = if active[1] { self.echo.next(input) } else { [0.0; 2] };
                for side in 0..2 {
                    let rough = if active[0] { distort(input[side], amount) * bent } else { 0.0 };
                    frame[side] = input[side] * dry + rough + late[side] * echo + hall[side] * space;
                }
            }
        }
        for frame in block.iter_mut() {
            let gain = self.master.next() * self.normal.next();
            *frame = frame.map(|v| v * gain);
        }
        self.guard.run(block);
    }
}

struct Mixer {
    shared: Arc<Shared>,
    runtime: Handle,
    events: UnboundedSender<Event>,
    output: Option<Output>,
    chain: Chain,
    current: Option<Voice>,
    tail: Option<Voice>,
    next: Option<Voice>,
    pending: VecDeque<(u64, Event)>,
    crossfade: f64,
    blend: Option<Blend>,
    mix: Option<Mix>,
    ending: Ending,
    playing: bool,
    buffering: bool,
    finished: bool,
    quiet_since: Instant,
}

impl Mixer {
    fn new(shared: Arc<Shared>, runtime: Handle, events: UnboundedSender<Event>) -> Self {
        Self {
            shared,
            runtime,
            events,
            output: None,
            chain: Chain::new(48000.0),
            current: None,
            tail: None,
            next: None,
            pending: VecDeque::new(),
            crossfade: 0.0,
            blend: None,
            mix: None,
            ending: Ending::default(),
            playing: false,
            buffering: false,
            finished: false,
            quiet_since: Instant::now(),
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn open(&mut self, song: Song) -> Option<Voice> {
        let id = song.id;
        match Voice::open(song, &self.runtime) {
            Ok(voice) => Some(voice),
            Err(e) => {
                self.emit(Event::Failed { id, error: e.to_string() });
                None
            }
        }
    }

    fn cut(&mut self) {
        self.shared.ring.flush();
        (self.mix, self.ending) = (None, Ending::default());
        self.pending.clear();
        self.chain.clear();
        self.finished = false;
        self.mark(true);
    }

    fn mark(&self, reset: bool) {
        let mut guard = self.shared.marks.lock().unwrap_or_else(PoisonError::into_inner);
        guard.1 = self.chain.rate as f64;
        let marks = &mut guard.0;
        if reset {
            marks.clear();
        }
        if let Some(voice) = &self.current {
            let speed = self.chain.settings.motion().0;
            let head = self.shared.ring.head();
            marks.push_back(Mark { head, id: voice.song.id, position: voice.position, speed });
        }
        let tail = self.shared.ring.tail();
        while marks.get(1).is_some_and(|m| m.head <= tail) {
            marks.pop_front();
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Play(song) => {
                let waiting = self.next.take().filter(|v| v.song.input == song.input && v.song.from == song.from);
                self.tail = None;
                self.current = match waiting {
                    Some(mut voice) => {
                        voice.song = song;
                        voice.announced = false;
                        Some(voice)
                    }
                    None => self.open(song),
                };
                self.cut();
                self.playing = true;
            }
            Command::Next(song) => {
                let same = match (&self.next, &song) {
                    (Some(voice), Some(song)) => voice.song.input == song.input && voice.song.from == song.from,
                    _ => false,
                };
                match (same, song) {
                    (true, Some(song)) => {
                        if let Some(voice) = &mut self.next {
                            voice.song = song;
                        }
                    }
                    (_, song) => self.next = song.and_then(|song| self.open(song)),
                }
            }
            Command::Resume => self.playing = self.current.is_some(),
            Command::Pause => self.playing = false,
            Command::Seek(to) => {
                self.tail = None;
                if let Some(voice) = &mut self.current {
                    voice.seek(to.max(0.0));
                }
                self.cut();
            }
            Command::Stop => {
                (self.current, self.tail, self.next) = (None, None, None);
                self.playing = false;
                self.cut();
            }
            Command::Sound(settings) => self.chain.sound(settings),
            Command::Enhance(hq) => self.chain.enhance(hq),
            Command::Normalize(on) => {
                self.chain.normalize = on;
                if !on {
                    self.chain.level = -120.0;
                    self.chain.normal.set(1.0);
                }
            }
            Command::Crossfade(seconds) => self.crossfade = seconds.max(0.0),
            Command::Blend(blend) => self.blend = blend,
            Command::Filters(filters) => self.chain.filters(filters),
        }
    }

    fn device(&mut self) {
        let ring = &self.shared.ring;
        if ring.broken.load(Ordering::Relaxed) {
            self.output = None;
        }
        if self.playing && self.output.is_none() {
            let output = Output::open(ring);
            if output.rate() as f32 != self.chain.rate {
                let old = std::mem::replace(&mut self.chain, Chain::new(output.rate() as f32));
                self.chain.normalize = old.normalize;
                self.chain.sound(old.settings);
                self.chain.enhance(old.hq);
                self.chain.filters(old.filters);
                ring.flush();
            }
            self.output = Some(output);
        }
        let active = self.playing && !self.buffering;
        ring.playing.store(self.playing, Ordering::Relaxed);
        if active {
            self.quiet_since = Instant::now();
        } else if self.quiet_since.elapsed() > SLEEP_AFTER {
            self.output = None;
        }
    }

    fn watch(&mut self) {
        for voice in [&mut self.current, &mut self.next].into_iter().flatten() {
            let (rate, duration, error) = {
                let mut queue = voice.deck.hold();
                (queue.rate, queue.duration, queue.error.take())
            };
            let id = voice.song.id;
            if let Some(error) = error {
                let _ = self.events.send(Event::Failed { id, error });
            }
            if rate > 0 && !voice.announced {
                voice.announced = true;
                let _ = self.events.send(Event::Ready { id, duration });
            }
        }
        let tail = self.shared.ring.tail();
        while self.pending.front().is_some_and(|(at, _)| *at <= tail) {
            if let Some((_, event)) = self.pending.pop_front() {
                self.emit(event);
            }
        }
    }

    fn advance(&mut self, fade: Option<f64>) -> bool {
        let Some(mut next) = self.next.take() else { return false };
        let frames = fade.map(|seconds| (seconds * self.chain.rate as f64).max(1.0));
        next.fade = frames.map(|total| (0.0, total, true));
        let id = next.song.id;
        let old = self.current.replace(next);
        if let (Some(mut old), Some(total)) = (old, frames) {
            old.fade = Some((0.0, total, false));
            self.tail = Some(old);
        }
        self.pending.push_back((self.shared.ring.head(), Event::Switched { id }));
        true
    }

    fn start_blend(&mut self, speed: f64) {
        let (Some(blend), Some(current)) = (&self.blend, &self.current) else { return };
        let length = current.end().unwrap_or(0.0) / speed;
        let Some(span) = self.ending.start(blend, current.left(speed), length) else { return };
        if self.next.as_mut().is_some_and(Voice::ready) {
            self.mix = Some(Mix::new(blend.clone(), span, self.ending.level(), self.chain.rate));
            self.ending = Ending::default();
            self.tail = self.current.take();
            self.advance(None);
        }
    }

    fn render(&mut self) -> bool {
        let rate = self.chain.rate as f64;
        let (speed, keep) = self.chain.settings.motion();
        if self.blend.is_some() {
            if self.tail.is_none() {
                self.start_blend(speed);
            }
        } else if self.crossfade > 0.0 && self.tail.is_none() {
            let due = self.current.as_ref().and_then(|v| Some((v.position, v.end()?))).is_some_and(|(at, end)| {
                end > (self.crossfade * 2.0).max(20.0) && at >= end - self.crossfade * speed
            });
            if due && self.next.as_mut().is_some_and(Voice::ready) {
                self.advance(Some(self.crossfade));
            }
        }
        if self.current.as_ref().is_some_and(|v| v.drained) && !self.finished && !self.advance(None) {
            self.finished = true;
            if let Some(voice) = &self.current {
                self.pending.push_back((self.shared.ring.head(), Event::Ended { id: voice.song.id }));
            }
        }
        let Some(current) = self.current.as_mut().filter(|_| !self.finished) else { return false };
        let mut block = [[0.0; 2]; BLOCK];
        if !current.render(&mut block, rate, speed, keep) {
            return false;
        }
        if let (Some(tail), Some(mix)) = (&mut self.tail, &mut self.mix) {
            let mut leaving = [[0.0; 2]; BLOCK];
            if !tail.drained {
                tail.render(&mut leaving, rate, speed, keep);
            }
            if mix.run(&mut block, &mut leaving, tail.left(speed), rate) {
                (self.tail, self.mix) = (None, None);
            }
        } else if let Some(tail) = &mut self.tail {
            let mut leaving = [[0.0; 2]; BLOCK];
            if tail.render(&mut leaving, rate, speed, keep) {
                block.iter_mut().zip(leaving).for_each(|(a, b)| *a = [a[0] + b[0], a[1] + b[1]]);
            }
            if tail.drained {
                self.tail = None;
            }
        }
        if self.blend.is_some() && self.mix.is_none() {
            self.ending.hear(&block, BLOCK as f64 / rate);
        }
        self.chain.run(&mut block);
        let position = self.current.as_ref().map(|v| v.position);
        if let (Some(voice), Some(position)) = (&mut self.current, position) {
            voice.position = position - BLOCK as f64 / rate * speed;
            self.mark(false);
            if let Some(voice) = &mut self.current {
                voice.position = position;
            }
        }
        self.shared.ring.push(&block);
        true
    }

    fn run(mut self, inbox: &Receiver<Command>) {
        loop {
            let wait = if self.playing || !self.pending.is_empty() {
                Duration::from_millis(20)
            } else if self.output.is_some() || self.next.is_some() {
                Duration::from_millis(250)
            } else {
                Duration::from_secs(3600)
            };
            match inbox.recv_timeout(wait) {
                Ok(command) => {
                    self.handle(command);
                    while let Ok(command) = inbox.try_recv() {
                        self.handle(command);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.device();
            if let Some(output) = &mut self.output {
                output.tick();
            }
            if self.playing {
                let wanted = (AHEAD * self.chain.rate) as usize;
                let mut starved = false;
                while self.shared.ring.filled() < wanted && !starved {
                    starved = !self.render();
                }
                let waiting = starved && !self.finished && self.current.is_some() && self.shared.ring.filled() < BLOCK;
                if waiting != self.buffering {
                    self.buffering = waiting;
                    self.emit(Event::Buffering(waiting));
                }
            }
            self.watch();
            if self.finished && self.pending.is_empty() {
                self.playing = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

    fn song(id: u64, name: &str) -> Option<Song> {
        let folder = std::env::var("RIFF_TEST_MUSIC").ok()?;
        Some(Song { id, input: Input::File(format!("{folder}/{name}").into()), from: 0.0, until: None, length: None })
    }

    async fn wait_for(events: &mut UnboundedReceiver<Event>, wanted: impl Fn(&Event) -> bool) -> Instant {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv()).await.expect("no event").unwrap();
            assert!(!matches!(event, Event::Failed { .. }), "{event:?}");
            if wanted(&event) {
                return Instant::now();
            }
        }
    }

    fn setup() -> (Engine, UnboundedReceiver<Event>) {
        unsafe { std::env::set_var("RIFF_SILENT", "1") };
        let (tx, rx) = unbounded_channel();
        let engine = Engine::start(Handle::current(), tx).unwrap();
        engine.volume(1.0, false);
        (engine, rx)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn plays_seeks_pauses_and_moves_on() {
        let (Some(first), Some(second)) = (song(1, "1-tone.mp3"), song(2, "5-tone.opus")) else { return };
        let (engine, mut events) = setup();
        engine.play(first);
        wait_for(&mut events, |e| matches!(e, Event::Ready { id: 1, duration: Some(d) } if (d - 12.0).abs() < 0.1)).await;
        engine.next(Some(second));
        tokio::time::sleep(Duration::from_millis(1000)).await;
        let (id, at) = engine.position().unwrap();
        assert!(id == 1 && (0.7..1.1).contains(&at), "{at}");
        engine.pause();
        tokio::time::sleep(Duration::from_millis(400)).await;
        let held = engine.position().unwrap().1;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(engine.position().unwrap().1, held);
        engine.seek(11.0);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!((engine.position().unwrap().1 - 11.0).abs() < 0.01);
        let began = Instant::now();
        engine.resume();
        let switched = wait_for(&mut events, |e| *e == Event::Switched { id: 2 }).await;
        let took = (switched - began).as_secs_f64();
        assert!((0.9..1.4).contains(&took), "{took}");
        let (id, at) = engine.position().unwrap();
        assert!(id == 2 && at < 0.2, "{id} {at}");
        engine.seek(11.7);
        wait_for(&mut events, |e| *e == Event::Ended { id: 2 }).await;
        engine.seek(0.0);
        engine.resume();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!((0.2..0.6).contains(&engine.position().unwrap().1));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plugin_blend_overlaps_two_songs_without_a_gap() {
        for (seconds, starts) in [(4.0, 8.0), (0.0, 12.0)] {
            let (Some(first), Some(second)) = (song(1, "2-tone.flac"), song(2, "6-tone.wav")) else { return };
            let (engine, mut events) = setup();
            engine.blend(Some(Blend { seconds, bass_hz: 190.0, bass_db: 10.0, match_db: 3.5, quiet: 2.2 }));
            engine.play(first);
            wait_for(&mut events, |e| matches!(e, Event::Ready { id: 1, .. })).await;
            engine.next(Some(second));
            engine.seek(starts - 1.0);
            let began = Instant::now();
            let switched = wait_for(&mut events, |e| *e == Event::Switched { id: 2 }).await;
            let took = (switched - began).as_secs_f64();
            assert!((0.6..1.5).contains(&took), "{seconds}: {took}");
            let mut quietest = f32::MAX;
            while switched.elapsed().as_secs_f64() < seconds + 0.8 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let mut heard = vec![0.0; 2048];
                engine.recent(&mut heard);
                quietest = quietest.min((heard.iter().map(|v| v * v).sum::<f32>() / 2048.0).sqrt());
            }
            assert!(quietest > 0.02, "{seconds}: {quietest}");
            let (id, at) = engine.position().unwrap();
            assert!(id == 2 && (at - seconds - 0.8).abs() < 0.5, "{seconds}: {at}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn speed_changes_how_fast_time_passes() {
        let Some(first) = song(1, "2-tone.flac") else { return };
        let (engine, mut events) = setup();
        engine.sound(Settings { speed: 2.0, reverb: 40.0, echo: 20.0, distortion: 30.0, ..Settings::default() });
        engine.enhance(Some(Hq { engine: "fyro1.1".into(), vocal: 10.0, air: 5.0, bass: 20.0 }));
        engine.normalize(true);
        engine.play(first);
        wait_for(&mut events, |e| matches!(e, Event::Ready { .. })).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let at = engine.position().unwrap().1;
        assert!((2.4..3.2).contains(&at), "{at}");
        let mut heard = vec![0.0; 4096];
        engine.recent(&mut heard);
        let peak = heard.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.05 && peak < 1.3, "{peak}");
    }

    #[test]
    fn a_plain_chain_leaves_the_sound_alone() {
        let mut chain = Chain::new(48000.0);
        chain.sound(Settings::default());
        let sound: Vec<Frame> = (0..BLOCK * 40).map(|i| [(i as f32 * 0.05).sin() * 0.3; 2]).collect();
        let mut out = Vec::new();
        for part in sound.chunks_exact(BLOCK) {
            let mut block: [Frame; BLOCK] = part.try_into().unwrap();
            chain.run(&mut block);
            out.extend(block);
        }
        let shift = (48000.0f32 * 0.006) as usize;
        let gain = db(1.9 * 0.6);
        for i in 4000..sound.len() - shift {
            assert!((out[i + shift][0] - sound[i][0] * gain).abs() < 2e-3);
        }
    }
}
