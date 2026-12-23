use super::rows::{Columns, Origin, row};
use super::{Core, Page, core, go, play};
use crate::{actions, files, net};
use crate::pictures::cover;
use crate::theme::theme;
use crate::track::{Song, Track};
use crate::widgets::{Look, button, heading, icon, note, spinner};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
};
use serde_json::{Value, json};
use std::rc::Rc;

struct Shelf {
    symbol: &'static str,
    title: &'static str,
    target: &'static str,
    songs: Vec<Song>,
    done: bool,
}

pub struct Home {
    core: Core,
    shelves: Vec<Shelf>,
    mixes: Vec<Value>,
    _watch: Vec<Subscription>,
}

impl Home {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let shelf = |symbol, title, target| Shelf { symbol, title, target, songs: Vec::new(), done: false };
        let mut shelves = vec![shelf("note", "Top chart", "/api/top-chart"), shelf("flame", "Trending now", "/api/trending"), shelf("radio", "Hot picks", "/api/hot")];
        if core.store.read(cx).history.len() >= 3 || !core.store.read(cx).favorites.is_empty() {
            shelves.insert(0, shelf("heart-fill", "Made for you", "/api/vibe"));
        }
        let watch = vec![cx.observe(&core.player, |_, _, cx| cx.notify()), cx.observe(&core.store, |_, _, cx| cx.notify())];
        let mut home = Self { core, shelves, mixes: Vec::new(), _watch: watch };
        home.load(cx);
        home
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let store = self.core.store.read(cx);
        let list = |songs: &[Song]| songs.iter().take(30).map(|t| t.write()).collect::<Value>();
        let taste = json!({ "shelf": true, "platform": "youtube", "limit": 20, "history": list(&store.history), "favorites": list(&store.favorites) });
        for (at, shelf) in self.shelves.iter_mut().enumerate() {
            let target = shelf.target;
            shelf.done = false;
            let taste = taste.clone();
            cx.spawn(async move |this, cx| {
                let reply = if target == "/api/vibe" { net::post(target, taste).await } else { net::get(target.into()).await };
                let _ = this.update(cx, |this, cx| {
                    let shelf = &mut this.shelves[at];
                    let songs = Track::list(&reply["tracks"]);
                    if !songs.is_empty() {
                        shelf.songs = songs;
                    }
                    shelf.done = true;
                    cx.notify();
                });
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            let reply = net::get("/api/community-playlists".into()).await;
            let _ = this.update(cx, |this, cx| {
                this.mixes = reply["playlists"].as_array().cloned().unwrap_or_default();
                cx.notify();
            });
        })
        .detach();
    }

    fn shelf(&self, at: usize, shelf: &Shelf, wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (title, target) = (shelf.title, shelf.target);
        let songs = shelf.songs.clone();
        let run: Rc<dyn Fn(usize, &mut Window, &mut gpui::App)> = Rc::new(move |i, _, cx| play(songs.clone(), i, "home", cx));
        let shown = shelf.songs.len().min(10);
        let column = |from: usize, cx: &gpui::App| {
            div().flex().flex_col().gap(px(3.0)).flex_1().min_w_0().children(
                (from..shown).step_by(if wide { 2 } else { 1 }).map(|i| row(i, &shelf.songs[i], Columns::default(), Origin::default(), run.clone(), cx)).collect::<Vec<_>>(),
            )
        };
        div()
            .id(at)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .id("more")
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .pr(px(10.0))
                    .cursor_pointer()
                    .child(icon(shelf.symbol, 17.0).text_color(t.text))
                    .child(heading(shelf.title).flex_1().text_size(px(22.0)))
                    .child(icon("right", 17.0).text_color(t.text))
                    .on_click(move |_, _, cx| go(if target.is_empty() || target == "/api/vibe" { Page::History } else { Page::Remote { title: title.into(), cover: SharedString::default(), target: target.into() } }, cx)),
            )
            .child(div().flex().gap(px(28.0)).px(px(11.0)).py(px(9.0)).rounded(px(12.0)).bg(t.text.opacity(0.045)).map(|d| {
                if shown == 0 {
                    d.justify_center().py(px(30.0)).child(spinner(22.0, t.muted))
                } else {
                    d.child(column(0, cx)).when(wide, |d| d.child(column(1, cx)))
                }
            }))
            .into_any_element()
    }
}

pub fn card(id: usize, picture: SharedString, title: SharedString, detail: SharedString, page: Page, cx: &gpui::App) -> AnyElement {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .flex_col()
        .w(px(160.0))
        .p(px(8.0))
        .rounded(px(10.0))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(cover(picture, 143.0).round(8.0))
        .child(div().mt(px(9.0)).truncate().text_size(px(16.5)).font_weight(FontWeight::MEDIUM).child(title))
        .child(div().truncate().text_size(px(14.0)).text_color(t.text.opacity(0.75)).child(detail))
        .on_click(move |_, _, cx| go(page.clone(), cx))
        .into_any_element()
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = window.viewport_size().width > px(900.0);
        let ready: Vec<_> = self.shelves.iter().enumerate().filter(|(_, s)| !s.done || !s.songs.is_empty()).map(|(i, s)| (i, s)).collect();
        let t = theme(cx);
        let store = self.core.store.read(cx);
        let known = !store.history.is_empty() || !store.favorites.is_empty();
        let fresh = !known && store.playlists.is_empty() && !riff_core::paths::tutorial_done();
        let offline = ready.is_empty() && self.mixes.is_empty();
        let shelves: Vec<AnyElement> = ready.into_iter().map(|(i, s)| self.shelf(i, s, wide, cx)).collect();
        div()
            .id("home-page")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(30.0))
                    .pl(px(18.0))
                    .pr(px(29.0))
                    .pt(px(20.0))
                    .pb(px(28.0))
                    .when(fresh, |d| {
                        let store = self.core.store.clone();
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(14.0))
                                .p(px(20.0))
                                .rounded(px(14.0))
                                .bg(t.hover)
                                .child(heading("Welcome to Riff").text_size(px(24.0)))
                                .child(div().text_color(t.muted).child("Press Ctrl K to search for any song, or bring your music along:"))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(8.0))
                                        .child(button("w-link", "Playlist from a link").icon("link").click(|_, _, cx| actions::import_link(cx)))
                                        .child(button("w-files", "Songs on this computer").icon("folder").click(|_, _, cx| files::add_music(true, cx)))
                                        .child(button("w-account", "Riff account file").icon("user").click(|_, _, cx| files::import_account(cx)))
                                        .child(button("w-done", "Got it").look(Look::Accent).click(move |_, _, cx| {
                                            riff_core::paths::mark_tutorial_done();
                                            store.update(cx, |_, cx| cx.notify());
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(18.0))
                            .h(px(92.0))
                            .px(px(20.0))
                            .rounded(px(14.0))
                            .bg(gpui::linear_gradient(90.0, gpui::linear_color_stop(t.accent.opacity(0.42), 0.0), gpui::linear_color_stop(t.accent.opacity(0.06), 1.0)))
                            .child(icon("radio", 28.0).text_color(t.accent))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(heading("My Wave").text_size(px(20.0)))
                                    .child(div().truncate().text_size(px(14.5)).text_color(t.text.opacity(0.7)).child("Endless music picked from what you play and like")),
                            )
                            .child(button("my-wave", "Play").icon("play").look(Look::Accent).click(|_, _, cx| actions::wave(cx))),
                    )
                    .when(known, |d| {
                        let songs: Vec<Song> = self.core.store.read(cx).history.iter().take(10).cloned().collect();
                        let recent = Shelf { symbol: "home", title: "Jump back in", target: "", songs, done: true };
                        d.when(!recent.songs.is_empty(), |d| d.child(self.shelf(usize::MAX, &recent, wide, cx)))
                    })
                    .when(offline, |d| {
                        d.child(
                            note("info", "Nothing could be loaded", "Check your internet connection. Your own library still works offline.", cx)
                                .child(button("again", "Try again").look(Look::Accent).click(cx.listener(|this, _, _, cx| this.load(cx)))),
                        )
                    })
                    .children(shelves)
                    .when(!self.mixes.is_empty(), |d| {
                        d.child(
                            div().flex().flex_col().gap(px(8.0)).child(heading("Community playlists").text_size(px(22.0))).child(
                                div().flex().flex_wrap().children(self.mixes.iter().enumerate().map(|(i, mix)| {
                                    let text = |key: &str| SharedString::from(mix[key].as_str().unwrap_or("").to_string());
                                    let id = mix["browseId"].as_str().or(mix["playlistId"].as_str()).unwrap_or("");
                                    let target = format!("/api/community-playlist-tracks?id={}", net::enc(id));
                                    let page = Page::Remote { title: text("title"), cover: text("thumbnail"), target };
                                    card(i, text("thumbnail"), text("title"), text("author"), page, cx)
                                })),
                            ),
                        )
                    }),
            )
    }
}
