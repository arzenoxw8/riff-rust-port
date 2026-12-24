use super::rows::{Origin, song_menu};
use super::{Core, Page, core, go, play};
use crate::motion::{ease, hover, rise};
use crate::pictures::{Paint, backdrop, cover};
use crate::theme::theme;
use crate::track::{Song, Track, clock};
use crate::widgets::{light, Aim, here, Look, PHONE, pressed, button, heading, icon, note};
use crate::{actions, files, net};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Easing, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription, TimedTransformation, Transformation, Window, black, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder, px, size, svg, white,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

const GAP: f32 = 18.0;

type Run = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Posters,
    Chart,
    Wide,
    Cards,
}

struct Shelf {
    style: Style,
    title: &'static str,
    target: &'static str,
    songs: Vec<Song>,
    done: bool,
}

pub struct Home {
    core: Core,
    shelves: Vec<Shelf>,
    mixes: Vec<Value>,
    slides: HashMap<&'static str, f32>,
    _watch: Vec<Subscription>,
}

struct Tune {
    song: Song,
    at: usize,
    here: bool,
    sounding: bool,
    run: Run,
}

impl Tune {
    fn new(songs: &[Song], at: usize, run: &Run, cx: &App) -> Self {
        let core = core(cx);
        let player = core.player.read(cx);
        let here = player.current.as_ref().is_some_and(|c| c.same(&songs[at]));
        Self { song: songs[at].clone(), at, here, sounding: here && player.playing, run: run.clone() }
    }

    fn touch(self, d: Div) -> Div {
        let (song, at) = (self.song, self.at);
        let held = song.clone();
        d.aim().child(pressed(move |spot, cx| song_menu(&held, &Origin::default(), at, spot, cx))).on_mouse_down(MouseButton::Right, move |event, _, cx| {
            cx.stop_propagation();
            song_menu(&song, &Origin::default(), at, event.position, cx)
        })
    }

    fn start(&self) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let (at, here, run) = (self.at, self.here, self.run.clone());
        move |_, window, cx| if here { core(cx).player.update(cx, |p, cx| p.toggle(cx)) } else { run(at, window, cx) }
    }
}

fn disc(size: f32, sounding: bool, part: f32, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(t.accent)
        .shadow_lg()
        .opacity(part)
        .top(px(10.0 * (1.0 - part)))
        .child(icon(if sounding { "pause" } else { "play" }, size * 0.48).text_color(t.on_accent))
}

fn wave(part: f32, color: Hsla, width: f32, height: f32) -> Div {
    let count = (width / 9.0).max(1.0) as usize;
    let bars = (0..count).map(|i| {
        let x = i as f32 / count as f32;
        let swell = ((x * 9.0).sin() * 0.5 + (x * 23.0).sin() * 0.3 + (x * 41.0).sin() * 0.2).abs();
        let shape = (x * std::f32::consts::PI).sin();
        let still = 0.1 + shape * 0.34 * (0.5 + swell * 0.9);
        let (low, high) = (0.08 + shape * 0.16, (0.12 + shape * 0.54 * (0.8 + swell * 0.7)).min(1.0));
        let tall = ((high * height / 4.0).ceil() * 4.0).max(4.0);
        let pose = |to: f32| Transformation::scale(size(1.0, (still + (to - still) * part) * height / tall));
        let period = Duration::from_millis(1100 + (i * 137 % 700) as u64);
        let beat = TimedTransformation::new(period).from(pose(low)).to(pose(high)).with_easing(Easing::EaseInOut).alternate().with_max_fps(30.0);
        let bar = svg().path(format!("bar/{tall}")).flex_none().w(px(4.0)).h(px(tall)).text_color(color.opacity((0.14 + 0.3 * part) * (0.4 + shape * 0.6)));
        if part == 0.0 || light() { bar.with_transformation(pose((low + high) / 2.0)) } else { bar.with_timed_transformation(beat) }
    });
    div().flex().items_center().justify_between().size_full().children(bars)
}

impl Home {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let shelf = |style, title, target| Shelf { style, title, target, songs: Vec::new(), done: false };
        let mut shelves = vec![shelf(Style::Chart, "Top chart", "/api/top-chart"), shelf(Style::Wide, "Trending now", "/api/trending"), shelf(Style::Cards, "Hot picks", "/api/hot")];
        if core.store.read(cx).history.len() >= 3 || !core.store.read(cx).favorites.is_empty() {
            shelves.insert(0, shelf(Style::Posters, "Made for you", "/api/vibe"));
        }
        let watch = vec![cx.observe(&core.player, |_, _, cx| cx.notify()), cx.observe(&core.store, |_, _, cx| cx.notify())];
        let mut home = Self { core, shelves, mixes: Vec::new(), slides: HashMap::new(), _watch: watch };
        home.load(cx);
        home
    }

    #[cfg(phone)]
    pub fn wake(&mut self, cx: &mut Context<Self>) {
        if self.shelves.iter().all(|s| s.done && s.songs.is_empty()) {
            self.load(cx);
        }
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

    fn strip(&self, title: &'static str, page: Option<Page>, count: usize, card: (f32, f32), room: f32, draw: impl Fn(usize, &App) -> AnyElement, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let step = card.0 + GAP;
        let most = (count as f32 * step - GAP - room).max(0.0);
        let goal = self.slides.get(title).copied().unwrap_or(0.0).clamp(0.0, most);
        let offset = if PHONE { goal } else { ease(SharedString::from(format!("{title} slide")), goal, 420, window, cx) };
        let jump = (room / step).floor().max(1.0) * step;
        let arrow = |name: &'static str, to: f32, off: bool| {
            div()
                .id(name)
                .flex()
                .items_center()
                .justify_center()
                .size(px(32.0))
                .rounded_full()
                .bg(t.text.opacity(if off { 0.03 } else { 0.08 }))
                .child(icon(name, 15.0).text_color(if off { t.faint.opacity(0.5) } else { t.text }))
                .when(!off, |d| {
                    d.aim().hover(|s| s.bg(t.text.opacity(0.16))).on_click(cx.listener(move |this, _, _, cx| {
                        this.slides.insert(title, to.clamp(0.0, most));
                        cx.notify();
                    }))
                })
        };
        let first = ((offset / step).floor().max(0.0)) as usize;
        let last = (((offset + room) / step).ceil() as usize).min(count);
        let arrows = (most > 0.0 && !PHONE).then(|| div().flex().gap(px(6.0)).child(arrow("left", goal - jump, goal <= 0.5)).child(arrow("right", goal + jump, goal >= most - 0.5)));
        let cards: Vec<_> = (first..last).map(|i| div().absolute().top_0().left(px(i as f32 * step - offset)).child(draw(i, cx))).collect();
        section(title, page, arrows, cx).child(
            div().id(title).relative().h(px(card.1)).w(px(room)).children(cards).on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                let by = match event.delta {
                    ScrollDelta::Pixels(by) => (f32::from(by.x), f32::from(by.y)),
                    ScrollDelta::Lines(by) => (by.x * 80.0, by.y * 80.0),
                };
                if by.0.abs() > by.1.abs() {
                    cx.stop_propagation();
                    let slide = this.slides.entry(title).or_default();
                    *slide = (*slide - by.0).clamp(0.0, most);
                    cx.notify();
                }
            })),
        )
    }

    fn shelf(&self, shelf: &Shelf, room: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let page = (shelf.target != "/api/vibe").then(|| Page::Remote { title: shelf.title.into(), cover: SharedString::default(), target: shelf.target.into() });
        let songs = Rc::new(shelf.songs.clone());
        let list = songs.clone();
        let run: Run = Rc::new(move |i, _, cx| play(list.to_vec(), i, "home", cx));
        if songs.is_empty() {
            let block = || div().flex_1().h(px(150.0)).rounded(px(16.0)).bg(t.text.opacity(0.04));
            return section(shelf.title, None, None, cx).child(div().flex().gap(px(GAP)).child(block()).child(block()).child(block()).child(block()));
        }
        let grid = |cols: usize, count: usize, gap: f32, draw: &dyn Fn(usize, f32) -> AnyElement| {
            let wide = ((room - gap * (cols - 1) as f32) / cols as f32).floor();
            div().flex().flex_wrap().gap(px(gap)).children((0..count).map(|i| draw(i, wide)))
        };
        match shelf.style {
            Style::Posters => self.strip(shelf.title, page, songs.len(), (212.0, 264.0), room, move |i, cx| poster(Tune::new(&songs, i, &run, cx)), window, cx),
            Style::Cards => self.strip(shelf.title, page, songs.len(), (164.0, 222.0), room, move |i, cx| song_card(Tune::new(&songs, i, &run, cx)), window, cx),
            Style::Chart => {
                let cols = if room > 1080.0 { 3 } else if room > 640.0 { 2 } else { 1 };
                let rows = 4;
                let draw = |i: usize, wide: f32| ranked(Tune::new(&songs, i % cols * rows + i / cols, &run, cx), wide);
                section(shelf.title, page, None, cx).child(grid(cols, if songs.len() >= cols * rows { cols * rows } else { 0 }, 8.0, &draw))
            }
            Style::Wide => {
                let cols = if room > 1000.0 { 3 } else if room > 560.0 { 2 } else { 1 };
                let draw = |i: usize, wide: f32| banner_card(Tune::new(&songs, i, &run, cx), wide);
                section(shelf.title, page, None, cx).child(grid(cols, songs.len().min(6) / cols * cols, 12.0, &draw))
            }
        }
    }

    fn hero(&self, room: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let player = self.core.player.read(cx);
        let on = player.context == "wave" && player.playing;
        let picture = player.current.as_ref().or(self.core.store.read(cx).history.first()).map(|s| s.cover()).unwrap_or_default();
        let name = self.core.store.read(cx).text("riff_user_nickname").trim().to_string();
        let hello = if name.is_empty() { "Welcome back".to_string() } else { format!("Welcome back, {name}") };
        let bare = picture.is_empty();
        hover("wave", move |part, _, _| {
            let left = (room * 0.4).max(400.0);
            let slim = room < 560.0;
            div()
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .w(px(room))
                .h(px(if slim { 156.0 } else { 208.0 }))
                .px(px(if slim { 22.0 } else { 34.0 }))
                .rounded(px(24.0))
                .overflow_hidden()
                .aim()
                .text_color(white())
                .bg(if bare { t.accent.opacity(0.35) } else { black() })
                .child(div().absolute().inset_0().opacity(0.85).child(backdrop(picture, room, if slim { 156.0 } else { 208.0 }, 24.0, Paint::Haze)))
                .child(div().absolute().inset_0().rounded(px(24.0)).bg(linear_gradient(90.0, linear_color_stop(black().opacity(0.62), 0.0), linear_color_stop(black().opacity(0.18), 1.0))))
                .when(!slim, |d| d.child(div().absolute().top(px(34.0)).bottom(px(34.0)).left(px(left)).right(px(120.0)).child(wave(part, white(), room - left - 120.0, 140.0))))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).text_color(white().opacity(0.72)).child(hello))
                        .child(heading("My Wave").text_size(px(if slim { 33.0 } else { 44.0 })).line_height(px(if slim { 44.0 } else { 58.0 })))
                        .child(div().text_size(px(15.0)).text_color(white().opacity(0.72)).child(if slim { "Endless music picked for you" } else { "Endless music picked from what you play and like" })),
                )
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(72.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(64.0 + 8.0 * part))
                                .rounded_full()
                                .bg(white())
                                .shadow_lg()
                                .child(icon(if on { "pause" } else { "play" }, 28.0 + 3.0 * part).text_color(black())),
                        ),
                )
        })
        .click(move |_, _, cx| if on { core(cx).player.update(cx, |p, cx| p.toggle(cx)) } else { actions::wave(cx) })
        .into_any_element()
    }

    fn quick(&self, room: f32, cx: &mut Context<Self>) -> Option<Div> {
        let cols = if room > 1000.0 { 4 } else if room > 640.0 { 3 } else { 2 };
        let store = self.core.store.read(cx);
        let recent = Rc::new(store.history.iter().take(12).cloned().collect::<Vec<_>>());
        let list = recent.clone();
        let run: Run = Rc::new(move |i, _, cx| play(list.to_vec(), i, "home", cx));
        let wide = ((room - 10.0 * (cols - 1) as f32) / cols as f32).floor();
        let mut tiles: Vec<AnyElement> = Vec::new();
        let list_tile = |id: usize, picture: AnyElement, name: SharedString, page: Page, songs: Vec<Song>| {
            quick_tile(id, picture, name, super::library::count(songs.len()), wide, false, false, move |_, _, cx| go(page.clone(), cx), (!songs.is_empty()).then(|| {
                Rc::new(move |_: usize, _: &mut Window, cx: &mut App| play(songs.clone(), 0, "playlist", cx)) as Run
            }))
        };
        if !store.favorites.is_empty() {
            tiles.push(list_tile(100, super::library::badge("heart-fill", 48.0, cx), "Liked songs".into(), Page::Favorites, store.favorites.clone()));
        }
        for (i, list) in store.playlists.iter().take(3).enumerate() {
            tiles.push(list_tile(101 + i, cover(list.cover(), 48.0).round(9.0).into_any_element(), list.name.clone().into(), Page::Playlist(list.id.clone()), list.tracks.clone()));
        }
        let left = (cols * 2usize).saturating_sub(tiles.len()).min(recent.len());
        for i in 0..left {
            let tune = Tune::new(&recent, i, &run, cx);
            let (here, sounding, play) = (tune.here, tune.sounding, run.clone());
            let act = move |_: &ClickEvent, window: &mut Window, cx: &mut App| if here { core(cx).player.update(cx, |p, cx| p.toggle(cx)) } else { play(i, window, cx) };
            tiles.push(quick_tile(i, cover(tune.song.cover(), 48.0).round(9.0).into_any_element(), tune.song.title.clone(), tune.song.artist.clone(), wide, here, sounding, act, None));
        }
        (!tiles.is_empty()).then(|| div().flex().flex_wrap().gap(px(10.0)).children(tiles))
    }
}

fn section(title: &'static str, page: Option<Page>, right: Option<Div>, cx: &App) -> Div {
    let t = theme(cx);
    div().flex().flex_col().gap(px(14.0)).child(
        div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(heading(title).text_size(px(22.0)))
            .child(div().flex_1())
            .when_some(page, |d, page| {
                d.child(
                    div().id((title, 0usize)).aim().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).hover(|s| s.text_color(t.text)).child("Show all").on_click(move |_, _, cx| go(page.clone(), cx)),
                )
            })
            .children(right),
    )
}

fn quick_tile(id: usize, picture: AnyElement, title: SharedString, detail: SharedString, wide: f32, here: bool, sounding: bool, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static, start: Option<Run>) -> AnyElement {
    let tile = hover((title.clone(), id), move |part, _, cx| {
        let t = theme(cx);
        let part = if sounding { 1.0 } else { part };
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .w(px(wide))
            .h(px(60.0))
            .pl(px(6.0))
            .pr(px(12.0))
            .rounded(px(15.0))
            .bg(t.text.opacity(0.06 + 0.07 * part + if here { 0.03 } else { 0.0 }))
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_size(px(14.5)).line_height(px(20.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().truncate().text_size(px(12.5)).line_height(px(17.0)).text_color(t.text.opacity(0.66)).child(detail)),
            )
            .when(part > 0.0, |d| {
                d.child(disc(34.0, sounding, part, cx).relative().flex_none().when_some(start, |d, start| {
                    d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_mouse_up(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        start(0, window, cx)
                    })
                }))
            })
    });
    div().id(("quick", id)).aim().child(tile).on_click(act).into_any_element()
}

fn words(title: SharedString, detail: SharedString, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .min_w_0()
        .child(div().truncate().text_size(px(14.5)).line_height(px(20.0)).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().truncate().text_size(px(13.0)).line_height(px(18.0)).text_color(t.text.opacity(0.66)).child(detail))
}

fn song_card(tune: Tune) -> AnyElement {
    let start = tune.start();
    hover(("card", tune.at), move |part, _, cx| {
        let part = if tune.sounding { 1.0 } else { part };
        let song = tune.song.clone();
        let sounding = tune.sounding;
        tune.touch(div())
            .w(px(164.0))
            .child(
                div()
                    .relative()
                    .size(px(164.0))
                    .top(px(-4.0 * part))
                    .rounded(px(14.0))
                    .shadow_lg()
                    .child(cover(song.cover(), 164.0).round(14.0))
                    .child(div().absolute().inset_0().rounded(px(14.0)).bg(black().opacity(0.28 * part)))
                    .child(div().absolute().right(px(10.0)).bottom(px(10.0)).child(disc(42.0, sounding, part, cx))),
            )
            .child(words(song.title.clone(), song.artist.clone(), cx).mt(px(10.0)))
    })
    .click(start)
    .into_any_element()
}

fn poster(tune: Tune) -> AnyElement {
    let start = tune.start();
    hover(("poster", tune.at), move |part, _, cx| {
        let part = if tune.sounding { 1.0 } else { part };
        let song = tune.song.clone();
        let sounding = tune.sounding;
        tune.touch(div())
            .relative()
            .w(px(212.0))
            .h(px(264.0))
            .rounded(px(18.0))
            .overflow_hidden()
            .text_color(white())
            .child(cover(song.cover(), 212.0).tall(264.0).round(18.0))
            .child(div().absolute().inset_0().rounded(px(18.0)).bg(linear_gradient(180.0, linear_color_stop(black().opacity(0.05 + 0.2 * part), 0.35), linear_color_stop(black().opacity(0.86), 1.0))))
            .child(div().absolute().right(px(14.0)).top(px(14.0)).child(disc(44.0, sounding, part, cx)))
            .child(
                div()
                    .absolute()
                    .left(px(16.0))
                    .right(px(16.0))
                    .bottom(px(14.0 + 5.0 * part))
                    .child(div().truncate().text_size(px(17.0)).line_height(px(23.0)).font_weight(FontWeight::BOLD).child(song.title.clone()))
                    .child(div().truncate().text_size(px(13.0)).line_height(px(18.0)).text_color(white().opacity(0.75)).child(song.artist.clone())),
            )
    })
    .click(start)
    .into_any_element()
}

fn ranked(tune: Tune, wide: f32) -> AnyElement {
    let start = tune.start();
    hover(("rank", tune.at), move |part, _, cx| {
        let t = theme(cx);
        let part = if tune.sounding { 1.0 } else { part };
        let song = tune.song.clone();
        let (sounding, here, at) = (tune.sounding, tune.here, tune.at);
        tune.touch(div())
            .flex()
            .items_center()
            .gap(px(12.0))
            .w(px(wide))
            .h(px(64.0))
            .pr(px(14.0))
            .rounded(px(12.0))
            .bg(t.text.opacity(0.07 * part + if here { 0.05 } else { 0.0 }))
            .child(heading((at + 1).to_string()).flex_none().w(px(44.0)).text_center().text_size(px(if at < 9 { 25.0 } else { 20.0 })).text_color(if at < 3 { t.accent } else { t.text.opacity(0.35) }))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(cover(song.cover(), 48.0).round(9.0))
                    .child(div().absolute().inset_0().rounded(px(9.0)).bg(black().opacity(0.5 * part)))
                    .child(div().absolute().inset_0().flex().items_center().justify_center().opacity(part).child(icon(if sounding { "pause" } else { "play" }, 20.0).text_color(white()))),
            )
            .child(words(song.title.clone(), song.artist.clone(), cx).flex_1())
            .child(div().flex_none().text_size(px(12.5)).text_color(t.muted).child(if song.duration > 0.0 { clock(song.duration) } else { String::new() }))
    })
    .click(start)
    .into_any_element()
}

fn banner_card(tune: Tune, wide: f32) -> AnyElement {
    let start = tune.start();
    hover(("wide", tune.at), move |part, _, cx| {
        let t = theme(cx);
        let part = if tune.sounding { 1.0 } else { part };
        let song = tune.song.clone();
        let sounding = tune.sounding;
        tune.touch(div())
            .relative()
            .flex()
            .items_center()
            .gap(px(14.0))
            .w(px(wide))
            .h(px(92.0))
            .pl(px(10.0))
            .pr(px(16.0))
            .rounded(px(16.0))
            .overflow_hidden()
            .bg(t.text.opacity(0.05))
            .child(div().absolute().inset_0().opacity(0.3 + 0.3 * part).child(backdrop(song.cover(), wide, 92.0, 16.0, Paint::Haze)))
            .child(div().relative().flex_none().left(px(2.0 * part)).child(cover(song.cover(), 72.0).round(11.0)))
            .child(words(song.title.clone(), song.artist.clone(), cx).relative().flex_1().left(px(4.0 * part)))
            .child(disc(38.0, sounding, part, cx).relative().flex_none())
    })
    .click(start)
    .into_any_element()
}

pub const CARD: f32 = 172.0;

pub fn card(id: usize, picture: SharedString, title: SharedString, detail: SharedString, page: Page, _: &App) -> AnyElement {
    let round = matches!(page, Page::Artist(_));
    let draw = hover(("page", id), move |part, _, cx| {
        let t = theme(cx);
        div()
            .w(px(CARD))
            .p(px(10.0))
            .rounded(px(16.0))
            .bg(t.text.opacity(0.07 * part))
            .child(div().relative().top(px(-3.0 * part)).child(cover(picture, CARD - 20.0).round(if round { CARD } else { 12.0 }).symbol(if round { "person" } else { "note" })))
            .child(words(title, detail, cx).mt(px(10.0)).when(round, |d| d.text_center()))
    });
    div().id(id).flex_none().aim().child(draw).on_click(move |_, _, cx| go(page.clone(), cx)).into_any_element()
}

fn mix_card(id: usize, picture: SharedString, title: SharedString, detail: SharedString, page: Page) -> AnyElement {
    let draw = hover(("mix", id), move |part, _, cx| {
        let t = theme(cx);
        div()
            .relative()
            .w(px(196.0))
            .child(div().absolute().top(px(-8.0 - 3.0 * part)).left(px(16.0)).right(px(16.0)).h(px(40.0)).rounded(px(14.0)).bg(t.text.opacity(0.08)))
            .child(div().absolute().top(px(-4.0 - 1.5 * part)).left(px(8.0)).right(px(8.0)).h(px(40.0)).rounded(px(14.0)).bg(t.text.opacity(0.14)))
            .child(div().relative().rounded(px(14.0)).shadow_lg().child(cover(picture, 196.0).round(14.0)).child(div().absolute().inset_0().rounded(px(14.0)).bg(black().opacity(0.25 * part))))
            .child(words(title, detail, cx).mt(px(10.0)))
    });
    div().id(("mix", id)).pt(px(10.0)).aim().child(draw).on_click(move |_, _, cx| go(page.clone(), cx)).into_any_element()
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let side = if PHONE { 16.0 } else { 28.0 };
        let room = super::shell::room(window, cx) - 2.0 * side;
        let t = theme(cx);
        let store = self.core.store.read(cx);
        let known = !store.history.is_empty() || !store.favorites.is_empty();
        let fresh = !known && store.playlists.is_empty() && !riff_core::paths::tutorial_done();
        let ready: Vec<usize> = (0..self.shelves.len()).filter(|i| !self.shelves[*i].done || !self.shelves[*i].songs.is_empty()).collect();
        let offline = ready.is_empty() && self.mixes.is_empty();
        let mut parts: Vec<AnyElement> = Vec::new();
        if fresh {
            let store = self.core.store.clone();
            parts.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .p(px(24.0))
                    .rounded(px(20.0))
                    .bg(t.text.opacity(0.06))
                    .child(heading("Welcome to Riff").text_size(px(26.0)))
                    .child(div().text_color(t.muted).child(if PHONE { "Search for any song, or bring your music along:" } else { "Press Ctrl K to search for any song, or bring your music along:" }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(button("w-link", "Playlist from a link").icon("link").click(|_, _, cx| actions::import_link(cx)))
                            .child(button("w-files", format!("Songs on {}", here())).icon("folder").click(|_, _, cx| files::add_music(true, cx)))
                            .child(button("w-account", "Riff account file").icon("user").click(|_, _, cx| files::import_account(cx)))
                            .child(button("w-done", "Got it").look(Look::Accent).click(move |_, _, cx| {
                                riff_core::paths::mark_tutorial_done();
                                store.update(cx, |_, cx| cx.notify());
                            })),
                    )
                    .into_any_element(),
            );
        }
        parts.push(self.hero(room, cx));
        parts.extend(self.quick(room, cx).map(IntoElement::into_any_element));
        if offline {
            parts.push(
                note("info", "Nothing could be loaded", "Check your internet connection. Your own library still works offline.", cx)
                    .child(button("again", "Try again").look(Look::Accent).click(cx.listener(|this, _, _, cx| this.load(cx))))
                    .into_any_element(),
            );
        }
        for i in ready {
            let shelf = self.shelf(&self.shelves[i], room, window, cx);
            parts.push(div().id(("shelf", i)).child(shelf).into_any_element());
        }
        if !self.mixes.is_empty() {
            let mixes = self.mixes.clone();
            let draw = move |i: usize, _: &App| {
                let text = |key: &str| SharedString::from(mixes[i][key].as_str().unwrap_or("").to_string());
                let id = mixes[i]["browseId"].as_str().or(mixes[i]["playlistId"].as_str()).unwrap_or("");
                let target = format!("/api/community-playlist-tracks?id={}", net::enc(id));
                mix_card(i, text("thumbnail"), text("title"), text("author"), Page::Remote { title: text("title"), cover: text("thumbnail"), target })
            };
            parts.push(self.strip("Community playlists", None, self.mixes.len(), (196.0, 262.0), room, draw, window, cx).into_any_element());
        }
        div().id("home-page").size_full().overflow_y_scroll().child(
            div()
                .flex()
                .flex_col()
                .gap(px(34.0))
                .px(px(side))
                .pt(px(14.0))
                .pb(px(34.0))
                .children(parts.into_iter().enumerate().map(|(i, part)| rise(("part", i), i, part))),
        )
    }
}
