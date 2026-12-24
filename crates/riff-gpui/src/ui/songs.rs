use super::rows::{Columns, Origin, ROW, playlist_menu, row};
use super::{Core, Page, ask_sure, ask_text, core, go, open_menu, toast};
use crate::input::{TextInput, Typed};
use crate::store::Store;
use crate::{actions, files};
use crate::net;
use crate::pictures::cover;
use crate::theme::theme;
use crate::track::{Song, Track};
use crate::widgets::{PHONE, cap, choice, heading, icon_button, note, play_button, spinner, tv};
use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Entity, IntoElement, ListAlignment, ListState, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder, list, px, uniform_list,
};
use serde_json::Value;
use std::rc::Rc;

const SLIM: f32 = 560.0;
const PHONE_TOP: f32 = if PHONE { 52.0 } else { 28.0 };

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Own,
    Title,
    Artist,
    Length,
}

pub struct Songs {
    core: Core,
    page: Page,
    all: Vec<Song>,
    shown: Vec<Song>,
    title: SharedString,
    detail: SharedString,
    picture: SharedString,
    loading: bool,
    order: Order,
    filter: Entity<TextInput>,
    finding: bool,
    scroll: ListState,
    _watch: Vec<Subscription>,
}

fn folder_menu(store: &Entity<Store>, playlist: &str, at: gpui::Point<gpui::Pixels>, cx: &mut gpui::App) {
    let folders = store.read(cx).folders();
    let (st, id) = (store.clone(), playlist.to_string());
    let mut choices = vec![choice("plus", "New folder…", move |_, cx| {
        let (st, id) = (st.clone(), id.clone());
        ask_text("New folder", "", "Create", move |name, cx| st.update(cx, |s, cx| s.create_folder(&name, Some(&id), cx)), cx)
    })];
    let mut inside = false;
    for folder in folders {
        let has = folder["playlistIds"].as_array().is_some_and(|l| l.iter().any(|i| i.as_str() == Some(playlist)));
        inside |= has;
        let (st, id, target) = (store.clone(), playlist.to_string(), folder["id"].as_str().unwrap_or("").to_string());
        let name = folder["name"].as_str().unwrap_or("Folder").to_string();
        choices.push(choice(if has { "check" } else { "folder" }, name, move |_, cx| st.update(cx, |s, cx| s.move_to_folder(&id, Some(&target), cx))));
    }
    if inside {
        let (st, id) = (store.clone(), playlist.to_string());
        choices.push(choice("close", "Take out of its folder", move |_, cx| st.update(cx, |s, cx| s.move_to_folder(&id, None, cx))));
    }
    cx.defer(move |cx| open_menu(at, choices, cx));
}

impl Songs {
    pub fn new(page: Page, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let filter = cx.new(|cx| TextInput::new("Filter songs", cx));
        let watch = vec![
            cx.observe(&core.store, |this, _, cx| {
                this.refresh(cx);
                cx.notify();
            }),
            cx.observe(&core.player, |this, _, cx| {
                if this.page == Page::Queue {
                    this.refresh(cx);
                }
                cx.notify();
            }),
            cx.subscribe(&filter, |this, _, _: &Typed, cx| {
                this.arrange(cx);
                cx.notify();
            }),
        ];
        let mut songs = Self {
            core,
            page,
            all: Vec::new(),
            shown: Vec::new(),
            title: SharedString::default(),
            detail: SharedString::default(),
            picture: SharedString::default(),
            loading: false,
            order: Order::Own,
            filter,
            finding: false,
            scroll: ListState::new(1, ListAlignment::Top, px(500.0)),
            _watch: watch,
        };
        songs.refresh(cx);
        songs.load(cx);
        songs
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let store = self.core.store.read(cx);
        let (title, songs): (SharedString, Vec<Song>) = match &self.page {
            Page::Favorites => ("Liked Songs".into(), store.favorites.clone()),
            Page::History => ("History".into(), store.history.clone()),
            #[cfg(phone)]
            Page::Saved => ("Downloads".into(), crate::saved::list(store)),
            Page::Queue => ("Queue".into(), self.core.player.read(cx).queue.clone()),
            Page::Playlist(id) => match store.playlist(id) {
                Some(p) => {
                    self.picture = p.cover();
                    (p.name.clone().into(), p.tracks.clone())
                }
                None => ("Deleted playlist".into(), Vec::new()),
            },
            _ => return,
        };
        self.title = title;
        if self.all.len() != songs.len() || !self.all.iter().zip(&songs).all(|(a, b)| std::sync::Arc::ptr_eq(a, b)) {
            self.all = songs;
            self.arrange(cx);
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let text = |album: &Value, key: &str| album[key].as_str().unwrap_or("").to_string();
        let target = match &self.page {
            Page::Local => {
                self.title = "My files".into();
                "/api/library".to_string()
            }
            Page::Remote { title, cover, target } => {
                (self.title, self.picture) = (title.clone(), cover.clone());
                target.clone()
            }
            Page::Album(album) => {
                (self.title, self.picture) = (text(album, "title").into(), text(album, "cover").into());
                self.detail = [text(album, "artist"), text(album, "year")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").into();
                let e = net::enc;
                format!("/api/albums/tracks?id={}&title={}&artist={}", e(&text(album, "id")), e(&text(album, "title")), e(&text(album, "artist")))
            }
            _ => return,
        };
        self.loading = true;
        cx.spawn(async move |this, cx| {
            let reply = net::get(target).await;
            let _ = this.update(cx, |this, cx| {
                let list = if reply.is_array() { &reply } else { &reply["tracks"] };
                this.all = Track::list(list);
                if this.page == Page::Local {
                    let store = this.core.store.read(cx);
                    let own = ["devsize_local_tracks", "devsize_local_files"].map(|key| Track::list(&store.parsed(key)));
                    for song in own.into_iter().flatten() {
                        if !this.all.iter().any(|s| s.id == song.id || (!song.url.is_empty() && s.url == song.url)) {
                            this.all.push(song);
                        }
                    }
                }
                this.loading = false;
                this.arrange(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let wanted = self.filter.read(cx).text().trim().to_lowercase();
        self.shown = self
            .all
            .iter()
            .filter(|t| wanted.is_empty() || t.title.to_lowercase().contains(&wanted) || t.artist.to_lowercase().contains(&wanted))
            .cloned()
            .collect();
        match self.order {
            Order::Own => {}
            Order::Title => self.shown.sort_by_cached_key(|t| t.title.to_lowercase()),
            Order::Artist => self.shown.sort_by_cached_key(|t| t.artist.to_lowercase()),
            Order::Length => self.shown.sort_by(|a, b| a.duration.total_cmp(&b.duration)),
        }
    }

    fn head(&self, room: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let total: f64 = self.all.iter().map(|s| s.duration).sum();
        let minutes = (total / 60.0).round() as u64;
        let length = if minutes >= 60 { format!("{} h {} min", minutes / 60, minutes % 60) } else { format!("{minutes} min") };
        let mut detail = format!("{}, {length}", super::library::count(self.all.len()));
        if !self.detail.is_empty() {
            detail = format!("{} • {detail}", self.detail);
        }
        let saved = if let Page::Album(album) = &self.page { Some((self.core.store.read(cx).is_saved_album(album["id"].as_str().unwrap_or("")), album.clone())) } else { None };
        let store = self.core.store.clone();
        let none = self.shown.is_empty();
        let picture = !self.picture.is_empty() || matches!(self.page, Page::Playlist(_));
        let symbol = match self.page {
            Page::Favorites => "heart-fill",
            Page::History => "history",
            Page::Queue => "queue",
            #[cfg(phone)]
            Page::Saved => "download",
            Page::Local => "folder-fill",
            _ => "note",
        };
        let glass = t.text.opacity(0.1);
        let slim = room < SLIM;
        let art = if room > 700.0 { 196.0 } else if slim { 176.0 } else { 140.0 };
        let kind = match &self.page {
            Page::Album(_) => "Album",
            Page::History | Page::Queue => "Your listening",
            Page::Local => if tv() { "On this TV" } else if PHONE { "On this phone" } else { "On this computer" },
            Page::Remote { .. } => "Collection",
            _ => "Playlist",
        };
        let tint = if self.picture.is_empty() && super::banners::busy(cx) {
            div()
        } else if self.picture.is_empty() {
            div().absolute().inset_0().rounded(px(12.0)).bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(t.accent.opacity(0.3), 0.0), gpui::linear_color_stop(t.accent.opacity(0.0), 1.0)))
        } else {
            div().absolute().inset_0().child(super::banners::header(self.picture.clone(), room, 430.0, cx))
        };
        let square = |button: crate::widgets::IconButton| div().flex_none().rounded_full().bg(glass).child(button.size(42.0, 18.0));
        let head = div()
                    .relative()
                    .flex()
                    .flex_none()
                    .map(|d| if slim { d.flex_col().items_center().gap(px(14.0)).px(px(18.0)).pt(px(PHONE_TOP)).pb(px(14.0)) } else { d.items_end().gap(px(26.0)).px(px(28.0)).pt(px(28.0)).pb(px(20.0)) })
                    .map(|d| if picture { d.child(div().flex_none().rounded(px(16.0)).shadow_2xl().child(cover(self.picture.clone(), art).round(16.0))) } else { d.child(super::library::badge(symbol, art, cx)) })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .map(|d| if slim { d.w_full().items_center() } else { d.flex_1().min_w_0() })
                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text.opacity(0.7)).child(kind))
                            .child(heading(self.title.clone()).max_w_full().truncate().text_size(px(if room > 700.0 { 40.0 } else { 28.0 })).line_height(px(if slim { 38.0 } else { 54.0 })))
                            .child(div().truncate().text_size(px(14.0)).text_color(t.text.opacity(0.7)).child(detail))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .when(slim, |d| d.w_full())
                                    .gap(px(if slim { 8.0 } else { 10.0 }))
                                    .mt(px(18.0))
                                    .child(
                                        play_button(false, false, 52.0, t.accent, t.on_accent).when(none, |d| d.opacity(0.4)).on_click(cx.listener(|this, _, _, cx| {
                                            if this.shown.is_empty() {
                                                return;
                                            }
                                            let (songs, context) = (this.shown.clone(), this.context());
                                            this.core.player.update(cx, |p, cx| p.play(songs, 0, context, cx));
                                        })),
                                    )
                                    .child(square(icon_button("shuffle", "shuffle").off(none).color(t.text).tip("Shuffle").click(cx.listener(|this, _, _, cx| {
                                        let (songs, context) = (this.shown.clone(), this.context());
                                        this.core.player.update(cx, |p, cx| p.play_shuffled(songs, context, cx));
                                    }))))
                                    .when_some(saved, |d, (saved, album)| {
                                        d.child(square(icon_button("save", if saved { "heart-fill" } else { "heart" }).color(t.text).tip("Save album").click(move |_, _, cx| {
                                            store.update(cx, |s, cx| s.toggle_album(&album, cx));
                                        })))
                                    })
                                    .when(self.page == Page::Local, |d| {
                                        d.child(square(icon_button("files", "plus").color(t.text).tip("Add files").click(|_, _, cx| files::add_music(false, cx))))
                                            .child(square(icon_button("folder", "folder").color(t.text).tip("Add folder").click(|_, _, cx| files::add_music(true, cx))))
                                    })
                                    .child(square(icon_button("menu", "dots").color(t.text).tip("More options").click(cx.listener(|this, e, _, cx| this.more_menu(e, cx)))))
                                    .child(div().flex_1())
                                    .when(self.finding && !slim, |d| d.child(div().w(px(170.0)).px(px(16.0)).py(px(10.0)).rounded_full().bg(glass).text_size(px(14.0)).child(self.filter.clone())))
                                    .child(square(icon_button("find", "search").color(t.text).tip("Search in this list").click(cx.listener(|this, _, window, cx| {
                                        this.finding = !this.finding;
                                        if this.finding {
                                            this.filter.update(cx, |i, cx| i.grab(window, cx));
                                        } else {
                                            this.filter.update(cx, |i, cx| i.set("", cx));
                                            this.arrange(cx);
                                        }
                                        cx.notify();
                                    }))))
                                    .child(square(icon_button("sort", "sort").color(if self.order != Order::Own { t.accent } else { t.text }).tip("Sort").click(cx.listener(|this, e, _, cx| this.sort_menu(e, cx))))),
                            ),
                    )
            .when(self.finding && slim, |d| d.child(div().w_full().px(px(18.0)).py(px(12.0)).rounded_full().bg(glass).text_size(px(15.0)).child(self.filter.clone())))
            .into_any_element();
        div()
            .relative()
            .flex_none()
            .child(div().absolute().top_0().left_0().right_0().h(px(430.0)).overflow_hidden().rounded_t(px(16.0)).child(tint))
            .child(head)
    }

    fn line(&self, i: usize, wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let columns = Columns {
            number: wide || !PHONE,
            album: wide && !matches!(self.page, Page::Album(_)),
            plays: false,
            date: wide && matches!(self.page, Page::Playlist(_) | Page::Favorites | Page::History),
        };
        let list = cx.entity().downgrade();
        let run: Rc<dyn Fn(usize, &mut Window, &mut gpui::App)> = Rc::new(move |i, _, cx| {
            let _ = list.update(cx, |this, cx| {
                let (songs, context, queue) = (this.shown.clone(), this.context(), this.origin().queue);
                this.core.player.update(cx, |p, cx| if queue { p.play_at(i, cx) } else { p.play(songs, i, context, cx) });
            });
        });
        div().h(px(ROW)).px(px(if PHONE { 8.0 } else { 18.0 })).child(row(i, &self.shown[i], columns, self.origin(), run, cx)).into_any_element()
    }

    fn state(&self, cx: &gpui::App) -> Option<AnyElement> {
        if self.loading {
            return Some(div().flex().justify_center().py(px(60.0)).child(spinner(26.0, theme(cx).muted)).into_any_element());
        }
        if !self.shown.is_empty() {
            return None;
        }
        let (title, text) = match () {
            _ if !self.all.is_empty() => ("No match", "Try another word in the filter."),
            _ if PHONE && self.page == Page::Local => ("No songs yet", "Press + to find music saved here."),
            _ => ("Nothing here yet", "Songs you add or play will show up here."),
        };
        Some(note("note", title, text, cx).into_any_element())
    }

    fn context(&self) -> &'static str {
        match self.page {
            Page::Favorites => "favorites",
            Page::History => "history",
            Page::Queue => "queue",
            Page::Local => "local",
            #[cfg(phone)]
            Page::Saved => "local",
            Page::Album(_) => "album",
            _ => "playlist",
        }
    }

    fn origin(&self) -> Origin {
        let plain = self.order == Order::Own && self.shown.len() == self.all.len();
        Origin {
            playlist: if let Page::Playlist(id) = &self.page { Some(id.clone()) } else { None },
            queue: self.page == Page::Queue && plain,
            history: self.page == Page::History,
        }
    }

    fn sort_menu(&mut self, event: &ClickEvent, cx: &mut Context<Self>) {
        let this = cx.entity();
        let choices = [("Original order", Order::Own), ("Title", Order::Title), ("Artist", Order::Artist), ("Length", Order::Length)]
            .into_iter()
            .map(|(name, order)| {
                let this = this.clone();
                choice(if self.order == order { "check" } else { "sort" }, name, move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.order = order;
                        this.arrange(cx);
                        cx.notify();
                    })
                })
            })
            .collect();
        let at = event.position();
        cx.defer(move |cx| open_menu(at, choices, cx));
    }

    fn more_menu(&mut self, event: &ClickEvent, cx: &mut Context<Self>) {
        let (store, player) = (self.core.store.clone(), self.core.player.clone());
        let at = event.position();
        let (all, p) = (self.all.clone(), player.clone());
        let mut choices = vec![choice("queue", "Add all to queue", move |_, cx| p.update(cx, |p, cx| p.enqueue(all.clone(), cx)))];
        let all = self.all.clone();
        choices.push(choice("add-list", "Add all to playlist…", move |_, cx| playlist_menu(all.clone(), at, cx)));
        let (all, name) = (self.all.clone(), self.title.clone());
        if self.all.iter().any(|s| !s.is_local()) {
            choices.push(choice("download", "Download all", move |_, cx| actions::download(all.clone(), &name, cx)));
        }
        match &self.page {
            Page::Playlist(id) => {
                let (st, pin) = (store.clone(), id.clone());
                let pinned = store.read(cx).pinned().contains(id);
                choices.push(choice("pin", if pinned { "Unpin" } else { "Pin to the top" }, move |_, cx| st.update(cx, |s, cx| s.toggle_pin(&pin, cx))));
                let (st, own) = (store.clone(), id.clone());
                choices.push(choice("folder", "Move to folder…", move |_, cx| folder_menu(&st, &own, at, cx)));
                let (id_a, id_b, name, st) = (id.clone(), id.clone(), self.title.clone(), store.clone());
                let old = name.clone();
                choices.push(choice("edit", "Rename…", move |_, cx| {
                    let (st, id) = (st.clone(), id_a.clone());
                    ask_text("Rename playlist", old.clone(), "Rename", move |name, cx| st.update(cx, |s, cx| s.edit_playlist(&id, cx, |p| p.name = name)), cx)
                }));
                choices.push(choice("trash", "Delete playlist…", move |_, cx| {
                    let (st, id) = (store.clone(), id_b.clone());
                    let detail = format!("“{name}” will be removed from your library. This can't be undone.");
                    ask_sure("Delete playlist?", detail, "Delete", move |cx| {
                        go(Page::Library, cx);
                        st.update(cx, |s, cx| s.delete_playlist(&id, cx));
                    }, cx)
                }));
            }
            Page::History => choices.push(choice("trash", "Clear history…", move |_, cx| {
                let st = store.clone();
                ask_sure("Clear history?", "All recently played songs will be forgotten. This can't be undone.", "Clear", move |cx| st.update(cx, |s, cx| s.forget_history(None, cx)), cx)
            })),
            Page::Queue => choices.push(choice("trash", "Clear queue", move |_, cx| player.update(cx, |p, cx| p.clear_queue(cx)))),
            Page::Album(_) | Page::Remote { .. } => {
                let (all, name) = (self.all.clone(), self.title.clone());
                choices.push(choice("library", "Save as playlist", move |_, cx| {
                    store.update(cx, |s, cx| s.create_playlist(&name, all.clone(), Default::default(), cx));
                    toast("Saved to Your Library", cx);
                }));
            }
            _ => {}
        }
        cx.defer(move |cx| open_menu(at, choices, cx));
    }
}

impl Render for Songs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = super::shell::room(window, cx);
        let wide = self.core.store.read(cx).flag("riff_sp_table_cols", true) && room > 800.0;
        let whole = div().relative().flex().flex_col().size_full().rounded(px(16.0)).overflow_hidden();
        if room < SLIM {
            let count = 1 + if self.loading { 1 } else { self.shown.len().max(1) };
            if self.scroll.item_count() != count {
                let at = self.scroll.logical_scroll_top();
                self.scroll.reset(count);
                self.scroll.scroll_to(at);
            }
            let draw = cx.processor(move |this, i: usize, _, cx| match i {
                0 => this.head(room, cx).into_any_element(),
                _ => this.state(cx).unwrap_or_else(|| if i <= this.shown.len() { this.line(i - 1, false, cx) } else { div().into_any_element() }),
            });
            let at = self.scroll.logical_scroll_top();
            let past = PHONE && (at.item_ix > 0 || f32::from(at.offset_in_item) > 230.0);
            return whole.child(list(self.scroll.clone(), draw).size_full()).when(past, |d| d.child(cap(self.title.clone(), window, cx)));
        }
        whole.child(self.head(room, cx)).map(|d| match self.state(cx) {
            Some(state) => d.child(state),
            None => d.child(
                uniform_list("songs", self.shown.len(), cx.processor(move |this, range: std::ops::Range<usize>, _, cx| range.map(|i| this.line(i, wide, cx)).collect::<Vec<_>>()))
                    .flex_1()
                    .pb(px(12.0)),
            ),
        })
    }
}
