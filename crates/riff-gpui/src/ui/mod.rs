mod addons;
mod artist;
mod banners;
mod bar;
mod drawer;
mod equalizer;
mod graph;
mod home;
mod library;
mod panels;
mod popup;
mod rows;
mod search;
mod settings;
mod shell;
mod side;
mod sidebar;
mod songs;
mod stage;
mod visual;

pub use popup::{OPEN as POPUP_OPEN, Popup, SURFACE as POPUP_SURFACE};
pub use settings::refresh_theme;
pub use shell::{Shell, bind};

use crate::player::Player;
use crate::store::Store;
use crate::track::Song;
use crate::widgets::Choice;
use gpui::{App, Entity, Global, Pixels, Point, SharedString, WeakEntity};
use serde_json::Value;

#[derive(Clone)]
pub struct Core {
    pub player: Entity<Player>,
    pub store: Entity<Store>,
}

impl Global for Core {}

pub fn core(cx: &App) -> Core {
    cx.global::<Core>().clone()
}

pub struct Ui(pub WeakEntity<Shell>);

impl Global for Ui {}

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Home,
    Library,
    Queue,
    History,
    Favorites,
    Albums,
    Local,
    Playlist(String),
    Album(Value),
    Remote { title: SharedString, cover: SharedString, target: String },
    Artist(SharedString),
    Settings,
}

pub fn shell(cx: &mut App, act: impl FnOnce(&mut Shell, &mut gpui::Context<Shell>)) {
    if let Some(shell) = cx.try_global::<Ui>().and_then(|ui| ui.0.upgrade()) {
        shell.update(cx, act);
    }
}

pub fn menu_open(cx: &App) -> bool {
    cx.try_global::<Ui>().and_then(|ui| ui.0.upgrade()).is_some_and(|shell| shell.read(cx).menu_open())
}

pub fn go(page: Page, cx: &mut App) {
    shell(cx, |s, cx| s.go(page, cx));
}

pub fn leave_settings(cx: &mut App) {
    shell(cx, |s, cx| s.shut_settings(cx));
}

pub fn toast(text: impl Into<SharedString>, cx: &mut App) {
    let text = text.into();
    shell(cx, |s, cx| s.toast(text, cx));
}

pub fn open_menu(at: Point<Pixels>, choices: Vec<Choice>, cx: &mut App) {
    shell(cx, |s, cx| s.open_menu(at, choices, cx));
}

pub fn ask_text(title: impl Into<SharedString>, value: impl Into<SharedString>, action: impl Into<SharedString>, done: impl Fn(String, &mut App) + 'static, cx: &mut App) {
    let (title, value, action) = (title.into(), value.into(), action.into());
    shell(cx, |s, cx| s.ask_text(title, value, action, std::rc::Rc::new(done), cx));
}

pub fn ask_sure(title: impl Into<SharedString>, detail: impl Into<SharedString>, action: impl Into<SharedString>, done: impl Fn(&mut App) + 'static, cx: &mut App) {
    let (title, detail, action) = (title.into(), detail.into(), action.into());
    shell(cx, |s, cx| s.ask_sure(title, detail, action, std::rc::Rc::new(done), cx));
}

pub fn play(songs: Vec<Song>, index: usize, context: &'static str, cx: &mut App) {
    core(cx).player.update(cx, |p, cx| p.play(songs, index, context, cx));
}
