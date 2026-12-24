use super::{Core, core};
use crate::motion::beat;
use crate::theme::theme;
use gpui::{Bounds, Context, IntoElement, Render, Styled, Window, canvas, fill, point, px, size};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;
use std::time::Duration;

const SIZE: usize = 2048;
const BARS: usize = 56;

pub struct Visual {
    core: Core,
    fft: Arc<dyn Fft<f32>>,
    sound: Vec<f32>,
    work: Vec<Complex<f32>>,
    levels: [f32; BARS],
}

pub fn levels(sound: &[f32], fft: &dyn Fft<f32>, work: &mut Vec<Complex<f32>>) -> [f32; BARS] {
    let count = sound.len();
    work.clear();
    work.extend(sound.iter().enumerate().map(|(i, x)| {
        let shape = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / count as f32).cos();
        Complex::new(x * shape, 0.0)
    }));
    fft.process(work);
    let edge = |bar: usize| (2.0 * (count as f32 * 0.36 / 2.0).powf(bar as f32 / BARS as f32)) as usize;
    std::array::from_fn(|bar| {
        let (from, to) = (edge(bar), edge(bar + 1).max(edge(bar) + 1));
        let peak = work[from..to.min(count / 2)].iter().map(|c| c.norm()).fold(0.0, f32::max) * 4.0 / count as f32;
        let tilt = bar as f32 / BARS as f32 * 18.0;
        ((20.0 * peak.max(1e-6).log10() + tilt + 58.0) / 58.0).clamp(0.0, 1.0)
    })
}

impl Visual {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                let wait = this.update(cx, |this, cx| this.step(cx));
                let Ok(wait) = wait else { break };
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
        Self { core: core(cx), fft: FftPlanner::new().plan_fft_forward(SIZE), sound: vec![0.0; SIZE], work: Vec::with_capacity(SIZE), levels: [0.0; BARS] }
    }

    fn step(&mut self, cx: &mut Context<Self>) -> Duration {
        let player = self.core.player.read(cx);
        let fresh = match player.engine().filter(|_| player.playing) {
            Some(engine) => {
                engine.recent(&mut self.sound);
                levels(&self.sound, self.fft.as_ref(), &mut self.work)
            }
            None => [0.0; BARS],
        };
        if fresh == [0.0; BARS] && self.levels.iter().all(|l| *l < 0.004) {
            return Duration::from_millis(200);
        }
        for (level, new) in self.levels.iter_mut().zip(fresh) {
            *level = if new > *level { *level + (new - *level) * 0.6 } else { (*level * 0.86).max(new) };
        }
        cx.notify();
        beat()
    }
}

impl Render for Visual {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (levels, color) = (self.levels, theme(cx).accent);
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let slot = bounds.size.width / BARS as f32;
                let width = slot * 0.6;
                for (i, level) in levels.iter().enumerate() {
                    let height = (bounds.size.height * *level).max(px(2.0));
                    let at = point(bounds.left() + slot * i as f32 + slot * 0.2, bounds.bottom() - height);
                    window.paint_quad(fill(Bounds::new(at, size(width, height)), color.opacity(0.35 + 0.5 * level)).corner_radii(width * 0.4));
                }
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lifts_its_own_bar() {
        let fft = FftPlanner::new().plan_fft_forward(SIZE);
        let peak = |hz: f32| {
            let sound: Vec<f32> = (0..SIZE).map(|i| (std::f32::consts::TAU * hz * i as f32 / 48000.0).sin() * 0.5).collect();
            let found = levels(&sound, fft.as_ref(), &mut Vec::new());
            (0..BARS).max_by(|a, b| found[*a].total_cmp(&found[*b])).unwrap()
        };
        assert!(peak(100.0) < peak(1000.0) && peak(1000.0) < peak(8000.0));
        assert_eq!(levels(&[0.0; SIZE], fft.as_ref(), &mut Vec::new()), [0.0; BARS]);
    }
}
