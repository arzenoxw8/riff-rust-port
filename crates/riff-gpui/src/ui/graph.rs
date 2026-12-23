use crate::theme::theme;
use gpui::{
    Bounds, Context, Div, Hsla, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, PathBuilder, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, linear_color_stop, linear_gradient, point, prelude::FluentBuilder, px, relative, rgb, size,
};
use std::collections::VecDeque;

pub fn slot(index: usize, dark: bool) -> Hsla {
    const DARK: [u32; 7] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef];
    const LIGHT: [u32; 7] = [0x257de0, 0xf47230, 0x00b894, 0xf2a600, 0xee7fac, 0x008a17, 0x6a4ce2];
    rgb(if dark { DARK[index % 7] } else { LIGHT[index % 7] }).into()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Range {
    FromZero,
    Around,
    Full(f64),
}

pub struct Graph {
    points: VecDeque<f64>,
    keep: usize,
    every: u64,
    range: Range,
    label: fn(f64) -> String,
    hover: Option<Pixels>,
    bounds: Bounds<Pixels>,
}

fn scale(points: &VecDeque<f64>, range: Range) -> (f64, f64) {
    let high = points.iter().copied().fold(0.0, f64::max);
    let low = points.iter().copied().fold(f64::MAX, f64::min).min(high);
    match range {
        Range::Full(top) => (0.0, top.max(1.0)),
        Range::FromZero => (0.0, (high * 1.25).max(1.0)),
        Range::Around => {
            let spare = ((high - low) * 0.25).max(high * 0.01).max(1.0);
            ((low - spare).max(0.0), high + spare)
        }
    }
}

impl Graph {
    pub fn new(keep: usize, every: u64, range: Range, label: fn(f64) -> String) -> Self {
        Self { points: VecDeque::new(), keep, every, range, label, hover: None, bounds: Bounds::default() }
    }

    pub fn push(&mut self, value: f64, cx: &mut Context<Self>) {
        self.points.push_back(value);
        while self.points.len() > self.keep {
            self.points.pop_front();
        }
        cx.notify();
    }

    pub fn full(&mut self, top: f64) {
        self.range = Range::Full(top);
    }

    pub fn first(&self) -> f64 {
        self.points.front().copied().unwrap_or(0.0)
    }

    pub fn peak(&self) -> f64 {
        self.points.iter().copied().fold(0.0, f64::max)
    }

    pub fn average(&self) -> f64 {
        self.points.iter().sum::<f64>() / self.points.len().max(1) as f64
    }

    fn picked(&self) -> Option<(usize, f32)> {
        let width = f32::from(self.bounds.size.width);
        let at = f32::from(self.hover? - self.bounds.left());
        if width <= 0.0 || self.points.is_empty() {
            return None;
        }
        let back = ((1.0 - at / width) * (self.keep - 1) as f32).round().max(0.0) as usize;
        let back = back.min(self.points.len() - 1);
        Some((back, 1.0 - back as f32 / (self.keep - 1) as f32))
    }
}

fn ago(seconds: u64) -> String {
    match seconds {
        0 => "now".into(),
        s if s < 60 => format!("{s} s ago"),
        s if s % 60 == 0 => format!("{} min ago", s / 60),
        s => format!("{} min {} s ago", s / 60, s % 60),
    }
}

impl Render for Graph {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let color = slot(0, t.dark);
        let (low, high) = scale(&self.points, self.range);
        let parts: Vec<f32> = self.points.iter().map(|v| ((v - low) / (high - low)).clamp(0.0, 1.0) as f32).collect();
        let picked = self.picked();
        let tip = picked.map(|(back, x)| (x, SharedString::from(format!("{}, {}", (self.label)(self.points[self.points.len() - 1 - back]), ago(back as u64 * self.every)))));
        let (keep, this) = (self.keep, cx.entity().clone());
        let plot = canvas(
            move |bounds, _, cx| this.update(cx, |g, _| g.bounds = bounds),
            move |bounds, _, window, _| {
                for part in [0.0, 0.5, 1.0] {
                    let y = bounds.top() + (bounds.size.height - px(1.0)) * part;
                    window.paint_quad(gpui::fill(Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.0))), t.line));
                }
                let spot = |i: usize| {
                    let back = (parts.len() - 1 - i) as f32 / (keep - 1) as f32;
                    point(bounds.right() - bounds.size.width * back, bounds.bottom() - bounds.size.height * parts[i])
                };
                if parts.is_empty() {
                    return;
                }
                let last = parts.len() - 1;
                if last > 0 {
                    let mut area = PathBuilder::fill();
                    area.move_to(point(spot(0).x, bounds.bottom()));
                    (0..=last).for_each(|i| area.line_to(spot(i)));
                    area.line_to(point(spot(last).x, bounds.bottom()));
                    area.close();
                    if let Ok(path) = area.build() {
                        window.paint_path(path, linear_gradient(180.0, linear_color_stop(color.opacity(0.28), 0.0), linear_color_stop(color.opacity(0.02), 1.0)));
                    }
                    let mut line = PathBuilder::stroke(px(2.0));
                    line.move_to(spot(0));
                    (1..=last).for_each(|i| line.line_to(spot(i)));
                    if let Ok(path) = line.build() {
                        window.paint_path(path, color);
                    }
                }
                let at = picked.map_or(last, |(back, _)| last - back.min(last));
                if picked.is_some() {
                    window.paint_quad(gpui::fill(Bounds::new(point(spot(at).x, bounds.top()), size(px(1.0), bounds.size.height)), t.muted.opacity(0.6)));
                }
                for (radius, fill) in [(px(6.0), t.panel), (px(4.0), color)] {
                    let dot = Bounds::new(point(spot(at).x - radius, spot(at).y - radius), size(radius * 2.0, radius * 2.0));
                    window.paint_quad(gpui::fill(dot, fill).corner_radii(radius));
                }
            },
        );
        let side = || div().flex().justify_between().text_size(px(12.5)).text_color(t.muted);
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(side().child((self.label)(high)))
            .child(
                div()
                    .id("plot")
                    .relative()
                    .h(px(130.0))
                    .w_full()
                    .pr(px(6.0))
                    .on_mouse_move(cx.listener(|g, event: &MouseMoveEvent, _, cx| {
                        g.hover = Some(event.position.x);
                        cx.notify();
                    }))
                    .on_hover(cx.listener(|g, inside: &bool, _, cx| {
                        if !inside {
                            g.hover = None;
                            cx.notify();
                        }
                    }))
                    .child(plot.size_full())
                    .when_some(tip, |d, (x, text)| {
                        let label = div().px(px(9.0)).py(px(4.0)).rounded(px(7.0)).bg(t.raised).shadow_md().text_size(px(13.0)).whitespace_nowrap().child(text);
                        let place = div().absolute().top(px(6.0));
                        d.child(if x > 0.5 { place.right(relative(1.0 - x)).pr(px(10.0)) } else { place.left(relative(x)).pl(px(10.0)) }.child(label))
                    }),
            )
            .child(side().child((self.label)(low)).child(format!("last {}", ago(self.every * (keep as u64 - 1)).trim_end_matches(" ago"))))
    }
}

pub struct Part {
    pub name: &'static str,
    pub value: u64,
    pub color: Hsla,
}

pub fn segments(parts: &[Part], whole: u64) -> Div {
    let whole = whole.max(parts.iter().map(|p| p.value).sum()).max(1) as f32;
    let last = parts.iter().rposition(|p| p.value > 0);
    div().flex().gap(px(2.0)).h(px(16.0)).w_full().children(parts.iter().enumerate().filter(|(_, p)| p.value > 0).map(|(i, p)| {
        div()
            .h_full()
            .min_w(px(3.0))
            .w(relative(p.value as f32 / whole))
            .bg(p.color)
            .when(Some(i) == last, |d| d.rounded_r(px(4.0)))
    }))
}

pub fn legend(parts: &[Part], label: fn(f64) -> String, muted: Hsla) -> Div {
    let total = parts.iter().map(|p| p.value).sum::<u64>().max(1) as f64;
    div().flex().flex_col().children(parts.iter().map(|p| {
        let share = p.value as f64 / total * 100.0;
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(34.0))
            .text_size(px(14.5))
            .child(div().size(px(10.0)).rounded(px(3.0)).bg(p.color))
            .child(div().flex_1().child(p.name))
            .child(label(p.value as f64))
            .child(div().w(px(52.0)).flex().justify_end().text_color(muted).child(if p.value > 0 && share < 1.0 { "<1%".into() } else { format!("{share:.0}%") }))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_hold_every_point() {
        let points = VecDeque::from([120.0, 180.0, 150.0]);
        assert_eq!(scale(&points, Range::FromZero), (0.0, 225.0));
        assert_eq!(scale(&points, Range::Full(500.0)), (0.0, 500.0));
        let (low, high) = scale(&points, Range::Around);
        assert!(low < 120.0 && high > 180.0);
        let (low, high) = scale(&VecDeque::new(), Range::Around);
        assert!(high > low);
    }

    #[test]
    fn says_when() {
        assert_eq!([0, 24, 120, 119].map(ago), ["now", "24 s ago", "2 min ago", "1 min 59 s ago"]);
    }
}
