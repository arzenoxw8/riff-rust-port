#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/actions.rs"]
mod actions;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/files.rs"]
mod files;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/input.rs"]
mod input;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/lyrics.rs"]
mod lyrics;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/motion.rs"]
mod motion;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/net.rs"]
mod net;
mod phone;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/pictures.rs"]
mod pictures;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/player.rs"]
mod player;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/plugins/mod.rs"]
mod plugins;
#[allow(dead_code)]
mod remote;
mod saved;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/sound/mod.rs"]
mod sound;
mod stage;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/store.rs"]
mod store;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/sound/source.rs"]
mod streams;
#[cfg(target_os = "android")]
mod system;
#[cfg(not(target_os = "android"))]
#[path = "system_pc.rs"]
mod system;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/theme.rs"]
mod theme;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/track.rs"]
mod track;
#[allow(dead_code)]
mod ui;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/updater.rs"]
mod updater;
mod view;
#[allow(dead_code)]
#[path = "../../crates/riff-gpui/src/widgets.rs"]
mod widgets;

mod desktop {
    unsafe extern "C" {
        fn mallopt(option: i32, value: i32) -> i32;
    }

    const PURGE: i32 = -101;
    const PURGE_ALL: i32 = -104;

    pub fn tidy(cx: &mut gpui::App) -> gpui::Task<()> {
        let clock = cx.background_executor().clone();
        cx.background_executor().spawn(async move {
            clock.timer(std::time::Duration::from_millis(1500)).await;
            unsafe {
                if mallopt(PURGE_ALL, 0) == 0 {
                    mallopt(PURGE, 0);
                }
            }
        })
    }

    pub fn restart(cx: &mut gpui::App) {
        cx.quit();
    }
}

use gpui::{App, AppContext, TaskExt, WindowOptions};

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    use gpui_mobile::android::jni;
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("riff"));
    if let Some(home) = app.internal_data_path() {
        unsafe { std::env::set_var("HOME", &home) };
    }
    jni::install_panic_hook();
    jni::init_platform(&app);
    let Some(platform) = jni::shared_platform() else {
        log::error!("no platform");
        return;
    };
    gpui::Application::with_platform(platform.into_rc()).with_assets(assets::Assets).run(start);
}

pub use assets::Assets;

pub fn start(cx: &mut App) {
    let (tv, weak) = system::device();
    if tv {
        remote::turn_on();
        remote::listen(cx);
    }
    if let Err(problem) = assets::fonts(cx) {
        log::error!("fonts: {problem}");
    }
    assets::load_display_font(cx);
    input::bind(cx);
    let store = cx.new(|_| store::Store::load());
    if tv && !store.read(cx).flag("riff_tv_ready", false) {
        store.update(cx, |s, cx| {
            s.set_flag("riff_tv_ready", true, cx);
            s.set_flag("riff_stage_visualizer", false, cx);
        });
    }
    let saved = store.read(cx);
    widgets::set_light(tv && saved.flag("riff_tv_light", weak));
    let look = theme::Theme::chosen(saved.text("riff_theme_mode"), saved.text("riff_theme_accent"));
    cx.set_global(look);
    let player = cx.new(|cx| player::Player::new(store.clone(), cx));
    player.update(cx, |p, cx| p.set_volume(1.0, cx));
    cx.set_global(ui::Core { player, store });
    plugins::start(cx);
    updater::start(cx);
    actions::start(cx);
    let mut options = WindowOptions::default();
    if cfg!(not(target_os = "android")) {
        options.window_bounds = Some(gpui::WindowBounds::Windowed(gpui::Bounds::centered(None, gpui::size(gpui::px(960.0), gpui::px(540.0)), cx)));
    }
    cx.open_window(options, |window, cx| {
        let phone = cx.new(|cx| phone::Phone::new(window, cx));
        cx.set_global(ui::Ui(phone.downgrade()));
        phone
    })
    .detach_and_log_err(cx);
}
