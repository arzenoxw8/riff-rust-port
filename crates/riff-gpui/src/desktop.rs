#[cfg(target_os = "linux")]
use crate::net;
use crate::player::{Player, Said};
use crate::ui::{self, Popup, Shell, Ui, core};
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, Global, QuitMode, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowKind, WindowOptions, point, px, size,
};
use riff_core::logger;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

pub enum Ask {
    Show,
    #[cfg(any(target_os = "linux", windows))]
    Toggle,
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    SeekBy(f64),
    SeekTo(f64),
    Volume(f64),
    Quit,
}

static ASKS: OnceLock<UnboundedSender<Ask>> = OnceLock::new();

pub fn ask(what: Ask) {
    if let Some(asks) = ASKS.get() {
        let _ = asks.send(what);
    }
}

pub fn listen() -> UnboundedReceiver<Ask> {
    let (asks, inbox) = unbounded_channel();
    let _ = ASKS.set(asks);
    inbox
}

#[derive(Default)]
struct Desktop {
    main: Option<AnyWindowHandle>,
    popup: Option<AnyWindowHandle>,
    tray: bool,
    media: Option<Entity<Media>>,
}

impl Global for Desktop {}

pub fn start(mut inbox: UnboundedReceiver<Ask>, cx: &mut App) {
    cx.set_global(Desktop::default());
    cx.set_quit_mode(QuitMode::Explicit);
    cx.spawn(async move |cx| {
        while let Some(what) = inbox.recv().await {
            cx.update(|cx| act(what, cx));
        }
    })
    .detach();
    let player = core(cx).player;
    let media = cx.new(|cx| Media::new(player, cx));
    cx.global_mut::<Desktop>().media = Some(media);
    #[cfg(target_os = "linux")]
    cx.spawn(async move |cx| {
        let ready = net::run(tray::start()).await.unwrap_or(false);
        cx.update(|cx| cx.global_mut::<Desktop>().tray = ready);
    })
    .detach();
    #[cfg(windows)]
    {
        cx.global_mut::<Desktop>().tray = tray::start();
    }
}

fn act(what: Ask, cx: &mut App) {
    let player = core(cx).player;
    let mut tell = |run: &dyn Fn(&mut Player, &mut Context<Player>)| player.update(cx, |p, cx| run(p, cx));
    match what {
        Ask::Show => show(cx),
        #[cfg(any(target_os = "linux", windows))]
        Ask::Toggle => {
            let main = cx.global_mut::<Desktop>().main.take();
            match main {
                Some(main) if main.update(cx, |_, window, cx| hide(window, cx)).is_ok() => {}
                _ => show(cx),
            }
        }
        Ask::PlayPause => tell(&|p, cx| p.toggle(cx)),
        Ask::Play => tell(&|p, cx| p.resume(cx)),
        Ask::Pause => tell(&|p, cx| p.pause(cx)),
        Ask::Next => tell(&|p, cx| p.next(cx)),
        Ask::Previous => tell(&|p, cx| p.previous(cx)),
        Ask::SeekBy(by) => tell(&move |p, cx| p.seek((p.position() + by).clamp(0.0, p.duration.max(0.0)), cx)),
        Ask::SeekTo(to) => tell(&move |p, cx| p.seek(to, cx)),
        Ask::Volume(level) => tell(&move |p, cx| p.set_volume(level as f32, cx)),
        Ask::Quit => quit(cx),
    }
}

fn save(cx: &mut App) {
    if let Some(main) = cx.global::<Desktop>().main {
        let _ = main.update(cx, |_, window, cx| keep_size(window, cx));
    }
    let core = core(cx);
    core.player.update(cx, |p, cx| p.remember(cx));
    core.store.update(cx, |s, _| s.flush());
}

pub fn quit(cx: &mut App) {
    cx.defer(|cx| {
        save(cx);
        cx.quit();
    });
}

pub fn restart(cx: &mut App) {
    save(cx);
    let installed = std::path::PathBuf::from("/usr/bin/riff-player");
    if cfg!(target_os = "linux") && installed.exists() {
        cx.set_restart_path(installed);
    }
    cx.restart();
}

fn keep_size(window: &Window, cx: &mut App) {
    let bounds = window.window_bounds();
    let large = matches!(bounds, WindowBounds::Maximized(_) | WindowBounds::Fullscreen(_));
    let size = bounds.get_bounds().size;
    let text = format!("{:.0},{:.0},{}", f32::from(size.width), f32::from(size.height), large as u8);
    core(cx).store.update(cx, |s, cx| s.set("riff_window", text, cx));
}

pub fn hide(window: &mut Window, cx: &mut App) {
    keep_size(window, cx);
    cx.global_mut::<Desktop>().main = None;
    window.remove_window();
    let core = core(cx);
    core.player.update(cx, |p, cx| p.remember(cx));
    core.store.update(cx, |s, _| s.flush());
    crate::pictures::clear(cx);
    tidy(cx).detach();
}

pub fn tidy(cx: &mut App) -> gpui::Task<()> {
    cx.background_executor().spawn({
        let clock = cx.background_executor().clone();
        async move {
            clock.timer(Duration::from_millis(1500)).await;
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            give_back();
        }
    })
}

pub fn keep_tidy(cx: &App) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    cx.background_executor()
        .spawn({
            let clock = cx.background_executor().clone();
            async move {
                clock.timer(Duration::from_secs(20)).await;
                loop {
                    give_back();
                    clock.timer(Duration::from_secs(60)).await;
                }
            }
        })
        .detach();
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    let _ = cx;
}

pub fn limit_pools() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn mallopt(name: i32, value: i32) -> i32;
        }
        const TRIM_THRESHOLD: i32 = -1;
        const MMAP_THRESHOLD: i32 = -3;
        const ARENA_MAX: i32 = -8;
        for (name, value) in [(ARENA_MAX, 2), (TRIM_THRESHOLD, 128 * 1024), (MMAP_THRESHOLD, 128 * 1024)] {
            unsafe { mallopt(name, value) };
        }
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn give_back() {
    unsafe extern "C" {
        fn malloc_trim(keep: usize) -> i32;
    }
    unsafe { malloc_trim(0) };
    let_go();
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn unused_file_parts(maps: &str, program: &str) -> Vec<(usize, usize)> {
    maps.lines()
        .filter_map(|line| {
            let mut parts = line.split_ascii_whitespace();
            let (range, access, start) = (parts.next()?, parts.next()?, parts.next()?);
            let path = parts.nth(2)?;
            let font = [".otf", ".ttf", ".ttc"].iter().any(|end| path.ends_with(end));
            let fixed = access == "r-xp" || access.starts_with("r--") && (font || path == program && start == "00000000");
            let (from, to) = range.split_once('-')?;
            let (from, to) = (usize::from_str_radix(from, 16).ok()?, usize::from_str_radix(to, 16).ok()?);
            (path.starts_with('/') && fixed).then_some((from, to - from))
        })
        .collect()
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn let_go() {
    unsafe extern "C" {
        fn madvise(at: *mut std::ffi::c_void, length: usize, advice: i32) -> i32;
    }
    const DONT_NEED: i32 = 4;
    let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else { return };
    let program = std::env::current_exe().unwrap_or_default();
    for (at, length) in unused_file_parts(&maps, &program.to_string_lossy()) {
        unsafe { madvise(at as *mut _, length, DONT_NEED) };
    }
}

pub fn close(window: &mut Window, cx: &mut App) {
    let stay = core(cx).store.read(cx).flag("riff_tray_on_close", !cfg!(target_os = "linux"));
    if stay && cx.global::<Desktop>().tray {
        return hide(window, cx);
    }
    keep_size(window, cx);
    window.remove_window();
    quit(cx);
}

pub fn minimize(window: &mut Window, cx: &mut App) {
    if core(cx).store.read(cx).flag("riff_auto_mini_minimize", false) {
        return shrink(window, cx);
    }
    window.minimize_window();
}

fn saved_size(text: &str) -> (f32, f32, bool) {
    let parts: Vec<f32> = text.split(',').filter_map(|p| p.parse().ok()).filter(|n: &f32| n.is_finite()).collect();
    match parts[..] {
        [width, height, large] => (width.clamp(860.0, 7680.0), height.clamp(560.0, 4320.0), large == 1.0),
        _ => (1180.0, 780.0, false),
    }
}

pub fn show(cx: &mut App) {
    if let Some(popup) = cx.global_mut::<Desktop>().popup.take() {
        let _ = popup.update(cx, |_, window, _| window.remove_window());
    }
    if let Some(main) = cx.global::<Desktop>().main
        && main.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let (width, height, large) = saved_size(core(cx).store.read(cx).text("riff_window"));
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    let options = WindowOptions {
        window_bounds: Some(if large { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) }),
        titlebar: Some(TitlebarOptions { title: Some("Riff".into()), appears_transparent: true, traffic_light_position: None }),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: Some(size(px(860.0), px(560.0))),
        app_id: Some("riff-player".into()),
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        let shell = cx.new(|cx| Shell::new(window, cx));
        cx.set_global(Ui(shell.downgrade()));
        window.on_window_should_close(cx, |window, cx| {
            close(window, cx);
            false
        });
        shell
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(window) => cx.update(|cx| {
            cx.global_mut::<Desktop>().main = Some(window.into());
            #[cfg(windows)]
            if let (Ok(Some(handle)), Some(media)) = (window.update(cx, |_, window, _| window_handle(window)), cx.global::<Desktop>().media.clone()) {
                media.update(cx, |m, cx| m.attach(handle, cx));
            }
        }),
        Err(problem) => {
            logger::log("error", &format!("The window could not be opened: {problem}"));
            eprintln!("Riff could not open its window: {problem}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

fn popup_options(layered: bool, cx: &App) -> WindowOptions {
    let area = if layered { ui::POPUP_SURFACE } else { ui::POPUP_OPEN };
    let area = size(px(area.0), px(area.1));
    let screen = cx.primary_display().map(|d| d.bounds()).unwrap_or_default();
    let origin = point(screen.origin.x + (screen.size.width - area.width) * 0.5, screen.origin.y + px(if layered { 0.0 } else { 12.0 }));
    #[cfg(target_os = "linux")]
    let kind = if layered {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        WindowKind::LayerShell(LayerShellOptions {
            namespace: "riff-popup".into(),
            layer: Layer::Overlay,
            anchor: Anchor::TOP,
            exclusive_zone: Some(px(-1.0)),
            keyboard_interactivity: KeyboardInteractivity::None,
            ..Default::default()
        })
    } else {
        WindowKind::PopUp
    };
    #[cfg(not(target_os = "linux"))]
    let kind = WindowKind::PopUp;
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size: area })),
        titlebar: None,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        focus: false,
        is_resizable: false,
        kind,
        app_id: Some("riff-player".into()),
        ..Default::default()
    }
}

pub fn shrink(window: &mut Window, cx: &mut App) {
    if cx.global::<Desktop>().popup.is_some() {
        return;
    }
    let main = window.window_handle();
    cx.spawn(async move |cx| {
        let wayland = cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
        let mut opened = None;
        for layered in [true, false] {
            if layered && !wayland {
                continue;
            }
            let opening = cx.update(|cx| {
                let options = popup_options(layered, cx);
                cx.open_window(options, move |window, cx| cx.new(|cx| Popup::new(layered, window, cx)))
            });
            match opening.await {
                Ok(popup) => {
                    opened = Some(AnyWindowHandle::from(popup));
                    break;
                }
                Err(problem) => logger::log("warn", &format!("Popup: {problem}")),
            }
        }
        cx.update(|cx| match opened {
            Some(popup) => {
                cx.global_mut::<Desktop>().popup = Some(popup);
                let _ = main.update(cx, |_, window, cx| hide(window, cx));
            }
            None => ui::toast("The mini player could not be opened", cx),
        });
    })
    .detach();
}

#[cfg(windows)]
fn window_handle(window: &Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as *mut _),
        _ => None,
    }
}

struct Media {
    controls: Option<MediaControls>,
    player: Entity<Player>,
    told: (String, bool, i64),
}

impl Media {
    fn new(player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        cx.observe(&player, |this, _, cx| this.tell(cx)).detach();
        cx.subscribe(&player, |this, _, _: &Said, cx| this.tell(cx)).detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if this.update(cx, |this, cx| this.tell(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let controls = if cfg!(target_os = "linux") { Self::connect(None) } else { None };
        Self { controls, player, told: Default::default() }
    }

    fn connect(hwnd: Option<*mut std::ffi::c_void>) -> Option<MediaControls> {
        let found = MediaControls::new(PlatformConfig { display_name: "Riff", dbus_name: "riff", hwnd }).and_then(|mut controls| {
            controls.attach(|event| {
                let step = |way: SeekDirection, by: f64| Ask::SeekBy(if way == SeekDirection::Forward { by } else { -by });
                ask(match event {
                    MediaControlEvent::Play => Ask::Play,
                    MediaControlEvent::Pause | MediaControlEvent::Stop => Ask::Pause,
                    MediaControlEvent::Toggle => Ask::PlayPause,
                    MediaControlEvent::Next => Ask::Next,
                    MediaControlEvent::Previous => Ask::Previous,
                    MediaControlEvent::Seek(way) => step(way, 5.0),
                    MediaControlEvent::SeekBy(way, by) => step(way, by.as_secs_f64()),
                    MediaControlEvent::SetPosition(MediaPosition(at)) => Ask::SeekTo(at.as_secs_f64()),
                    MediaControlEvent::SetVolume(level) => Ask::Volume(level),
                    MediaControlEvent::Raise => Ask::Show,
                    MediaControlEvent::Quit => Ask::Quit,
                    _ => return,
                });
            })?;
            Ok(controls)
        });
        found.map_err(|problem| logger::log("warn", &format!("Media keys: {problem:?}"))).ok()
    }

    #[cfg(windows)]
    fn attach(&mut self, handle: *mut std::ffi::c_void, cx: &mut Context<Self>) {
        self.controls = None;
        self.controls = Self::connect(Some(handle));
        self.told = Default::default();
        self.tell(cx);
    }

    fn tell(&mut self, cx: &mut Context<Self>) {
        let Some(controls) = &mut self.controls else { return };
        let player = self.player.read(cx);
        let Some(song) = &player.current else { return };
        let at = player.position().max(0.0);
        let now = (format!("{}{}", song.key(), player.duration as u64), player.playing, (at / 5.0) as i64);
        if now == self.told {
            return;
        }
        if now.0 != self.told.0 {
            let cover = song.cover();
            let _ = controls.set_metadata(MediaMetadata {
                title: Some(&song.title),
                album: Some(&song.album),
                artist: Some(&song.artist),
                cover_url: Some(cover.as_ref()).filter(|c| c.starts_with("http") || c.starts_with("file:")),
                duration: (player.duration > 0.0).then(|| Duration::from_secs_f64(player.duration)),
            });
        }
        let progress = Some(MediaPosition(Duration::from_secs_f64(at)));
        let _ = controls.set_playback(if player.playing { MediaPlayback::Playing { progress } } else { MediaPlayback::Paused { progress } });
        self.told = now;
    }
}

#[cfg(target_os = "linux")]
mod tray {
    use super::{Ask, ask};
    use ksni::menu::StandardItem;
    use ksni::{Icon, MenuItem, ToolTip, Tray, TrayMethods};
    use riff_core::logger;

    struct Riff(Vec<Icon>);

    fn item(label: &str, run: fn() -> Ask) -> MenuItem<Riff> {
        StandardItem { label: label.into(), activate: Box::new(move |_: &mut Riff| ask(run())), ..Default::default() }.into()
    }

    impl Tray for Riff {
        fn id(&self) -> String {
            "riff".into()
        }

        fn title(&self) -> String {
            "Riff".into()
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            self.0.clone()
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip { title: "Riff".into(), ..Default::default() }
        }

        fn activate(&mut self, _: i32, _: i32) {
            ask(Ask::Toggle);
        }

        fn secondary_activate(&mut self, _: i32, _: i32) {
            ask(Ask::PlayPause);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            vec![
                item("Show or hide", || Ask::Toggle),
                item("Play or pause", || Ask::PlayPause),
                item("Next song", || Ask::Next),
                MenuItem::Separator,
                item("Quit", || Ask::Quit),
            ]
        }
    }

    pub async fn start() -> bool {
        let icon = image::load_from_memory(include_bytes!("../assets/logo.png")).map(|logo| {
            let small = logo.resize_exact(48, 48, image::imageops::FilterType::Triangle).into_rgba8();
            let data = small.pixels().flat_map(|p| [p.0[3], p.0[0], p.0[1], p.0[2]]).collect();
            Icon { width: 48, height: 48, data }
        });
        match Riff(icon.into_iter().collect()).spawn().await {
            Ok(handle) => {
                std::mem::forget(handle);
                true
            }
            Err(problem) => {
                logger::log("warn", &format!("Tray: {problem}"));
                false
            }
        }
    }
}

#[cfg(windows)]
mod tray {
    use super::{Ask, ask};
    use riff_core::logger;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    fn build() -> Result<(), Box<dyn std::error::Error>> {
        let logo = image::load_from_memory(include_bytes!("../assets/logo.png"))?.resize_exact(32, 32, image::imageops::FilterType::Triangle).into_rgba8();
        let menu = Menu::new();
        for (id, label) in [("toggle", "Show or hide"), ("play", "Play or pause"), ("next", "Next song")] {
            menu.append(&MenuItem::with_id(id, label, true, None))?;
        }
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&MenuItem::with_id("quit", "Quit", true, None))?;
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(|event: MenuEvent| {
            ask(match event.id.0.as_str() {
                "toggle" => Ask::Toggle,
                "play" => Ask::PlayPause,
                "next" => Ask::Next,
                _ => Ask::Quit,
            });
        })));
        TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                ask(Ask::Toggle);
            }
        }));
        let icon = Icon::from_rgba(logo.into_raw(), 32, 32)?;
        let tray = TrayIconBuilder::new().with_tooltip("Riff").with_icon(icon).with_menu(Box::new(menu)).with_menu_on_left_click(false).build()?;
        std::mem::forget(tray);
        Ok(())
    }

    pub fn start() -> bool {
        build().map_err(|problem| logger::log("warn", &format!("Tray: {problem}"))).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::saved_size;

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn only_unchanged_file_parts_are_let_go() {
        let maps = "1000-3000 r--p 00000000 00:1f 7 /usr/bin/riff\n3000-5000 r-xp 00002000 00:1f 7 /usr/bin/riff\n5000-6000 r--p 00004000 00:1f 7 /usr/bin/riff\n6000-7000 rw-p 00005000 00:1f 7 /usr/bin/riff\n7000-8000 rw-p 00000000 00:00 0 [heap]\n8000-9000 r-xp 00000000 00:00 0 [vdso]\n9000-a000 r--p 00000000 00:1f 8 /usr/lib/libc.so.6\na000-b000 r-xp 00001000 00:1f 8 /usr/lib/libc.so.6\nb000-c000 r--p 00000000 00:1f 9 /fonts/Inter.otf\n";
        assert_eq!(super::unused_file_parts(maps, "/usr/bin/riff"), [(0x1000, 0x2000), (0x3000, 0x2000), (0xa000, 0x1000), (0xb000, 0x1000)]);
    }

    #[test]
    fn window_sizes_are_read_safely() {
        assert_eq!(saved_size("1300,800,1"), (1300.0, 800.0, true));
        assert_eq!(saved_size("10,99999,0"), (860.0, 4320.0, false));
        assert_eq!((saved_size(""), saved_size("a,b,c")), ((1180.0, 780.0, false), (1180.0, 780.0, false)));
    }
}
