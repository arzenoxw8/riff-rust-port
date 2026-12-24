use super::rows::{Columns, Origin, row};
use super::{Core, Page, core, go, toast};
use crate::input::{TextInput, Typed};
use crate::net;
use crate::motion::hover;
use crate::pictures::{Paint, backdrop, cover};
use crate::theme::theme;
use crate::track::{Song, Track};
use crate::widgets::{Aim, Look, PHONE, button, chip, icon, icon_button, note, pill, spinner, tip};
use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    All,
    Songs,
    Artists,
    Albums,
    Playlists,
}

const KINDS: [(&str, Kind); 5] = [("All", Kind::All), ("Songs", Kind::Songs), ("Artists", Kind::Artists), ("Albums", Kind::Albums), ("Playlists", Kind::Playlists)];
const PLATFORMS: [(&str, &str); 3] = [("soundcloud", "SoundCloud"), ("youtube", "YouTube"), ("ytmusic", "YouTube Music")];
const PAGE: usize = 25;

pub struct Search {
    core: Core,
    input: Entity<TextInput>,
    kind: Kind,
    platform: String,
    asked: String,
    songs: Vec<Song>,
    albums: Vec<Value>,
    playlists: Vec<Value>,
    more: bool,
    loading: bool,
    paused: bool,
    work: Option<Task<()>>,
    _watch: Vec<Subscription>,
}

impl Search {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let input = cx.new(|cx| TextInput::new(if PHONE { "Search, or paste a link" } else { "Search songs, artists, albums or paste a link" }, cx));
        let platform = match core.store.read(cx).text("riff_platform") {
            "" => "ytmusic".to_string(),
            own => own.to_string(),
        };
        let watch = vec![
            cx.subscribe(&input, |this, _, event: &Typed, cx| {
                let wait = if matches!(event, Typed::Submitted) { 0 } else { 350 };
                this.search(wait, cx);
            }),
            cx.observe(&core.player, |_, _, cx| cx.notify()),
        ];
        Self {
            core,
            input,
            kind: Kind::All,
            platform,
            asked: String::new(),
            songs: Vec::new(),
            albums: Vec::new(),
            playlists: Vec::new(),
            more: false,
            loading: false,
            paused: false,
            work: None,
            _watch: watch,
        }
    }

    pub fn grab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.grab(window, cx));
    }

    fn search(&mut self, wait: u64, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().trim().to_string();
        if query.is_empty() {
            (self.asked, self.loading, self.work) = (String::new(), false, None);
            (self.songs, self.albums, self.playlists) = Default::default();
            return cx.notify();
        }
        if query == self.asked && wait > 0 {
            return;
        }
        if query.starts_with("http://") || query.starts_with("https://") {
            return self.open_link(query, cx);
        }
        self.loading = true;
        cx.notify();
        let platform = self.platform.clone();
        self.work = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(wait)).await;
            let e = net::enc(&query);
            let songs = net::get(format!("/api/search?q={e}&platform={platform}&limit={PAGE}"));
            let extra = async { tokio::join!(net::get(format!("/api/albums/search?q={e}")), net::get(format!("/api/playlists/search?q={e}"))) };
            let mut extra = std::pin::pin!(extra);
            let mut songs = std::pin::pin!(songs);
            let (mut a, mut b) = (false, false);
            while !(a && b) {
                tokio::select! {
                    reply = &mut songs, if !a => {
                        a = true;
                        let _ = this.update(cx, |this, cx| {
                            this.songs = Track::list(&reply["tracks"]);
                            this.more = reply["hasMore"] == true;
                            this.paused = reply["paused"] == true;
                            this.loading = false;
                            this.asked = query.clone();
                            this.keep(&query, cx);
                            cx.notify();
                        });
                    }
                    (albums, playlists) = &mut extra, if !b => {
                        b = true;
                        let _ = this.update(cx, |this, cx| {
                            this.albums = albums["albums"].as_array().cloned().unwrap_or_default();
                            this.playlists = playlists["playlists"].as_array().cloned().unwrap_or_default();
                            cx.notify();
                        });
                    }
                }
            }
        }));
    }

    fn use_platform(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.platform = id.into();
        self.core.store.update(cx, |s, cx| s.set("riff_platform", id, cx));
        self.search(0, cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        self.more = false;
        self.loading = true;
        let target = format!("/api/search?q={}&platform={}&limit={PAGE}&offset={}", net::enc(&self.asked), self.platform, self.songs.len());
        self.work = Some(cx.spawn(async move |this, cx| {
            let reply = net::get(target).await;
            let _ = this.update(cx, |this, cx| {
                let fresh: Vec<Song> = Track::list(&reply["tracks"]).into_iter().filter(|t| !this.songs.iter().any(|s| s.id == t.id)).collect();
                this.more = reply["hasMore"] == true && !fresh.is_empty();
                this.songs.extend(fresh);
                this.loading = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_link(&mut self, link: String, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        self.work = Some(cx.spawn(async move |this, cx| {
            let reply = net::get(format!("/api/playlist-import?url={}", net::enc(&link))).await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                let songs = Track::list(&reply["tracks"]);
                if songs.is_empty() {
                    let problem = reply["error"].as_str().unwrap_or("That link has no songs Riff can read").to_string();
                    cx.defer(move |cx| toast(problem, cx));
                }
                this.songs = songs;
                this.asked = link;
                cx.notify();
            });
        }));
    }

    fn past(&self, cx: &gpui::App) -> Vec<String> {
        let saved = self.core.store.read(cx).parsed("riff_search_history_v2");
        let items = saved.as_array().cloned().unwrap_or_default();
        items.iter().filter_map(|v| v.as_str().or(v["query"].as_str()).or(v["q"].as_str()).map(String::from)).collect()
    }

    fn keep(&mut self, query: &str, cx: &mut Context<Self>) {
        let mut past = self.past(cx);
        past.retain(|p| !query.to_lowercase().starts_with(&p.to_lowercase()));
        past.insert(0, query.into());
        past.truncate(12);
        self.core.store.update(cx, |s, cx| s.set("riff_search_history_v2", json!(past), cx));
    }

    fn artists(&self) -> Vec<(SharedString, SharedString)> {
        let mut seen = HashSet::new();
        let mut names: Vec<_> = self.songs.iter().flat_map(|s| s.artists().into_iter().map(|a| (a, s.cover()))).collect();
        let wanted = self.asked.to_lowercase();
        names.sort_by_key(|(name, _)| !name.to_lowercase().contains(&wanted));
        names.into_iter().filter(|(name, _)| seen.insert(name.to_lowercase())).map(|(name, cover)| (name.into(), cover)).collect()
    }

    fn line(id: usize, picture: SharedString, title: SharedString, detail: SharedString, page: Page, round: bool, cx: &gpui::App) -> AnyElement {
        let t = theme(cx);
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(13.0))
            .h(px(58.0))
            .px(px(10.0))
            .rounded(px(12.0))
            .aim()
            .hover(|s| s.bg(t.hover))
            .child(cover(picture, 42.0).round(if round { 21.0 } else { 9.0 }))
            .child(
                div()
                    .min_w_0()
                    .child(div().truncate().line_height(px(21.0)).text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().truncate().line_height(px(19.0)).text_size(px(13.0)).text_color(t.muted).child(detail)),
            )
            .on_click(move |_, _, cx| go(page.clone(), cx))
            .into_any_element()
    }
}

impl Render for Search {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let label = |text: &'static str| div().px(px(12.0)).pt(px(14.0)).pb(px(6.0)).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(text);
        let wants = |kind: Kind| self.kind == Kind::All || self.kind == kind;
        let cut = |kind: Kind, few: usize| if self.kind == kind { usize::MAX } else { few };
        let searching = !self.input.read(cx).text().trim().is_empty();
        let mut body: Vec<AnyElement> = Vec::new();
        if !searching {
            let past = self.past(cx);
            if past.is_empty() {
                body.push(note("search", "Search everything", "Type a song, an artist or an album, or paste a playlist link.", cx).into_any_element());
            } else {
                body.push(label("Recent searches").into_any_element());
                body.extend(past.into_iter().enumerate().map(|(i, text)| {
                    let again = text.clone();
                    div()
                        .id(i)
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .h(px(38.0))
                        .px(px(10.0))
                        .rounded(px(9.0))
                        .aim()
                        .hover(|s| s.bg(t.hover))
                        .child(icon("history", 15.0).text_color(t.muted))
                        .child(div().truncate().child(text))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.input.update(cx, |i, cx| i.set(again.clone(), cx));
                            this.search(0, cx);
                        }))
                        .into_any_element()
                }));
            }
        } else {
            if self.paused && !self.loading && self.songs.is_empty() {
                body.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(t.raised)
                        .child(icon("info", 18.0).text_color(t.accent))
                        .child(div().flex_1().min_w_0().child("YouTube is refusing searches from this connection for now. Riff will try again in a few minutes."))
                        .child(button("switch", "Use SoundCloud").look(Look::Accent).click(cx.listener(|this, _, _, cx| this.use_platform("soundcloud", cx))))
                        .into_any_element(),
                );
            }
            let artists = self.artists();
            if wants(Kind::Artists) && !artists.is_empty() {
                body.push(label("Artists").into_any_element());
                let lines = artists.into_iter().take(cut(Kind::Artists, 3)).enumerate();
                body.push(div().id("artists").children(lines.map(|(i, (name, picture))| Self::line(i, picture, name.clone(), "Artist".into(), Page::Artist(name), true, cx))).into_any_element());
            }
            if wants(Kind::Songs) && !self.songs.is_empty() {
                body.push(label("Songs").into_any_element());
                let songs = self.songs.clone();
                let run: Rc<dyn Fn(usize, &mut Window, &mut gpui::App)> = Rc::new(move |i, _, cx| super::play(songs.clone(), i, "search", cx));
                let best = (self.kind == Kind::All).then(|| self.songs[0].clone());
                let skip = usize::from(best.is_some());
                if let Some(song) = best {
                    let (run, here) = (run.clone(), self.core.player.read(cx).current.as_ref().is_some_and(|c| c.same(&song)));
                    let top = hover("best", move |part, _, cx| {
                        let t = theme(cx);
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(18.0))
                            .h(px(116.0))
                            .mx(px(4.0))
                            .mt(px(6.0))
                            .px(px(14.0))
                            .rounded(px(18.0))
                            .overflow_hidden()
                            .aim()
                            .bg(t.text.opacity(0.05))
                            .child(div().absolute().inset_0().opacity(0.4 + 0.25 * part).child(backdrop(song.cover(), 640.0, 116.0, 18.0, Paint::Haze)))
                            .child(div().relative().child(cover(song.cover(), 88.0).round(13.0)))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.text.opacity(0.65)).child("Best match"))
                                    .child(div().truncate().text_size(px(21.0)).line_height(px(29.0)).font_weight(FontWeight::BOLD).child(song.title.clone()))
                                    .child(div().truncate().text_size(px(14.0)).text_color(t.text.opacity(0.75)).child(song.artist.clone())),
                            )
                            .child(
                                div().relative().flex().flex_none().items_center().justify_center().size(px(52.0)).child(
                                    div().flex().items_center().justify_center().size(px(46.0 + 5.0 * part)).rounded_full().bg(t.accent).child(icon("play", 22.0).text_color(t.on_accent)),
                                ),
                            )
                    })
                    .click(move |_, window, cx| if here { core(cx).player.update(cx, |p, cx| p.toggle(cx)) } else { run(0, window, cx) });
                    body.insert(0, top.into_any_element());
                }
                let rows = self.songs.iter().take(cut(Kind::Songs, 8)).enumerate().skip(skip);
                body.push(div().id("found").children(rows.map(|(i, s)| row(i, s, Columns::default(), Origin::default(), run.clone(), cx)).collect::<Vec<_>>()).into_any_element());
                if self.kind == Kind::Songs && self.more {
                    body.push(div().flex().justify_center().py(px(10.0)).child(chip("more", "Load more", false, cx).on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))).into_any_element());
                }
            }
            let text = |v: &Value, key: &str| v[key].as_str().unwrap_or("").to_string();
            if wants(Kind::Albums) && !self.albums.is_empty() {
                body.push(label("Albums").into_any_element());
                let lines = self.albums.iter().take(cut(Kind::Albums, 4)).enumerate();
                body.push(div().id("albums").children(lines.map(|(i, a)| Self::line(i, text(a, "cover").into(), text(a, "title").into(), format!("{} · {}", text(a, "artist"), text(a, "year")).into(), Page::Album(a.clone()), false, cx))).into_any_element());
            }
            if wants(Kind::Playlists) && !self.playlists.is_empty() {
                body.push(label("Playlists").into_any_element());
                let lines = self.playlists.iter().take(cut(Kind::Playlists, 4)).enumerate();
                body.push(div().id("playlists").children(lines.map(|(i, p)| {
                    let (title, picture) = (SharedString::from(text(p, "title")), SharedString::from(text(p, "cover")));
                    let page = Page::Remote { title: title.clone(), cover: picture.clone(), target: format!("/api/playlist-import?url={}", net::enc(&text(p, "url"))) };
                    Self::line(i, picture, title, format!("{} · {} songs", text(p, "author"), p["trackCount"]).replace(" 1 songs", " 1 song").into(), page, false, cx)
                })).into_any_element());
            }
            if self.loading && self.songs.is_empty() && wants(Kind::Songs) {
                body.insert(0, div().flex().items_center().gap(px(10.0)).p(px(12.0)).text_color(t.muted).child(spinner(16.0, t.muted)).child("Searching songs…").into_any_element());
            }
            if body.is_empty() && !self.loading {
                body.push(note("search", "Nothing found", "Try other words or another source.", cx).into_any_element());
            }
        }
        let tall = (window.viewport_size().height - px(290.0)).max(px(160.0));
        let clear = cx.listener(|this, _, _, cx| {
            this.input.update(cx, |i, cx| i.set("", cx));
            this.search(0, cx);
        });
        if PHONE {
            let field = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.0))
                .mx(px(16.0))
                .h(px(52.0))
                .pl(px(18.0))
                .pr(px(10.0))
                .rounded_full()
                .bg(t.text.opacity(0.08))
                .text_size(px(16.0))
                .child(icon("search", 19.0).text_color(t.muted))
                .child(div().flex_1().min_w_0().child(self.input.clone()))
                .when(self.loading, |d| d.child(spinner(16.0, t.muted)))
                .when(searching, |d| d.child(icon_button("wipe", "close").size(36.0, 13.0).click(clear)));
            let kinds = div().id("kinds").flex().flex_none().gap(px(5.0)).px(px(16.0)).py(px(10.0)).overflow_x_scroll().children(KINDS.map(|(name, kind)| {
                                pill(name, name, self.kind == kind, cx).on_click(cx.listener(move |this, _, _, cx| {
                                    this.kind = kind;
                                    cx.notify();
                                }))
                            }));
            let sources = div().flex().flex_none().items_center().gap(px(6.0)).px(px(16.0)).pb(px(6.0)).children(PLATFORMS.map(|(id, name)| chip(id, name, self.platform == id, cx).on_click(cx.listener(move |this, _, _, cx| this.use_platform(id, cx)))));
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(field)
                .child(kinds)
                .child(sources)
                .child(div().id("results").flex_1().min_h_0().overflow_y_scroll().px(px(8.0)).pb(px(12.0)).children(body))
                .into_any_element();
        }
        div()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(660.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(13.0))
                    .px(px(20.0))
                    .h(px(56.0))
                    .rounded(px(18.0))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.text.opacity(0.1))
                    .shadow_lg()
                    .text_size(px(19.0))
                    .child(icon("search", 20.0).text_color(t.muted))
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .when(self.loading, |d| d.child(spinner(16.0, t.muted)))
                    .when(searching, |d| d.child(icon_button("wipe", "close").size(26.0, 12.0).click(clear)))
                    .child(div().px(px(6.0)).py(px(2.0)).rounded(px(5.0)).bg(t.active).text_size(px(10.5)).font_weight(FontWeight::BOLD).child("ESC")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .mt(px(8.0))
                    .rounded(px(18.0))
                    .border_1()
                    .border_color(t.text.opacity(0.07))
                    .overflow_hidden()
                    .bg(t.card)
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(14.0))
                            .pt(px(14.0))
                            .pb(px(6.0))
                            .children(KINDS.map(|(name, kind)| {
                                pill(name, name, self.kind == kind, cx).on_click(cx.listener(move |this, _, _, cx| {
                                    this.kind = kind;
                                    cx.notify();
                                }))
                            }))
                            .child(div().flex_1())
                            .children(PLATFORMS.map(|(id, name)| {
                                let on = self.platform == id;
                                let symbol = match id {
                                    "soundcloud" => "src-soundcloud",
                                    "youtube" => "src-youtube",
                                    _ => "src-ytmusic",
                                };
                                div()
                                    .id(id)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(29.0))
                                    .h(px(25.0))
                                    .rounded(px(7.0))
                                    .aim()
                                    .bg(if on { t.text } else { t.raised })
                                    .child(icon(symbol, 15.0).text_color(if on { t.window } else { t.text }))
                                    .tooltip(tip(name))
                                    .on_click(cx.listener(move |this, _, _, cx| this.use_platform(id, cx)))
                            })),
                    )
                    .child(div().id("results").overflow_y_scroll().max_h(tall).px(px(8.0)).pb(px(12.0)).children(body)),
            )
            .into_any_element()
    }
}
