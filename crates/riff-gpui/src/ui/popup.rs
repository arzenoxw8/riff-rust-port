use super::rows::like;
use super::{Core, core};
use crate::desktop;
use crate::pictures::cover;
use crate::player::Player;
use crate::track::clock;
use crate::widgets::{Slide, Slider, icon, icon_button};
use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, black, div, point, prelude::FluentBuilder, px, rgb, size, white,
};
use std::time::{Duration, Instant};

pub const SURFACE: (f32, f32) = (480.0, 176.0);
const CLOSED: (f32, f32) = (236.0, 34.0);
pub const OPEN: (f32, f32) = (440.0, 150.0);
const OPENING: Duration = Duration::from_millis(60);
const CLOSING: Duration = Duration::from_millis(240);
const MOVE: f32 = 0.32;

pub struct Popup {
    core: Core,
    layered: bool,
    open: bool,
    from: f32,
    since: Instant,
    seek: Entity<Slider>,
    wait: Option<Task<()>>,
    region: Option<bool>,
    _watch: Vec<Subscription>,
}

impl Popup {
    pub fn new(layered: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let seek = cx.new(|_| Slider::new(0.0));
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
        cx.spawn_in(window, async move |this, cx| {
            let mut beat = 500;
            loop {
                cx.background_executor().timer(Duration::from_millis(beat)).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    beat = if this.open && this.layered { 150 } else { 500 };
                    if this.open && this.wait.is_none() && !window.is_window_hovered() {
                        this.hovered(false, cx);
                    }
                    let player = this.core.player.read(cx);
                    if this.open && player.playing && player.duration > 0.0 {
                        let share = (player.position() / player.duration) as f32;
                        this.seek.update(cx, |s, cx| s.set(share, cx));
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { core, layered, open: !layered, from: if layered { 0.0 } else { 1.0 }, since: Instant::now(), seek, wait: None, region: None, _watch: watch }
    }

    fn grown(&self) -> f32 {
        let left = 1.0 - (self.since.elapsed().as_secs_f32() / MOVE).min(1.0);
        let to = if self.open { 1.0 } else { 0.0 };
        self.from + (to - self.from) * (1.0 - left.powi(4))
    }

    fn hovered(&mut self, inside: bool, cx: &mut Context<Self>) {
        if !self.layered {
            return;
        }
        if inside == self.open {
            self.wait = None;
            return;
        }
        self.wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(if inside { OPENING } else { CLOSING }).await;
            let _ = this.update(cx, |this, cx| {
                this.wait = None;
                if inside || !this.seek.read(cx).held {
                    this.from = this.grown();
                    this.open = inside;
                    this.since = Instant::now();
                    cx.notify();
                }
            });
        }));
    }

    fn details(&self, cx: &mut Context<Self>) -> Div {
        let muted = white().opacity(0.62);
        let player = self.core.player.read(cx);
        let (playing, length) = (player.playing, player.duration);
        let held = self.seek.read(cx);
        let at = if held.held { held.value as f64 * length } else { player.position() };
        let song = player.current.clone();
        let liked = song.as_ref().is_some_and(|s| self.core.store.read(cx).is_favorite(s));
        let title = song.as_ref().map_or("Nothing is playing".into(), |s| s.title.clone());
        let artist = song.as_ref().map(|s| s.artist.clone()).unwrap_or_default();
        let picture = song.as_ref().map(|s| s.cover()).unwrap_or_default();
        let press = |id: &'static str, symbol: &'static str, run: fn(&mut Player, &mut Context<Player>)| {
            let player = self.core.player.clone();
            icon_button(id, symbol).color(white()).size(34.0, 18.0).click(move |_, _, cx| player.update(cx, run))
        };
        let time = |at: f64| div().flex_none().text_size(px(11.0)).text_color(muted).child(clock(at));
        div()
            .absolute()
            .top_0()
            .left_0()
            .flex()
            .items_center()
            .gap(px(16.0))
            .w(px(OPEN.0))
            .h(px(OPEN.1))
            .p(px(20.0))
            .child(cover(picture, 110.0).round(14.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().text_size(px(15.0)).font_weight(FontWeight::BOLD).child(title))
                                    .child(div().truncate().text_size(px(12.5)).text_color(muted).child(artist)),
                            )
                            .child(icon_button("app", "side-panel").color(white()).size(32.0, 17.0).tip("Open Riff").click(|_, _, cx| cx.defer(desktop::show))),
                    )
                    .child(div().flex().items_center().gap(px(8.0)).mt(px(6.0)).child(time(at)).child(div().flex_1().child(self.seek.clone())).child(time(length)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(icon_button("like", if liked { "heart-fill" } else { "heart" }).color(if liked { rgb(0xff7a45).into() } else { white() }).click(move |_, _, cx: &mut App| {
                                if let Some(song) = &song {
                                    like(song, cx);
                                }
                            }))
                            .child(press("previous", "prev", |p, cx| p.previous(cx)))
                            .child(press("play", if playing { "pause" } else { "play" }, |p, cx| p.toggle(cx)).size(38.0, 22.0))
                            .child(press("next", "next", |p, cx| p.next(cx)))
                            .child(icon_button("quit", "close").color(muted).tip("Close Riff").click(|_: &ClickEvent, _, cx| cx.defer(desktop::quit))),
                    ),
            )
    }
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grown = self.grown();
        if self.since.elapsed().as_secs_f32() < MOVE {
            window.request_animation_frame();
        }
        let mix = |a: f32, b: f32| a + (b - a) * grown;
        let (width, height) = (mix(CLOSED.0, OPEN.0), mix(CLOSED.1, OPEN.1));
        if self.layered && self.region != Some(self.open) {
            self.region = Some(self.open);
            let area = if self.open { OPEN } else { CLOSED };
            let at = point(px((SURFACE.0 - area.0) * 0.5), px(0.0));
            window.set_input_region(Some(&[Bounds::new(at, size(px(area.0), px(area.1)))]));
        }
        let player = self.core.player.read(cx);
        let (playing, song) = (player.playing, player.current.clone());
        let small = (1.0 - grown * 3.0).max(0.0);
        let full = ((grown - 0.35) / 0.65).clamp(0.0, 1.0);
        let details = (full > 0.0).then(|| self.details(cx).opacity(full));
        let line = song.as_ref().map_or("Riff".to_string(), |s| format!("{} · {}", s.title, s.artist));
        let picture = song.map(|s| s.cover()).unwrap_or_default();
        div().flex().justify_center().size_full().font_family("Inter Display").text_color(white()).child(
            div()
                .id("popup")
                .relative()
                .w(px(width))
                .h(px(height))
                .overflow_hidden()
                .bg(black())
                .map(|d| if self.layered { d.rounded_b(px(mix(16.0, 28.0))) } else { d.rounded(px(22.0)) })
                .on_hover(cx.listener(|this, inside: &bool, _, cx| this.hovered(*inside, cx)))
                .when(!self.layered, |d| d.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()))
                .when(small > 0.0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .w_full()
                            .h(px(CLOSED.1))
                            .px(px(10.0))
                            .opacity(small)
                            .child(cover(picture, 22.0).round(6.0))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).child(line))
                            .child(icon(if playing { "volume" } else { "pause" }, 13.0).text_color(rgb(0xff7a45))),
                    )
                })
                .children(details),
        )
    }
}
