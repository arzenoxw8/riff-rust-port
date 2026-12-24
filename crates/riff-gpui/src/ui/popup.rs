use super::rows::like;
use super::{Core, core};
use crate::desktop;
use crate::pictures::{Paint, backdrop, cover};
use crate::player::Player;
use crate::track::clock;
use crate::widgets::{Slide, Slider, icon, tip};
use gpui::{
    App, AppContext, Bounds, Context, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, black, div, linear_color_stop, linear_gradient, point, prelude::FluentBuilder, px, rgb, size,
    white,
};
use std::time::{Duration, Instant};

pub const SURFACE: (f32, f32) = (480.0, 190.0);
const CLOSED: (f32, f32) = (224.0, 34.0);
pub const OPEN: (f32, f32) = (412.0, 164.0);
const OPENING: Duration = Duration::from_millis(50);
const CLOSING: Duration = Duration::from_millis(220);
const BEAT: Duration = Duration::from_millis(125);
const PICTURE: f32 = 60.0;
const FLARE: f32 = 12.0;

#[derive(Clone, Copy)]
struct Spring {
    from: f32,
    speed: f32,
    to: f32,
    since: Instant,
}

impl Spring {
    const RATE: f32 = 17.0;
    const REST: f32 = 0.52;

    fn still(at: f32) -> Self {
        Self { from: at, speed: 0.0, to: at, since: Instant::now() }
    }

    fn at(&self, time: f32) -> (f32, f32) {
        if time >= Self::REST {
            return (self.to, 0.0);
        }
        let damping = if self.to > 0.5 { 0.82f32 } else { 0.97 };
        let (fade, turn) = (damping * Self::RATE, Self::RATE * (1.0 - damping * damping).sqrt());
        let a = self.from - self.to;
        let b = (self.speed + fade * a) / turn;
        let (sin, cos) = (turn * time).sin_cos();
        let left = (-fade * time).exp();
        (self.to + left * (a * cos + b * sin), left * ((b * turn - fade * a) * cos - (a * turn + fade * b) * sin))
    }

    fn now(&self) -> (f32, f32) {
        self.at(self.since.elapsed().as_secs_f32())
    }

    fn moving(&self) -> bool {
        self.from != self.to && self.since.elapsed().as_secs_f32() < Self::REST
    }

    fn aim(&mut self, to: f32) {
        let (from, speed) = self.now();
        *self = Self { from, speed, to, since: Instant::now() };
    }
}

pub struct Popup {
    core: Core,
    layered: bool,
    open: bool,
    spring: Spring,
    seek: Entity<Slider>,
    wait: Option<Task<()>>,
    beat: Option<Task<()>>,
    second: u64,
    region: Option<bool>,
    _watch: Vec<Subscription>,
}

fn press(id: &'static str, symbol: &'static str, glyph: f32, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(34.0))
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(white().opacity(0.13)))
        .active(|s| s.bg(white().opacity(0.22)))
        .child(icon(symbol, glyph).text_color(color))
}

impl Popup {
    pub fn new(layered: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let seek = cx.new(|_| Slider::new(0.0).color(white()));
        let watch = vec![
            cx.observe(&core.player, |_, _, cx| cx.notify()),
            cx.observe(&core.store, |_, _, cx| cx.notify()),
            cx.subscribe(&seek, |this, _, slide: &Slide, cx| {
                if let Slide::Done(to) = slide {
                    let to = *to as f64;
                    this.core.player.update(cx, |p, cx| p.seek(to * p.duration, cx));
                }
                cx.notify();
            }),
        ];
        let spring = Spring::still(if layered { 0.0 } else { 1.0 });
        let mut popup = Self { core, layered, open: !layered, spring, seek, wait: None, beat: None, second: 0, region: None, _watch: watch };
        if !layered {
            popup.follow(window, cx);
        }
        popup
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tick(cx);
        self.beat = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    if this.layered && this.wait.is_none() && !window.is_window_hovered() {
                        this.hovered(false, window, cx);
                    }
                    this.tick(cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let player = self.core.player.read(cx);
        let (at, length) = (player.position(), player.duration);
        self.seek.update(cx, |s, cx| s.set(if length > 0.0 { (at / length) as f32 } else { 0.0 }, cx));
        if std::mem::replace(&mut self.second, at as u64) != at as u64 {
            cx.notify();
        }
    }

    fn hovered(&mut self, inside: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.layered {
            return;
        }
        if inside == self.open {
            self.wait = None;
            return;
        }
        self.wait = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(if inside { OPENING } else { CLOSING }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.wait = None;
                if !inside && this.seek.read(cx).held {
                    return;
                }
                this.open = inside;
                this.spring.aim(if inside { 1.0 } else { 0.0 });
                if inside {
                    this.follow(window, cx);
                } else {
                    this.beat = None;
                }
                cx.notify();
            });
        }));
    }

    fn details(&self, cx: &mut Context<Self>) -> Div {
        let (soft, bright) = (white().opacity(0.6), white().opacity(0.92));
        let player = self.core.player.read(cx);
        let (playing, shuffle, length) = (player.playing, player.shuffle, player.duration);
        let held = self.seek.read(cx);
        let at = if held.held { held.value as f64 * length } else { player.position() };
        let song = player.current.clone();
        let liked = song.as_ref().is_some_and(|s| self.core.store.read(cx).is_favorite(s));
        let title = song.as_ref().map_or("Nothing is playing".into(), |s| s.title.clone());
        let artist = song.as_ref().map(|s| s.artist.clone()).unwrap_or_default();
        let run = |act: fn(&mut Player, &mut Context<Player>)| {
            let player = self.core.player.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| player.update(cx, act)
        };
        let time = |at: f64| div().flex().flex_none().w(px(34.0)).text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(soft).child(clock(at));
        let orange: Hsla = rgb(0xff7a45).into();
        div()
            .absolute()
            .top_0()
            .left_0()
            .w(px(OPEN.0))
            .h(px(OPEN.1))
            .child(
                div()
                    .absolute()
                    .left(px(18.0 + PICTURE + 14.0))
                    .top(px(18.0))
                    .right(px(12.0))
                    .h(px(PICTURE))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(15.5)).line_height(px(21.0)).font_weight(FontWeight::BOLD).child(title))
                            .child(div().truncate().text_size(px(13.0)).line_height(px(19.0)).text_color(soft).child(artist)),
                    )
                    .child(press("app", "side-panel", 16.0, bright).tooltip(tip("Open Riff")).on_click(|_, _, cx| cx.defer(desktop::show)))
                    .child(press("quit", "close", 11.0, soft).tooltip(tip("Close Riff")).on_click(|_, _, cx| cx.defer(desktop::quit))),
            )
            .child(
                div()
                    .absolute()
                    .left(px(18.0))
                    .right(px(18.0))
                    .top(px(87.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(time(at))
                    .child(div().flex_1().child(self.seek.clone()))
                    .child(time(length).justify_end()),
            )
            .child(
                div()
                    .absolute()
                    .left(px(14.0))
                    .right(px(14.0))
                    .top(px(112.0))
                    .h(px(40.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(press("like", if liked { "heart-fill" } else { "heart" }, 17.0, if liked { orange } else { bright }).on_click(move |_, _, cx| {
                        if let Some(song) = &song {
                            like(song, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .child(press("previous", "prev", 19.0, bright).on_click(run(|p, cx| p.previous(cx))))
                            .child(
                                div()
                                    .id("play")
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(40.0))
                                    .rounded_full()
                                    .bg(white())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(white().opacity(0.86)))
                                    .child(icon(if playing { "pause" } else { "play" }, 20.0).text_color(black()))
                                    .on_click(run(|p, cx| p.toggle(cx))),
                            )
                            .child(press("next", "next", 19.0, bright).on_click(run(|p, cx| p.next(cx)))),
                    )
                    .child(press("shuffle", "shuffle", 17.0, if shuffle { orange } else { bright }).on_click(run(|p, cx| p.toggle_shuffle(cx)))),
            )
    }
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grown = self.spring.now().0;
        if self.spring.moving() {
            window.request_animation_frame();
        }
        if self.layered && self.region != Some(self.open) {
            self.region = Some(self.open);
            let area = if self.open { OPEN } else { CLOSED };
            let at = point(px((SURFACE.0 - area.0) * 0.5), px(0.0));
            window.set_input_region(Some(&[Bounds::new(at, size(px(area.0), px(area.1)))]));
        }
        let mix = |a: f32, b: f32| a + (b - a) * grown;
        let (width, height, round) = (mix(CLOSED.0, OPEN.0), mix(CLOSED.1, OPEN.1), mix(15.0, 30.0));
        let small = (1.0 - grown * 3.5).clamp(0.0, 1.0);
        let full = ((grown - 0.4) / 0.6).clamp(0.0, 1.0);
        let details = (full > 0.0).then(|| self.details(cx).opacity(full).top(px(-10.0 * (1.0 - full))));
        let player = self.core.player.read(cx);
        let playing = player.playing;
        let song = player.current.as_ref();
        let line = song.map_or("Riff".to_string(), |s| if s.artist.is_empty() { s.title.to_string() } else { format!("{} · {}", s.title, s.artist) });
        let picture = song.map(|s| s.cover()).unwrap_or_default();
        let shape = |d: Div| if self.layered { d.rounded_b(px(round)) } else { d.rounded(px(24.0)) };
        let flare = |name: &'static str| self.layered.then(|| icon(name, FLARE).text_color(black()));
        let glow = (full > 0.0).then(|| {
            div()
                .absolute()
                .inset_0()
                .opacity(full)
                .child(div().absolute().inset_0().opacity(0.42).child(backdrop(picture.clone(), width, height, round, Paint::Haze)))
                .child(shape(div().absolute().inset_0()).bg(linear_gradient(180.0, linear_color_stop(black(), 0.0), linear_color_stop(black().opacity(0.25), 1.0))))
        });
        div()
            .flex()
            .items_start()
            .justify_center()
            .size_full()
            .font_family(crate::assets::text_font())
            .text_color(white())
            .children(flare("notch-left"))
            .child(
                shape(div())
                    .id("popup")
                    .relative()
                    .flex_none()
                    .w(px(width))
                    .h(px(height))
                    .overflow_hidden()
                    .bg(black())
                    .on_hover(cx.listener(|this, inside: &bool, window, cx| this.hovered(*inside, window, cx)))
                    .when(!self.layered, |d| d.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()))
                    .children(glow)
                    .child(
                        div()
                            .absolute()
                            .left(px(mix(10.0, 18.0)))
                            .top(px(mix(6.0, 18.0)))
                            .child(cover(picture, mix(22.0, PICTURE)).detail(PICTURE).round(mix(6.0, 13.0))),
                    )
                    .when(small > 0.0, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(40.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .w(px(CLOSED.0 - 52.0))
                                .h(px(CLOSED.1))
                                .opacity(small)
                                .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).child(line))
                                .child(icon(if playing { "chart" } else { "pause" }, 13.0).text_color(rgb(0xff7a45))),
                        )
                    })
                    .children(details),
            )
            .children(flare("notch-right"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spring_starts_and_ends_exactly() {
        let mut spring = Spring::still(0.0);
        assert!(!spring.moving());
        spring.to = 1.0;
        assert_eq!(spring.at(0.0), (0.0, 0.0));
        assert_eq!(spring.at(Spring::REST), (1.0, 0.0));
        assert!((spring.at(Spring::REST - 0.001).0 - 1.0).abs() < 0.004);
        let most = (0..520).map(|t| spring.at(t as f32 / 1000.0).0).fold(0.0, f32::max);
        assert!(most > 1.0 && OPEN.0 * most + FLARE * 2.0 < SURFACE.0 && OPEN.1 * most < SURFACE.1);
    }

    #[test]
    fn turning_back_keeps_place_and_speed() {
        let opening = Spring { from: 0.0, speed: 0.0, to: 1.0, since: Instant::now() };
        let (place, speed) = opening.at(0.09);
        let closing = Spring { from: place, speed, to: 0.0, since: Instant::now() };
        let (next, _) = closing.at(0.001);
        assert!(speed > 0.0 && (next - place - speed * 0.001).abs() < 0.001);
        assert!((0..520).all(|t| closing.at(t as f32 / 1000.0).0 > -0.02));
    }
}
