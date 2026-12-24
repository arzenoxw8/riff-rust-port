use super::dsp::{BLOCK, Biquad, Frame, Shape, db};
use std::f32::consts::{FRAC_PI_2, PI};

const HEARD: f32 = 0.001;
const LONGEST_INTRO: f64 = 3.2;
const LISTEN: f64 = 0.075;
const GAP: f64 = 0.09;

#[derive(Clone, Debug, PartialEq)]
pub struct Blend {
    pub seconds: f64,
    pub bass_hz: f32,
    pub bass_db: f32,
    pub match_db: f32,
    pub quiet: f64,
}

impl Blend {
    pub fn span(&self, length: f64) -> f64 {
        self.seconds.min(length / 2.5)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Filter {
    pub shape: Shape,
    pub hz: f32,
    pub db: f32,
}

pub fn loudness(block: &[Frame]) -> f32 {
    (block.iter().map(|f| ((f[0] + f[1]) * 0.5).powi(2)).sum::<f32>() / block.len() as f32).sqrt()
}

fn ease(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

#[derive(Default)]
pub struct Ending {
    level: f32,
    hush: f64,
}

impl Ending {
    pub fn hear(&mut self, block: &[Frame], step: f64) {
        let now = loudness(block);
        self.level = (self.level * 0.989f32.powf(step as f32 / 0.032)).max(now);
        self.hush = if now < (self.level * 0.13).max(0.002) { self.hush + step } else { 0.0 };
    }

    pub fn start(&self, blend: &Blend, left: f64, length: f64) -> Option<f64> {
        let span = blend.span(length);
        if blend.seconds <= 0.0 || length < 5.0 || left < 0.4 {
            return None;
        }
        let early = self.hush >= 0.16 && self.level > 0.00002 && left < span + blend.quiet;
        if early { Some((left - 0.12).min(span + blend.quiet)) } else { (left <= span).then_some(span) }
    }

    pub fn level(&self) -> f32 {
        self.level
    }
}

pub struct Mix {
    blend: Blend,
    span: f64,
    before: f32,
    after: f32,
    trim: f32,
    waited: f64,
    onset: Option<f64>,
    done: f64,
    total: Option<f64>,
    gains: [f32; 2],
    old_bass: Biquad,
    new_bass: Biquad,
}

impl Mix {
    pub fn new(blend: Blend, span: f64, before: f32, rate: f32) -> Self {
        let shelf = || Biquad::new(Shape::Low, blend.bass_hz, rate);
        let mut new_bass = shelf();
        new_bass.set(-blend.bass_db);
        Self { span, before, after: 0.0, trim: 0.0, waited: 0.0, onset: None, done: 0.0, total: None, gains: [1.0, 0.0], old_bass: shelf(), new_bass, blend }
    }

    fn listen(&mut self, new: &[Frame], left: f64, step: f64) {
        let level = loudness(new);
        self.after = (self.after * 0.97).max(level);
        self.waited += step;
        if self.onset.is_none() && (level > HEARD || left < 0.7 || self.waited > LONGEST_INTRO) {
            self.onset = Some(self.waited);
        }
        if self.onset.is_some_and(|at| self.waited - at >= LISTEN) || left < 0.55 {
            if self.before > 0.002 && self.after > 0.002 {
                self.trim = (20.0 * (self.before / self.after).log10()).clamp(-self.blend.match_db, self.blend.match_db);
            }
            self.total = Some(self.span.min(left - GAP).max(0.05));
        }
    }

    pub fn run(&mut self, new: &mut [Frame; BLOCK], old: &mut [Frame; BLOCK], left: f64, rate: f64) -> bool {
        let step = BLOCK as f64 / rate;
        let mut goal = [1.0, 0.0];
        if let Some(total) = self.total {
            self.done += step;
            let at = (self.done / total).min(1.0) as f32;
            let angle = ease(at) * FRAC_PI_2;
            let strength = (at * PI).sin();
            let swap = ease(((at - 0.2) / 0.6).clamp(0.0, 1.0));
            goal = [angle.cos() * db((-self.trim).min(0.0) * strength), angle.sin() * db(self.trim.min(0.0) * strength)];
            self.old_bass.set(-self.blend.bass_db * swap);
            self.new_bass.set(-self.blend.bass_db * (1.0 - swap));
        } else {
            self.listen(new, left, step);
        }
        if self.blend.bass_db > 0.0 {
            self.old_bass.run(old);
            self.new_bass.run(new);
        }
        let from = std::mem::replace(&mut self.gains, goal);
        for (i, (new, old)) in new.iter_mut().zip(old).enumerate() {
            let at = (i + 1) as f32 / BLOCK as f32;
            let [out, into] = [0, 1].map(|k| from[k] + (goal[k] - from[k]) * at);
            *new = [new[0] * into + old[0] * out, new[1] * into + old[1] * out];
        }
        self.total.is_some_and(|total| self.done >= total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48000.0;

    fn blend() -> Blend {
        Blend { seconds: 4.0, bass_hz: 190.0, bass_db: 10.0, match_db: 3.5, quiet: 2.2 }
    }

    fn tone(hz: f64, gain: f32, block: usize) -> [Frame; BLOCK] {
        std::array::from_fn(|i| [((block * BLOCK + i) as f64 * hz * std::f64::consts::TAU / RATE).sin() as f32 * gain; 2])
    }

    fn mix(mut mix: Mix, silence: f64, old: (f64, f32), new: (f64, f32)) -> (Vec<f32>, f64) {
        let mut levels = Vec::new();
        for at in 0.. {
            let time = at as f64 * BLOCK as f64 / RATE;
            let mut a = if time < silence { [[0.0; 2]; BLOCK] } else { tone(new.0, new.1, at) };
            let mut b = tone(old.0, old.1, at);
            let ended = mix.run(&mut a, &mut b, 8.0 - time, RATE);
            levels.push(loudness(&a));
            if ended {
                return (levels, time);
            }
        }
        unreachable!()
    }

    #[test]
    fn a_blend_keeps_its_loudness_and_ends_on_the_new_song() {
        let quiet = 0.2 / 2f32.sqrt();
        let (levels, took) = mix(Mix::new(blend(), 4.0, quiet, RATE as f32), 0.0, (1000.0, 0.2), (1500.0, 0.2));
        assert!((4.0..4.2).contains(&took), "{took}");
        assert!(levels.iter().all(|l| (quiet * 0.8..quiet * 1.25).contains(l)), "{levels:?}");
        assert!(levels.windows(2).all(|w| (w[1] - w[0]).abs() < quiet * 0.12));
    }

    #[test]
    fn a_silent_intro_is_waited_for() {
        let quiet = 0.2 / 2f32.sqrt();
        let (levels, took) = mix(Mix::new(blend(), 4.0, quiet, RATE as f32), 1.5, (1000.0, 0.2), (1500.0, 0.2));
        assert!((5.5..5.8).contains(&took), "{took}");
        assert!(levels[..130].iter().all(|l| (l - quiet).abs() < quiet * 0.1));
    }

    #[test]
    fn the_basses_do_not_add_up() {
        let level = 0.3 / 2f32.sqrt();
        let run = |bass_db| mix(Mix::new(Blend { bass_db, ..blend() }, 4.0, level, RATE as f32), 0.0, (60.0, 0.3), (60.0, 0.3)).0.into_iter().fold(0f32, f32::max);
        assert!(run(10.0) < run(0.0) * 0.8);
    }

    #[test]
    fn a_quiet_ending_starts_the_blend_early() {
        let mut ending = Ending::default();
        let step = BLOCK as f64 / RATE;
        (0..100).for_each(|i| ending.hear(&tone(500.0, 0.4, i), step));
        assert_eq!(ending.start(&blend(), 6.0, 200.0), None);
        assert_eq!(ending.start(&blend(), 3.9, 200.0), Some(4.0));
        (0..20).for_each(|i| ending.hear(&tone(500.0, 0.004, i), step));
        assert!(ending.start(&blend(), 6.0, 200.0).is_some_and(|s| (s - 5.88).abs() < 0.01));
        assert_eq!(ending.start(&Blend { seconds: 0.0, ..blend() }, 1.0, 200.0), None);
    }
}
