use super::home::card;
use super::{Core, Page, ask_text, core, go, open_menu};
use crate::actions;
use crate::store::Playlist;
use crate::motion::{hover, rise};
use crate::theme::theme;
use crate::widgets::{Aim, PHONE, Look, button, choice, heading, icon, icon_button, note};
use gpui::{
    AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};

use serde_json::{Value, json};

pub struct Library {
    core: Core,
    albums: bool,
    _watch: Subscription,
}

impl Library {
    pub fn new(albums: bool, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let watch = cx.observe(&core.store, |_, _, cx| cx.notify());
        Self { core, albums, _watch: watch }
    }
}

impl Library {
    fn folder(&self, at: usize, folder: &Value, closed: bool, inside: Vec<AnyElement>, cx: &App) -> AnyElement {
        let t = theme(cx);
        let id = folder["id"].as_str().unwrap_or("").to_string();
        let name = folder["name"].as_str().unwrap_or("Folder").to_string();
        let size = inside.len();
        let (store, own) = (self.core.store.clone(), id.clone());
        let change = move |edit: &dyn Fn(&mut Vec<Value>, usize), cx: &mut App| {
            store.update(cx, |s, cx| {
                let mut folders = s.folders();
                if let Some(at) = folders.iter().position(|f| f["id"].as_str() == Some(&own)) {
                    edit(&mut folders, at);
                    s.save_folders(folders, cx);
                }
            })
        };
        let (toggle, old) = (change.clone(), name.clone());
        let menu = move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let (rename, remove, old) = (change.clone(), change.clone(), old.clone());
            let choices = vec![
                choice("edit", "Rename folder…", move |_, cx| {
                    let rename = rename.clone();
                    ask_text("Rename folder", old.clone(), "Rename", move |name, cx| rename(&|f, at| f[at]["name"] = json!(name), cx), cx)
                }),
                choice("trash", "Remove folder, keep playlists", move |_, cx| remove(&|f, at| drop(f.remove(at)), cx)),
            ];
            open_menu(event.position(), choices, cx);
        };
        div()
            .id(("folder", at))
            .flex()
            .flex_col()
            .rounded(px(18.0))
            .bg(t.text.opacity(0.05))
            .child(
                div()
                    .id("head")
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .aim()
                    .child(icon(if closed { "right" } else { "down" }, 16.0).text_color(t.muted))
                    .child(icon("folder", 18.0).text_color(t.accent))
                    .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(name))
                    .child(div().text_color(t.muted).text_size(px(12.5)).child(format!("{size}")))
                    .child(icon_button("folder-more", "more").size(28.0, 16.0).click(menu))
                    .on_click(move |_, _, cx| toggle(&|f, at| f[at]["collapsed"] = json!(!closed), cx)),
            )
            .when(!closed, |d| {
                d.child(if size == 0 {
                    div().px(px(18.0)).pb(px(14.0)).text_color(t.muted).child("Empty. Open a playlist and choose Move to folder.")
                } else {
                    div().flex().flex_wrap().px(px(6.0)).pb(px(6.0)).children(inside)
                })
            })
            .into_any_element()
    }
}

pub fn new_playlist(cx: &mut App) {
    let store = core(cx).store;
    ask_text("New playlist", "", "Create", move |name, cx| {
        let id = store.update(cx, |s, cx| s.create_playlist(&name, Vec::new(), Default::default(), cx));
        go(Page::Playlist(id), cx);
    }, cx)
}

fn tile(symbol: &'static str, name: &'static str, detail: SharedString, page: Page) -> AnyElement {
    let color: gpui::Hsla = gpui::rgb(match symbol {
        "heart-fill" => 0xf0527a,
        "folder-fill" => 0x4c8dff,
        _ => 0x2fb98a,
    })
    .into();
    let draw = hover((name, 0usize), move |part, _, cx| {
        let t = theme(cx);
        div()
            .relative()
            .flex()
            .flex_col()
            .justify_end()
            .h(px(if PHONE { 104.0 } else { 128.0 }))
            .p(px(18.0))
            .rounded(px(18.0))
            .overflow_hidden()
            .bg(t.card.blend(color.opacity(0.2 + 0.12 * part)))
            .child(div().absolute().right(px(16.0)).top(px(if PHONE { 14.0 } else { 20.0 } - 5.0 * part)).child(icon(symbol, if PHONE { 44.0 } else { 72.0 } + 6.0 * part).text_color(color.opacity(0.32 + 0.25 * part))))
            .child(heading(name).text_size(px(if PHONE { 16.0 } else { 19.0 })))
            .child(div().text_size(px(13.0)).text_color(t.text.opacity(0.7)).child(detail))
    });
    div().id(name).flex_1().min_w(px(if PHONE { 150.0 } else { 170.0 })).aim().child(draw).on_click(move |_, _, cx| go(page.clone(), cx)).into_any_element()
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

pub fn count(number: usize) -> SharedString {
    format!("{number} {}", if number == 1 { "song" } else { "songs" }).into()
}

impl Render for Library {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.core.store.read(cx);
        let mut folders: Vec<AnyElement> = Vec::new();
        let cards: Vec<_> = if self.albums {
            store
                .albums
                .iter()
                .enumerate()
                .map(|(i, album)| {
                    let text = |key: &str| SharedString::from(album[key].as_str().unwrap_or("").to_string());
                    card(i, text("cover"), text("title"), text("artist"), Page::Album(album.clone()), cx)
                })
                .collect()
        } else {
            let pins = store.pinned();
            let mut lists: Vec<_> = store.playlists.iter().enumerate().collect();
            lists.sort_by_key(|(_, p)| pins.iter().position(|id| *id == p.id).unwrap_or(usize::MAX));
            let show = |i: usize, p: &Playlist| card(i, p.cover(), p.name.clone().into(), count(p.tracks.len()), Page::Playlist(p.id.clone()), cx);
            for (at, folder) in store.folders().iter().enumerate() {
                let own: Vec<&str> = folder["playlistIds"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).collect();
                let (inside, rest): (Vec<_>, Vec<_>) = lists.into_iter().partition(|(_, p)| own.contains(&p.id.as_str()));
                lists = rest;
                let closed = folder["collapsed"] == true;
                let inside: Vec<_> = inside.into_iter().map(|(i, p)| show(i, p)).collect();
                folders.push(self.folder(at, folder, closed, inside, cx));
            }
            lists.into_iter().map(|(i, p)| show(i, p)).collect()
        };
        let empty = cards.is_empty() && folders.is_empty();
        let follows = if self.albums { Vec::new() } else { store.follows() };
        let mut tiles = Vec::new();
        if !self.albums {
            let files: usize = ["devsize_local_tracks", "devsize_local_files"].iter().map(|key| store.parsed(key).as_array().map_or(0, Vec::len)).sum();
            tiles.push(tile("heart-fill", "Liked songs", count(store.favorites.len()), Page::Favorites));
            #[cfg(phone)]
            {
                tiles.push(tile("download", "Downloads", count(crate::saved::list(store).len()), Page::Saved));
                tiles.push(tile("history", "History", count(store.history.len()), Page::History));
            }
            tiles.push(tile("folder-fill", "My files", format!("{files} files").into(), Page::Local));
            if !store.albums.is_empty() {
                tiles.push(tile("disc", "Albums", format!("{} saved", store.albums.len()).into(), Page::Albums));
            }
        }
        div().id("library-page").size_full().overflow_y_scroll().child(
            div()
                .flex()
                .flex_col()
                .gap(px(22.0))
                .px(px(if PHONE { 18.0 } else { 28.0 }))
                .py(px(if PHONE { 10.0 } else { 22.0 }))
                .when(!(PHONE && self.albums), |d| d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when(!PHONE, |d| d.child(heading(if self.albums { "Albums" } else { "Your Library" }).flex_1().text_size(px(32.0))))
                        .when(!self.albums, |d| {
                            d.child(button("link", "From a link").icon("link").click(|_, _, cx| actions::import_link(cx)))
                                .child(button("new", "Create playlist").icon("add").look(Look::Accent).click(|_, _, cx| new_playlist(cx)))
                        }),
                ))
                .children(folders)
                .when(!tiles.is_empty(), |d| d.child(rise("tiles", 0, div().flex().flex_wrap().gap(px(14.0)).children(tiles))))
                .when(!cards.is_empty() && !self.albums, |d| d.child(heading("Playlists").text_size(px(20.0))))
                .when(!cards.is_empty(), |d| d.child(rise("cards", 1, div().id("lists").flex().flex_wrap().gap(px(6.0)).mx(px(-10.0)).children(cards))))
                .when(!follows.is_empty(), |d| {
                    d.child(heading("Artists you follow").text_size(px(20.0))).child(div().id("follows").flex().flex_wrap().children(follows.iter().enumerate().map(|(i, artist)| {
                        let text = |key: &str| SharedString::from(artist[key].as_str().unwrap_or("").to_string());
                        card(i, text("avatar"), text("name"), "Artist".into(), Page::Artist(text("name")), cx)
                    })))
                })
                .when(empty, |d| {
                    d.child(if self.albums {
                        note("disc", "No saved albums yet", "Open an album and press the heart to keep it here.", cx)
                    } else {
                        div()
                    })
                }),
        )
    }
}
