use super::rows::{artist_links, like};
use super::visual::Visual;
use super::{Core, core};
use crate::motion::ease;
use crate::desktop;
use crate::lyrics::Lyrics;
use crate::player::{Repeat, Said};
use crate::pictures::{cover, haze};
use crate::theme::theme;
use crate::track::clock;
use crate::widgets::{Slide, Slider, icon_button, play_button};
use std::time::{Duration, Instant};
use gpui::{
    AnyView, App, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, StatefulInteractiveElement, StyleRefinement, Styled, Subscription, Window, black, canvas, div,
    prelude::FluentBuilder, px,
};

const CALM: Duration = Duration::from_secs(4);

pub struct Stage {
    core: Core,
    words: Entity<Lyrics>,
    visual: Option<Entity<Visual>>,
    seek: Entity<Slider>,
    volume: Entity<Slider>,
    large: bool,
    stirred: Instant,
    dock: f32,
    _watch: Vec<Subscription>,
}

impl Stage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let level = core.player.read(cx).volume;
        let (seek, volume) = (cx.new(|_| Slider::new(0.0).thick(5.0)), cx.new(|_| Slider::new(level)));
        let watch = vec![
            cx.observe(&core.player, |this, player, cx| {
                let level = if player.read(cx).muted { 0.0 } else { player.read(cx).volume };
                this.volume.update(cx, |s, cx| s.set(level, cx));
                this.follow(cx);
            }),
            cx.observe(&core.store, |_, _, cx| cx.notify()),
            cx.subscribe(&core.player, |this, _, _: &Said, cx| this.follow(cx)),
            cx.subscribe(&seek, |this, _, slide: &Slide, cx| {
                if let Slide::Done(to) = slide {
                    let to = *to as f64;
                    this.core.player.update(cx, |p, cx| p.seek(to * p.duration, cx));
                }
                cx.notify();
            }),
            cx.subscribe(&volume, |this, _, slide: &Slide, cx| {
                let (Slide::Move(to) | Slide::Done(to)) = *slide;
                this.core.player.update(cx, |p, cx| p.set_volume(to, cx));
            }),
        ];
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                if this.update(cx, |this, cx| if this.core.player.read(cx).playing { this.follow(cx) }).is_err() {
                    break;
                }
            }
        })
        .detach();
        let visual = core.store.read(cx).flag("riff_stage_visualizer", true).then(|| cx.new(Visual::new));
        let large = core.store.read(cx).flag("riff_stage_cover", false);
        Self { core, words: cx.new(|cx| Lyrics::new(true, cx)), visual, seek, volume, large, stirred: Instant::now(), dock: 150.0, _watch: watch }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let player = self.core.player.read(cx);
        let share = if player.duration > 0.0 { (player.position() / player.duration) as f32 } else { 0.0 };
        self.seek.update(cx, |s, cx| s.set(share, cx));
        cx.notify();
    }
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let area = window.viewport_size();
        let (width, height) = (f32::from(area.width), f32::from(area.height));
        let player = self.core.player.read(cx);
        let (playing, song) = (player.playing, player.current.clone());
        let picture = song.as_ref().map(|s| s.cover()).unwrap_or_default();
        let missing = self.words.read(cx).missing();
        let large = self.large || missing;
        let calm = playing && !large && self.stirred.elapsed() > CALM && !self.seek.read(cx).held && !self.volume.read(cx).held;
        let shown = ease("shown", if calm { 0.0 } else { 1.0 }, 420, window, cx);
        let cover_part = ease("large", if large { 1.0 } else { 0.0 }, 380, window, cx);
        let beat = ease("beat", if playing { 1.0 } else { 0.0 }, 420, window, cx);
        let visual = self.visual.clone();
        let choice = |id: &'static str, name: &'static str, on: bool, off: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(28.0))
                .px(px(16.0))
                .rounded_full()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .map(|d| if on { d.bg(t.text.opacity(0.16)).text_color(t.text) } else { d.text_color(t.text.opacity(if off { 0.3 } else { 0.6 })) })
                .when(!on && !off, |d| d.cursor_pointer().hover(|s| s.text_color(t.text)))
                .child(name)
        };
        let pick = |large: bool| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.large = large;
                this.core.store.update(cx, |s, cx| s.set_flag("riff_stage_cover", large, cx));
                cx.notify();
            })
        };
        let asleep = shown <= 0.0;
        let header = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(56.0))
            .px(px(14.0))
            .opacity(shown)
            .on_mouse_down(MouseButton::Left, |event, window, _| if event.click_count == 2 { window.zoom_window() } else { window.start_window_move() })
            .child(div().flex().flex_1().child(super::shell::held(icon_button("leave", "down").size(38.0, 18.0).color(t.text).tip("Back to Riff").click(|_, _, cx| super::shell(cx, |s, cx| s.close_stage(cx))))))
            .child(super::shell::held(
                div()
                    .flex()
                    .p(px(3.0))
                    .rounded_full()
                    .bg(t.text.opacity(0.08))
                    .child(choice("show-words", "Lyrics", !large, missing).when(!missing, |d| d.on_click(pick(false))))
                    .child(choice("show-cover", "Cover", large, false).on_click(pick(true))),
            ))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .justify_end()
                    .child(super::shell::held(icon_button("visual", "chart").size(38.0, 18.0).color(if visual.is_some() { t.text } else { t.muted }).tip("Visualizer").click(cx.listener(|this, _, _, cx| {
                        this.visual = if this.visual.is_some() { None } else { Some(cx.new(Visual::new)) };
                        let on = this.visual.is_some();
                        this.core.store.update(cx, |s, cx| s.set_flag("riff_stage_visualizer", on, cx));
                        cx.notify();
                    }))))
                    .child(super::shell::held(icon_button("full", "maximize").size(38.0, 14.0).color(t.text).tip("Full screen (F11)").click(|_, window, _| window.toggle_fullscreen())))
                    .child(super::shell::held(icon_button("close", "close").size(38.0, 14.0).color(t.text).click(desktop_close))),
            );
        let middle = if cover_part < 0.5 {
            let part = 1.0 - cover_part * 2.0;
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .items_center()
                .px(px(40.0))
                .opacity(part)
                .child(div().flex_1().min_h_0().w_full().max_w(px(1060.0)).child(AnyView::from(self.words.clone()).map(|v| if part >= 1.0 { v.cached(StyleRefinement::default().size_full()).into_any_element() } else { v.into_any_element() })))
        } else {
            let part = cover_part * 2.0 - 1.0;
            let most = (height - 330.0).min(width * 0.6).clamp(140.0, 640.0);
            let art = most * (0.9 + 0.1 * beat) * (0.94 + 0.06 * part);
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap(px(20.0))
                .opacity(part)
                .child(div().flex().items_center().justify_center().size(px(most)).child(div().rounded(px(18.0)).shadow_2xl().child(cover(picture.clone(), art).detail(most).round(18.0))))
                .children(song.as_ref().map(|song| {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .max_w(px(width * 0.7))
                        .child(div().max_w_full().truncate().text_size(px(27.0)).line_height(px(36.0)).font_weight(FontWeight::BOLD).child(song.title.clone()))
                        .child(artist_links("stage-artist", song, cx))
                        .when(missing && !self.large, |d| d.child(div().mt(px(4.0)).text_size(px(12.5)).text_color(t.text.opacity(0.4)).child("No lyrics found for this song")))
                }))
        };
        let player = self.core.player.read(cx);
        let held = self.seek.read(cx);
        let at = if held.held { held.value as f64 * player.duration } else { player.position() };
        let p = self.core.player.clone();
        macro_rules! press {
            ($act:expr) => {{
                let p = p.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| p.update(cx, $act)
            }};
        }
        let time = |text: String| div().flex_none().w(px(40.0)).text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text.opacity(0.65)).child(text);
        let bright = t.text.opacity(0.85);
        let on_or = |on: bool| if on { t.text } else { t.text.opacity(0.45) };
        let (shuffle, repeat, silent) = (player.shuffle, player.repeat, player.muted || player.volume == 0.0);
        let controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .child(icon_button("shuffle", "shuffle").size(38.0, 19.0).color(on_or(shuffle)).tip("Shuffle").click(press!(|p, cx| p.toggle_shuffle(cx))))
            .child(icon_button("previous", "prev").size(42.0, 23.0).color(bright).click(press!(|p, cx| p.previous(cx))))
            .child(play_button(player.playing, player.loading, 58.0, t.text, t.window).on_click(press!(|p, cx| p.toggle(cx))))
            .child(icon_button("next", "next").size(42.0, 23.0).color(bright).click(press!(|p, cx| p.next(cx))))
            .child(icon_button("repeat", if repeat == Repeat::One { "repeat-one" } else { "repeat" }).size(38.0, 19.0).color(on_or(repeat != Repeat::Off)).tip("Repeat").click(press!(|p, cx| p.cycle_repeat(cx))));
        let duration = player.duration;
        let info = song.map(|song| {
            let liked = self.core.store.read(cx).is_favorite(&song);
            let heart = song.clone();
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(13.0))
                .when(!large, |d| {
                    d.child(cover(picture.clone(), 58.0).round(10.0)).child(
                        div()
                            .min_w_0()
                            .child(div().truncate().text_size(px(16.5)).line_height(px(22.0)).font_weight(FontWeight::BOLD).child(song.title.clone()))
                            .child(artist_links("stage-artist", &song, cx)),
                    )
                })
                .child(icon_button("like", if liked { "heart-fill" } else { "heart" }).size(38.0, 20.0).color(on_or(liked)).tip("Favorite").click(move |_, _, cx| like(&heart, cx)))
        });
        let words = if large || asleep { None } else { self.words.update(cx, |w, cx| w.controls(cx)) };
        let own = cx.entity();
        let dock = div()
            .relative()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(12.0))
            .px(px(36.0))
            .pb(px(26.0))
            .opacity(shown)
            .top(px(14.0 * (1.0 - shown)))
            .child(canvas(move |area, _, cx| own.update(cx, |s, _| s.dock = f32::from(area.size.height)), |_, _, _, _| {}).absolute().inset_0())
            .children(words.map(|words| div().flex().justify_center().pb(px(4.0)).child(words)))
            .child(div().flex().items_center().child(time(clock(at))).child(div().flex_1().child(self.seek.clone())).child(time(clock(duration)).flex().justify_end()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .child(div().flex().flex_1().min_w_0().children(info))
                    .child(controls)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .child(icon_button("mute", if silent { "mute" } else { "volume" }).size(34.0, 18.0).color(bright).click(press!(|p, cx| p.toggle_mute(cx))))
                            .child(div().w(px(130.0)).child(self.volume.clone())),
                    ),
            );
        div()
            .id("stage")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.window)
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                let asleep = this.stirred.elapsed() > CALM;
                this.stirred = Instant::now();
                if asleep {
                    cx.notify();
                }
            }))
            .child(div().absolute().inset_0().overflow_hidden().child(haze(picture, width, height)))
            .child(div().absolute().inset_0().bg(if t.dark { black().opacity(0.58) } else { t.window.opacity(0.78) }))
            .when_some(visual, |d, visual| d.child(div().absolute().left_0().right_0().bottom_0().h(px(height * 0.22)).opacity(0.16).child(visual)))
            .map(|d| match asleep {
                true => d.child(div().flex_none().h(px(56.0))).child(middle).child(div().flex_none().h(px(self.dock))),
                false => d.child(header).child(middle).child(dock),
            })
    }
}

fn desktop_close(_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App) {
    desktop::close(window, cx);
}
