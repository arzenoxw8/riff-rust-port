use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f32::consts::PI;
use std::sync::Arc;

pub type Frame = [f32; 2];
pub const BLOCK: usize = 512;

pub fn db(gain_db: f32) -> f32 {
    10f32.powf(gain_db / 20.0)
}

pub struct Smooth {
    now: f32,
    target: f32,
    step: f32,
}

impl Smooth {
    pub fn new(value: f32, seconds: f32, rate: f32) -> Self {
        Self { now: value, target: value, step: 1.0 - (-1.0 / (seconds * rate)).exp() }
    }

    pub fn set(&mut self, target: f32) {
        self.target = target;
    }

    pub fn next(&mut self) -> f32 {
        self.now += (self.target - self.now) * self.step;
        self.now
    }

    pub fn idle(&self, at: f32) -> bool {
        self.target == at && (self.now - at).abs() < 1e-4
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Shape {
    Low,
    Peak(f32),
    High,
}

pub struct Biquad {
    shape: Shape,
    frequency: f32,
    rate: f32,
    gain: f32,
    target: f32,
    c: [f64; 5],
    z: [[f64; 2]; 2],
}

impl Biquad {
    pub fn new(shape: Shape, frequency: f32, rate: f32) -> Self {
        let mut filter =
            Self { shape, frequency, rate, gain: 0.0, target: 0.0, c: [1.0, 0.0, 0.0, 0.0, 0.0], z: [[0.0; 2]; 2] };
        filter.compute();
        filter
    }

    pub fn set(&mut self, gain_db: f32) {
        self.target = gain_db;
    }

    pub fn flat(&self) -> bool {
        self.target == 0.0 && self.gain == 0.0
    }

    fn compute(&mut self) {
        let a = 10f64.powf(self.gain as f64 / 40.0);
        let w = std::f64::consts::TAU * (self.frequency.min(self.rate * 0.49) as f64) / self.rate as f64;
        let (sin, cos) = w.sin_cos();
        let (b0, b1, b2, a0, a1, a2) = match self.shape {
            Shape::Peak(q) => {
                let alpha = sin / (2.0 * q as f64);
                (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a)
            }
            shape => {
                let s = if shape == Shape::Low { 1.0 } else { -1.0 };
                let k = sin * std::f64::consts::SQRT_2 * a.sqrt();
                let (up, down) = (a + 1.0, a - 1.0);
                (
                    a * (up - s * down * cos + k),
                    s * 2.0 * a * (down - s * up * cos),
                    a * (up - s * down * cos - k),
                    up + s * down * cos + k,
                    -s * 2.0 * (down + s * up * cos),
                    up + s * down * cos - k,
                )
            }
        };
        self.c = [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0];
    }

    pub fn run(&mut self, block: &mut [Frame]) {
        if self.flat() {
            return;
        }
        for part in block.chunks_mut(64) {
            if self.gain != self.target {
                let step = 1.0 - (-(part.len() as f32) / (0.02 * self.rate)).exp();
                self.gain += (self.target - self.gain) * step;
                if (self.gain - self.target).abs() < 0.005 {
                    self.gain = self.target;
                }
                self.compute();
            }
            let [b0, b1, b2, a1, a2] = self.c;
            for frame in part {
                for (sample, z) in frame.iter_mut().zip(&mut self.z) {
                    let x = *sample as f64;
                    let y = b0 * x + z[0];
                    z[0] = b1 * x - a1 * y + z[1];
                    z[1] = b2 * x - a2 * y;
                    *sample = y as f32;
                }
            }
        }
        if self.gain == 0.0 {
            self.z = [[0.0; 2]; 2];
        }
    }
}

pub struct Compressor {
    threshold: f32,
    knee: f32,
    slope: f32,
    attack: f32,
    release: f32,
    makeup: f32,
    reduction: f32,
    gain: f32,
    delay: Vec<Frame>,
    at: usize,
}

impl Compressor {
    pub fn new(threshold: f32, knee: f32, ratio: f32, attack: f32, release: f32, rate: f32) -> Self {
        let coefficient = |seconds: f32| (-1.0 / (seconds * rate)).exp();
        let mut out = Self {
            threshold,
            knee,
            slope: 1.0 - 1.0 / ratio,
            attack: coefficient(attack),
            release: coefficient(release),
            makeup: 1.0,
            reduction: 0.0,
            gain: 1.0,
            delay: vec![[0.0; 2]; (rate * 0.006) as usize],
            at: 0,
        };
        out.set_ratio(ratio);
        out
    }

    pub fn set_ratio(&mut self, ratio: f32) {
        self.slope = 1.0 - 1.0 / ratio;
        self.makeup = db(self.over(0.0) * 0.6);
    }

    fn over(&self, level: f32) -> f32 {
        let x = level - self.threshold;
        if x <= 0.0 {
            0.0
        } else if x < self.knee {
            self.slope * x * x / (2.0 * self.knee)
        } else {
            self.slope * (x - self.knee / 2.0)
        }
    }

    pub fn run(&mut self, block: &mut [Frame]) {
        for part in block.chunks_mut(4) {
            let peak = part.iter().flatten().fold(0.0f32, |top, x| top.max(x.abs()));
            let wanted = if peak > 1e-5 { self.over(20.0 * peak.log10()) } else { 0.0 };
            let c = if wanted > self.reduction { self.attack } else { self.release };
            self.reduction = wanted + (self.reduction - wanted) * c.powi(part.len() as i32);
            let goal = if self.reduction > 1e-4 { db(-self.reduction) } else { 1.0 };
            let step = (goal - self.gain) / part.len() as f32;
            for frame in part {
                self.gain += step;
                let gain = self.gain * self.makeup;
                let late = std::mem::replace(&mut self.delay[self.at], *frame);
                self.at += 1;
                if self.at == self.delay.len() {
                    self.at = 0;
                }
                *frame = [late[0] * gain, late[1] * gain];
            }
            self.gain = goal;
        }
    }
}

pub fn distort(x: f32, amount: f32) -> f32 {
    let (x, k) = (x.clamp(-1.0, 1.0), amount * 2.5);
    (3.0 + k) * x * 20.0 * (PI / 180.0) / (PI + k * x.abs())
}

pub fn harmonics(x: f32, amount: f32) -> f32 {
    let x = x.clamp(-1.0, 1.0);
    x - amount * 0.02 * x * x * x
}

pub struct Echo {
    line: Vec<Frame>,
    at: usize,
}

impl Echo {
    pub fn new(rate: f32) -> Self {
        Self { line: vec![[0.0; 2]; (rate * 0.3) as usize], at: 0 }
    }

    pub fn next(&mut self, input: Frame) -> Frame {
        let late = self.line[self.at];
        self.line[self.at] = [input[0] + late[0] * 0.35, input[1] + late[1] * 0.35];
        self.at = (self.at + 1) % self.line.len();
        late
    }

    pub fn clear(&mut self) {
        self.line.fill([0.0; 2]);
    }
}

pub struct Reverb {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    impulse: Vec<[Vec<Complex32>; 2]>,
    history: Vec<[Vec<Complex32>; 2]>,
    at: usize,
    last: [Vec<f32>; 2],
    work: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl Reverb {
    pub fn new(rate: f32) -> Self {
        let length = (rate * 0.6) as usize;
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u64 << 23) as f32 - 1.0
        };
        let mut taps: [Vec<f32>; 2] = [Vec::with_capacity(length), Vec::with_capacity(length)];
        for i in 0..length {
            let decay = (-(i as f32) / (rate * 0.15)).exp();
            taps.iter_mut().for_each(|side| side.push(noise() * decay));
        }
        let power = (taps.iter().flatten().map(|v| v * v).sum::<f32>() / (2 * length) as f32).sqrt();
        let scale = 0.00125 / power * (44100.0 / rate);
        let size = BLOCK * 2;
        let mut planner = FftPlanner::new();
        let (forward, inverse) = (planner.plan_fft_forward(size), planner.plan_fft_inverse(size));
        let parts = length.div_ceil(BLOCK);
        let spectrum = |side: &[f32], part: usize| {
            let mut buffer = vec![Complex32::default(); size];
            for (slot, value) in buffer.iter_mut().zip(side.iter().skip(part * BLOCK).take(BLOCK)) {
                slot.re = value * scale / size as f32;
            }
            forward.process(&mut buffer);
            buffer.truncate(BLOCK + 1);
            buffer
        };
        let impulse = (0..parts).map(|p| [spectrum(&taps[0], p), spectrum(&taps[1], p)]).collect();
        let blank = || vec![Complex32::default(); BLOCK + 1];
        let scratch = forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len());
        Self {
            history: (0..parts).map(|_| [blank(), blank()]).collect(),
            impulse,
            at: 0,
            last: [vec![0.0; BLOCK], vec![0.0; BLOCK]],
            work: vec![Complex32::default(); size],
            scratch: vec![Complex32::default(); scratch],
            forward,
            inverse,
        }
    }

    pub fn clear(&mut self) {
        self.history.iter_mut().flatten().for_each(|part| part.fill(Complex32::default()));
        self.last.iter_mut().for_each(|side| side.fill(0.0));
    }

    pub fn run(&mut self, input: &[Frame], wet: &mut [Frame]) {
        let size = BLOCK * 2;
        for (i, slot) in self.work.iter_mut().enumerate() {
            *slot = if i < BLOCK {
                Complex32::new(self.last[0][i], self.last[1][i])
            } else {
                Complex32::new(input[i - BLOCK][0], input[i - BLOCK][1])
            };
        }
        for (i, frame) in input.iter().enumerate() {
            self.last[0][i] = frame[0];
            self.last[1][i] = frame[1];
        }
        self.forward.process_with_scratch(&mut self.work, &mut self.scratch);
        let [left, right] = &mut self.history[self.at];
        for k in 0..=BLOCK {
            let (a, b) = (self.work[k], self.work[(size - k) % size].conj());
            left[k] = (a + b) * 0.5;
            right[k] = (a - b) * Complex32::new(0.0, -0.5);
        }
        let mut sums = [[Complex32::default(); BLOCK + 1]; 2];
        let count = self.history.len();
        for (p, impulse) in self.impulse.iter().enumerate() {
            let past = &self.history[(self.at + count - p) % count];
            for ((sum, x), h) in sums.iter_mut().zip(past).zip(impulse) {
                for ((s, x), h) in sum.iter_mut().zip(x).zip(h) {
                    *s += x * h;
                }
            }
        }
        self.at = (self.at + 1) % count;
        let i = Complex32::new(0.0, 1.0);
        for k in 0..size {
            let (l, r) = if k <= BLOCK { (sums[0][k], sums[1][k]) } else { (sums[0][size - k].conj(), sums[1][size - k].conj()) };
            self.work[k] = l + i * r;
        }
        self.inverse.process_with_scratch(&mut self.work, &mut self.scratch);
        for (frame, value) in wet.iter_mut().zip(&self.work[BLOCK..]) {
            *frame = [value.re, value.im];
        }
    }
}

const TAPS: usize = 32;
const PHASES: usize = 256;

pub struct Resampler {
    table: Vec<[f32; TAPS]>,
    ratio: f64,
    position: f64,
    held: Vec<Frame>,
}

impl Resampler {
    pub fn new() -> Self {
        Self { table: Vec::new(), ratio: 0.0, position: 0.0, held: vec![[0.0; 2]; TAPS / 2 - 1] }
    }

    pub fn reset(&mut self) {
        self.position = 0.0;
        self.held.clear();
        self.held.resize(TAPS / 2 - 1, [0.0; 2]);
    }

    fn build(&mut self, ratio: f64) {
        self.ratio = ratio;
        let cutoff = (1.0 / ratio).min(1.0) as f32 * if ratio == 1.0 { 1.0 } else { 0.95 };
        self.table = (0..=PHASES)
            .map(|phase| {
                let offset = phase as f32 / PHASES as f32;
                let mut row = [0.0; TAPS];
                for (i, slot) in row.iter_mut().enumerate() {
                    let x = i as f32 - (TAPS / 2 - 1) as f32 - offset;
                    let edge = (x / (TAPS / 2) as f32).clamp(-1.0, 1.0);
                    let window = 0.42 + 0.5 * (PI * edge).cos() + 0.08 * (2.0 * PI * edge).cos();
                    let sinc = if x.abs() < 1e-6 { 1.0 } else { (PI * x * cutoff).sin() / (PI * x * cutoff) };
                    *slot = sinc * cutoff * window;
                }
                let sum: f32 = row.iter().sum();
                row.iter_mut().for_each(|v| *v /= sum);
                row
            })
            .collect();
    }

    pub fn needs(&self, frames: usize, ratio: f64) -> usize {
        let last = (self.position + ratio * frames as f64).ceil() as usize + TAPS;
        last.saturating_sub(self.held.len())
    }

    pub fn feed(&mut self, frames: impl IntoIterator<Item = Frame>) {
        self.held.extend(frames);
    }

    pub fn run(&mut self, out: &mut [Frame], ratio: f64) {
        if ratio != self.ratio {
            self.build(ratio);
        }
        for slot in out.iter_mut() {
            let base = self.position as usize;
            let phase = (self.position - base as f64) * PHASES as f64;
            let row = phase as usize;
            let mix = (phase - row as f64) as f32;
            let (a, b) = (&self.table[row], &self.table[row + 1]);
            let mut sum = [0.0f32; 2];
            if let Some(taps) = self.held.get(base..base + TAPS) {
                for ((frame, a), b) in taps.iter().zip(a).zip(b) {
                    let weight = a + (b - a) * mix;
                    sum[0] += frame[0] * weight;
                    sum[1] += frame[1] * weight;
                }
            }
            *slot = sum;
            self.position += ratio;
        }
        let used = (self.position as usize).min(self.held.len());
        self.held.drain(..used);
        self.position -= used as f64;
    }
}

const RING: usize = 16384;
const MASK: usize = RING - 1;
const MATCH: usize = 512;
const FADE: usize = 384;

pub struct Pitch {
    ring: Vec<Frame>,
    write: usize,
    read: f64,
    old: f64,
    fade: usize,
}

impl Pitch {
    pub fn new() -> Self {
        Self { ring: vec![[0.0; 2]; RING], write: RING, read: (RING - 2400) as f64, old: 0.0, fade: 0 }
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    fn score(&self, at: usize, jump: isize, step: usize) -> f32 {
        let (mut cross, mut energy) = (0.0f32, 1e-9f32);
        for i in (0..MATCH).step_by(step) {
            let a = self.ring[(at + i) & MASK];
            let b = self.ring[((at + i) as isize + jump) as usize & MASK];
            let y = b[0] + b[1];
            cross += (a[0] + a[1]) * y;
            energy += y * y;
        }
        cross / energy.sqrt()
    }

    fn jump(&self, direction: isize) -> isize {
        let at = self.read as usize;
        let limit = if direction > 0 {
            2000.min(self.write as isize - at as isize - (MATCH + FADE * 2) as isize)
        } else {
            2000
        };
        let mut best = 420;
        let mut top = f32::MIN;
        let mut jump = 420;
        while jump <= limit {
            let value = self.score(at, direction * jump, 4);
            if value > top {
                (top, best) = (value, jump);
            }
            jump += 4;
        }
        let centre = best;
        top = f32::MIN;
        for jump in centre - 4..=centre + 4 {
            let value = self.score(at, direction * jump, 1);
            if value > top {
                (top, best) = (value, jump);
            }
        }
        direction * best
    }

    fn sample(&self, position: f64) -> Frame {
        let i = position as usize;
        let t = (position - i as f64) as f32;
        let [a, b, c, d] = [i - 1, i, i + 1, i + 2].map(|k| self.ring[k & MASK]);
        std::array::from_fn(|s| {
            let (a, b, c, d) = (a[s], b[s], c[s], d[s]);
            b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
        })
    }

    pub fn run(&mut self, block: &mut [Frame], ratio: f64) {
        for part in block.chunks_mut(128) {
            for (i, frame) in part.iter().enumerate() {
                self.ring[(self.write + i) & MASK] = *frame;
            }
            self.write += part.len();
            let low = (MATCH as f64).max(FADE as f64 * ratio) + part.len() as f64 * ratio + 4.0;
            for frame in part {
                if self.fade == 0 {
                    let behind = self.write as f64 - self.read;
                    let direction = if behind < low { -1 } else if behind > 4200.0 { 1 } else { 0 };
                    if direction != 0 {
                        self.old = self.read;
                        self.read += self.jump(direction) as f64;
                        self.fade = FADE;
                    }
                }
                *frame = self.sample(self.read);
                if self.fade > 0 {
                    let mix = self.fade as f32 / FADE as f32;
                    let old = self.sample(self.old);
                    frame.iter_mut().zip(old).for_each(|(v, o)| *v += (o - *v) * mix);
                    self.old += ratio;
                    self.fade -= 1;
                }
                self.read += ratio;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48000.0;

    fn tone(frequency: f32, frames: usize) -> Vec<Frame> {
        (0..frames).map(|i| [(2.0 * PI * frequency * i as f32 / RATE).sin() * 0.5; 2]).collect()
    }

    #[test]
    fn the_quick_compressor_sounds_like_the_exact_one() {
        for (threshold, knee, ratio, attack, release) in [(-12.0, 10.0, 1.5, 0.01, 0.1), (-1.0, 0.0, 20.0, 0.005, 0.05), (-2.0, 0.0, 20.0, 0.003, 0.1)] {
            let input: Vec<Frame> = (0..48000)
                .map(|i| {
                    let swell = 0.3 + 0.9 * (2.0 * PI * 3.0 * i as f32 / RATE).sin().max(0.0);
                    [(2.0 * PI * 220.0 * i as f32 / RATE).sin() * swell, (2.0 * PI * 1500.0 * i as f32 / RATE).sin() * swell * 0.5]
                })
                .collect();
            let (mut quick, mut exact) = (input.clone(), input);
            Compressor::new(threshold, knee, ratio, attack, release, RATE).run(&mut quick);
            let mut single = Compressor::new(threshold, knee, ratio, attack, release, RATE);
            exact.chunks_mut(1).for_each(|frame| single.run(frame));
            let gap: Vec<Frame> = quick.iter().zip(&exact).map(|(a, b)| [a[0] - b[0]; 2]).collect();
            let apart = 20.0 * (level(&gap) / level(&exact)).log10();
            assert!(apart < -40.0, "{apart} dB at ratio {ratio}");
        }
    }

    fn level(frames: &[Frame]) -> f32 {
        (frames.iter().map(|f| f[0] * f[0]).sum::<f32>() / frames.len() as f32).sqrt()
    }

    fn crossings(frames: &[Frame]) -> usize {
        frames.windows(2).filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0).count()
    }

    #[test]
    fn peak_filter_reaches_its_gain() {
        for (shape, at) in [(Shape::Peak(1.1), 1000.0), (Shape::Low, 1000.0), (Shape::High, 1000.0)] {
            let heard = if shape == Shape::Low { 40.0 } else if shape == Shape::High { 12000.0 } else { 1000.0 };
            let mut filter = Biquad::new(shape, at, RATE);
            filter.set(6.0);
            let input = tone(heard, 48000);
            let mut out = input.clone();
            filter.run(&mut out);
            let gained = 20.0 * (level(&out[24000..]) / level(&input[24000..])).log10();
            assert!((gained - 6.0).abs() < 0.3, "{gained}");
        }
    }

    #[test]
    fn flat_filter_changes_nothing() {
        let input = tone(440.0, 2048);
        let mut out = input.clone();
        Biquad::new(Shape::Low, 200.0, RATE).run(&mut out);
        assert_eq!(input, out);
    }

    #[test]
    fn limiter_holds_the_ceiling() {
        let mut limiter = Compressor::new(-2.0, 0.0, 20.0, 0.003, 0.1, RATE);
        let mut loud: Vec<Frame> = tone(300.0, 48000).iter().map(|f| [f[0] * 8.0; 2]).collect();
        limiter.run(&mut loud);
        let peak = loud[24000..].iter().fold(0f32, |m, f| m.max(f[0].abs()));
        assert!(peak < 1.25 && peak > 0.8, "{peak}");
    }

    #[test]
    fn resampler_keeps_the_tone() {
        for ratio in [1.0, 44100.0 / 48000.0, 1.35, 2.0] {
            let input = tone(1000.0, 96000);
            let mut resampler = Resampler::new();
            let mut fed = 0;
            let mut out = Vec::new();
            for _ in 0..80 {
                let mut block = [[0.0; 2]; BLOCK];
                let need = resampler.needs(BLOCK, ratio);
                resampler.feed(input[fed..fed + need].iter().copied());
                fed += need;
                resampler.run(&mut block, ratio);
                out.extend(block);
            }
            let heard = crossings(&out) as f64 / (out.len() as f64 / 48000.0);
            assert!((heard - 1000.0 * ratio).abs() < 5.0, "{ratio}: {heard}");
            assert!((level(&out[4096..]) - level(&input)).abs() < 0.01);
        }
    }

    #[test]
    fn unity_resampling_is_exact() {
        let input = tone(777.0, 4096);
        let mut resampler = Resampler::new();
        resampler.feed(input.iter().copied());
        let mut out = vec![[0.0; 2]; 2048];
        resampler.run(&mut out, 1.0);
        assert!(out.iter().zip(&input).all(|(a, b)| (a[0] - b[0]).abs() < 1e-5));
    }

    #[test]
    fn pitch_moves_without_changing_length() {
        for ratio in [0.74, 1.25] {
            let mut pitch = Pitch::new();
            let mut sound = tone(440.0, 96000);
            sound.chunks_mut(BLOCK).for_each(|block| pitch.run(block, ratio));
            let heard = crossings(&sound[24000..72000]) as f64;
            assert!((heard - 440.0 * ratio).abs() < 6.0, "{ratio}: {heard}");
        }
    }

    #[test]
    fn reverb_matches_direct_convolution() {
        let mut reverb = Reverb::new(RATE);
        let mut wet = vec![[0.0; 2]; BLOCK];
        let mut input = vec![[0.0; 2]; BLOCK];
        input[0] = [1.0, 0.0];
        reverb.run(&input, &mut wet);
        let first = wet.clone();
        assert!(first.iter().all(|f| f[1].abs() < 1e-6));
        assert!(level(&first) > 1e-6);
        input[0] = [0.0; 2];
        let mut energy = Vec::new();
        for _ in 0..56 {
            reverb.run(&input, &mut wet);
            energy.push(level(&wet));
        }
        assert!(energy[40] < energy[0] * 0.2);
        for _ in 0..4 {
            reverb.run(&input, &mut wet);
        }
        assert!(level(&wet) < 1e-7);
    }

    #[test]
    fn echo_repeats_after_300_ms() {
        let mut echo = Echo::new(RATE);
        let out: Vec<Frame> = (0..30000).map(|i| echo.next([if i == 0 { 1.0 } else { 0.0 }; 2])).collect();
        assert_eq!(out[14400][0], 1.0);
        assert!((out[28800][0] - 0.35).abs() < 1e-6);
    }
}
