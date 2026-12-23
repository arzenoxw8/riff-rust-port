use super::home::card;
use super::{Core, Page, ask_text, core, go, open_menu};
use crate::actions;
use crate::store::Playlist;
use crate::theme::theme;
use crate::widgets::{Look, button, choice, heading, icon, icon_button, note};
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
            .rounded(px(14.0))
            .bg(t.hover)
            .child(
                div()
                    .id("head")
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .cursor_pointer()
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

fn tile(symbol: &'static str, name: &'static str, detail: SharedString, pinned: bool, page: Page, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .id(name)
        .flex()
        .flex_none()
        .flex_col()
        .w(px(160.0))
        .p(px(8.0))
        .rounded(px(10.0))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(super::sidebar::badge(symbol, 143.0, cx))
        .child(div().mt(px(9.0)).truncate().text_size(px(16.5)).font_weight(gpui::FontWeight::MEDIUM).child(name))
        .child(div().flex().items_center().gap(px(4.0)).text_size(px(14.0)).text_color(t.text.opacity(0.75)).when(pinned, |d| d.child(icon("pin", 11.0).text_color(t.accent))).child(detail))
        .on_click(move |_, _, cx| go(page.clone(), cx))
        .into_any_element()
}

pub fn count(number: usize) -> SharedString {
    format!("{number} {}", if number == 1 { "song" } else { "songs" }).into()
}

impl Render for Library {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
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
            tiles.push(tile("heart-fill", "Liked songs", count(store.favorites.len()), true, Page::Favorites, cx));
            tiles.push(tile("folder-fill", "My files", format!("{files} files").into(), false, Page::Local, cx));
            if !store.albums.is_empty() {
                tiles.push(tile("disc", "Albums", format!("{} saved", store.albums.len()).into(), false, Page::Albums, cx));
            }
        }
        div().id("library-page").size_full().overflow_y_scroll().child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .pl(px(31.0))
                .pr(px(42.0))
                .py(px(23.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_1().text_size(px(32.0)).font_weight(gpui::FontWeight::BOLD).child(if self.albums { "Albums" } else { "Your Library" }))
                        .when(!self.albums, |d| {
                            d.child(button("link", "From a link").icon("link").click(|_, _, cx| actions::import_link(cx)))
                                .child(button("new", "Create playlist").icon("add").look(Look::Accent).click(|_, _, cx| new_playlist(cx)))
                        }),
                )
                .children(folders)
                .when(!tiles.is_empty() || !cards.is_empty(), |d| d.child(div().flex().flex_wrap().p(px(8.0)).rounded(px(12.0)).bg(t.text.opacity(0.045)).children(tiles).child(div().id("lists").flex().flex_wrap().children(cards))))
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
