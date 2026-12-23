use super::dsp::Frame;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIZE: usize = 32768;
const FADE: f32 = 0.035;

pub struct Ring {
    slots: Box<[AtomicU64]>,
    head: AtomicU64,
    tail: AtomicU64,
    flush: AtomicU64,
    volume: AtomicU32,
    pub playing: AtomicBool,
    pub broken: AtomicBool,
}

impl Ring {
    pub fn new() -> Self {
        Self {
            slots: (0..SIZE).map(|_| AtomicU64::new(0)).collect(),
            head: AtomicU64::new(0),
            tail: AtomicU64::new(0),
            flush: AtomicU64::new(0),
            volume: AtomicU32::new(0),
            playing: AtomicBool::new(false),
            broken: AtomicBool::new(false),
        }
    }

    pub fn head(&self) -> u64 {
        self.head.load(Ordering::Acquire)
    }

    pub fn tail(&self) -> u64 {
        self.tail.load(Ordering::Acquire).max(self.flush.load(Ordering::Acquire))
    }

    pub fn filled(&self) -> usize {
        self.head().saturating_sub(self.tail()) as usize
    }

    pub fn push(&self, frames: &[Frame]) {
        let head = self.head.load(Ordering::Relaxed);
        for (i, [left, right]) in frames.iter().enumerate() {
            let packed = (left.to_bits() as u64) << 32 | right.to_bits() as u64;
            self.slots[(head as usize + i) % SIZE].store(packed, Ordering::Relaxed);
        }
        self.head.store(head + frames.len() as u64, Ordering::Release);
    }

    pub fn flush(&self) {
        self.flush.store(self.head(), Ordering::Release);
    }

    fn at(&self, index: u64) -> Frame {
        let packed = self.slots[index as usize % SIZE].load(Ordering::Relaxed);
        [f32::from_bits((packed >> 32) as u32), f32::from_bits(packed as u32)]
    }

    pub fn recent(&self, out: &mut [f32]) {
        let tail = self.tail();
        let count = out.len() as u64;
        for (i, slot) in out.iter_mut().enumerate() {
            let index = (tail + i as u64).checked_sub(count);
            *slot = index.map_or(0.0, |k| self.at(k).iter().sum::<f32>() * 0.5);
        }
    }

    pub fn set_volume(&self, gain: f32) {
        self.volume.store(gain.to_bits(), Ordering::Relaxed);
    }
}

pub struct Tap {
    ring: Arc<Ring>,
    gate: f32,
    volume: f32,
    ramp: f32,
    last: Frame,
    step: f32,
}

impl Tap {
    fn new(ring: Arc<Ring>, rate: f32) -> Self {
        let volume = f32::from_bits(ring.volume.load(Ordering::Relaxed));
        Self { ring, gate: 0.0, volume, ramp: 1.0, last: [0.0; 2], step: 1.0 - (-1.0 / (FADE * rate)).exp() }
    }

    fn fill(&mut self, frames: usize, mut emit: impl FnMut(Frame)) {
        let flush = self.ring.flush.load(Ordering::Acquire);
        let mut tail = self.ring.tail.load(Ordering::Relaxed);
        if flush > tail {
            tail = flush;
            self.ramp = 0.0;
        }
        let head = self.ring.head.load(Ordering::Acquire);
        let target = if self.ring.playing.load(Ordering::Relaxed) { 1.0 } else { 0.0 };
        let volume = f32::from_bits(self.ring.volume.load(Ordering::Relaxed));
        for _ in 0..frames {
            self.gate += (target - self.gate) * self.step;
            self.volume += (volume - self.volume) * self.step;
            let open = target > 0.0 || self.gate > 0.002;
            let mut frame = [0.0; 2];
            if open && tail < head {
                self.ramp = (self.ramp + 1.0 / 256.0).min(1.0);
                let fresh = self.ring.at(tail);
                tail += 1;
                for side in 0..2 {
                    frame[side] = fresh[side] * self.ramp + self.last[side] * (1.0 - self.ramp);
                    if self.ramp >= 1.0 {
                        self.last[side] = fresh[side];
                    }
                }
            } else {
                self.ramp = 0.0;
                self.last = self.last.map(|v| v * 0.98);
                frame = self.last;
            }
            let gain = self.gate * self.volume;
            emit(frame.map(|v| (v * gain).clamp(-1.0, 1.0)));
        }
        self.ring.tail.store(tail, Ordering::Release);
    }
}

fn build<T: SizedSample + FromSample<f32>>(device: &Device, config: StreamConfig, ring: Arc<Ring>) -> Result<Stream, cpal::Error> {
    let channels = config.channels.max(1) as usize;
    let mut tap = Tap::new(ring.clone(), config.sample_rate as f32);
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &_| {
            let mut slots = data.chunks_mut(channels);
            tap.fill(slots.len(), |[left, right]| {
                let Some(slot) = slots.next() else { return };
                match slot {
                    [one] => *one = T::from_sample((left + right) * 0.5),
                    [a, b, rest @ ..] => {
                        (*a, *b) = (T::from_sample(left), T::from_sample(right));
                        rest.fill(T::from_sample(0.0));
                    }
                    [] => {}
                }
            });
        },
        move |error| {
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            if !matches!(error.kind(), DeviceChanged | RealtimeDenied | Xrun) {
                ring.broken.store(true, Ordering::Relaxed);
            }
        },
        None,
    )
}

pub enum Output {
    Device { _stream: Stream, rate: u32 },
    Silent { tap: Tap, since: Instant },
}

const SILENT_RATE: u32 = 48000;

impl Output {
    pub fn open(ring: &Arc<Ring>) -> Self {
        ring.broken.store(false, Ordering::Relaxed);
        match Self::device(ring) {
            Ok(output) => output,
            Err(error) => {
                riff_core::logger::log("warn", &format!("no sound device: {error}"));
                Self::Silent { tap: Tap::new(ring.clone(), SILENT_RATE as f32), since: Instant::now() }
            }
        }
    }

    fn device(ring: &Arc<Ring>) -> Result<Self, String> {
        if std::env::var_os("RIFF_SILENT").is_some() {
            return Err("turned off".into());
        }
        let text = |e: cpal::Error| e.to_string();
        let device = cpal::default_host().default_output_device().ok_or("none found")?;
        let chosen = device.default_output_config().map_err(text)?;
        let (format, config) = (chosen.sample_format(), StreamConfig::from(chosen));
        let rate = config.sample_rate;
        let ring = ring.clone();
        let stream = match format {
            SampleFormat::I16 => build::<i16>(&device, config, ring),
            SampleFormat::I32 => build::<i32>(&device, config, ring),
            SampleFormat::U8 => build::<u8>(&device, config, ring),
            SampleFormat::U16 => build::<u16>(&device, config, ring),
            SampleFormat::F64 => build::<f64>(&device, config, ring),
            _ => build::<f32>(&device, config, ring),
        }
        .map_err(text)?;
        stream.play().map_err(text)?;
        Ok(Self::Device { _stream: stream, rate })
    }

    pub fn rate(&self) -> u32 {
        match self {
            Self::Device { rate, .. } => *rate,
            Self::Silent { .. } => SILENT_RATE,
        }
    }

    pub fn tick(&mut self) {
        if let Self::Silent { tap, since } = self {
            let due = (since.elapsed().as_secs_f64() * SILENT_RATE as f64) as usize;
            if due > SIZE {
                *since = Instant::now();
            } else if due > 0 {
                *since += Duration::from_secs_f64(due as f64 / SILENT_RATE as f64);
                tap.fill(due, |_| {});
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(tap: &mut Tap, frames: usize) -> Vec<Frame> {
        let mut out = Vec::new();
        tap.fill(frames, |f| out.push(f));
        out
    }

    #[test]
    fn plays_what_was_pushed_and_pauses_quietly() {
        let ring = Arc::new(Ring::new());
        ring.set_volume(1.0);
        ring.playing.store(true, Ordering::Relaxed);
        let mut tap = Tap::new(ring.clone(), 48000.0);
        ring.push(&vec![[0.5, -0.5]; 30000]);
        let heard = pull(&mut tap, 20000);
        assert!((heard[19999][0] - 0.5).abs() < 1e-3 && (heard[19999][1] + 0.5).abs() < 1e-3);
        assert_eq!(ring.tail(), 20000);
        ring.playing.store(false, Ordering::Relaxed);
        let fading = pull(&mut tap, 48000);
        assert!(fading.windows(2).all(|w| (w[0][0] - w[1][0]).abs() < 0.02));
        assert!(fading[47999][0].abs() < 1e-3);
        assert!(ring.filled() < 10000);
    }

    #[test]
    fn a_flush_drops_the_rest_without_a_click() {
        let ring = Arc::new(Ring::new());
        ring.set_volume(1.0);
        ring.playing.store(true, Ordering::Relaxed);
        let mut tap = Tap::new(ring.clone(), 48000.0);
        ring.push(&vec![[0.8; 2]; 20000]);
        pull(&mut tap, 15000);
        ring.flush();
        assert_eq!(ring.filled(), 0);
        ring.push(&vec![[-0.8; 2]; 5000]);
        let heard = pull(&mut tap, 4000);
        assert!(heard.windows(2).all(|w| (w[0][0] - w[1][0]).abs() < 0.02));
        assert!((heard[3999][0] + 0.8).abs() < 1e-3);
    }
}
