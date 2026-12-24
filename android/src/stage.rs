use crate::phone::{Panel, Phone};
use crate::pictures::{Paint, backdrop, cover};
use crate::player::Repeat;
use crate::theme::theme;
use crate::track::{Song, clock};
use crate::ui::drawer::Kind;
use crate::ui::rows::{Origin, artist_links, like, playlist_menu, sleep_menu, song_menu};
use crate::ui::side::Mode;
use crate::ui::visual::Visual;
use crate::view::{names, round_button};
use crate::remote;
use crate::widgets::{icon, light, touched, tv};
use gpui::{
    AnyElement, AnyView, AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, ScrollDelta, ScrollEvent, StatefulInteractiveElement,
    StyleRefinement, Styled, Subscription, TouchPhase, WeakEntity, Window, canvas, div, prelude::FluentBuilder, px, relative,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

type Draw = fn(&mut Phone, &mut Window, &mut Context<Phone>) -> AnyElement;

pub struct Slice {
    phone: WeakEntity<Phone>,
    draw: Draw,
    _watch: Subscription,
}

impl Slice {
    fn new(phone: &Entity<Phone>, draw: Draw, cx: &mut Context<Self>) -> Self {
        Self { phone: phone.downgrade(), draw, _watch: cx.observe(phone, |_, _, cx| cx.notify()) }
    }
}

impl Render for Slice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = self.draw;
        self.phone.update(cx, |phone, cx| draw(phone, window, cx)).unwrap_or_else(|_| div().into_any_element())
    }
}

impl Phone {
    fn swipe(&mut self, event: &ScrollEvent, height: f32, cx: &mut Context<Self>) {
        let (x, y) = match event.delta {
            ScrollDelta::Pixels(by) => (f32::from(by.x), f32::from(by.y)),
            ScrollDelta::Lines(_) => return,
        };
        if event.touch_phase == TouchPhase::Started {
            self.pan = Some((0.0, 0.0));
        }
        let Some((across, down)) = &mut self.pan else { return };
        *across += x;
        *down += y;
        let (across, down) = (*across, *down);
        if down > 0.0 && down > across.abs() {
            self.lift = (1.0 - down / height).clamp(0.0, 1.0);
        }
        if matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.pan = None;
            self.moved = Instant::now();
            if down > 90.0 && down > across.abs() {
                self.open = false;
            } else if across.abs() > 70.0 && across.abs() > down.abs() {
                self.player.update(cx, |p, cx| if across < 0.0 { p.next(cx) } else { p.previous(cx) });
            }
        }
        cx.notify();
    }

    fn seeker(&self, part: f32, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let part = part.clamp(0.0, 1.0);
        let area = Rc::new(Cell::new((0.0f32, 1.0f32)));
        let (seen, this) = (area.clone(), cx.weak_entity());
        div()
            .relative()
            .h(px(34.0))
            .w_full()
            .flex()
            .items_center()
            .child(div().w_full().h(px(5.0)).rounded_full().bg(t.text.opacity(0.16)).child(div().h_full().w(relative(part)).rounded_full().bg(t.text)))
            .child(div().absolute().left(relative(part)).ml(px(-7.0)).size(px(14.0)).rounded_full().bg(t.text))
            .child(canvas(move |b, _, _| area.set((f32::from(b.left()), f32::from(b.size.width).max(1.0))), |_, _, _, _| {}).absolute().inset_0())
            .when(tv(), |d| {
                let player = self.player.downgrade();
                d.child(remote::across(move |by, cx| {
                    let _ = player.update(cx, |p, cx| p.seek((p.position() + by as f64 * 10.0).clamp(0.0, p.duration), cx));
                }))
            })
            .child(touched(
                |_, _| true,
                move |at, done, cx| {
                    let (left, width) = seen.get();
                    let part = ((f32::from(at.x) - left) / width).clamp(0.0, 1.0);
                    let _ = this.update(cx, |this, cx| {
                        this.drag = (!done).then_some(part);
                        if done {
                            this.player.update(cx, |p, cx| p.seek(part as f64 * p.duration, cx));
                        }
                        cx.notify();
                    });
                },
            ))
    }

    fn stage_head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some(song) = self.player.read(cx).current.clone() else { return div().into_any_element() };
        let sleeping = self.player.read(cx).sleep_label();
        let height = f32::from(window.viewport_size().height);
        let small = self.panel != Panel::Cover;
        let source = match song.platform.as_ref() {
            "soundcloud" => "SoundCloud",
            "youtube" => "YouTube",
            "local" => "My files",
            _ => "YouTube Music",
        };
        let menu = song.clone();
        div()
            .id("stage-head")
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .px(px(10.0))
            .h(px(54.0))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| this.swipe(event, height, cx)))
            .child(round_button("close", "down", 46.0, 22.0, t.text, cx).on_click(cx.listener(|this, _, _, cx| this.lay_down(cx))))
            .child(div().flex_1().min_w_0().flex().justify_center().map(|d| match (small, sleeping.clone()) {
                (true, _) => d.child(names(song.title.clone(), song.artist.clone(), 15.0, t.text, cx).text_center()),
                (false, Some(label)) => d.child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.accent).child(format!("Sleep timer: {label}"))),
                (false, None) => d.child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(source)),
            }))
            .child(round_button("menu", "more", 46.0, 21.0, t.text, cx).on_click(move |event, _, cx| song_menu(&menu, &Origin::default(), 0, event.position(), cx)))
            .into_any_element()
    }

    fn stage_foot(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let player = self.player.read(cx);
        let Some(song) = player.current.clone() else { return div().into_any_element() };
        let (playing, loading, shuffle, repeat, duration, at) = (player.playing, player.loading, player.shuffle, player.repeat, player.duration, player.position());
        let sleeping = player.sleep_label();
        let liked = self.store.read(cx).is_favorite(&song);
        let shown = self.drag.map_or(at, |part| part as f64 * duration);
        let seek = self.seeker(if duration > 0.0 { (shown / duration) as f32 } else { 0.0 }, cx);
        let small = self.panel != Panel::Cover && !tv();
        let more = song.clone();
        let mark = |on: bool| if on { t.accent } else { t.muted };
        let (heart, add) = (song.clone(), song.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .px(px(26.0))
            .when(!small, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .pb(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().text_size(px(23.0)).line_height(px(31.0)).font_weight(FontWeight::BOLD).child(song.title.clone()))
                                .child(div().text_size(px(17.0)).child(artist_links("stage-artist", &song, cx))),
                        )
                        .child(round_button("like", if liked { "heart-fill" } else { "heart" }, 50.0, 26.0, if liked { t.accent } else { t.text }, cx).mr(px(-10.0)).on_click(move |_, _, cx| like(&heart, cx))),
                )
            })
            .child(seek)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .h(px(20.0))
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child(if loading { "Loading…".to_string() } else { clock(shown) })
                    .child(clock(duration)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mx(px(-10.0))
                    .py(px(12.0))
                    .child(round_button("shuffle", "shuffle", 52.0, 23.0, mark(shuffle), cx).on_click(cx.listener(|this, _, _, cx| this.player.update(cx, |p, cx| p.toggle_shuffle(cx)))))
                    .child(round_button("previous", "prev", 60.0, 32.0, t.text, cx).on_click(cx.listener(|this, _, _, cx| this.player.update(cx, |p, cx| p.previous(cx)))))
                    .child(
                        div()
                            .id("play")
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(74.0))
                            .rounded_full()
                            .bg(t.text)
                            .when(tv(), |d| d.child(remote::first()))
                            .active(|s| s.opacity(0.75))
                            .child(icon(if playing { "pause" } else { "play" }, 34.0).text_color(t.window))
                            .on_click(cx.listener(|this, _, _, cx| this.player.update(cx, |p, cx| p.toggle(cx)))),
                    )
                    .child(round_button("next", "next", 60.0, 32.0, t.text, cx).on_click(cx.listener(|this, _, _, cx| this.player.update(cx, |p, cx| p.next(cx)))))
                    .child(
                        round_button("repeat", if repeat == Repeat::One { "repeat-one" } else { "repeat" }, 52.0, 23.0, mark(repeat != Repeat::Off), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.player.update(cx, |p, cx| p.cycle_repeat(cx)))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mx(px(-10.0))
                    .child(self.switch("lyrics", Panel::Lyrics, cx))
                    .child(round_button("sound", "tune", 52.0, 21.0, t.muted, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_drawer(Kind::Presets, cx))))
                    .child(round_button("sleep", "clock", 52.0, 21.0, mark(sleeping.is_some()), cx).on_click(|event, _, cx| sleep_menu(event.position(), cx)))
                    .child(round_button("add", "add-list", 52.0, 22.0, t.muted, cx).on_click(move |event, _, cx| playlist_menu(vec![add.clone()], event.position(), cx)))
                    .child(round_button("about", "info", 52.0, 21.0, t.muted, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_side(Mode::Now, cx))))
                    .child(self.switch("queue", Panel::Queue, cx))
                    .when(tv(), |d| d.child(round_button("more", "more", 52.0, 21.0, t.muted, cx).on_click(move |event, _, cx| song_menu(&more, &Origin::default(), 0, event.position(), cx)))),
            )
            .into_any_element()
    }

    pub fn stage(&mut self, top: f32, bottom: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some(song) = self.player.read(cx).current.clone() else { return div().size_full().bg(t.window).into_any_element() };
        let wanted = self.store.read(cx).flag("riff_stage_visualizer", true) && self.panel == Panel::Cover && window.is_window_active();
        if wanted != self.visual.is_some() {
            self.visual = wanted.then(|| cx.new(Visual::new));
        }
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let phone = cx.entity();
        let [head, foot] = self.parts.get_or_insert_with(|| [Self::stage_head as Draw, Self::stage_foot].map(|draw| cx.new(|cx| Slice::new(&phone, draw, cx)))).clone();
        let part = |view: Entity<Slice>, tall: f32| div().flex_none().h(px(tall)).child(AnyView::from(view).cached(StyleRefinement::default().size_full()));
        let full = StyleRefinement::default().size_full();
        if tv() {
            return self.wide_stage(&song, part(foot, 274.0), width, height, cx);
        }
        let middle = match self.panel {
            Panel::Cover => self.big_cover(&song, width, cx),
            Panel::Lyrics => {
                let controls = self.words.clone().and_then(|w| w.update(cx, |w, cx| w.controls(cx)));
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().overflow_hidden().px(px(22.0)).children(self.words.clone().map(|w| AnyView::from(w).cached(full))))
                    .children(controls.map(|c| div().flex().flex_none().justify_center().py(px(8.0)).child(c)))
            }
            Panel::Queue => div().flex_1().min_h_0().px(px(6.0)).children(self.queue.clone().map(|q| AnyView::from(q).cached(full))),
        };
        div()
            .size_full()
            .relative()
            .bg(t.window)
            .child(div().absolute().inset_0().opacity(0.5).child(backdrop(song.cover(), width, height, 0.0, Paint::Haze)))
            .child(div().absolute().inset_0().bg(t.window.opacity(0.55)))
            .children(self.visual.clone().map(|v| div().absolute().left_0().right_0().bottom_0().h(px(height * 0.24)).opacity(0.18).child(v)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .pt(px(top + 6.0))
                    .pb(px(bottom + 10.0))
                    .child(part(head, 54.0))
                    .child(middle)
                    .child(part(foot, if self.panel == Panel::Cover { 274.0 } else { 204.0 })),
            )
            .into_any_element()
    }

    fn wide_stage(&mut self, song: &Song, foot: Div, width: f32, height: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let full = StyleRefinement::default().size_full();
        let side = match self.panel {
            Panel::Cover => None,
            Panel::Lyrics => {
                let controls = self.words.clone().and_then(|w| w.update(cx, |w, cx| w.controls(cx)));
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().flex_1().min_h_0().overflow_hidden().children(self.words.clone().map(|w| AnyView::from(w).cached(full))))
                        .children(controls.map(|c| div().flex().flex_none().justify_center().pt(px(8.0)).child(c))),
                )
            }
            Panel::Queue => Some(div().children(self.queue.clone().map(|q| AnyView::from(q).cached(full)))),
        };
        let art = (height - 274.0 - 58.0).clamp(80.0, 320.0);
        let left = div()
            .flex()
            .flex_none()
            .flex_col()
            .w(px(400.0))
            .h_full()
            .child(div().flex_1().min_h_0().flex().items_center().justify_center().child(cover(song.cover(), art).round(22.0)))
            .child(foot);
        div()
            .size_full()
            .relative()
            .bg(t.window)
            .when(!light(), |d| {
                d.child(div().absolute().inset_0().opacity(0.5).child(backdrop(song.cover(), width, height, 0.0, Paint::Haze))).child(div().absolute().inset_0().bg(t.window.opacity(0.55)))
            })
            .children(self.visual.clone().map(|v| div().absolute().left_0().right_0().bottom_0().h(px(height * 0.24)).opacity(0.18).child(v)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .gap(px(20.0))
                    .px(px(28.0))
                    .py(px(18.0))
                    .child(left)
                    .children(side.map(|s| s.flex_1().min_w_0().h_full())),
            )
            .into_any_element()
    }

    fn switch(&self, name: &'static str, panel: Panel, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let on = self.panel == panel;
        round_button(name, name, 52.0, 22.0, if on { t.accent } else { t.muted }, cx).on_click(cx.listener(move |this, _, _, cx| this.turn(if on { Panel::Cover } else { panel }, cx)))
    }

    fn big_cover(&self, song: &Song, width: f32, cx: &mut Context<Self>) -> Div {
        div().flex_1().min_h_0().child(
            div()
                .id("cover")
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| this.swipe(event, f32::from(window.viewport_size().height), cx)))
                .child(cover(song.cover(), width - 52.0).round(26.0)),
        )
    }
}
