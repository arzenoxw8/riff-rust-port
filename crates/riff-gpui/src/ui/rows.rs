use super::{Page, ask_text, core, go, open_menu, toast};
use crate::actions;
use crate::pictures::cover;
use crate::store::now;
use crate::theme::theme;
use crate::track::{Song, clock, grouped};
use crate::player::Sleep;
use crate::widgets::{Aim, Choice, PHONE, choice, icon, icon_button, pressed};
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use serde_json::Value;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const ROW: f32 = 60.0;

#[derive(Clone, Default)]
pub struct Origin {
    pub playlist: Option<String>,
    pub queue: bool,
    pub history: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Columns {
    pub number: bool,
    pub album: bool,
    pub plays: bool,
    pub date: bool,
}

pub fn artist_links(id: impl Into<ElementId>, song: &Song, cx: &App) -> AnyElement {
    let t = theme(cx);
    let artist: SharedString = song.artists().into_iter().next().unwrap_or_default().into();
    div()
        .id(id)
        .truncate()
        .text_size(px(13.0))
        .line_height(px(18.0))
        .text_color(t.text.opacity(0.62))
        .aim()
        .hover(|s| s.text_color(t.text))
        .child(song.artist.clone())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            if !artist.is_empty() {
                go(Page::Artist(artist.clone()), cx);
            }
        })
        .into_any_element()
}

pub fn explicit(cx: &App) -> Div {
    let t = theme(cx);
    div().flex().flex_none().items_center().justify_center().size(px(15.0)).rounded(px(3.0)).bg(t.active).text_size(px(9.0)).font_weight(FontWeight::BOLD).text_color(t.text).child("E")
}

pub fn ago(ms: f64) -> String {
    let days = (now() as f64 - ms).max(0.0) / 86_400_000.0;
    match days {
        d if d < 1.0 / 24.0 => "Just now".into(),
        d if d < 1.0 => format!("{}h ago", (d * 24.0) as u32),
        d if d < 30.0 => format!("{}d ago", d as u32),
        d if d < 365.0 => format!("{}mo ago", (d / 30.0) as u32),
        d => format!("{}y ago", (d / 365.0) as u32),
    }
}

pub fn row(index: usize, song: &Song, columns: Columns, origin: Origin, run: Rc<dyn Fn(usize, &mut Window, &mut App)>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    let core = core(cx);
    let player = core.player.read(cx);
    let here = if origin.queue { player.index == index } else { player.current.as_ref().is_some_and(|c| c.same(song)) };
    let sounding = here && player.playing;
    let (menu_song, menu_origin) = (song.clone(), origin.clone());
    let (more_song, more_origin) = (song.clone(), origin.clone());
    let (held_song, held_origin) = (song.clone(), origin.clone());
    let cell = |width: f32, text: String| div().flex_none().w(px(width)).text_size(px(13.0)).text_color(t.muted).text_right().child(text);
    let added = song.extra.get(if origin.history { "playedAt" } else { "addedAt" }).and_then(Value::as_f64);
    div()
        .id(index)
        .flex()
        .items_center()
        .group("row")
        .gap(px(13.0))
        .h(px(ROW - 2.0))
        .px(px(10.0))
        .rounded(px(12.0))
        .aim()
        .relative()
        .child(pressed(move |at, cx| song_menu(&held_song, &held_origin, index, at, cx)))
        .when(here, |d| d.bg(t.text.opacity(0.09)))
        .hover(|s| s.bg(t.text.opacity(0.07)))
        .when(columns.number, |d| {
            d.child(div().flex_none().flex().justify_center().w(px(26.0)).text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(t.muted).map(|d| {
                if here { d.child(icon(if sounding { "chart" } else { "pause" }, 16.0).text_color(t.accent)) } else { d.child((index + 1).to_string()) }
            }))
        })
        .child(
            div()
                .relative()
                .flex_none()
                .child(cover(song.cover(), 42.0).round(9.0))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(9.0))
                        .bg(gpui::black().opacity(0.52))
                        .opacity(0.0)
                        .group_hover("row", |s| s.opacity(1.0))
                        .child(icon(if sounding { "pause" } else { "play" }, 18.0).text_color(gpui::white())),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(15.0))
                        .line_height(px(21.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(here, |d| d.text_color(t.accent))
                        .child(song.title.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .when(song.explicit, |d| {
                            d.child(explicit(cx))
                        })
                        .child(artist_links("artist", song, cx)),
                ),
        )
        .when(columns.album, |d| d.child(div().w(px(190.0)).flex_none().truncate().text_size(px(13.0)).text_color(t.muted).child(song.album.clone())))
        .when(columns.plays, |d| {
            let plays = ["playCount", "listeners"].iter().find_map(|k| song.extra.get(*k)?.as_u64()).filter(|n| *n > 0);
            d.child(cell(110.0, plays.map(grouped).unwrap_or_default()))
        })
        .when(columns.date, |d| d.child(cell(80.0, added.map(ago).unwrap_or_default())))
        .child(cell(46.0, if song.duration > 0.0 { clock(song.duration) } else { String::new() }).text_size(px(13.0)))
        .child(icon_button("more", if PHONE { "more" } else { "more-up" }).size(if PHONE { 40.0 } else { 24.0 }, if PHONE { 18.0 } else { 15.0 }).click(move |event: &ClickEvent, _, cx| {
            song_menu(&more_song, &more_origin, index, event.position(), cx)
        }))
        .on_mouse_down(MouseButton::Right, move |event, _, cx| {
            cx.stop_propagation();
            song_menu(&menu_song, &menu_origin, index, event.position, cx)
        })
        .on_click(move |_, window, cx| if here { super::core(cx).player.update(cx, |p, cx| p.toggle(cx)) } else { run(index, window, cx) })
}

pub fn like(song: &Song, cx: &mut App) {
    let added = core(cx).store.update(cx, |s, cx| s.toggle_favorite(song, cx));
    toast(if added { "Added to Liked songs" } else { "Removed from Liked songs" }, cx);
}

pub fn song_menu(song: &Song, origin: &Origin, index: usize, at: Point<Pixels>, cx: &mut App) {
    let core = core(cx);
    let liked = core.store.read(cx).is_favorite(song);
    let player = core.player.clone();
    let with = |act: fn(&mut crate::player::Player, Song, &mut gpui::Context<crate::player::Player>)| {
        let (player, song) = (player.clone(), song.clone());
        move |_: &mut Window, cx: &mut App| player.update(cx, |p, cx| act(p, song.clone(), cx))
    };
    let mut choices: Vec<Choice> = vec![
        choice("play-next", "Play next", with(|p, s, cx| p.play_next(s, cx))),
        choice("queue", "Add to queue", with(|p, s, cx| p.enqueue(vec![s], cx))),
        choice("radio", "Start radio", with(|p, s, cx| p.start_radio(s, cx))),
    ];
    let s = song.clone();
    choices.push(choice(if liked { "heart-fill" } else { "heart" }, if liked { "Remove from Liked songs" } else { "Add to Liked songs" }, move |_, cx| like(&s, cx)));
    let s = song.clone();
    choices.push(choice("add-list", "Add to playlist…", move |_, cx| playlist_menu(vec![s.clone()], at, cx)));
    if let Some(id) = origin.playlist.clone() {
        let (store, s) = (core.store.clone(), song.clone());
        choices.push(choice("trash", "Remove from this playlist", move |_, cx| {
            store.update(cx, |st, cx| st.edit_playlist(&id, cx, |p| p.tracks.retain(|t| !t.same(&s))))
        }));
    }
    if origin.queue {
        let last = core.player.read(cx).queue.len().saturating_sub(1);
        for (symbol, label, to) in [("up", "Move up", index.checked_sub(1)), ("down", "Move down", Some(index + 1).filter(|i| *i <= last))] {
            let Some(to) = to else { continue };
            let player = core.player.clone();
            choices.push(choice(symbol, label, move |_, cx| player.update(cx, |p, cx| p.move_song(index, to, cx))));
        }
        let player = core.player.clone();
        choices.push(choice("trash", "Remove from queue", move |_, cx| player.update(cx, |p, cx| p.remove(index, cx))));
    }
    if origin.history {
        let (store, s) = (core.store.clone(), song.clone());
        choices.push(choice("trash", "Remove from history", move |_, cx| store.update(cx, |st, cx| st.forget_history(Some(&s), cx))));
    }
    if actions::is_kept(song, cx) {
        let s = song.clone();
        choices.push(choice("trash", "Remove download", move |_, cx| actions::discard(&s, cx)));
    } else if !song.is_local() {
        let s = song.clone();
        choices.push(choice("download", "Download", move |_, cx| actions::download(vec![s.clone()], "", cx)));
    } else if !song.url.is_empty() {
        let (store, s) = (core.store.clone(), song.clone());
        choices.push(choice("trash", "Remove from My files", move |_, cx| store.update(cx, |st, cx| st.forget_local(&s, cx))));
    }
    let s = song.clone();
    choices.push(choice("edit", "Rename or trim…", move |_, cx| edit_menu(&s, at, cx)));
    if let Some(artist) = song.artists().into_iter().next() {
        let name: SharedString = artist.clone().into();
        choices.push(choice("user", "Go to artist", move |_, cx| go(Page::Artist(name.clone()), cx)));
        let (store, s) = (core.store.clone(), song.clone());
        choices.push(choice("close", "Don't play this song", move |_, cx| {
            store.update(cx, |st, cx| st.block_song(&s, cx));
            toast("This song will be skipped", cx);
        }));
        let store = core.store.clone();
        choices.push(choice("close", format!("Don't play {artist}"), move |_, cx| {
            store.update(cx, |s, cx| s.block_artist(&artist, cx));
            toast(format!("{artist} will be skipped"), cx);
        }));
    }
    if song.url.starts_with("http") {
        let url = song.url.to_string();
        choices.push(choice("link", "Copy link", move |_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
            toast("Link copied", cx);
        }));
    }
    open_menu(at, choices, cx);
}

fn seconds(text: &str) -> Option<f64> {
    let mut total = 0.0;
    for part in text.trim().split(':') {
        total = total * 60.0 + part.trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0)?;
    }
    Some(total)
}

fn trim_of(text: &str, length: f64) -> Option<(f64, Option<f64>)> {
    let (start, end) = text.split_once('-')?;
    let start = if start.trim().is_empty() { 0.0 } else { seconds(start)? };
    let end = if end.trim().is_empty() { None } else { Some(seconds(end)?) };
    let last = if length > 0.0 { length } else { f64::MAX };
    let end = end.filter(|e| *e < last);
    (start < end.unwrap_or(last)).then_some((start, end))
}

fn edit_menu(song: &Song, at: Point<Pixels>, cx: &mut App) {
    let store = core(cx).store;
    let (start, end) = store.read(cx).trim(song);
    let mut choices = Vec::new();
    for (label, title, old) in [("Change title…", true, song.title.clone()), ("Change artist…", false, song.artist.clone())] {
        let (store, song) = (store.clone(), song.clone());
        choices.push(choice("edit", label, move |_, cx| {
            let (store, song) = (store.clone(), song.clone());
            ask_text(label.trim_end_matches('…'), old.clone(), "Save", move |text, cx| {
                let (new_title, new_artist) = if title { (Some(text.as_str()), None) } else { (None, Some(text.as_str())) };
                store.update(cx, |s, cx| s.rename(&song, new_title, new_artist, cx));
                toast("Saved", cx);
            }, cx);
        }));
    }
    let now = format!("{} - {}", clock(start), clock(end.unwrap_or(song.duration)));
    let (st, s) = (store.clone(), song.clone());
    choices.push(choice("clock", "Trim start and end…", move |_, cx| {
        let (st, s) = (st.clone(), s.clone());
        ask_text("Play only from - to", now.clone(), "Trim", move |text, cx| match trim_of(&text, s.duration) {
            Some((start, end)) => {
                st.update(cx, |st, cx| st.set_trim(&s, start, end, cx));
                toast("Used the next time this song starts", cx);
            }
            None => toast("Write it like 0:12 - 3:05", cx),
        }, cx);
    }));
    if start > 0.0 || end.is_some() {
        let (st, s) = (store, song.clone());
        choices.push(choice("repeat", "Remove the trim", move |_, cx| st.update(cx, |st, cx| st.set_trim(&s, 0.0, None, cx))));
    }
    cx.defer(move |cx| open_menu(at, choices, cx));
}

pub fn playlist_menu(songs: Vec<Song>, at: Point<Pixels>, cx: &mut App) {
    let store = core(cx).store;
    let mut choices = vec![];
    let (st, s) = (store.clone(), songs.clone());
    choices.push(choice("plus", "New playlist…", move |_, cx| {
        let (st, s) = (st.clone(), s.clone());
        ask_text("New playlist", "", "Create", move |name, cx| {
            st.update(cx, |st, cx| st.create_playlist(&name, s.clone(), Default::default(), cx));
            toast(format!("Added to {name}"), cx);
        }, cx);
    }));
    for playlist in &store.read(cx).playlists {
        let (id, name, st, s) = (playlist.id.clone(), playlist.name.clone(), store.clone(), songs.clone());
        choices.push(choice("queue", name.clone(), move |_, cx| {
            let added = st.update(cx, |st, cx| s.iter().filter(|t| st.add_to_playlist(&id, t, cx)).count());
            toast(if added > 0 { format!("Added to {name}") } else { format!("Already in {name}") }, cx);
        }));
    }
    open_menu(at, choices, cx);
}

pub fn sleep_menu(at: Point<Pixels>, cx: &mut App) {
    let set = |sleep: fn() -> Option<Sleep>| move |_: &mut Window, cx: &mut App| core(cx).player.update(cx, |p, cx| p.sleep_in(sleep(), cx));
    fn after(minutes: u64) -> Option<Sleep> {
        Some(Sleep::At(Instant::now() + Duration::from_secs(minutes * 60)))
    }
    let mut choices = vec![
        choice("clock", "15 minutes", set(|| after(15))),
        choice("clock", "30 minutes", set(|| after(30))),
        choice("clock", "45 minutes", set(|| after(45))),
        choice("clock", "60 minutes", set(|| after(60))),
        choice("clock", "90 minutes", set(|| after(90))),
        choice("note", "When this song ends", set(|| Some(Sleep::SongEnd))),
    ];
    if let Some(Sleep::At(end)) = core(cx).player.read(cx).sleep {
        choices.push(choice("plus", "Add 5 minutes", move |_, cx| core(cx).player.update(cx, |p, cx| p.sleep_in(Some(Sleep::At(end + Duration::from_secs(300))), cx))));
    }
    if let Some(label) = core(cx).player.read(cx).sleep_label() {
        choices.push(choice("close", format!("Turn off ({label})"), set(|| None)));
    }
    open_menu(at, choices, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_are_read_and_checked() {
        assert_eq!(trim_of("0:12 - 3:05", 200.0), Some((12.0, Some(185.0))));
        assert_eq!(trim_of("0:00 - 3:20", 200.0), Some((0.0, None)));
        assert_eq!(trim_of("5 -", 0.0), Some((5.0, None)));
        for bad in ["", "abc - 1", "0:50 - 0:10", "4:00 - ", "-5 - 9"] {
            assert_eq!(trim_of(bad, 200.0), None, "{bad}");
        }
    }
}
