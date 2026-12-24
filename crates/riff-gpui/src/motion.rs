use gpui::{Animation, AnimationExt, AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px};
use crate::widgets::{PHONE, light, tip};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

struct Glide {
    from: f32,
    to: f32,
    since: Instant,
}

pub fn beat() -> Duration {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    let step = 1_000_000_000 / if light() { 12 } else if PHONE { 24 } else { 30 };
    Duration::from_nanos((step - START.elapsed().as_nanos() % step) as u64)
}

pub fn smooth(part: f32) -> f32 {
    1.0 - (1.0 - part.clamp(0.0, 1.0)).powi(3)
}

pub fn ease(key: impl Into<ElementId>, to: f32, millis: u64, window: &mut Window, cx: &mut App) -> f32 {
    if light() {
        return to;
    }
    let state = window.use_keyed_state(key, cx, |_, _| Glide { from: to, to, since: Instant::now() });
    let length = millis as f32 / 1000.0;
    let glide = state.read(cx);
    let part = glide.since.elapsed().as_secs_f32() / length;
    let value = glide.from + (glide.to - glide.from) * smooth(part);
    if glide.to != to {
        state.update(cx, |g, _| *g = Glide { from: value, to, since: Instant::now() });
        window.request_animation_frame();
        return value;
    }
    if glide.from != to && part < 1.0 {
        window.request_animation_frame();
    }
    value
}

pub fn rise(id: impl Into<ElementId>, order: usize, child: impl IntoElement) -> AnyElement {
    if light() {
        return child.into_any_element();
    }
    let wait = (order.min(8) * 45) as f32;
    let whole = wait + 340.0;
    div()
        .child(child)
        .with_animation(id, Animation::new(Duration::from_millis(whole as u64)), move |d, part| {
            let part = smooth((part * whole - wait) / 340.0);
            d.opacity(part).top(px(18.0 * (1.0 - part)))
        })
        .into_any_element()
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Draw = Box<dyn FnOnce(f32, &mut Window, &mut App) -> Div>;

#[derive(IntoElement)]
pub struct Hover {
    id: ElementId,
    draw: Draw,
    click: Option<Click>,
    tip: Option<SharedString>,
}

pub fn hover(id: impl Into<ElementId>, draw: impl FnOnce(f32, &mut Window, &mut App) -> Div + 'static) -> Hover {
    Hover { id: id.into(), draw: Box::new(draw), click: None, tip: None }
}

impl Hover {
    pub fn click(mut self, click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.click = Some(Box::new(click));
        self
    }

    pub fn tip(mut self, text: SharedString) -> Self {
        self.tip = Some(text);
        self
    }
}

impl RenderOnce for Hover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let over = window.use_keyed_state((self.id.clone(), "over"), cx, |_, _| false);
        let to = if *over.read(cx) { 1.0 } else { 0.0 };
        let part = ease((self.id.clone(), "ease"), to, 190, window, cx);
        (self.draw)(part, window, cx).id(self.id).when_some(self.click, |d, click| d.on_click(click)).when_some(self.tip, |d, text| d.tooltip(tip(text))).on_hover(move |inside, _, cx| {
            over.update(cx, |o, cx| {
                *o = *inside;
                cx.notify();
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animations_share_one_beat() {
        for _ in 0..50 {
            let wait = beat();
            assert!(wait > Duration::ZERO && wait <= Duration::from_nanos(1_000_000_000 / 30));
        }
    }
}
