use super::drawer::Kind;
use super::library::{count, new_playlist};
use super::{Core, Page, core, go, open_menu};
use crate::input::{TextInput, Typed};
use crate::pictures::cover;
use crate::theme::theme;
use crate::widgets::{choice, heading, icon, icon_button, tip};
use crate::{actions, files};
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq)]
enum Shelf {
    Playlists,
    Albums,
    Queue,
}

pub struct Sidebar {
    core: Core,
    shelf: Shelf,
    by_name: bool,
    search: Option<Entity<TextInput>>,
    typed: Option<Subscription>,
    pub page: Page,
    _watch: [Subscription; 2],
}

fn entry(id: usize, picture: AnyElement, title: SharedString, detail: SharedString, pinned: bool, on: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.0))
        .h(px(56.0))
        .px(px(8.0))
        .rounded(px(12.0))
        .cursor_pointer()
        .when(on, |d| d.bg(t.text.opacity(0.1)))
        .hover(|s| s.bg(t.text.opacity(0.07)))
        .child(picture)
        .child(
            div().flex_1().min_w_0().child(div().truncate().line_height(px(21.0)).text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).when(on, |d| d.text_color(t.text)).child(title)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(12.5))
                    .line_height(px(17.0))
                    .text_color(t.muted)
                    .when(pinned, |d| d.child(icon("pin", 11.0).text_color(t.accent)))
                    .child(div().truncate().child(detail)),
            ),
        )
}

pub fn badge(symbol: &'static str, size: f32, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px((size * 0.21).min(18.0)))
        .bg(t.raised.blend(t.accent.opacity(0.24)))
        .child(icon(symbol, size * 0.44).text_color(t.text))
        .into_any_element()
}

impl Sidebar {
    pub fn new(page: Page, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let watch = [cx.observe(&core.player, |_, _, cx| cx.notify()), cx.observe(&core.store, |_, _, cx| cx.notify())];
        Self { core, shelf: Shelf::Playlists, by_name: false, search: None, typed: None, page, _watch: watch }
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_none() {
            let input = cx.new(|cx| TextInput::new("Search in Your Library", cx));
            self.typed = Some(cx.subscribe(&input, |_, _, _: &Typed, cx| cx.notify()));
            input.update(cx, |i, cx| i.grab(window, cx));
            self.search = Some(input);
        }
        cx.notify();
    }

    fn create(&self, event: &ClickEvent, cx: &mut App) {
        let store = self.core.store.clone();
        let choices = vec![
            choice("note", "Playlist", |_, cx| new_playlist(cx)),
            choice("folder", "Folder", move |_, cx| {
                let store = store.clone();
                super::ask_text("New folder", "", "Create", move |name, cx| store.update(cx, |s, cx| s.create_folder(&name, None, cx)), cx)
            }),
            choice("link", "Import playlist", |_, cx| actions::import_link(cx)),
            choice("download", "Add music from this computer", |_, cx| files::add_music(true, cx)),
        ];
        open_menu(event.position(), choices, cx);
    }

    fn entries(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let store = self.core.store.read(cx);
        let wanted = self.search.as_ref().map(|s| s.read(cx).text().trim().to_lowercase()).unwrap_or_default();
        let fits = |name: &str| wanted.is_empty() || name.to_lowercase().contains(&wanted);
        let mut out = Vec::new();
        match self.shelf {
            Shelf::Playlists => {
                if fits("Liked songs") {
                    let row = entry(0, badge("heart-fill", 42.0, cx), "Liked songs".into(), count(store.favorites.len()), true, self.page == Page::Favorites, cx);
                    out.push(row.on_click(|_, _, cx| go(Page::Favorites, cx)).into_any_element());
                }
                let pins = store.pinned();
                let mut lists: Vec<_> = store.playlists.iter().filter(|p| fits(&p.name)).collect();
                if self.by_name {
                    lists.sort_by_cached_key(|p| p.name.to_lowercase());
                }
                lists.sort_by_key(|p| pins.iter().position(|id| *id == p.id).unwrap_or(usize::MAX));
                for (at, list) in lists.into_iter().enumerate() {
                    let page = Page::Playlist(list.id.clone());
                    let row = entry(at + 1, cover(list.cover(), 42.0).round(9.0).into_any_element(), list.name.clone().into(), count(list.tracks.len()), pins.contains(&list.id), self.page == page, cx);
                    out.push(row.on_click(move |_, _, cx| go(page.clone(), cx)).into_any_element());
                }
            }
            Shelf::Albums => {
                let text = |album: &Value, key: &str| SharedString::from(album[key].as_str().unwrap_or("").to_string());
                for (at, album) in store.albums.iter().enumerate().filter(|(_, a)| fits(a["title"].as_str().unwrap_or(""))) {
                    let page = Page::Album(album.clone());
                    let row = entry(at, cover(text(album, "cover"), 42.0).round(9.0).into_any_element(), text(album, "title"), text(album, "artist"), false, self.page == page, cx);
                    out.push(row.on_click(move |_, _, cx| go(page.clone(), cx)).into_any_element());
                }
            }
            Shelf::Queue => {
                let player = self.core.player.read(cx);
                for (at, song) in player.queue.iter().enumerate().skip(player.index()).filter(|(_, s)| fits(&s.title)).take(60) {
                    let row = entry(at, cover(song.cover(), 42.0).round(9.0).into_any_element(), song.title.clone(), song.artist.clone(), false, at == player.index(), cx);
                    out.push(row.on_click(move |_, _, cx| core(cx).player.update(cx, |p, cx| p.play_at(at, cx))).into_any_element());
                }
            }
        }
        out
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let entries = self.entries(cx);
        let none = entries.is_empty();
        let tabs = [(Shelf::Playlists, "note", "Playlists"), (Shelf::Albums, "disc", "Albums"), (Shelf::Queue, "queue", "Queue")];
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(60.0))
                    .pl(px(17.0))
                    .pr(px(12.0))
                    .child(crate::pictures::logo(32.0))
                    .child(heading("Riff").flex_1().text_size(px(20.0)))
                    .child(icon_button("collapse", "collapse").size(32.0, 17.0).tip("Close the sidebar").click(|_, _, cx| super::shell(cx, |s, cx| s.toggle_sidebar(cx)))),
            )
            .child(div().flex().flex_none().flex_col().gap(px(2.0)).px(px(10.0)).children([("home", "Home", Page::Home), ("library", "Your Library", Page::Library)].map(|(symbol, name, page)| {
                let on = self.page == page;
                div()
                    .id(name)
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(13.0))
                    .h(px(42.0))
                    .px(px(13.0))
                    .rounded(px(12.0))
                    .cursor_pointer()
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .map(|d| if on { d.bg(t.text.opacity(0.1)).child(div().absolute().left(px(-10.0)).w(px(4.0)).h(px(18.0)).rounded_r(px(4.0)).bg(t.accent)) } else { d.text_color(t.text.opacity(0.7)).hover(|s| s.bg(t.text.opacity(0.06))) })
                    .child(icon(symbol, 18.0).text_color(if on { t.text } else { t.text.opacity(0.7) }))
                    .child(name)
                    .on_click(move |_, _, cx| go(page.clone(), cx))
            })))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(46.0))
                    .mt(px(8.0))
                    .pl(px(18.0))
                    .pr(px(14.0))
                    .child(div().flex_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child("Collection"))
                    .child(
                        div()
                            .id("create")
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .h(px(27.0))
                            .px(px(11.0))
                            .rounded_full()
                            .bg(t.text.opacity(0.08))
                            .cursor_pointer()
                            .hover(|s| s.bg(t.text.opacity(0.14)))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(icon("create", 13.0).text_color(t.text))
                            .child("Create")
                            .on_click(cx.listener(|this, event, _, cx| this.create(event, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(32.0))
                    .px(px(10.0))
                    .child(icon_button("find", "search").size(30.0, 18.0).on(self.search.is_some()).tip("Search in Your Library").click(cx.listener(|this, _, window, cx| this.find(window, cx))))
                    .map(|d| match &self.search {
                        Some(search) => d.child(div().flex_1().min_w_0().px(px(9.0)).py(px(5.0)).rounded(px(8.0)).bg(t.card).text_size(px(13.5)).child(search.clone())),
                        None => d
                            .child(div().flex().items_center().h(px(28.0)).p(px(2.0)).rounded(px(9.0)).bg(t.text.opacity(0.06)).children(tabs.map(|(shelf, symbol, name)| {
                                div()
                                    .id(name)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(34.0))
                                    .h_full()
                                    .rounded(px(7.0))
                                    .cursor_pointer()
                                    .when(self.shelf == shelf, |d| d.bg(t.active))
                                    .child(icon(symbol, 15.0).text_color(if self.shelf == shelf { t.text } else { t.muted }))
                                    .tooltip(tip(name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.shelf = shelf;
                                        cx.notify();
                                    }))
                            })))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("order")
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .cursor_pointer()
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .child(if self.by_name { "Name" } else { "Custom" })
                                    .child(icon("sort", 13.0).text_color(t.muted))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.by_name = !this.by_name;
                                        cx.notify();
                                    })),
                            ),
                    }),
            )
            .child(
                div().id("shelf").flex().flex_col().flex_1().min_h_0().mt(px(5.0)).px(px(11.0)).overflow_y_scroll().children(entries).when(none, |d| {
                    d.child(div().py(px(30.0)).text_center().text_color(t.muted).child("Nothing here yet"))
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_around()
                    .h(px(46.0))
                    .px(px(12.0))
                    .child(icon_button("settings", "settings").size(38.0, 19.0).color(t.text).tip("Settings").click(|_, _, cx| go(Page::Settings, cx)))
                    .child(icon_button("presets", "presets").size(38.0, 19.0).color(t.text).tip("Audio presets").click(|_, _, cx| super::shell(cx, |s, cx| s.toggle_drawer(Kind::Presets, cx))))
                    .child(icon_button("new-list", "new-list").size(38.0, 19.0).color(t.text).tip("Create playlist").click(|_, _, cx| new_playlist(cx))),
            )
    }
}
