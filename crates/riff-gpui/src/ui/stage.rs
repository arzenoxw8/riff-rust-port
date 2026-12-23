use super::rows::{artist_links, like};
use super::visual::Visual;
use super::{Core, core};
use crate::desktop;
use crate::lyrics::Lyrics;
use crate::player::{Repeat, Said};
use crate::pictures::{cover, haze};
use crate::theme::theme;
use crate::track::clock;
use crate::widgets::{Slide, Slider, icon, icon_button, spinner};
use gpui::{
    App, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, black, div,
    prelude::FluentBuilder, px,
};

pub struct Stage {
    core: Core,
    words: Entity<Lyrics>,
    visual: Option<Entity<Visual>>,
    seek: Entity<Slider>,
    volume: Entity<Slider>,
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
        Self { core, words: cx.new(|cx| Lyrics::new(true, cx)), visual, seek, volume, _watch: watch }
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
        let art = (height - 476.0).min(width * 0.36).clamp(160.0, 520.0);
        let song = self.core.player.read(cx).current.clone();
        let picture = song.as_ref().map(|s| s.cover()).unwrap_or_default();
        let visual = self.visual.clone();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(48.0))
            .px(px(12.0))
            .on_mouse_down(MouseButton::Left, |event, window, _| if event.click_count == 2 { window.zoom_window() } else { window.start_window_move() })
            .child(super::shell::held(icon_button("leave", "down").tip("Back to Riff").click(|_, _, cx| super::shell(cx, |s, cx| s.close_stage(cx)))))
            .child(div().flex_1())
            .child(super::shell::held(icon_button("visual", "tune").on(visual.is_some()).tip("Visualizer").click(cx.listener(|this, _, _, cx| {
                this.visual = if this.visual.is_some() { None } else { Some(cx.new(Visual::new)) };
                let on = this.visual.is_some();
                this.core.store.update(cx, |s, cx| s.set_flag("riff_stage_visualizer", on, cx));
                cx.notify();
            }))))
            .child(super::shell::held(icon_button("full", "maximize").size(34.0, 14.0).tip("Full screen (F11)").click(|_, window, _| window.toggle_fullscreen())))
            .child(super::shell::held(icon_button("close", "close").click(desktop_close)));
        let info = song.map(|song| {
            let liked = self.core.store.read(cx).is_favorite(&song);
            let heart = song.clone();
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .w(px(art))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(px(22.0)).font_weight(FontWeight::BOLD).child(song.title.clone()))
                        .child(artist_links("stage-artist", &song, cx)),
                )
                .child(icon_button("like", if liked { "heart-fill" } else { "heart" }).on(liked).size(40.0, 22.0).click(move |_, _, cx| like(&heart, cx)))
        });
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
        let time = |text: String| div().flex_none().w(px(36.0)).text_center().text_size(px(12.0)).child(text);
        let bright = t.text.opacity(0.7);
        let controls = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(icon_button("shuffle", "shuffle").size(38.0, 20.0).on(player.shuffle).click(press!(|p, cx| p.toggle_shuffle(cx))))
            .child(icon_button("previous", "prev").size(38.0, 21.0).color(bright).click(press!(|p, cx| p.previous(cx))))
            .child(
                div()
                    .id("play")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(54.0))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .map(|d| match player.loading && player.playing {
                        true => d.child(spinner(30.0, t.text)),
                        false => d.child(icon(if player.playing { "pause" } else { "play" }, 33.0).text_color(t.text)),
                    })
                    .on_click(press!(|p, cx| p.toggle(cx))),
            )
            .child(icon_button("next", "next").size(38.0, 21.0).color(bright).click(press!(|p, cx| p.next(cx))))
            .child(icon_button("repeat", if player.repeat == Repeat::One { "repeat-one" } else { "repeat" }).size(38.0, 20.0).on(player.repeat != Repeat::Off).click(press!(|p, cx| p.cycle_repeat(cx))));
        let silent = player.muted || player.volume == 0.0;
        let below = div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(controls)
            .child(div().flex().items_center().gap(px(4.0)).mx(px(-40.0)).child(time(clock(at))).child(div().flex_1().child(self.seek.clone())).child(time(clock(player.duration))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(icon_button("mute", if silent { "mute" } else { "volume" }).size(28.0, 15.0).color(t.text).click(press!(|p, cx| p.toggle_mute(cx))))
                    .child(div().w(px(146.0)).child(self.volume.clone())),
            );
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.window)
            .child(div().absolute().inset_0().overflow_hidden().child(haze(picture.clone(), width, height)))
            .child(div().absolute().inset_0().bg(if t.dark { black().opacity(0.62) } else { t.window.opacity(0.78) }))
            .child(header)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .gap(px(width * 0.09))
                    .pl(px(69.0))
                    .pr(px(width * 0.055))
                    .pb(px(40.0))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .flex_col()
                            .gap(px(20.0))
                            .child(cover(picture, art).round(8.0))
                            .children(info)
                            .child(below),
                    )
                    .child(div().flex_1().min_w_0().h_full().child(self.words.clone())),
            )
            .when_some(visual, |d, visual| d.child(div().absolute().left_0().right_0().bottom_0().h(px(54.0)).opacity(0.5).child(visual)))
    }
}

fn desktop_close(_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App) {
    desktop::close(window, cx);
}
