use super::rows::{Origin, artist_links, like, song_menu};
use super::side::Mode;
use super::{Core, Ui, core, open_menu};
use crate::pictures::cover;
use crate::player::{Repeat, Said, Sleep};
use crate::theme::theme;
use crate::track::clock;
use crate::widgets::{Slide, Slider, choice, icon, icon_button, spinner};
use gpui::{
    App, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render, StatefulInteractiveElement,
    Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use std::time::{Duration, Instant};

pub struct Bar {
    core: Core,
    seek: Entity<Slider>,
    volume: Entity<Slider>,
    loud: bool,
    _watch: Vec<Subscription>,
}

impl Bar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let level = core.player.read(cx).volume;
        let seek = cx.new(|_| Slider::new(0.0).thick(5.0));
        let volume = cx.new(|_| Slider::new(level));
        let watch = vec![
            cx.observe(&core.player, |this, player, cx| {
                let level = if player.read(cx).muted { 0.0 } else { player.read(cx).volume };
                this.volume.update(cx, |s, cx| s.set(level, cx));
                this.follow(cx);
                cx.notify();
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
                let (Slide::Move(to) | Slide::Done(to)) = slide;
                let to = *to;
                this.core.player.update(cx, |p, cx| p.set_volume(to, cx));
            }),
        ];
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let alive = this.update(cx, |this, cx| {
                    if this.core.player.read(cx).playing {
                        this.follow(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { core, seek, volume, loud: false, _watch: watch }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let player = self.core.player.read(cx);
        let (at, length) = (player.position(), player.duration);
        let share = if length > 0.0 { (at / length) as f32 } else { 0.0 };
        self.seek.update(cx, |s, cx| s.set(share, cx));
    }
}

fn toggle_side(mode: Mode, cx: &mut App) {
    super::shell(cx, |s, cx| s.toggle_side(mode, cx));
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let player = self.core.player.read(cx);
        let song = player.current.clone();
        let liked = song.as_ref().is_some_and(|s| self.core.store.read(cx).is_favorite(s));
        let held = self.seek.read(cx);
        let at = if held.held { held.value as f64 * player.duration } else { player.position() };
        let side = cx.try_global::<Ui>().and_then(|ui| ui.0.upgrade()).and_then(|s| s.read(cx).side_state(cx));
        let silent = player.muted || player.volume == 0.0;
        let p = &self.core.player;
        macro_rules! press {
            ($act:expr) => {{
                let p = p.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| p.update(cx, $act)
            }};
        }
        let time = |text: String| div().absolute().bottom(px(5.0)).text_size(px(11.0)).text_color(t.muted).invisible().group_hover("seek", |s| s.visible()).child(text);
        let (heart, more) = (song.clone(), song.clone());
        let picture = song.as_ref().map(|s| s.cover()).unwrap_or_default();
        let title = song.as_ref().map_or("No track playing".into(), |s| s.title.clone());
        let info = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .child(
                div()
                    .id("open-player")
                    .relative()
                    .flex_none()
                    .cursor_pointer()
                    .child(cover(picture, 58.0).round(8.0).symbol("play-circle"))
                    .child(div().absolute().left(px(3.0)).bottom(px(3.0)).flex().items_center().justify_center().size(px(16.0)).rounded(px(5.0)).bg(gpui::black().opacity(0.55)).child(icon("down", 10.0).text_color(gpui::white())))
                    .on_click(|_, _, cx| super::shell(cx, |s, cx| s.toggle_stage(cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .min_w(px(60.0))
                    .w(px(168.0))
                    .ml(px(12.0))
                    .child(div().truncate().line_height(px(22.0)).text_size(px(17.0)).font_weight(FontWeight::MEDIUM).child(title))
                    .child(match &song {
                        Some(song) => div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .min_w_0()
                            .when(song.explicit, |d| d.child(super::rows::explicit(cx)))
                            .child(artist_links("bar-artist", song, cx))
                            .into_any_element(),
                        None => div().truncate().text_size(px(15.0)).text_color(t.text.opacity(0.75)).child("Select a track to listen").into_any_element(),
                    }),
            )
            .child(icon_button("like", if liked { "heart-fill" } else { "heart" }).size(36.0, 18.0).color(if song.is_none() { t.muted } else { t.text.opacity(0.85) }).off(song.is_none()).tip("Favorite").click(move |_, _, cx| {
                if let Some(song) = &heart {
                    like(song, cx)
                }
            }))
            .child(div().w(px(7.0)))
            .child(icon_button("more", "dots").size(36.0, 18.0).off(song.is_none()).tip("More options").click(move |event: &ClickEvent, _, cx| {
                if let Some(song) = &more {
                    song_menu(song, &Origin::default(), 0, event.position(), cx)
                }
            }));
        let repeat = if player.repeat == Repeat::One { "repeat-one" } else { "repeat" };
        let bright = t.text.opacity(0.62);
        let controls = div()
            .group("seek")
            .relative()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .w(px(455.0))
            .ml(px(14.0))
            .h_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(46.0))
                    .child(icon_button("shuffle", "shuffle").size(36.0, 19.0).on(player.shuffle).tip("Shuffle").click(press!(|p, cx| p.toggle_shuffle(cx))))
                    .child(icon_button("previous", "prev").size(36.0, 20.0).color(bright).tip("Previous").click(press!(|p, cx| p.previous(cx))))
                    .child(
                        div()
                            .id("play")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(46.0))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .map(|d| {
                                if player.loading && player.playing {
                                    d.child(spinner(26.0, t.text))
                                } else {
                                    d.child(icon(if player.playing { "pause" } else { "play" }, 28.0).text_color(t.text))
                                }
                            })
                            .on_click(press!(|p, cx| p.toggle(cx))),
                    )
                    .child(icon_button("next", "next").size(36.0, 20.0).color(bright).tip("Next").click(press!(|p, cx| p.next(cx))))
                    .child(icon_button("repeat", repeat).size(36.0, 19.0).on(player.repeat != Repeat::Off).tip("Repeat").click(press!(|p, cx| p.cycle_repeat(cx)))),
            )
            .child(div().absolute().bottom(px(4.0)).left(px(44.0)).right(px(44.0)).child(self.seek.clone()))
            .child(time(clock(at)).left(px(4.0)))
            .child(time(clock(player.duration)).right(px(4.0)));
        let pill = || div().flex().items_center().h(px(34.0)).px(px(3.0)).rounded(px(9.0)).bg(t.text.opacity(0.07));
        let tool = |id: &'static str, symbol: &'static str| icon_button(id, symbol).size(30.0, 17.0);
        let loud = self.loud || self.volume.read(cx).held;
        let tools = div()
            .flex()
            .flex_1()
            .justify_end()
            .items_center()
            .gap(px(7.0))
            .pr(px(29.0))
            .child(
                pill()
                    .child(tool("lyrics", "mic").tip("Lyrics").click(|_, _, cx| super::shell(cx, |s, cx| s.toggle_stage(cx))))
                    .child(tool("queue", "queue").tip("Queue").click(|_, _, cx| super::shell(cx, |s, cx| s.toggle_drawer(super::drawer::Kind::Next, cx))))
                    .child(tool("now", "side-panel").on(side.is_some()).tip("Now playing").click(|_, _, cx| toggle_side(Mode::Now, cx))),
            )
            .child(
                pill()
                    .child(tool("audio", "audio").on(player.sleep.is_some()).tip("Audio").click(|_, _, cx| super::shell(cx, |s, cx| s.open_settings(true, cx))))
                    .child(tool("devices", "devices").tip("Connect to a device").click(|_, _, cx| super::shell(cx, |s, cx| s.open_account(cx))))
                    .child(
                        div()
                            .id("volume")
                            .flex()
                            .items_center()
                            .child(tool("mute", if silent { "mute" } else { "volume" }).click(press!(|p, cx| p.toggle_mute(cx))))
                            .when(loud, |d| d.child(div().w(px(86.0)).pr(px(9.0)).child(self.volume.clone())))
                            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                                this.loud = *on;
                                cx.notify();
                            })),
                    ),
            );
        div().flex().items_center().size_full().pl(px(9.0)).child(info).child(controls).child(tools)
    }
}

pub fn sleep_menu(at: Point<Pixels>, cx: &mut App) {
    let set = |sleep: fn() -> Option<Sleep>| move |_: &mut Window, cx: &mut App| core(cx).player.update(cx, |p, cx| p.sleep_in(sleep(), cx));
    fn after(minutes: u64) -> Option<Sleep> {
        Some(Sleep::At(Instant::now() + Duration::from_secs(minutes * 60)))
    }
    let mut choices = vec![
        choice("clock", "15 minutes", set(|| after(15))),
        choice("clock", "30 minutes", set(|| after(30))),
        choice("clock", "45 minutes", set(|| after(45))),
        choice("clock", "60 minutes", set(|| after(60))),
        choice("clock", "90 minutes", set(|| after(90))),
        choice("note", "When this song ends", set(|| Some(Sleep::SongEnd))),
    ];
    if let Some(Sleep::At(end)) = core(cx).player.read(cx).sleep {
        choices.push(choice("plus", "Add 5 minutes", move |_, cx| core(cx).player.update(cx, |p, cx| p.sleep_in(Some(Sleep::At(end + Duration::from_secs(300))), cx))));
    }
    if let Some(label) = core(cx).player.read(cx).sleep_label() {
        choices.push(choice("close", format!("Turn off ({label})"), set(|| None)));
    }
    open_menu(at, choices, cx);
}
