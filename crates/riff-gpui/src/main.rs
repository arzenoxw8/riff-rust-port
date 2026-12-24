#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod assets;
mod desktop;
mod files;
#[cfg(target_os = "linux")]
mod gpu;
mod input;
mod instance;
mod lyrics;
mod motion;
mod net;
mod pictures;
mod player;
mod plugins;
mod sound;
mod store;
mod theme;
mod track;
mod ui;
mod updater;
mod widgets;

use gpui::{App, AppContext};
use riff_core::{discord, legacy, storage};
use theme::Theme;
use tokio::sync::mpsc::UnboundedReceiver;
use ui::Core;

fn start(inbox: UnboundedReceiver<desktop::Ask>, cx: &mut App) {
    if let Err(problem) = assets::fonts(cx) {
        riff_core::logger::log("error", &format!("Fonts could not be loaded: {problem}"));
    }
    assets::load_display_font(cx);
    input::bind(cx);
    ui::bind(cx);
    let brought = legacy::import();
    let store = cx.new(|_| store::Store::load());
    let saved = store.read(cx);
    let look = Theme::chosen(saved.text("riff_theme_mode"), saved.text("riff_theme_accent"));
    cx.set_global(look);
    let player = cx.new(|cx| player::Player::new(store.clone(), cx));
    cx.set_global(Core { player, store });
    plugins::start(cx);
    updater::start(cx);
    net::runtime().spawn(async { discord::set_enabled(storage::discord_enabled()) });
    actions::start(cx);
    desktop::start(inbox, cx);
    desktop::show(cx);
    desktop::keep_tidy(cx);
    match brought {
        legacy::Import::Done(_) => welcome("Your playlists, liked songs and settings are here", cx),
        legacy::Import::Failed(_) => welcome("The older Riff's playlists could not be read. Riff 0.9.1 can still open them.", cx),
        legacy::Import::Nothing => {}
    }
}

fn welcome(text: &'static str, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
        cx.update(|cx| ui::toast(text, cx));
    })
    .detach();
}

fn log_crashes() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |crash| {
        riff_core::logger::log("error", &format!("Crash: {crash}"));
        usual(crash);
    }));
}

fn main() {
    desktop::limit_pools();
    log_crashes();
    let inbox = desktop::listen();
    if !instance::claim() {
        return;
    }
    #[cfg(target_os = "linux")]
    gpu::load_one_driver();
    #[cfg(target_os = "linux")]
    gpu::avoid_nvidia();
    gpui_platform::application().with_assets(assets::Assets).run(|cx| start(inbox, cx));
}
