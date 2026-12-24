#[path = "../../crates/riff-gpui/src/ui/addons.rs"]
mod addons;
#[path = "../../crates/riff-gpui/src/ui/artist.rs"]
pub mod artist;
#[path = "../../crates/riff-gpui/src/ui/banners.rs"]
pub mod banners;
#[path = "../../crates/riff-gpui/src/ui/drawer.rs"]
pub mod drawer;
#[path = "../../crates/riff-gpui/src/ui/equalizer.rs"]
mod equalizer;
#[path = "../../crates/riff-gpui/src/ui/graph.rs"]
mod graph;
#[path = "../../crates/riff-gpui/src/ui/home.rs"]
pub mod home;
#[path = "../../crates/riff-gpui/src/ui/library.rs"]
pub mod library;
#[path = "../../crates/riff-gpui/src/ui/panels.rs"]
pub mod panels;
#[path = "../../crates/riff-gpui/src/ui/rows.rs"]
pub mod rows;
#[path = "../../crates/riff-gpui/src/ui/search.rs"]
pub mod search;
#[path = "../../crates/riff-gpui/src/ui/settings.rs"]
pub mod settings;
#[path = "../../crates/riff-gpui/src/ui/side.rs"]
pub mod side;
#[path = "../../crates/riff-gpui/src/ui/songs.rs"]
pub mod songs;
#[path = "../../crates/riff-gpui/src/ui/visual.rs"]
pub mod visual;

pub mod shell {
    pub const SIDE: f32 = 420.0;

    pub fn room(window: &gpui::Window, _: &gpui::App) -> f32 {
        let width: f32 = window.viewport_size().width.into();
        if crate::remote::on() { width - crate::remote::RAIL } else { width }
    }
}

pub use settings::refresh_theme;

use crate::phone::Phone;
use crate::player::Player;
use crate::store::Store;
use crate::track::Song;
use crate::widgets::Choice;
use gpui::{App, Context, Entity, Global, Pixels, Point, SharedString, WeakEntity};
use serde_json::Value;
use std::rc::Rc;

#[derive(Clone)]
pub struct Core {
    pub player: Entity<Player>,
    pub store: Entity<Store>,
}

impl Global for Core {}

pub fn core(cx: &App) -> Core {
    cx.global::<Core>().clone()
}

pub struct Ui(pub WeakEntity<Phone>);

impl Global for Ui {}

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Library,
    Queue,
    History,
    Favorites,
    Albums,
    Local,
    Saved,
    Playlist(String),
    Album(Value),
    Remote { title: SharedString, cover: SharedString, target: String },
    Artist(SharedString),
    Settings,
}

pub fn shell(cx: &mut App, act: impl FnOnce(&mut Phone, &mut Context<Phone>)) {
    if let Some(phone) = cx.try_global::<Ui>().and_then(|ui| ui.0.upgrade()) {
        phone.update(cx, act);
    }
}

pub fn menu_open(cx: &App) -> bool {
    cx.try_global::<Ui>().and_then(|ui| ui.0.upgrade()).is_some_and(|phone| phone.read(cx).menu.is_some())
}

pub fn go(page: Page, cx: &mut App) {
    shell(cx, |s, cx| s.go(page, cx));
}

pub fn leave_settings(cx: &mut App) {
    shell(cx, |s, cx| s.leave(cx));
}

pub fn toast(text: impl Into<SharedString>, cx: &mut App) {
    let text = text.into();
    shell(cx, |s, cx| s.say(text, cx));
}

pub fn open_menu(_: Point<Pixels>, choices: Vec<Choice>, cx: &mut App) {
    shell(cx, |s, cx| {
        s.menu = Some(choices);
        cx.notify();
    });
}

pub fn ask_text(title: impl Into<SharedString>, value: impl Into<SharedString>, action: impl Into<SharedString>, done: impl Fn(String, &mut App) + 'static, cx: &mut App) {
    let (title, value, action) = (title.into(), value.into(), action.into());
    shell(cx, |s, cx| s.ask_text(title, value, action, Rc::new(done), cx));
}

pub fn ask_sure(title: impl Into<SharedString>, detail: impl Into<SharedString>, action: impl Into<SharedString>, done: impl Fn(&mut App) + 'static, cx: &mut App) {
    let (title, detail, action) = (title.into(), detail.into(), action.into());
    shell(cx, |s, cx| s.ask_sure(title, detail, action, Rc::new(done), cx));
}

pub fn play(songs: Vec<Song>, index: usize, context: &'static str, cx: &mut App) {
    shell(cx, |s, _| s.typed = true);
    core(cx).player.update(cx, |p, cx| p.play(songs, index, context, cx));
}
