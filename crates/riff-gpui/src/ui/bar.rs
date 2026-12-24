use super::rows::{Origin, artist_links, like, song_menu};
use super::side::Mode;
use super::{Core, Ui, core, open_menu};
use crate::motion::hover;
use crate::pictures::{Paint, backdrop, cover};
use crate::player::{Repeat, Said, Sleep};
use crate::theme::theme;
use crate::track::clock;
use crate::widgets::{Slide, Slider, choice, icon, icon_button, play_button};
use gpui::{
    App, AppContext, ClickEvent, Context, Entity, FontWeight, IntoElement, ParentElement, Pixels, Point, Render, StatefulInteractiveElement,
    Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use std::time::{Duration, Instant};

pub struct Bar {
    core: Core,
    seek: Entity<Slider>,
    volume: Entity<Slider>,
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
        Self { core, seek, volume, _watch: watch }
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let width = f32::from(window.viewport_size().width);
        let roomy = width > 1180.0;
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
        let time = |text: String| div().flex_none().w(px(38.0)).text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(text);
        let (heart, more) = (song.clone(), song.clone());
        let picture = song.as_ref().map(|s| s.cover()).unwrap_or_default();
        let title = song.as_ref().map_or("Nothing is playing".into(), |s| s.title.clone());
        let glow = picture.clone();
        let art = hover("open-player", move |part, _, _| {
            div()
                .relative()
                .flex_none()
                .cursor_pointer()
                .child(cover(picture, 60.0).round(12.0))
                .child(div().absolute().inset_0().rounded(px(12.0)).bg(gpui::black().opacity(0.5 * part)))
                .child(div().absolute().inset_0().flex().items_center().justify_center().opacity(part).top(px(8.0 * (1.0 - part))).child(icon("up", 20.0).text_color(gpui::white())))
        })
        .tip("Full screen and lyrics".into())
        .click(|_, _, cx| super::shell(cx, |s, cx| s.toggle_stage(cx)));
        let info = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .child(art)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(50.0))
                    .max_w(px(230.0))
                    .ml(px(14.0))
                    .mr(px(8.0))
                    .child(div().truncate().line_height(px(21.0)).text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(match &song {
                        Some(song) => div().flex().items_center().gap(px(5.0)).min_w_0().when(song.explicit, |d| d.child(super::rows::explicit(cx))).child(artist_links("bar-artist", song, cx)).into_any_element(),
                        None => div().truncate().text_size(px(13.0)).text_color(t.muted).child("Pick a song to start").into_any_element(),
                    }),
            )
            .child(icon_button("like", if liked { "heart-fill" } else { "heart" }).size(36.0, 18.0).color(if liked { t.accent } else { t.text.opacity(0.7) }).off(song.is_none()).tip("Favorite").click(move |_, _, cx| {
                if let Some(song) = &heart {
                    like(song, cx)
                }
            }))
            .when(roomy, |d| d.child(icon_button("more", "dots").size(36.0, 18.0).off(song.is_none()).tip("More options").click(move |event: &ClickEvent, _, cx| {
                if let Some(song) = &more {
                    song_menu(song, &Origin::default(), 0, event.position(), cx)
                }
            })));
        let repeat = if player.repeat == Repeat::One { "repeat-one" } else { "repeat" };
        let bright = t.text.opacity(0.85);
        let soft = |on: bool| if on { t.accent } else { t.text.opacity(0.5) };
        let controls = div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .w(px((width * 0.36).clamp(300.0, 560.0)))
            .mx(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon_button("shuffle", "shuffle").size(34.0, 18.0).color(soft(player.shuffle)).tip("Shuffle").click(press!(|p, cx| p.toggle_shuffle(cx))))
                    .child(icon_button("previous", "prev").size(36.0, 20.0).color(bright).tip("Previous").click(press!(|p, cx| p.previous(cx))))
                    .child(play_button(player.playing, player.loading, 42.0, t.text, t.window).on_click(press!(|p, cx| p.toggle(cx))))
                    .child(icon_button("next", "next").size(36.0, 20.0).color(bright).tip("Next").click(press!(|p, cx| p.next(cx))))
                    .child(icon_button("repeat", repeat).size(34.0, 18.0).color(soft(player.repeat != Repeat::Off)).tip("Repeat").click(press!(|p, cx| p.cycle_repeat(cx)))),
            )
            .child(div().flex().items_center().w_full().child(time(clock(at))).child(div().flex_1().child(self.seek.clone())).child(time(clock(player.duration)).flex().justify_end()));
        let tool = |id: &'static str, symbol: &'static str, on: bool| icon_button(id, symbol).size(34.0, 17.0).color(if on { t.accent } else { t.text.opacity(0.7) });
        let tools = div()
            .flex()
            .flex_1()
            .min_w_0()
            .justify_end()
            .items_center()
            .gap(px(2.0))
            .child(tool("lyrics", "mic", false).tip("Lyrics").click(|_, _, cx| super::shell(cx, |s, cx| s.toggle_stage(cx))))
            .child(tool("queue", "queue", false).tip("Queue").click(|_, _, cx| super::shell(cx, |s, cx| s.toggle_drawer(super::drawer::Kind::Next, cx))))
            .child(tool("now", "side-panel", side.is_some()).tip("Now playing").click(|_, _, cx| toggle_side(Mode::Now, cx)))
            .child(tool("audio", "audio", player.sleep.is_some()).tip("Audio").click(|_, _, cx| super::shell(cx, |s, cx| s.open_settings(true, cx))))
            .when(roomy, |d| d.child(tool("devices", "devices", false).tip("Connect to a device").click(|_, _, cx| super::shell(cx, |s, cx| s.open_account(cx)))))
            .child(div().w(px(6.0)))
            .child(tool("mute", if silent { "mute" } else { "volume" }, false).click(press!(|p, cx| p.toggle_mute(cx))))
            .child(div().flex_none().w(px(if roomy { 92.0 } else { 64.0 })).child(self.volume.clone()));
        div()
            .relative()
            .flex()
            .items_center()
            .size_full()
            .pl(px(14.0))
            .pr(px(20.0))
            .when(!super::banners::busy(cx), |d| d.child(div().absolute().inset_0().opacity(if t.dark { 0.34 } else { 0.2 }).child(backdrop(glow, 1000.0, 88.0, 18.0, Paint::Haze))))
            .child(info.relative())
            .child(controls.relative())
            .child(tools.relative())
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
