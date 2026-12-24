use super::rows::{Origin, song_menu};
use super::settings::{preset_cards, save_preset};
use super::{Core, core, play};
use crate::pictures::cover;
use crate::theme::theme;
use crate::track::Song;
use crate::widgets::{Aim, PHONE, heading, icon, icon_button, pressed, switch};
use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Queue,
    History,
    Presets,
    Next,
}

pub struct Drawer {
    core: Core,
    pub kind: Kind,
    recent: bool,
    _watch: [Subscription; 2],
}

impl Drawer {
    pub fn new(kind: Kind, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let watch = [cx.observe(&core.player, |_, _, cx| cx.notify()), cx.observe(&core.store, |_, _, cx| cx.notify())];
        Self { core, kind, recent: false, _watch: watch }
    }

    fn songs(&self, cx: &App) -> Vec<Song> {
        match self.kind {
            Kind::Queue => self.core.player.read(cx).queue.clone(),
            Kind::History => self.core.store.read(cx).history.clone(),
            Kind::Presets | Kind::Next => Vec::new(),
        }
    }

    fn next(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let recent = self.recent;
        let player = self.core.player.read(cx);
        let auto = self.core.store.read(cx).flag("riff_autoplay", true);
        let (songs, from) = if recent { (self.core.store.read(cx).history.clone(), 0) } else { (player.queue.clone(), player.index() + 1) };
        let now = player.current.clone().filter(|_| !recent);
        let rest = songs.len().saturating_sub(from);
        let label = |text: &'static str| div().flex_none().px(px(18.0)).pt(px(9.0)).pb(px(5.0)).text_size(px(15.0)).font_weight(FontWeight::MEDIUM).child(text);
        let tab = |name: &'static str, on: bool, to: bool, cx: &mut Context<Self>| {
            div()
                .id(name)
                .relative()
                .flex()
                .items_center()
                .h(px(34.0))
                .px(px(9.0))
                .rounded(px(8.0))
                .aim()
                .text_size(px(15.5))
                .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .when(on, |d| d.bg(t.active).child(div().absolute().bottom_0().left(px(18.0)).right(px(18.0)).h(px(3.0)).rounded_full().bg(t.text)))
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.recent = to;
                    cx.notify();
                }))
        };
        let store = self.core.store.clone();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(54.0))
                    .pl(px(15.0))
                    .pr(px(10.0))
                    .child(tab("Queue", !recent, false, cx))
                    .child(tab("Recently played", recent, true, cx))
                    .child(div().flex_1())
                    .when(!recent, |d| d.child(icon_button("clear", "trash").size(32.0, 15.0).tip("Clear").click(cx.listener(|this, _, _, cx| this.core.player.update(cx, |p, cx| p.clear_queue(cx))))))
                    .child(icon_button("shut", "close").size(32.0, 13.0).click(|_, _, cx| super::shell(cx, |s, cx| s.shut_drawer(cx)))),
            )
            .when(!recent, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .mx(px(9.0))
                        .px(px(11.0))
                        .h(px(56.0))
                        .rounded(px(9.0))
                        .bg(t.text.opacity(0.05))
                        .child(
                            div()
                                .flex_1()
                                .child(div().text_size(px(15.5)).line_height(px(21.0)).font_weight(FontWeight::SEMIBOLD).child("Autoplay"))
                                .child(div().text_size(px(13.5)).line_height(px(19.0)).child("Plays similar tracks at the end of the queue")),
                        )
                        .child(switch("autoplay", auto, cx).on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_flag("riff_autoplay", !auto, cx)))),
                )
            })
            .when_some(now, |d, song| d.child(label("Now playing")).child(div().flex_none().px(px(9.0)).child(small_row(from.saturating_sub(1), &song, true, true, cx))))
            .when(rest > 0, |d| {
                d.when(!recent, |d| d.child(label("Next up"))).child(
                    uniform_list(
                        "next",
                        rest,
                        cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|i| {
                                    let (at, songs) = (from + i, songs.clone());
                                    small_row(at, &songs[at], !recent, false, cx).on_click(cx.listener(move |this, _, _, cx| {
                                        if recent { play(songs.clone(), at, "history", cx) } else { this.core.player.update(cx, |p, cx| p.play_at(at, cx)) }
                                    }))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .flex_1()
                    .px(px(9.0))
                    .pb(px(8.0)),
                )
            })
            .when(rest == 0, |d| d.child(div().flex_1().flex().items_center().justify_center().text_color(t.muted).child(if recent { "History is empty" } else { "Nothing is next" })))
            .into_any_element()
    }

    fn clear(&self, cx: &mut Context<Self>) {
        match self.kind {
            Kind::Queue => self.core.player.update(cx, |p, cx| p.clear_queue(cx)),
            Kind::History => {
                let store = self.core.store.clone();
                super::ask_sure("Clear history?", "All recently played songs will be forgotten. This can't be undone.", "Clear", move |cx| store.update(cx, |s, cx| s.forget_history(None, cx)), cx)
            }
            Kind::Presets | Kind::Next => {}
        }
    }
}

pub fn small_row(at: usize, song: &Song, queue: bool, here: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    let (menu, held, more) = (song.clone(), song.clone(), song.clone());
    let origin = move || Origin { queue, history: !queue, ..Default::default() };
    div()
        .id(at)
        .relative()
        .child(pressed(move |spot, cx| song_menu(&held, &origin(), at, spot, cx)))
        .flex()
        .items_center()
        .gap(px(10.0))
        .w_full()
        .h(px(56.0))
        .px(px(8.0))
        .rounded(px(12.0))
        .aim()
        .when(here, |d| d.bg(t.text.opacity(0.09)))
        .hover(|s| s.bg(t.text.opacity(0.07)))
        .child(cover(song.cover(), 42.0).round(9.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().line_height(px(21.0)).text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).when(here, |d| d.text_color(t.accent)).child(song.title.clone()))
                .child(div().truncate().line_height(px(18.0)).text_size(px(12.5)).text_color(t.muted).child(song.artist.clone())),
        )
        .when(PHONE, |d| {
            d.child(icon_button(("small-more", at), "more").size(40.0, 18.0).click(move |event, _, cx| {
                cx.stop_propagation();
                song_menu(&more, &origin(), at, event.position(), cx)
            }))
        })
        .on_mouse_down(MouseButton::Right, move |event, _, cx| song_menu(&menu, &origin(), at, event.position, cx))
}

impl Render for Drawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let kind = self.kind;
        if kind == Kind::Next {
            return self.next(cx);
        }
        let songs = self.songs(cx);
        let (title, empty) = match kind {
            Kind::Queue => ("Queue", "Queue is empty"),
            Kind::History => ("History", "History is empty"),
            Kind::Presets | Kind::Next => ("Presets", ""),
        };
        let body: AnyElement = match kind {
            Kind::Presets => div()
                .id("presets")
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(div().flex().flex_col().gap(px(6.0)).px(px(10.0)).children(preset_cards(&self.core, cx)))
                .into_any_element(),
            _ if songs.is_empty() => div().flex_1().flex().items_center().justify_center().text_size(px(15.0)).text_color(t.muted).child(empty).into_any_element(),
            _ => uniform_list(
                "drawer",
                songs.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    let player = this.core.player.read(cx);
                    let (index, current) = (player.index(), player.current.clone());
                    let queue = kind == Kind::Queue;
                    range
                        .map(|at| {
                            let song = &songs[at];
                            let here = if queue { at == index } else { current.as_ref().is_some_and(|c| c.same(song)) };
                            let songs = songs.clone();
                            small_row(at, song, queue, here, cx).on_click(cx.listener(move |this, _, _, cx| {
                                if queue { this.core.player.update(cx, |p, cx| p.play_at(at, cx)) } else { play(songs.clone(), at, "history", cx) }
                            }))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .px(px(6.0))
            .pb(px(8.0))
            .into_any_element(),
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(54.0))
                    .pl(px(14.0))
                    .pr(px(10.0))
                    .child(heading(title).flex_1().text_size(px(18.0)))
                    .map(|d| match kind {
                        Kind::Presets => d,
                        _ => d.child(icon_button("clear", "trash").size(32.0, 15.0).tip("Clear").click(cx.listener(|this, _, _, cx| this.clear(cx)))),
                    })
                    .child(icon_button("shut", "close").size(32.0, 13.0).click(|_, _, cx| super::shell(cx, |s, cx| s.shut_drawer(cx)))),
            )
            .child(body)
            .when(kind == Kind::Presets, |d| {
                let press = |id: &'static str, symbol: &'static str, name: &'static str| {
                    div().id(id).flex().flex_1().items_center().justify_center().gap(px(8.0)).h(px(44.0)).rounded_full().aim().bg(t.text.opacity(0.08)).hover(|s| s.bg(t.text.opacity(0.14))).text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(icon(symbol, 16.0).text_color(t.text)).child(name)
                };
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(8.0))
                        .p(px(12.0))
                        .child(press("keep-sound", "plus", "Save sound").on_click(cx.listener(|this, _, _, cx| save_preset(&this.core, cx))))
                        .child(press("tune-sound", "tune", "Fine-tune").on_click(|_, _, cx| super::shell(cx, |s, cx| s.open_sound(cx)))),
                )
            })
            .into_any_element()
    }
}
