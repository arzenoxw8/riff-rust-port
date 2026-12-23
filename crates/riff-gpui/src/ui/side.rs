use super::rows::{artist_links, explicit, like, playlist_menu};
use super::{Core, Page, core, go};
use crate::lyrics::Lyrics;
use crate::net;
use crate::pictures::cover;
use crate::theme::theme;
use crate::track::Song;
use crate::widgets::{chip, icon_button};
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder, px,
};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Now,
    Lyrics,
}

pub struct Side {
    core: Core,
    pub mode: Mode,
    words: Option<Entity<Lyrics>>,
    credits: Value,
    of: SharedString,
    _watch: Vec<Subscription>,
}

fn people(credits: &Value, artist: &str) -> Vec<(String, Vec<&'static str>)> {
    let mut found: Vec<(String, Vec<&'static str>)> = Vec::new();
    for (key, role) in [("performers", "Main Artist"), ("composers", "Composer"), ("writers", "Lyricist"), ("producers", "Producer")] {
        for name in credits[key].as_array().into_iter().flatten().filter_map(Value::as_str) {
            match found.iter_mut().find(|(known, _)| known.eq_ignore_ascii_case(name)) {
                Some((_, roles)) if roles.contains(&role) => {}
                Some((_, roles)) => roles.push(role),
                None => found.push((name.to_string(), vec![role])),
            }
        }
    }
    if found.is_empty() && !artist.is_empty() {
        found.push((artist.to_string(), vec!["Main Artist"]));
    }
    found
}

impl Side {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let watch = vec![
            cx.observe(&core.player, |this, _, cx| {
                this.load(cx);
                cx.notify();
            }),
            cx.observe(&core.store, |_, _, cx| cx.notify()),
        ];
        Self { core, mode: Mode::Now, words: None, credits: Value::Null, of: SharedString::default(), _watch: watch }
    }

    pub fn show(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.words = (mode == Mode::Lyrics).then(|| cx.new(|cx| Lyrics::new(false, cx)));
        self.load(cx);
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(song) = self.core.player.read(cx).current.clone() else { return };
        if self.mode != Mode::Now || self.of == song.id {
            return;
        }
        self.of = song.id.clone();
        self.credits = Value::Null;
        if song.is_local() {
            return;
        }
        let target = format!("/api/track-credits?title={}&artist={}", net::enc(&song.title), net::enc(&song.artist));
        cx.spawn(async move |this, cx| {
            let mut reply = net::get(target).await;
            let _ = this.update(cx, |this, cx| {
                if this.of == song.id {
                    this.credits = reply["credits"].take();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn credits(&self, song: &Song, cx: &App) -> Div {
        let t = theme(cx);
        let store = self.core.store.read(cx);
        let album = self.credits["album"].clone();
        let small = |text: String| div().text_size(px(14.5)).text_color(t.text.opacity(0.8)).child(text);
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .mt(px(14.0))
            .p(px(16.0))
            .rounded(px(12.0))
            .bg(t.text.opacity(0.035))
            .child(div().text_size(px(18.0)).font_weight(FontWeight::BOLD).child("Credits"))
            .children(people(&self.credits, &song.artist).into_iter().take(12).enumerate().map(|(i, (name, roles))| {
                let followed = store.is_followed(&name);
                let (open, follow, st) = (name.clone(), name.clone(), self.core.store.clone());
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().id(("person", i)).truncate().text_size(px(17.5)).font_weight(FontWeight::SEMIBOLD).cursor_pointer().child(name).on_click(move |_, _, cx| go(Page::Artist(open.clone().into()), cx)),
                            )
                            .child(small(roles.join(" • "))),
                    )
                    .when(roles.contains(&"Main Artist"), |d| {
                        d.child(
                            div()
                                .id(("follow", i))
                                .flex_none()
                                .px(px(14.0))
                                .py(px(3.0))
                                .rounded_full()
                                .border_1()
                                .border_color(t.muted)
                                .cursor_pointer()
                                .hover(|s| s.border_color(t.text))
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if followed { "Following" } else { "Follow" })
                                .on_click(move |_, _, cx| {
                                    st.update(cx, |s, cx| s.toggle_follow(&follow, "", 0, cx));
                                }),
                        )
                    })
            }))
            .when(album.is_object(), |d| {
                let text = |key: &str| album[key].as_str().unwrap_or("").to_string();
                let title = if text("year").is_empty() { text("title") } else { format!("{} • {}", text("title"), text("year")) };
                let picture = if text("cover").is_empty() { song.cover() } else { text("cover").into() };
                d.child(
                    div()
                        .id("album")
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .child(cover(picture, 40.0))
                        .child(div().flex_1().min_w_0().child(small("Album".into())).child(div().truncate().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(title)))
                        .on_click(move |_, _, cx| go(Page::Album(album.clone()), cx)),
                )
            })
            .child(div().flex().child(div().flex_1().child(small("Audio source".into()))).child(small(source(&song.platform))))
    }

    fn now(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some(song) = self.core.player.read(cx).current.clone() else {
            return div().size_full().flex().items_center().justify_center().text_color(t.muted).child("No track playing").into_any_element();
        };
        let liked = self.core.store.read(cx).is_favorite(&song);
        let add = song.clone();
        let banner = super::banners::panel(song.cover(), f32::from(window.viewport_size().height) - 150.0, cx);
        div()
            .relative()
            .size_full()
            .children(banner)
            .child(
        div()
            .id("now")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px(px(14.0))
                    .pt(px(8.0))
                    .pb(px(14.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(35.0))
                            .child(div().flex_1())
                            .when(!self.core.store.read(cx).flag("riff_lyrics_fullscreen_only", true), |d| {
                                d.child(chip("words", "Lyrics", false, cx).on_click(cx.listener(|this, _, _, cx| this.show(Mode::Lyrics, cx))))
                            }),
                    )
                    .child(cover(song.cover(), 322.0).round(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .mt(px(12.0))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(25.0)).font_weight(FontWeight::BOLD).child(song.title.clone()))
                            .child(icon_button("add", if liked { "added" } else { "add" }).size(34.0, 23.0).color(t.text).tip(if liked { "Add to playlist" } else { "Add to Liked songs" }).click(move |event: &ClickEvent, _, cx| {
                                if liked { playlist_menu(vec![add.clone()], event.position(), cx) } else { like(&add, cx) }
                            })),
                    )
                    .child(div().flex().items_center().gap(px(6.0)).when(song.explicit, |d| d.child(explicit(cx))).child(artist_links("now-artist", &song, cx)))
                    .child(self.credits(&song, cx)),
            ),
            )
            .into_any_element()
    }
}

fn source(platform: &str) -> String {
    match platform {
        "youtube" | "ytmusic" => "YouTube".into(),
        "soundcloud" => "SoundCloud".into(),
        "local" => "This computer".into(),
        "" => "Unknown".into(),
        other => other[..1].to_uppercase() + &other[1..],
    }
}

impl Render for Side {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match self.mode {
            Mode::Now => return self.now(window, cx),
            Mode::Lyrics => "Lyrics",
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(50.0))
                    .px(px(16.0))
                    .child(div().flex_1().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(icon_button("now-close", "close").size(30.0, 13.0).tip("Now playing").click(cx.listener(|this, _, _, cx| this.show(Mode::Now, cx)))),
            )
            .child(div().flex_1().min_h_0().children(self.words.clone()))
            .into_any_element()
    }
}
