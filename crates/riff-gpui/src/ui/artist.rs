use super::home::card;
use super::rows::{Columns, Origin, row};
use super::{Core, Page, core, play};
use crate::net;
use crate::theme::theme;
use crate::track::{Song, Track, grouped};
use crate::widgets::{PHONE, Look, button, cap, heading, icon, note, play_button, spinner};
use gpui::{
    Context, InteractiveElement, ScrollHandle, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use serde_json::Value;
use std::rc::Rc;

pub struct ArtistPage {
    core: Core,
    name: SharedString,
    data: Option<Value>,
    songs: Vec<Song>,
    similar: Vec<Value>,
    every: bool,
    scroll: ScrollHandle,
    _watch: Vec<Subscription>,
}

impl ArtistPage {
    pub fn new(name: SharedString, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let watch = vec![cx.observe(&core.player, |_, _, cx| cx.notify()), cx.observe(&core.store, |_, _, cx| cx.notify())];
        let query = net::enc(&name);
        let other = format!("/api/artist/similar?name={query}");
        cx.spawn(async move |this, cx| {
            let reply = net::get(format!("/api/artist?name={query}")).await;
            let _ = this.update(cx, |this, cx| {
                this.songs = Track::list(&reply["artist"]["tracks"]);
                this.data = Some(reply["artist"].clone());
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let reply = net::get(other).await;
            let _ = this.update(cx, |this, cx| {
                this.similar = reply["artists"].as_array().cloned().unwrap_or_default();
                cx.notify();
            });
        })
        .detach();
        Self { core, name, data: None, songs: Vec::new(), similar: Vec::new(), every: false, scroll: ScrollHandle::new(), _watch: watch }
    }
}

impl Render for ArtistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let side = if PHONE { 16.0 } else { 28.0 };
        let width = f32::from(window.viewport_size().width);
        let Some(data) = &self.data else {
            return div().size_full().flex().items_center().justify_center().child(spinner(28.0, t.muted)).into_any_element();
        };
        let text = |key: &str| SharedString::from(data[key].as_str().unwrap_or("").to_string());
        let banner = if text("banner").is_empty() { text("avatar") } else { text("banner") };
        let fans = data["fans"].as_u64().filter(|n| *n > 0).map(|n| format!("{} fans", grouped(n)));
        let shown = if self.every { self.songs.len() } else { self.songs.len().min(5) };
        let songs = self.songs.clone();
        let run: Rc<dyn Fn(usize, &mut Window, &mut gpui::App)> = Rc::new(move |i, _, cx| play(songs.clone(), i, "artist", cx));
        let columns = Columns { number: !PHONE, album: false, plays: width > 900.0, date: false };
        let albums = data["albums"].as_array().cloned().unwrap_or_default();
        let none = self.songs.is_empty();
        let followed = self.core.store.read(cx).is_followed(&self.name);
        let past = PHONE && f32::from(self.scroll.offset().y) < -230.0;
        let page = div()
            .id("artist-page")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .relative()
                    .h(px(360.0))
                    .child(super::banners::hero(banner, super::shell::room(window, cx), 360.0))
                    .child(div().absolute().inset_0().bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(t.window.opacity(0.0), 0.3), gpui::linear_color_stop(t.window.opacity(if PHONE { 0.0 } else { 0.62 }), 0.8))))
                    .child(
                        div()
                            .absolute()
                            .left(px(side))
                            .right(px(side))
                            .bottom(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(heading(self.name.clone()).truncate().text_size(px(if PHONE { 36.0 } else { 58.0 })).line_height(px(if PHONE { 48.0 } else { 76.0 })))
                                    .when(data["isVerified"] == true, |d| d.child(icon("verified", 20.0).text_color(t.accent))),
                            )
                            .child(div().text_color(t.muted).child(fans.unwrap_or_default()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .mt(px(8.0))
                                    .child(play_button(false, false, 52.0, t.accent, t.on_accent).when(none, |d| d.opacity(0.4)).on_click(cx.listener(|this, _, _, cx| {
                                        let songs = this.songs.clone();
                                        if !songs.is_empty() {
                                            this.core.player.update(cx, |p, cx| p.play(songs, 0, "artist", cx));
                                        }
                                    })))
                                    .child(button("shuffle", "Shuffle").icon("shuffle").off(none).click(cx.listener(|this, _, _, cx| {
                                        let songs = this.songs.clone();
                                        this.core.player.update(cx, |p, cx| p.play_shuffled(songs, "artist", cx));
                                    })))
                                    .child(button("follow", if followed { "Following" } else { "Follow" }).icon(if followed { "check" } else { "plus" }).click(cx.listener(|this, _, _, cx| {
                                        let data = this.data.clone().unwrap_or_default();
                                        let (name, picture) = (this.name.clone(), data["avatar"].as_str().unwrap_or("").to_string());
                                        this.core.store.update(cx, |s, cx| s.toggle_follow(&name, &picture, data["fans"].as_u64().unwrap_or(0), cx));
                                    }))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .p(px(side))
                    .when(none, |d| d.child(note("user", "No songs found", "Riff couldn't find songs for this artist.", cx)))
                    .when(!none, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .child(heading("Popular songs").text_size(px(22.0)).flex_1())
                                .child(button("every", if self.every { "Show less" } else { "Show all" }).look(Look::Ghost).click(cx.listener(|this, _, _, cx| {
                                    this.every = !this.every;
                                    cx.notify();
                                }))),
                        )
                        .child(div().flex().flex_col().children((0..shown).map(|i| row(i, &self.songs[i], columns, Origin::default(), run.clone(), cx)).collect::<Vec<_>>()))
                    })
                    .when(!albums.is_empty(), |d| {
                        d.child(heading("Albums").text_size(px(21.0))).child(div().id("albums").flex().flex_wrap().children(albums.iter().enumerate().map(|(i, album)| {
                            let text = |key: &str| SharedString::from(album[key].as_str().unwrap_or("").to_string());
                            card(i, text("cover"), text("title"), text("year"), Page::Album(album.clone()), cx)
                        })))
                    })
                    .when(!self.similar.is_empty(), |d| {
                        d.child(heading("Similar artists").text_size(px(21.0))).child(div().id("similar").flex().flex_wrap().children(self.similar.iter().enumerate().map(|(i, artist)| {
                            let name = SharedString::from(artist["name"].as_str().or(artist.as_str()).unwrap_or("").to_string());
                            let picture = ["avatar", "image", "cover", "thumbnail"].iter().find_map(|k| artist[*k].as_str()).unwrap_or("").to_string();
                            card(i, picture.into(), name.clone(), "Artist".into(), Page::Artist(name), cx)
                        })))
                    })
                    .when(!text("bio").is_empty(), |d| {
                        d.child(heading("About").text_size(px(21.0))).child(div().max_w(px(760.0)).text_color(t.muted).line_height(px(22.0)).child(text("bio")))
                    }),
            );
        div().relative().size_full().child(page).when(past, |d| d.child(cap(self.name.clone(), window, cx))).into_any_element()
    }
}
