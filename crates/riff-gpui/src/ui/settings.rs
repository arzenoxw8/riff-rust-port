use super::equalizer::{Changed, Equalizer};
use super::graph::{Graph, Part, Range, legend, segments, slot};
use super::{Core, ask_sure, ask_text, core, open_menu, toast};
use crate::input::{TextInput, Typed};
use crate::pictures::{self, logo};
use crate::player::{read_sound, write_sound};
use crate::theme::{Theme, parse_color, theme};
use crate::updater::{self, State};
use crate::widgets::{Look, Slide, Slider, button, chip, choice, heading, icon, icon_button, spinner, switch, tip};
use crate::{actions, files, net};
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px, relative, rgb,
};
use riff_core::{discord, google, lan, launcher, logger, memory, outputs, paths, storage, themes};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Interface,
    Theme,
    Banners,
    Tracks,
    Links,
    Storage,
    Memory,
    About,
    Advanced,
    Themes,
    Account,
    Audio,
}

const TABS: [(Tab, &str, &str); 10] = [
    (Tab::Interface, "Interface", "nav-interface"),
    (Tab::Theme, "Theme", "nav-theme"),
    (Tab::Banners, "Banners", "nav-banners"),
    (Tab::Tracks, "Tracks", "nav-tracks"),
    (Tab::Links, "Integrations", "nav-links"),
    (Tab::Storage, "Storage", "nav-storage"),
    (Tab::Memory, "Memory (RAM)", "nav-memory"),
    (Tab::About, "About", "nav-about"),
    (Tab::Advanced, "Advanced", "nav-advanced"),
    (Tab::Themes, "Custom themes", "nav-theme"),
];

const PLACES: [(&str, Tab); 43] = [
    ("Blurred cover background", Tab::Banners),
    ("Playlist and Now Playing banners", Tab::Banners),
    ("Custom app background", Tab::Banners),
    ("Custom banner picture", Tab::Banners),
    ("Banner fit, blur, opacity and fade", Tab::Banners),
    ("Cover background brightness and blur", Tab::Banners),
    ("YouTube saver", Tab::Advanced),
    ("Mini player when minimized", Tab::Interface),
    ("Visualizer in the full-screen player", Tab::Interface),
    ("Keyboard shortcuts", Tab::Interface),
    ("Theme mode", Tab::Theme),
    ("Accent color", Tab::Theme),
    ("Crossfade", Tab::Tracks),
    ("Same loudness for every song", Tab::Tracks),
    ("Keep playing similar songs", Tab::Tracks),
    ("Audio output device", Tab::Tracks),
    ("Lyrics source", Tab::Tracks),
    ("Show lyrics only in fullscreen mode", Tab::Tracks),
    ("Show table columns", Tab::Tracks),
    ("Translation language", Tab::Tracks),
    ("Discord", Tab::Links),
    ("Last.fm", Tab::Links),
    ("Playlist from a link", Tab::Links),
    ("Download format", Tab::Storage),
    ("Download folder", Tab::Storage),
    ("Music folder", Tab::Storage),
    ("Storage usage", Tab::Storage),
    ("Cache limit", Tab::Storage),
    ("Export and import playlists", Tab::Storage),
    ("RAM used by Riff", Tab::Memory),
    ("Updates", Tab::About),
    ("Diagnostics and logs", Tab::About),
    ("Create app menu shortcut", Tab::Advanced),
    ("YouTube account", Tab::Advanced),
    ("In-app proxy", Tab::Advanced),
    ("Song quality", Tab::Advanced),
    ("Minimize to tray on close", Tab::Advanced),
    ("Allow multiple instances", Tab::Advanced),
    ("Theme files", Tab::Themes),
    ("Nickname", Tab::Account),
    ("Wi-Fi sync", Tab::Account),
    ("Riff account file (.rfacc)", Tab::Account),
    ("Equalizer, speed, reverb, sleep timer", Tab::Audio),
];

const ACCENTS: [u32; 10] = [0xa199e8, 0xff7a45, 0xf25f7a, 0xf29ac2, 0xf2c14e, 0x8fd16a, 0x4fd1b5, 0x5cb8f2, 0x6c8cff, 0xc3c3cc];

const PRESETS: [(&str, &str); 6] = [
    ("Default", "{}"),
    ("Speed up (orig pitch)", r#"{"speed":1.35}"#),
    ("Speed up", r#"{"speedPitch":1.3}"#),
    ("Slowed + reverb", r#"{"speedPitch":0.82,"reverb":65,"echo":15}"#),
    ("Nightcore", r#"{"speedPitch":1.25,"reverb":20}"#),
    ("Distortion", r#"{"distortion":75,"volume":1.25}"#),
];

const ENGINES: [(&str, &str); 3] = [("hqmusic-3", "HQ Music 3"), ("glyphs-7B", "Glyphs 7B"), ("fyro1.1", "Fyro 1.1")];

const FORMATS: &[(&str, &str)] = &[("mp3", "MP3"), ("m4a", "M4A"), ("flac", "FLAC"), ("opus", "Opus"), ("ogg", "OGG"), ("wav", "WAV")];

const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ru", "Русский"),
    ("es", "Español"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("pt", "Português"),
    ("tl", "Filipino"),
    ("id", "Indonesia"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh-CN", "中文"),
];

const SHORTCUTS: [(&str, &str); 18] = [
    ("Ctrl K", "Search"),
    ("Space", "Play or pause"),
    ("Ctrl →", "Next song"),
    ("Ctrl ←", "Previous song"),
    ("Ctrl ↑", "Louder"),
    ("Ctrl ↓", "Quieter"),
    ("M", "Mute"),
    ("S", "Shuffle"),
    ("R", "Repeat"),
    ("L", "Like the playing song"),
    ("Ctrl B", "Show or hide the side panel"),
    ("Alt ←", "Back"),
    ("Alt →", "Forward"),
    ("Ctrl ,", "Settings"),
    ("F", "Full-screen player"),
    ("F11", "Full screen"),
    ("Ctrl M", "Mini player at the top of the screen"),
    ("Ctrl Q", "Quit"),
];

#[derive(Clone, Copy, PartialEq)]
enum Dial {
    Speed,
    SpeedPitch,
    Pitch,
    Gain,
    Reverb,
    Distortion,
    Echo,
    Low,
    Mid,
    High,
    Vocal,
    Air,
    Bass,
    Crossfade,
    CoverBright,
    CoverBlur,
    BackBlur,
    BackOpacity,
    BannerBlur,
    BannerOpacity,
    BannerFade,
}

impl Dial {
    const ALL: [Self; 21] = [
        Self::Speed,
        Self::SpeedPitch,
        Self::Pitch,
        Self::Gain,
        Self::Reverb,
        Self::Distortion,
        Self::Echo,
        Self::Low,
        Self::Mid,
        Self::High,
        Self::Vocal,
        Self::Air,
        Self::Bass,
        Self::Crossfade,
        Self::CoverBright,
        Self::CoverBlur,
        Self::BackBlur,
        Self::BackOpacity,
        Self::BannerBlur,
        Self::BannerOpacity,
        Self::BannerFade,
    ];

    fn saved(self) -> Option<(&'static str, f32)> {
        Some(match self {
            Self::CoverBright => ("riff_cover_bg_brightness", 55.0),
            Self::CoverBlur => ("riff_cover_bg_blur", 32.0),
            Self::BackBlur => ("riff_bg_blur", 0.0),
            Self::BackOpacity => ("riff_bg_opacity", 100.0),
            Self::BannerBlur => ("riff_banner_blur", 3.0),
            Self::BannerOpacity => ("riff_banner_opacity", 100.0),
            Self::BannerFade => ("riff_banner_fade", 100.0),
            _ => return None,
        })
    }

    fn about(self) -> (&'static str, f32, f32, f32, &'static str) {
        match self {
            Self::Speed => ("Speed, same pitch", 0.5, 2.0, 0.01, "×"),
            Self::SpeedPitch => ("Speed and pitch", 0.5, 2.0, 0.01, "×"),
            Self::Pitch => ("Pitch", -12.0, 12.0, 0.1, " st"),
            Self::Gain => ("Volume boost", 0.0, 200.0, 1.0, "%"),
            Self::Reverb => ("Reverb", 0.0, 100.0, 1.0, "%"),
            Self::Distortion => ("Distortion", 0.0, 100.0, 1.0, "%"),
            Self::Echo => ("Echo", 0.0, 100.0, 1.0, "%"),
            Self::Low => ("Low", -12.0, 12.0, 1.0, " dB"),
            Self::Mid => ("Mid", -12.0, 12.0, 1.0, " dB"),
            Self::High => ("High", -12.0, 12.0, 1.0, " dB"),
            Self::Vocal => ("Vocals", -50.0, 50.0, 1.0, "%"),
            Self::Air => ("Air", -50.0, 50.0, 1.0, "%"),
            Self::Bass => ("Bass", -50.0, 50.0, 1.0, "%"),
            Self::Crossfade => ("Crossfade", 0.0, 12.0, 1.0, " s"),
            Self::CoverBright => ("Cover background brightness", 5.0, 100.0, 5.0, "%"),
            Self::CoverBlur => ("Cover background blur", 20.0, 120.0, 4.0, " px"),
            Self::BackBlur => ("Custom background blur", 0.0, 40.0, 1.0, " px"),
            Self::BackOpacity => ("Custom background opacity", 5.0, 100.0, 5.0, "%"),
            Self::BannerBlur => ("Banner blur", 0.0, 12.0, 1.0, " px"),
            Self::BannerOpacity => ("Banner opacity", 20.0, 100.0, 5.0, "%"),
            Self::BannerFade => ("Banner fade", 20.0, 100.0, 2.0, "%"),
        }
    }

    fn read(self, core: &Core, cx: &App) -> f32 {
        if let Some((key, normal)) = self.saved() {
            return core.store.read(cx).number(key).map_or(normal, |n| n as f32);
        }
        let player = core.player.read(cx);
        let (sound, hq) = (&player.sound, &player.hq);
        match self {
            Self::Speed => sound.speed,
            Self::SpeedPitch => sound.speed_pitch,
            Self::Pitch => sound.pitch,
            Self::Gain => sound.volume * 100.0,
            Self::Reverb => sound.reverb,
            Self::Distortion => sound.distortion,
            Self::Echo => sound.echo,
            Self::Low => sound.eq[0],
            Self::Mid => sound.eq[1],
            Self::High => sound.eq[2],
            Self::Vocal => hq.vocal,
            Self::Air => hq.air,
            Self::Bass => hq.bass,
            Self::Crossfade => core.store.read(cx).number("riff_crossfade").unwrap_or(0.0) as f32,
            _ => 0.0,
        }
    }

    fn write(self, value: f32, core: &Core, cx: &mut App) {
        if let Some((key, _)) = self.saved() {
            if self.read(core, cx) != value {
                core.store.update(cx, |s, cx| s.set(key, value as u32, cx));
                cx.refresh_windows();
            }
            return;
        }
        if self == Self::Crossfade {
            core.store.update(cx, |s, cx| s.set("riff_crossfade", value as u32, cx));
            return core.player.update(cx, |p, cx| p.apply_options(cx));
        }
        core.player.update(cx, |p, cx| {
            p.apply_sound(cx, |p| {
                let (sound, hq) = (&mut p.sound, &mut p.hq);
                *match self {
                    Self::Speed => &mut sound.speed,
                    Self::SpeedPitch => &mut sound.speed_pitch,
                    Self::Pitch => &mut sound.pitch,
                    Self::Reverb => &mut sound.reverb,
                    Self::Distortion => &mut sound.distortion,
                    Self::Echo => &mut sound.echo,
                    Self::Low => &mut sound.eq[0],
                    Self::Mid => &mut sound.eq[1],
                    Self::High => &mut sound.eq[2],
                    Self::Vocal => &mut hq.vocal,
                    Self::Air => &mut hq.air,
                    Self::Bass => &mut hq.bass,
                    _ => &mut sound.volume,
                } = if self == Self::Gain { value / 100.0 } else { value };
            });
        });
    }

    fn part(self, value: f32) -> f32 {
        let (_, low, high, ..) = self.about();
        ((value - low) / (high - low)).clamp(0.0, 1.0)
    }

    fn value(self, part: f32) -> f32 {
        let (_, low, high, step, _) = self.about();
        let value = ((low + part * (high - low)) / step).round() * step;
        (value * 100.0).round() / 100.0
    }

    fn label(self, value: f32) -> String {
        let (.., step, unit) = self.about();
        let digits = if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else { 2 };
        format!("{value:.digits$}{unit}")
    }
}

pub struct SettingsPage {
    core: Core,
    tab: Tab,
    pub audio: bool,
    panel: usize,
    find: Entity<TextInput>,
    dials: Vec<(Dial, Entity<Slider>)>,
    bands: Entity<Equalizer>,
    memory: Value,
    ram: Entity<Graph>,
    computer: Entity<Graph>,
    disk: Entity<Graph>,
    pictures: usize,
    sizes: Value,
    tools: Value,
    outputs: Vec<(String, String)>,
    connecting: bool,
    youtube: Value,
    devices: Value,
    pace: Value,
    scanning: bool,
    _watch: Vec<Subscription>,
}

fn size(bytes: u64) -> String {
    match bytes as f64 {
        b if b >= 1e9 => format!("{:.1} GB", b / 1e9),
        b if b >= 1e6 => format!("{:.0} MB", b / 1e6),
        b => format!("{:.0} KB", b / 1e3),
    }
}

fn group(title: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_none()
        .flex_col()
        .gap(px(2.0))
        .mb(px(20.0))
        .child(div().mb(px(6.0)).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(title.into()))
}

fn panel(cx: &App) -> Div {
    div().flex().flex_none().flex_col().gap(px(14.0)).p(px(18.0)).rounded(px(10.0)).bg(theme(cx).text.opacity(0.022))
}

fn row(title: impl Into<SharedString>, hint: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    let hint = hint.into();
    div()
        .flex()
        .items_center()
        .gap(px(14.0))
        .min_h(px(64.0))
        .px(px(16.0))
        .py(px(9.0))
        .rounded(px(10.0))
        .bg(t.text.opacity(0.022))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(15.5)).child(title.into()))
                .when(!hint.is_empty(), |d| d.child(div().text_size(px(14.0)).text_color(t.muted).child(hint))),
        )
}

fn use_preset(core: &Core, settings: &Value, cx: &mut App) {
    let sound = read_sound(settings);
    core.player.update(cx, |p, cx| {
        p.apply_sound(cx, |p| p.sound = sound);
        p.save_sound(cx);
    });
}

pub fn save_preset(core: &Core, cx: &mut App) {
    let core = core.clone();
    ask_text("Save this sound", "", "Save", move |name, cx| {
        let sound = write_sound(&core.player.read(cx).sound);
        core.store.update(cx, |s, cx| {
            let mut list = s.parsed("devsize_custom_presets").as_array().cloned().unwrap_or_default();
            list.push(json!({ "id": crate::store::unique("custom"), "name": name, "settings": sound }));
            s.set("devsize_custom_presets", Value::Array(list), cx);
        });
    }, cx);
}

pub fn preset_chips(core: &Core, cx: &App) -> Vec<AnyElement> {
    let sound = core.player.read(cx).sound.clone();
    let own = core.store.read(cx).parsed("devsize_custom_presets");
    let show = |at: usize, name: String, settings: Value| {
        let (on, core) = (read_sound(&settings) == sound, core.clone());
        chip(("preset", at), name, on, cx).on_click(move |_, _, cx| use_preset(&core, &settings, cx))
    };
    let mut chips: Vec<AnyElement> =
        PRESETS.iter().enumerate().map(|(i, (name, settings))| show(i, name.to_string(), serde_json::from_str(settings).unwrap_or(Value::Null)).into_any_element()).collect();
    for (i, preset) in own.as_array().into_iter().flatten().enumerate() {
        let (core, id) = (core.clone(), preset["id"].clone());
        let own = show(PRESETS.len() + i, preset["name"].as_str().unwrap_or("Preset").to_string(), preset["settings"].clone());
        let own = own.on_mouse_down(gpui::MouseButton::Right, move |event, _, cx| {
            let (core, id) = (core.clone(), id.clone());
            let delete = choice("trash", "Delete preset", move |_, cx| {
                core.store.update(cx, |s, cx| {
                    let mut list = s.parsed("devsize_custom_presets").as_array().cloned().unwrap_or_default();
                    list.retain(|p| p["id"] != id);
                    s.set("devsize_custom_presets", Value::Array(list), cx);
                });
            });
            open_menu(event.position, vec![delete], cx);
        });
        chips.push(own.into_any_element());
    }
    chips
}

fn refresh_theme(core: &Core, cx: &mut App) {
    let store = core.store.read(cx);
    let next = Theme::chosen(store.text("riff_theme_mode"), store.text("riff_theme_accent"));
    cx.set_global(next);
    cx.refresh_windows();
}

impl SettingsPage {
    pub fn new(audio: bool, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let find = cx.new(|cx| TextInput::new("Search settings...", cx));
        let mut watch = vec![
            cx.subscribe(&find, |_, _, _: &Typed, cx| cx.notify()),
            cx.observe(&core.store, |_, _, cx| cx.notify()),
            cx.observe(&updater::updater(cx), |_, _, cx| cx.notify()),
            cx.observe(&core.player, |this, player, cx| {
                let bands = player.read(cx).sound.bands;
                if this.bands.read(cx).bands != bands {
                    this.bands.update(cx, |e, cx| {
                        e.bands = bands;
                        cx.notify();
                    });
                }
                this.refresh_dials(cx);
            }),
        ];
        let mut dials = Vec::new();
        for dial in Dial::ALL {
            let at = dial.part(dial.read(&core, cx));
            let slider = cx.new(|_| Slider::new(at));
            watch.push(cx.subscribe(&slider, move |this, _, event, cx| {
                let (Slide::Move(at) | Slide::Done(at)) = event;
                let core = this.core.clone();
                dial.write(dial.value(*at), &core, cx);
                if matches!(event, Slide::Done(_)) && dial.saved().is_none() {
                    core.player.update(cx, |p, cx| p.save_sound(cx));
                }
                cx.notify();
            }));
            dials.push((dial, slider));
        }
        let bands = cx.new(|cx| Equalizer::new(core.player.read(cx).sound.bands));
        watch.push(cx.subscribe(&bands, |this, bands, event: &Changed, cx| {
            let levels = bands.read(cx).bands;
            this.core.player.update(cx, |p, cx| {
                p.apply_sound(cx, |p| p.sound.bands = levels);
                if event.done {
                    p.save_sound(cx);
                }
            });
        }));
        let bytes = |v: f64| size(v as u64);
        let ram = cx.new(|_| Graph::new(121, 1, Range::FromZero, bytes));
        let computer = cx.new(|_| Graph::new(121, 1, Range::Full(1.0), bytes));
        let disk = cx.new(|_| Graph::new(91, 2, Range::Around, bytes));
        Self {
            core,
            tab: if audio { Tab::Audio } else { Tab::Interface },
            audio,
            panel: 1,
            find,
            dials,
            bands,
            memory: Value::Null,
            ram,
            computer,
            disk,
            pictures: 0,
            sizes: Value::Null,
            tools: Value::Null,
            outputs: Vec::new(),
            connecting: false,
            youtube: Value::Null,
            devices: Value::Null,
            pace: Value::Null,
            scanning: false,
            _watch: watch,
        }
    }

    fn refresh_dials(&self, cx: &mut Context<Self>) {
        for (dial, slider) in &self.dials {
            let at = dial.part(dial.read(&self.core, cx));
            slider.update(cx, |s, cx| s.set(at, cx));
        }
        cx.notify();
    }

    pub fn show_account(&mut self, cx: &mut Context<Self>) {
        self.open(Tab::Account, cx);
    }

    fn open(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
        match tab {
            Tab::Memory => self.watch_memory(cx),
            Tab::Storage => self.watch_storage(cx),
            Tab::Account | Tab::Advanced => {
                self.check_youtube(cx);
                self.check_pace(false, cx);
                if self.core.store.read(cx).flag("riff_lan_on", false) {
                    self.scan(cx);
                }
            }
            Tab::Tracks => {
                cx.spawn(async move |this, cx| {
                    let found = net::run(outputs::list()).await.flatten().unwrap_or(Value::Null);
                    let _ = this.update(cx, |this, cx| {
                        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                        this.outputs = found.as_array().into_iter().flatten().map(|d| (text(&d["deviceId"]), text(&d["label"]))).collect();
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    fn watch_memory(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let used = net::run(async { tokio::task::spawn_blocking(memory::usage).await.unwrap_or(Value::Null) }).await.unwrap_or(Value::Null);
                let open = this.update(cx, |this, cx| {
                    this.pictures = pictures::held(cx);
                    let bytes = |key: &str| used[key].as_u64().unwrap_or(0) as f64;
                    this.ram.update(cx, |g, cx| g.push(bytes("total"), cx));
                    this.computer.update(cx, |g, cx| {
                        g.full(bytes("systemTotal"));
                        g.push(bytes("systemUsed"), cx);
                    });
                    this.memory = used;
                    cx.notify();
                    this.tab == Tab::Memory
                });
                if !matches!(open, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    fn themes(&self, cx: &mut Context<Self>) -> Div {
        let list = themes::list().as_array().cloned().unwrap_or_default();
        let this = cx.entity().downgrade();
        let import = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let this = this.clone();
            files::pick(false, true, "Import themes", cx, move |picked, cx| {
                let added = themes::import(&picked);
                let usable = added.as_array().into_iter().flatten().filter(|t| Theme::from_css(t["css"].as_str().unwrap_or("")).is_some()).count();
                toast(if usable == 0 { "No colors were found in that file" } else { "Theme added. Switch it on to use it." }, cx);
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        };
        group("Themes", cx)
            .child(row("Theme files", "Riff's CSS themes. Their colors are used, not their layout.", cx).child(button("theme-in", "Import").click(import)))
            .children(list.into_iter().enumerate().map(|(i, item)| {
                let text = |key: &str| item[key].as_str().unwrap_or("").to_string();
                let (id, on) = (text("id"), item["enabled"] == true);
                let gone = id.clone();
                let author = if text("author").is_empty() { String::new() } else { format!("by {}", text("author")) };
                row(text("name"), author, cx)
                    .child(button(("theme-out", i), "Remove").look(Look::Ghost).click(cx.listener(move |this, _, _, cx| {
                        themes::remove(&gone);
                        refresh_theme(&this.core.clone(), cx);
                        cx.notify();
                    })))
                    .child(switch(("theme", i), on, cx).on_click(cx.listener(move |this, _, _, cx| {
                        themes::disable_all();
                        themes::set_enabled(&id, !on);
                        refresh_theme(&this.core.clone(), cx);
                        cx.notify();
                    })))
            }))
    }

    fn check_youtube(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let found = net::run(google::status()).await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.youtube = found;
                cx.notify();
            });
        })
        .detach();
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        self.scanning = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = net::run(lan::scan()).await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.scanning = false;
                this.devices = found;
                cx.notify();
            });
        })
        .detach();
    }

    fn check_pace(&mut self, resume: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let pace = net::get(format!("/api/youtube-pace?resume={}", resume as u8)).await;
            let _ = this.update(cx, |this, cx| {
                this.pace = pace;
                cx.notify();
            });
        })
        .detach();
    }

    fn saver(&self, cx: &mut Context<Self>) -> Div {
        let count = |key: &str| self.pace[key].as_u64().unwrap_or(0);
        let paused = self.pace["paused"] == true;
        let now = if paused { format!("YouTube is not taking searches, so Riff is resting for {} min.", count("minutes")) } else { "Ready.".into() };
        row("YouTube saver", format!("{now} Since Riff opened: {} requests sent, {} answered from saved results.", count("sent"), count("reused")), cx)
            .when(paused, |d| d.child(button("pace-now", "Try now").click(cx.listener(|this, _, _, cx| this.check_pace(true, cx)))))
    }

    fn banners(&self, cx: &mut Context<Self>) -> Vec<Div> {
        const FITS: &[(&str, &str)] = &[("fit", "Fit"), ("zoom", "Zoom"), ("stretch", "Stretch")];
        let redraw = |_: &Core, _: bool, cx: &mut App| cx.refresh_windows();
        let store = self.core.store.read(cx);
        let (own, media) = (!store.text("riff_bg_url").is_empty(), !store.text("riff_banner_media").is_empty());
        let (cover, banners) = (store.flag("riff_adv_cover_bg", true), store.flag("riff_adv_banners", true));
        let picture = |id: &'static str, key: &'static str, set: bool, cx: &mut Context<Self>| {
            let core = self.core.clone();
            div().flex().gap(px(8.0)).child(button((id, 0usize), if set { "Change" } else { "Choose picture" }).look(Look::Accent).click(move |_, _, cx| files::choose_backdrop(key, cx))).when(set, |d| {
                d.child(button((id, 1usize), "Remove").click(cx.listener(move |_, _, _, cx| {
                    core.store.update(cx, |s, cx| s.set(key, "", cx));
                    cx.refresh_windows();
                })))
            })
        };
        let choose_back = picture("bg", "riff_bg_url", own, cx);
        let choose_media = picture("media", "riff_banner_media", media, cx);
        let behind = match (own, cover) {
            (true, true) => "Hidden while the blurred cover background is on",
            _ => "Your own picture behind the whole app",
        };
        vec![
            group("Banners", cx)
                .child(self.flag("riff_adv_banners", true, "Playlist & Now Playing banners", "The cover as a banner on top of playlists and albums", redraw, cx))
                .when(banners, |d| {
                    d.child(self.flag("riff_adv_track_banners", false, "Now Playing cover banner", "The same behind the panel on the right", redraw, cx))
                        .child(row("Custom banner picture", "Used instead of the cover everywhere", cx).child(choose_media))
                        .child(row("Banner fit", "", cx).child(self.options("riff_banner_fit", "zoom", FITS, |_, cx| cx.refresh_windows(), cx)))
                        .children([Dial::BannerBlur, Dial::BannerOpacity, Dial::BannerFade].into_iter().filter_map(|d| self.dial(d, cx)))
                }),
            group("Background", cx)
                .child(self.flag("riff_adv_cover_bg", true, "Blurred cover background", "Colors the window with the cover of the song that is playing", redraw, cx))
                .when(cover, |d| d.children([Dial::CoverBright, Dial::CoverBlur].into_iter().filter_map(|d| self.dial(d, cx))))
                .child(row("Custom app background", behind, cx).child(choose_back))
                .when(own && !cover, |d| d.children([Dial::BackBlur, Dial::BackOpacity].into_iter().filter_map(|d| self.dial(d, cx)))),
        ]
    }

    fn youtube(&self, cx: &mut Context<Self>) -> Div {
        let on = self.youtube["loggedIn"] == true;
        let name = ["name", "handle"].iter().find_map(|k| self.youtube["user"][*k].as_str()).filter(|n| !n.is_empty());
        let state = match (on, name) {
            (true, Some(name)) => format!("Signed in as {name}"),
            (true, None) => "Signed in".into(),
            _ => "Optional. Use the login of a browser on this computer to get your likes and playlists.".into(),
        };
        let this = cx.entity().downgrade();
        let again = move |cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.check_youtube(cx));
        };
        group("YouTube", cx)
            .child(self.saver(cx))
            .child(
                row("Account", state, cx)
                    .when(!on, |d| d.child(button("borrow", "Use browser login").look(Look::Accent).click(move |_, _, cx| actions::borrow_login(cx, again.clone()))))
                    .when(on, |d| {
                        d.child(button("sign-out", "Sign out").click(cx.listener(|_, _, _, cx| {
                            cx.spawn(async move |this, cx| {
                                net::run(google::logout()).await;
                                let _ = this.update(cx, |this, cx| this.check_youtube(cx));
                            })
                            .detach();
                        })))
                    }),
            )
            .when(on, |d| d.child(row("Likes and playlists", "Copied into Riff. Songs you already have are not added twice.", cx).child(button("yt-import", "Import").click(|_, _, cx| actions::import_youtube(cx)))))
    }

    fn sharing(&self, cx: &mut Context<Self>) -> Div {
        let on = self.core.store.read(cx).flag("riff_lan_on", false);
        let ip = self.devices["localIp"].as_str().unwrap_or("");
        let hint = if on && !ip.is_empty() { format!("This computer is {ip}") } else { "Anyone running Riff on your network can then read and add to your library, and play songs here".into() };
        let core = self.core.clone();
        let list = self.devices["devices"].as_array().cloned().unwrap_or_default();
        group("Other devices on this Wi-Fi", cx)
            .child(row("Share with my devices", hint, cx).child(switch("riff_lan_on", on, cx).on_click(cx.listener(move |this, _, _, cx| {
                core.store.update(cx, |s, cx| s.set_flag("riff_lan_on", !on, cx));
                actions::share(!on, cx);
                if !on {
                    this.scan(cx);
                }
            }))))
            .when(on, |d| {
                d.child(
                    row("Devices", if self.scanning { "Searching…" } else if list.is_empty() { "None found. Riff has to be open there too." } else { "" }, cx)
                        .child(button("scan", "Search again").off(self.scanning).click(cx.listener(|this, _, _, cx| this.scan(cx))))
                        .child(button("by-ip", "Add by address").click(cx.listener(|_, _, _, cx| {
                            let this = cx.entity().downgrade();
                            ask_text("Address, like 192.168.1.20", "", "Connect", move |ip, cx| {
                                let this = this.clone();
                                cx.spawn(async move |cx| {
                                    let reply = net::run(async move { lan::connect(&ip).await }).await.unwrap_or_default();
                                    cx.update(|cx| {
                                        if reply["ok"] != true {
                                            return toast(reply["error"].as_str().unwrap_or("No answer").to_string(), cx);
                                        }
                                        let _ = this.update(cx, |this, cx| {
                                            this.devices["devices"] = reply["devices"].clone();
                                            cx.notify();
                                        });
                                    });
                                })
                                .detach();
                            }, cx);
                        }))),
                )
                .children(list.into_iter().enumerate().map(|(i, device)| {
                    let name = device["name"].as_str().unwrap_or("Device").to_string();
                    let act = |id: &'static str, label: &'static str, what: actions::Send| {
                        let device = device.clone();
                        button((id, i), label).click(move |_, _, cx| actions::with_device(&device, what, cx))
                    };
                    row(name, device["ip"].as_str().unwrap_or("").to_string(), cx)
                        .child(act("dev-play", "Play there", actions::Send::Song))
                        .child(act("dev-fetch", "Continue here", actions::Send::Fetch))
                        .child(act("dev-sync", "Sync library", actions::Send::Library))
                }))
            })
    }

    fn proxy(&self, cx: &mut Context<Self>) -> Div {
        let store = self.core.store.read(cx);
        let on = store.text("riff_proxy_enabled") == "true";
        let list = store.parsed("riff_proxy_list").as_array().cloned().unwrap_or_default();
        let active = list.iter().find(|p| p["id"].as_str() == Some(store.text("riff_proxy_active_id"))).or(list.first());
        let url = active.and_then(|p| p["url"].as_str()).unwrap_or("").to_string();
        let shown = url.rsplit('@').next().unwrap_or("").to_string();
        let (core, other) = (self.core.clone(), self.core.clone());
        let old = url.clone();
        group("Proxy", cx).child(
            row("Use a proxy", if url.is_empty() { "For networks where YouTube is blocked".into() } else { shown }, cx)
                .child(button("proxy-set", if url.is_empty() { "Add" } else { "Change" }).click(move |_, _, cx| {
                    let core = core.clone();
                    ask_text("Address, like socks5://127.0.0.1:1080", old.clone(), "Use", move |text, cx| {
                        let text = if text.contains("://") { text } else { format!("http://{text}") };
                        let id = crate::store::unique("pxy");
                        core.store.update(cx, |s, cx| {
                            s.set("riff_proxy_list", json!([{ "id": id, "url": text, "ping": null }]), cx);
                            s.set("riff_proxy_active_id", id, cx);
                            s.set("riff_proxy_enabled", "true", cx);
                        });
                        actions::use_proxy(cx);
                    }, cx);
                }))
                .when(!url.is_empty(), |d| {
                    d.child(switch("riff_proxy_enabled", on, cx).on_click(move |_, _, cx| {
                        other.store.update(cx, |s, cx| s.set("riff_proxy_enabled", !on, cx));
                        actions::use_proxy(cx);
                    }))
                }),
        )
    }

    fn watch_storage(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let sizes = cx.background_executor().spawn(async { storage::breakdown() }).await;
                let tools = net::get("/api/tools-status".into()).await;
                let open = this.update(cx, |this, cx| {
                    this.disk.update(cx, |g, cx| g.push(sizes["total"].as_u64().unwrap_or(0) as f64, cx));
                    (this.sizes, this.tools) = (sizes, tools);
                    cx.notify();
                    this.tab == Tab::Storage
                });
                if !matches!(open, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }

    fn dial(&self, wanted: Dial, cx: &App) -> Option<Div> {
        let (dial, slider) = self.dials.iter().find(|(d, _)| *d == wanted)?;
        let value = dial.read(&self.core, cx);
        Some(
            row(dial.about().0, "", cx)
                .child(div().id(dial.about().0).flex_none().w(px(250.0)).child(slider.clone()))
                .child(div().flex_none().w(px(62.0)).flex().justify_end().text_size(px(13.0)).child(dial.label(value))),
        )
    }

    fn knob(&self, wanted: Dial, cx: &mut Context<Self>) -> Option<Div> {
        let t = theme(cx);
        let (dial, slider) = self.dials.iter().find(|(d, _)| *d == wanted)?;
        let (dial, value) = (*dial, dial.read(&self.core, cx));
        let (name, low, high, step, _) = dial.about();
        let nudge = |id: &'static str, sign: &'static str, by: f32, cx: &mut Context<Self>| {
            div()
                .id((id, dial as usize))
                .flex()
                .items_center()
                .justify_center()
                .w(px(47.0))
                .h(px(30.0))
                .rounded(px(8.0))
                .bg(t.raised)
                .cursor_pointer()
                .hover(|s| s.bg(t.active))
                .font_weight(FontWeight::SEMIBOLD)
                .child(sign)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let core = this.core.clone();
                    dial.write((dial.read(&core, cx) + by).clamp(low, high), &core, cx);
                    core.player.update(cx, |p, cx| p.save_sound(cx));
                    cx.notify();
                }))
        };
        let step = if step < 0.05 { 0.05 } else if step < 1.0 { 0.5 } else { step };
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(14.0))
                .px(px(15.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .bg(t.text.opacity(0.02))
                .child(div().text_size(px(15.0)).child(name))
                .child(div().id(name).child(slider.clone()))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(nudge("less", "−", -step, cx))
                        .child(div().flex().items_center().justify_center().min_w(px(78.0)).h(px(30.0)).rounded(px(8.0)).bg(t.raised).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(dial.label(value)))
                        .child(nudge("plus", "+", step, cx)),
                ),
        )
    }

    fn popover(&self, cx: &mut Context<Self>) -> AnyElement {
        const PANELS: [(&str, &str); 5] = [("fx-enhance", "Clear sound"), ("fx-tempo", "Speed & Pitch"), ("fx-effects", "Audio FX"), ("fx-eq", "Equalizer"), ("fx-sleep", "Sleep timer")];
        let t = theme(cx);
        let player = self.core.player.read(cx);
        let (hq, speed, auto) = (player.hq_on, player.sound.speed_pitch, self.core.store.read(cx).flag("riff_audio_normalize", false));
        let (sleeping, sleep) = (player.sleep.is_some(), player.sleep_label().unwrap_or_else(|| "Off".into()));
        let mut body: Vec<AnyElement> = Vec::new();
        let knobs = |list: &[Dial], cx: &mut Context<Self>| list.iter().filter_map(|d| self.knob(*d, cx)).map(IntoElement::into_any_element).collect::<Vec<_>>();
        let keep = self.flag("riff_persist_sound_settings", false, "Save sound settings", "", |core, on, cx| if on { core.player.update(cx, |p, cx| p.save_sound(cx)) }, cx).into_any_element();
        match self.panel {
            0 => {
                body.push(row("Clear sound", "", cx).child(switch("hq", hq, cx).on_click(cx.listener(move |this, _, _, cx| this.core.player.update(cx, |p, cx| {
                    p.apply_sound(cx, |p| p.hq_on = !hq);
                    p.save_sound(cx);
                })))).into_any_element());
                if hq {
                    body.extend(knobs(&[Dial::Vocal, Dial::Air, Dial::Bass], cx));
                }
                body.push(row("Normalize volume", "", cx).child(switch("even", auto, cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.core.store.update(cx, |s, cx| s.set_flag("riff_audio_normalize", !auto, cx));
                    this.core.player.update(cx, |p, cx| p.apply_options(cx));
                }))).into_any_element());
            }
            1 => {
                body.push(
                    div()
                        .flex()
                        .flex_none()
                        .justify_between()
                        .p(px(4.0))
                        .rounded(px(10.0))
                        .bg(t.card)
                        .children([0.8f32, 0.9, 1.0, 1.15, 1.25, 1.35].map(|to| {
                            let on = (speed - to).abs() < 0.004;
                            div()
                                .id((to * 100.0) as usize)
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(46.0))
                                .h(px(30.0))
                                .rounded(px(7.0))
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(on, |d| d.bg(t.text).text_color(t.window))
                                .child(if to == 1.0 { "x1.0".into() } else { format!("x{to}") })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let core = this.core.clone();
                                    Dial::SpeedPitch.write(to, &core, cx);
                                    core.player.update(cx, |p, cx| p.save_sound(cx));
                                }))
                        }))
                        .into_any_element(),
                );
                body.extend(knobs(&[Dial::SpeedPitch, Dial::Speed, Dial::Pitch], cx));
                body.push(keep);
            }
            2 => body.extend(knobs(&[Dial::Gain, Dial::Reverb, Dial::Echo, Dial::Distortion], cx)),
            3 => {
                body.push(div().flex_none().py(px(8.0)).child(self.bands.clone()).into_any_element());
                body.extend(knobs(&[Dial::Low, Dial::Mid, Dial::High], cx));
            }
            _ => {
                body.push(div().flex().flex_none().justify_center().py(px(26.0)).text_size(px(40.0)).font_weight(FontWeight::BOLD).child(sleep).into_any_element());
                body.push(div().flex().flex_none().justify_center().gap(px(8.0)).child(button("sleep", if sleeping { "Change" } else { "Set timer" }).look(Look::Accent).click(|event, _, cx| super::bar::sleep_menu(event.position(), cx))).when(sleeping, |d| {
                    d.child(button("wake", "Turn off").click(cx.listener(|this, _, _, cx| this.core.player.update(cx, |p, cx| p.sleep_in(None, cx)))))
                }).into_any_element());
            }
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .mx(px(16.0))
                    .pt(px(14.0))
                    .pb(px(3.0))
                    .border_b_1()
                    .border_color(t.line)
                    .children(PANELS.into_iter().enumerate().map(|(at, (symbol, name))| {
                        icon_button(name, symbol).size(38.0, 18.0).color(if self.panel == at { t.text } else { t.muted }).tip(name).click(cx.listener(move |this, _, _, cx| {
                            this.panel = at;
                            cx.notify();
                        }))
                    }))
                    .child(icon_button("reset", "fx-reset").size(38.0, 17.0).tip("Reset audio settings").click(cx.listener(|this, _, _, cx| {
                        use_preset(&this.core.clone(), &json!({}), cx);
                        this.core.player.update(cx, |p, cx| {
                            p.apply_sound(cx, |p| p.hq_on = false);
                            p.save_sound(cx);
                        });
                    }))),
            )
            .child(div().id(("audio", self.panel)).flex().flex_col().flex_1().min_h_0().gap(px(4.0)).overflow_y_scroll().px(px(27.0)).pt(px(20.0)).pb(px(16.0)).children(body))
            .into_any_element()
    }

    fn flag(&self, key: &'static str, normal: bool, title: &'static str, hint: &'static str, after: fn(&Core, bool, &mut App), cx: &Context<Self>) -> Div {
        let on = self.core.store.read(cx).flag(key, normal);
        let core = self.core.clone();
        row(title, hint, cx).child(switch(key, on, cx).on_click(move |_, _, cx| {
            core.store.update(cx, |s, cx| s.set_flag(key, !on, cx));
            after(&core, !on, cx);
        }))
    }

    fn options(&self, key: &'static str, normal: &'static str, list: &'static [(&'static str, &'static str)], after: fn(&Core, &mut App), cx: &Context<Self>) -> Div {
        let own = self.core.store.read(cx).text(key);
        let own = if own.is_empty() { normal } else { own };
        div().flex().flex_wrap().justify_end().gap(px(6.0)).children(list.iter().map(|(value, label)| {
            let core = self.core.clone();
            chip(*value, *label, own == *value, cx).on_click(move |_, _, cx| {
                core.store.update(cx, |s, cx| s.set(key, value, cx));
                after(&core, cx);
            })
        }))
    }

    fn sound(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let t = theme(cx);
        let player = self.core.player.read(cx);
        let (hq_on, engine) = (player.hq_on, player.hq.engine.clone());
        let presets = div().flex().flex_wrap().gap(px(7.0)).children(preset_chips(&self.core, cx)).child(button("save", "Save current").icon("plus").look(Look::Ghost).click(cx.listener(|this, _, _, cx| save_preset(&this.core, cx))));
        let sleep = player.sleep_label().unwrap_or_else(|| "Off".into());
        let core = self.core.clone();
        let dials = |list: &[Dial]| list.iter().filter_map(|d| self.dial(*d, cx)).collect::<Vec<_>>();
        vec![
            group("Presets", cx).child(presets),
            group("Equalizer", cx)
                .child(div().p(px(16.0)).rounded(px(10.0)).bg(t.text.opacity(0.022)).child(self.bands.clone()))
                .children(dials(&[Dial::Low, Dial::Mid, Dial::High])),
            group("Effects", cx).children(dials(&[Dial::SpeedPitch, Dial::Speed, Dial::Pitch, Dial::Gain, Dial::Reverb, Dial::Echo, Dial::Distortion])),
            group("HQ enhancer", cx)
                .child(row("Enhance the sound", "Adds clarity and depth while the song plays", cx).child(switch("hq", hq_on, cx).on_click(move |_, _, cx| {
                    core.player.update(cx, |p, cx| {
                        p.apply_sound(cx, |p| p.hq_on = !hq_on);
                        p.save_sound(cx);
                    });
                })))
                .when(hq_on, |d| {
                    d.child(row("Engine", "", cx).child(div().flex().gap(px(6.0)).children(ENGINES.map(|(id, name)| {
                        chip(id, name, engine == id, cx).on_click(cx.listener(move |this, _, _, cx| {
                            this.core.player.update(cx, |p, cx| {
                                p.apply_sound(cx, |p| p.hq.engine = id.into());
                                p.save_sound(cx);
                            });
                        }))
                    }))))
                    .children(dials(&[Dial::Vocal, Dial::Air, Dial::Bass]))
                }),
            group("Sleep timer", cx).child(row("Stop the music", sleep, cx).child(button("sleep", "Set").icon("clock").click(|event, _, cx| super::bar::sleep_menu(event.position(), cx)))),
            group("Keep", cx).child(self.flag(
                "riff_persist_sound_settings",
                false,
                "Save sound settings",
                "Keep these when Riff restarts",
                |core, on, cx| {
                    if on {
                        core.player.update(cx, |p, cx| p.save_sound(cx));
                    }
                },
                cx,
            )),
        ]
    }

    fn pick_output(&self, event: &ClickEvent, cx: &mut Context<Self>) {
        let mut list = vec![("default".to_string(), "System default".to_string())];
        list.extend(self.outputs.clone());
        let choices = list.into_iter().map(|(id, name)| {
            let core = self.core.clone();
            choice("volume", name, move |_, cx| {
                core.store.update(cx, |s, cx| s.set("riff_audio_output_device", &id, cx));
                let id = id.clone();
                cx.spawn(async move |cx| {
                    if let Some(Err(problem)) = net::run(async move { outputs::select(&id).await }).await {
                        cx.update(|cx| toast(problem, cx));
                    }
                })
                .detach();
            })
        });
        open_menu(event.position(), choices.collect(), cx);
    }

    fn playback(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let device = self.core.store.read(cx).text("riff_audio_output_device");
        let device = self.outputs.iter().find(|(id, _)| id == device).map_or("System default".to_string(), |(_, name)| name.clone());
        vec![
            group("Songs", cx)
                .child(self.flag("riff_audio_normalize", false, "Same loudness for every song", "Turns loud songs down and quiet songs up", |core, _, cx| {
                    core.player.update(cx, |p, cx| p.apply_options(cx))
                }, cx)),
            group("Between songs", cx)
                .children(self.dial(Dial::Crossfade, cx))
                .child(self.flag("riff_autoplay", true, "Keep playing similar songs", "When the queue ends, Riff adds songs like the last one", |_, _, _| {}, cx)),
            group("Output", cx).child(
                row("Audio output device", device, cx).child(button("output", "Change").off(self.outputs.is_empty()).click(cx.listener(|this, e, _, cx| this.pick_output(e, cx)))),
            ),
        ]
    }

    fn look(&self, cx: &mut Context<Self>) -> Vec<Div> {
        const MODES: &[(&str, &str)] = &[("dark", "Dark"), ("light", "Light")];
        let t = theme(cx);
        let own = self.core.store.read(cx).text("riff_theme_accent").to_string();
        let swatches = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(8.0))
            .children(ACCENTS.map(|color| {
                let hex = format!("#{color:06x}");
                let on = own.eq_ignore_ascii_case(&hex);
                let core = self.core.clone();
                div()
                    .id(color as usize)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(26.0))
                    .rounded_full()
                    .bg(rgb(color))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .when(on, |d| d.child(icon("check", 15.0).text_color(rgb(0x15131f))))
                    .on_click(move |_, _, cx| {
                        core.store.update(cx, |s, cx| s.set("riff_theme_accent", &hex, cx));
                        refresh_theme(&core, cx);
                    })
            }))
            .child(button("custom", "Custom").click(cx.listener(move |this, _, _, cx| {
                let core = this.core.clone();
                let now = core.store.read(cx).text("riff_theme_accent").to_string();
                ask_text("Accent color, like #ff7a45", now, "Use", move |text, cx| {
                    if parse_color(&text).is_none() {
                        return toast("Write a color as # and six letters or digits", cx);
                    }
                    core.store.update(cx, |s, cx| s.set("riff_theme_accent", text.trim(), cx));
                    refresh_theme(&core, cx);
                }, cx);
            })));
        vec![
            group("Colors", cx)
                .child(row("Theme mode", "", cx).child(self.options("riff_theme_mode", if t.dark { "dark" } else { "light" }, MODES, refresh_theme, cx)))
                .child(row("Accent color", "Buttons, sliders and the playing song", cx).flex_col().items_start().child(swatches)),
        ]
    }

    fn interface(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let t = theme(cx);
        vec![
            group("Window", cx)
                .child(self.flag("riff_auto_mini_minimize", false, "Auto-show miniplayer on minimize", "It sits at the top of the screen and opens when you point at it", |_, _, _| {}, cx))
                .child(self.flag("riff_stage_visualizer", true, "Visualizer in the full-screen player", "", |_, _, _| {}, cx)),
            group("Keyboard shortcuts", cx).children(SHORTCUTS.map(|(keys, what)| {
                row(what, "", cx).min_h(px(42.0)).child(div().px(px(9.0)).py(px(3.0)).rounded(px(6.0)).bg(t.raised).text_size(px(12.5)).child(keys))
            })),
        ]
    }

    fn advanced(&self, cx: &mut Context<Self>) -> Vec<Div> {
        const QUALITY: &[(&str, &str)] = &[("low", "Low"), ("medium", "Medium"), ("high", "High"), ("max", "Max")];
        let many = paths::startup_flag("multiInstance");
        let shortcut = launcher::info()["installed"] == true;
        vec![
            group("Riff", cx)
                .child(row("Create app menu shortcut", if shortcut { "Added to your applications menu" } else { "Add Riff to your applications menu" }, cx).child(button("shortcut", if shortcut { "Add again" } else { "Create shortcut" }).click(cx.listener(|_, _, _, cx| {
                    let done = launcher::install();
                    toast(if done["ok"] == true { "Shortcut added".to_string() } else { done["error"].as_str().unwrap_or("Could not add it").to_string() }, cx);
                    cx.notify();
                }))))
                .child(row("Song quality", "Audio bitrate, used from the next song on", cx).child(self.options("riff_audio_quality", "medium", QUALITY, |_, _| {}, cx)))
                .child(self.flag("riff_tray_on_close", !cfg!(target_os = "linux"), "Minimize to tray on close", "Keep running in background when window is closed", |_, _, _| {}, cx))
                .child(row("Allow multiple instances", "Each one has its own settings", cx).child(switch("many", many, cx).on_click(cx.listener(move |_, _, _, cx| {
                    paths::write_startup_config("multiInstance", json!(!many));
                    cx.notify();
                })))),
            self.youtube(cx),
            self.proxy(cx),
        ]
    }

    fn account(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let t = theme(cx);
        let name = self.nickname(cx);
        let (old, core) = (name.clone(), self.core.clone());
        vec![
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(20.0))
                .h(px(110.0))
                .px(px(16.0))
                .mb(px(20.0))
                .rounded(px(10.0))
                .child(
                    div().id("avatar").relative().cursor_pointer().child(face(72.0, cx)).tooltip(tip("Change picture")).on_click(cx.listener(|_, _, _, cx| files::choose_avatar(cx))),
                )
                .child(heading(name).text_size(px(28.0)))
                .child(icon_button("rename", "edit").size(32.0, 15.0).tip("Change nickname").click(move |_, _, cx| {
                    let core = core.clone();
                    ask_text("Nickname", old.clone(), "Save", move |name, cx| core.store.update(cx, |s, cx| s.set("riff_user_nickname", name.trim(), cx)), cx)
                }))
                .child(div().flex_1())
                .child(button("picture", "Change picture").look(Look::Accent).click(|_, _, cx| files::choose_avatar(cx)))
                .when(!self.core.store.read(cx).text("riff_user_avatar").is_empty(), |d| d.child(button("no-picture", "Remove").click(|_, _, cx| files::set_avatar("", cx)))),
            self.sharing(cx),
            group("Riff account", cx)
                .child(row("Export Riff account (.rfacc)", "Save your playlists, favorites, history, and settings to a file", cx).child(button("account-out", "Export").look(Look::Accent).click(|_, _, cx| files::export_account(cx))))
                .child(row("Import Riff account (.rfacc)", "Restore your entire Riff account from a .rfacc backup file", cx).child(button("account-in", "Import").click(|_, _, cx| files::import_account(cx)))),
            div()
                .flex()
                .px(px(6.0))
                .text_size(px(13.0))
                .text_color(t.muted)
                .child("Riff made by rootless, support me:")
                .child(div().id("support").ml(px(4.0)).cursor_pointer().text_color(t.accent).child("t.me/riffplayer").on_click(|_, _, cx| cx.open_url("https://t.me/riffplayer")))
                .child(div().flex_1())
                .child(format!("v{}", updater::VERSION)),
        ]
    }

    fn nickname(&self, cx: &App) -> SharedString {
        let name = self.core.store.read(cx).text("riff_user_nickname").trim().to_string();
        if name.is_empty() { "User".into() } else { name.into() }
    }

    fn lyrics(&self, cx: &mut Context<Self>) -> Vec<Div> {
        const SOURCES: &[(&str, &str)] =
            &[("auto", "Auto"), ("lrclib", "LRCLIB"), ("musixmatch", "Musixmatch"), ("kugou", "KuGou"), ("netease", "NetEase"), ("genius", "Genius")];
        vec![group("Lists", cx).child(self.flag("riff_sp_table_cols", true, "Show table columns", "Album, plays and date added in playlists and liked songs, when there is room", |_, _, _| {}, cx)), group("Lyrics", cx).child(self.flag("riff_lyrics_fullscreen_only", true, "Show lyrics only in fullscreen mode", "Turn off to open them in the Now Playing panel too", |_, _, _| {}, cx)).child(row("Lyrics source", "Used from the next song on", cx).flex_col().items_start().child(self.options("riff_lyrics_source", "auto", SOURCES, |_, _| {}, cx).w_full().justify_start())).child(row("Translate into", "Turn translation on under the lyrics", cx).flex_col().items_start().child(self.options("riff_tr_lang", "en", LANGUAGES, |_, _| {}, cx).w_full().justify_start()))]
    }

    fn library(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let bytes = |key: &str| self.sizes[key].as_u64().unwrap_or(0);
        let limit = storage::cache_limit()["limitGb"].as_u64().unwrap_or(5);
        let downloads = paths::resolve_download_dir().unwrap_or_else(paths::default_download_dir);
        let ready = |key: &str| if self.tools[key] == true { "ready" } else { "missing" };
        let t = theme(cx);
        let part = |name, key: &str, color| Part { name, value: bytes(key), color: slot(color, t.dark) };
        let parts = [
            part("Saved songs", "tracks", 0),
            part("Covers", "covers", 1),
            part("Lyrics and lists", "lyrics", 2),
            part("Tools, yt-dlp and ffmpeg", "tools", 3),
            part("Your own music", "library", 4),
            part("Everything else", "other", 5),
        ];
        let total = bytes("total");
        let change = total as f64 - self.disk.read(cx).first();
        let moved = match change {
            c if c >= 1000.0 => format!("{} added since you opened this page", size(c as u64)),
            c if c <= -1000.0 => format!("{} freed since you opened this page", size(-c as u64)),
            _ => "No change since you opened this page".into(),
        };
        let kept = bytes("tracks") + bytes("covers");
        let room = if limit == 0 { "No limit is set".to_string() } else { format!("{} of {limit} GB used by songs and covers", size(kept)) };
        let meter = |part: f64| div().h(px(8.0)).w_full().rounded_full().bg(t.active).child(div().h_full().when(part > 0.0, |d| d.min_w(px(3.0))).w(relative(part.clamp(0.0, 1.0) as f32)).rounded_full().bg(slot(0, t.dark)));
        let (disk, free) = (bytes("disk"), bytes("free"));
        let limits = [(1, "1 GB"), (5, "5 GB"), (10, "10 GB"), (0, "No limit")].map(|(gb, name)| {
            chip(name, name, limit == gb, cx).on_click(cx.listener(move |_, _, _, cx| {
                storage::set_cache_limit(&json!(gb));
                cx.notify();
            }))
        });
        let this = cx.entity().downgrade();
        let choose = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let this = this.clone();
            files::choose_downloads(cx, move |cx| {
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        };
        let clear = cx.listener(|_, _, _, cx| {
            let this = cx.entity().downgrade();
            ask_sure("Clear the cache?", "Stored songs and covers are deleted and load again when you need them. Your library and downloads stay.", "Clear", move |cx| {
                storage::clear_cache();
                let _ = this.update(cx, |_, cx| cx.notify());
            }, cx);
        });
        vec![
            group("Used by Riff", cx).child(
                panel(cx)
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(14.0))
                            .child(div().flex_1().child(heading(if self.sizes.is_null() { "Measuring…".to_string() } else { size(total) }).text_size(px(34.0))).child(div().text_color(t.muted).child(moved)))
                            .child(button("clear", "Clear cache").click(clear)),
                    )
                    .child(segments(&parts, total))
                    .child(legend(&parts, |v| size(v as u64), t.muted)),
            ),
            group("Size over time", cx).child(panel(cx).child(self.disk.clone())),
            group("Limits", cx)
                .child(
                    panel(cx)
                        .child(div().flex().items_center().child(div().flex_1().child(div().text_size(px(15.5)).child("Cache limit")).child(div().text_color(t.muted).child(room))).child(div().flex().gap(px(6.0)).children(limits)))
                        .when(limit > 0, |d| d.child(meter(kept as f64 / (limit as f64 * 1e9)))),
                )
                .when(disk > 0, |d| {
                    d.child(panel(cx).child(div().child(div().text_size(px(15.5)).child("This disk")).child(div().text_color(t.muted).child(format!("{} free of {}", size(free), size(disk))))).child(meter(1.0 - free as f64 / disk as f64)))
                }),
            group("Your music", cx)
                .child(
                    row("Songs on this computer", "They show up in My files", cx)
                        .child(button("files", "Add files").click(|_, _, cx| files::add_music(false, cx)))
                        .child(button("folder", "Add folder").click(|_, _, cx| files::add_music(true, cx))),
                )
                .child(
                    row("Playlists", "Saved as one JSON file", cx)
                        .child(button("in", "Import").click(|_, _, cx| files::import_playlists(cx)))
                        .child(button("out", "Export").click(|_, _, cx| files::export_playlists(cx))),
                ),
            group("Folders", cx)
                .child(row("Download format", "", cx).child(self.options("riff_download_format", "mp3", FORMATS, |_, _| {}, cx)))
                .child(
                    row("Download folder", downloads.display().to_string(), cx)
                        .child(button("open", "Open").click(move |_, _, cx| {
                            let _ = std::fs::create_dir_all(&downloads);
                            cx.open_with_system(&downloads);
                        }))
                        .child(button("choose", "Change").click(choose)),
                )
                .child(row("Music folder", paths::DATA_DIR.display().to_string(), cx).child(button("data", "Open").click(|_, _, cx| cx.open_with_system(&paths::DATA_DIR)))),
            group("Tools", cx).child(row("Required tools", format!("yt-dlp {}, ffmpeg {}", ready("ytDlp"), ready("ffmpeg")), cx)),
        ]
    }

    fn connect_lastfm(&mut self, cx: &mut Context<Self>) {
        let store = self.core.store.read(cx);
        let keys = json!({ "apiKey": store.text("riff_lastfm_apikey"), "apiSecret": store.text("riff_lastfm_apisecret") });
        self.connecting = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = net::post("/api/lastfm/token", keys.clone()).await;
            let mut problem = reply["error"].as_str().filter(|e| !e.is_empty()).unwrap_or("Last.fm did not answer").to_string();
            if let (Some(token), Some(url)) = (reply["token"].as_str().filter(|t| !t.is_empty()), reply["authUrl"].as_str()) {
                cx.update(|cx| cx.open_url(url));
                problem = "Last.fm was not connected in time".into();
                for _ in 0..60 {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    let mut body = keys.clone();
                    body["token"] = json!(token);
                    let session = net::post("/api/lastfm/session", body).await;
                    if let Some(key) = session["sessionKey"].as_str().filter(|k| !k.is_empty()) {
                        let name = session["username"].as_str().or(session["name"].as_str()).unwrap_or("Connected").to_string();
                        let _ = this.update(cx, |this, cx| {
                            this.core.store.update(cx, |s, cx| {
                                s.set("riff_lastfm_sk", key, cx);
                                s.set("riff_lastfm_user", name, cx);
                                s.set_flag("riff_lastfm_enabled", true, cx);
                            });
                        });
                        problem.clear();
                        break;
                    }
                    if this.update(cx, |_, _| ()).is_err() {
                        return;
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.connecting = false;
                toast(if problem.is_empty() { "Last.fm is connected".into() } else { problem }, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn connections(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let store = self.core.store.read(cx);
        let linked = !store.text("riff_lastfm_sk").is_empty();
        let keyed = !store.text("riff_lastfm_apikey").is_empty() && !store.text("riff_lastfm_apisecret").is_empty();
        let user = store.text("riff_lastfm_user").to_string();
        let on = storage::discord_enabled();
        let ask = |id: &'static str, title: &'static str, key: &'static str| {
            let core = self.core.clone();
            button(id, title).click(move |_, _, cx| {
                let (core, now) = (core.clone(), core.store.read(cx).text(key).to_string());
                ask_text(title, now, "Save", move |text, cx| core.store.update(cx, |s, cx| s.set(key, text, cx)), cx);
            })
        };
        let again: fn(&Core, bool, &mut App) = |core, _, cx| core.player.update(cx, |p, cx| p.presence(cx));
        let state = if linked { format!("Connected as {user}") } else if keyed { "Not connected".into() } else { "Add your Last.fm API key and secret first".into() };
        let core = self.core.clone();
        vec![
            group("Import", cx).child(
                row("Playlist from a link", "Spotify, Apple Music, YouTube, SoundCloud, Deezer, Yandex Music, VK, TikTok", cx).child(button("link", "Import").look(Look::Accent).click(|_, _, cx| actions::import_link(cx))),
            ),
            group("Discord", cx)
                .child(row("Show what you play", "Discord has to be running on this computer", cx).child(switch("discord", on, cx).on_click(cx.listener(move |this, _, _, cx| {
                    {
                        let _guard = net::runtime().enter();
                        storage::set_discord_enabled(!on);
                        discord::set_enabled(!on);
                    }
                    this.core.store.update(cx, |s, cx| s.set_flag("riff_discord_rpc", !on, cx));
                    this.core.player.update(cx, |p, cx| p.presence(cx));
                    cx.notify();
                }))))
                .child(self.flag("riff_discord_artist_status", true, "Show the artist in your status", "", again, cx))
                .child(self.flag("riff_discord_rpc_source_icon", true, "Show where the song comes from", "", again, cx)),
            group("Last.fm", cx)
                .child(
                    row("Account", state, cx)
                        .when(!linked, |d| {
                            d.child(ask("key", "API key", "riff_lastfm_apikey"))
                                .child(ask("secret", "API secret", "riff_lastfm_apisecret"))
                                .child(button("connect", if self.connecting { "Waiting for Last.fm…" } else { "Connect" }).look(Look::Accent).off(!keyed || self.connecting).click(cx.listener(|this, _, _, cx| this.connect_lastfm(cx))))
                        })
                        .when(linked, |d| {
                            d.child(button("leave", "Disconnect").click(move |_, _, cx| {
                                core.store.update(cx, |s, cx| {
                                    s.set("riff_lastfm_sk", "", cx);
                                    s.set("riff_lastfm_user", "", cx);
                                });
                            }))
                        }),
                )
                .child(self.flag("riff_lastfm_enabled", true, "Send songs you play", "After half of a song, or four minutes", |_, _, _| {}, cx)),
        ]
    }

    fn memory(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let t = theme(cx);
        let bytes = |key: &str| self.memory[key].as_u64().unwrap_or(0);
        let (total, used, whole) = (bytes("total"), bytes("systemUsed"), bytes("systemTotal").max(1));
        let helpers = bytes("other") + bytes("page") + bytes("network");
        let held = (self.pictures as u64).min(bytes("app"));
        let part = |name, value, color| Part { name, value, color: slot(color, t.dark) };
        let parts = [part("Riff itself", bytes("app") - held, 0), part("Pictures ready to draw", held, 1), part("Helpers, like yt-dlp", helpers, 2)];
        let ram = self.ram.read(cx);
        let stat = |name: &'static str, value: f64| {
            div().flex().flex_col().items_end().child(div().text_size(px(13.0)).text_color(t.muted).child(name)).child(div().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child(size(value as u64)))
        };
        let (average, peak) = (stat("Average", ram.average()), stat("Peak", ram.peak()));
        vec![
            group("Used by Riff", cx)
                .child(
                    panel(cx)
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .gap(px(28.0))
                                .child(div().flex_1().child(heading(size(total)).text_size(px(34.0))).child(div().text_color(t.muted).child(format!("{:.1}% of this computer's memory", total as f64 / whole as f64 * 100.0))))
                                .child(average)
                                .child(peak),
                        )
                        .child(self.ram.clone()),
                )
                .child(panel(cx).child(segments(&parts, total)).child(legend(&parts, |v| size(v as u64), t.muted))),
            group("This computer", cx).child(
                panel(cx)
                    .child(div().child(heading(format!("{:.0}% in use", used as f64 / whole as f64 * 100.0)).text_size(px(22.0))).child(div().text_color(t.muted).child(format!("{} of {}, all programs together", size(used), size(whole)))))
                    .child(self.computer.clone()),
            ),
            group("Free memory", cx).child(row("Clear the RAM cache", "Drops pictures that are not on screen. They load again when needed.", cx).child(button("free", "Clear").click(cx.listener(|_, _, _, cx| {
                let before = pictures::held(cx);
                pictures::trim(0, cx);
                let freed = before.saturating_sub(pictures::held(cx));
                toast(format!("Freed {}", size(freed as u64)), cx);
            })))),
        ]
    }

    fn update_row(&self, cx: &mut Context<Self>) -> Div {
        let updater = updater::updater(cx);
        let state = updater.read(cx).state.clone();
        let release = updater.read(cx).release.clone();
        let version = release.as_ref().map(|r| r.version.clone()).unwrap_or_default();
        let hint = match &state {
            State::Idle => format!("Version {}", updater::VERSION),
            State::Checking => "Checking…".into(),
            State::Latest => format!("Version {} is the newest", updater::VERSION),
            State::Found => format!("Version {version} is available"),
            State::Loading(percent) => format!("Downloading version {version}… {percent}%"),
            State::Ready => format!("Version {version} is downloaded and its signature is correct"),
            State::Installing => "Installing…".into(),
            State::Installed => "Installed. Restart Riff to use it.".into(),
            State::Failed(problem) => problem.clone(),
        };
        let act = |id: &'static str, label: &'static str, run: fn(&mut updater::Updater, &mut Context<updater::Updater>)| {
            let updater = updater.clone();
            button(id, label).look(Look::Accent).click(move |_, _, cx| updater.update(cx, run))
        };
        let t = theme(cx);
        row("Riff", hint, cx).map(|d| match state {
            State::Checking | State::Loading(_) | State::Installing => d.child(spinner(18.0, t.muted)),
            State::Found => d.child(button("notes", "What's new").click(move |_, _, cx| cx.open_url(&format!("{}/tag/v{version}", updater::RELEASES)))).child(act("download", "Download", |u, cx| u.download(cx))),
            State::Ready if updater::can_install() => d.child(act("install", "Install", |u, cx| u.install(cx))),
            State::Ready => d.child(button("page", "Open the download page").click(|_, _, cx| cx.open_url(updater::RELEASES))),
            State::Installed => d.child(button("restart", "Restart").look(Look::Accent).click(|_, _, cx| cx.defer(crate::desktop::restart))),
            _ => d.child(act("check", "Check for updates", |u, cx| u.check(false, cx)).look(Look::Plain)),
        })
    }

    fn about(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let t = theme(cx);
        let link = |id: &'static str, label: &'static str, url: &'static str| button(id, label).click(move |_, _, cx| cx.open_url(url));
        let rust: gpui::Hsla = rgb(0xfa6b1f).into();
        let pill = |text: SharedString| div().px(px(10.0)).py(px(3.0)).rounded_full().bg(t.text.opacity(0.08)).text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child(text);
        let tile = |name: &'static str, what: &'static str| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(170.0))
                .gap(px(4.0))
                .p(px(16.0))
                .rounded(px(10.0))
                .bg(t.text.opacity(0.022))
                .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(name))
                .child(div().text_size(px(14.0)).text_color(t.muted).child(what))
        };
        vec![
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(22.0))
                .mb(px(20.0))
                .p(px(24.0))
                .rounded(px(14.0))
                .bg(gpui::linear_gradient(100.0, gpui::linear_color_stop(rust.opacity(0.24), 0.0), gpui::linear_color_stop(rust.opacity(0.03), 1.0)))
                .child(logo(92.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.0))
                        .child(heading("Riff").text_size(px(36.0)))
                        .child(div().text_size(px(15.5)).text_color(t.text.opacity(0.8)).child("A light, fast music player for YouTube Music, SoundCloud and your own files."))
                        .child(div().flex().flex_wrap().gap(px(7.0)).mt(px(4.0)).child(pill(format!("Version {}", updater::VERSION).into())).child(pill("Open source, AGPL 3.0".into()))),
                ),
            group("The project", cx)
                .child(div().mb(px(8.0)).text_size(px(15.5)).line_height(px(23.0)).child("Riff began as an Electron app. This version is rebuilt from scratch in Rust, with no browser inside. In our tests it used about a quarter of the memory."))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(tile("Rust", "The language the whole app is written in"))
                        .child(tile("GPUI", "Draws the interface on your graphics card. Made for the Zed editor."))
                        .child(tile("Symphonia", "Decodes the music for Riff's own sound engine")),
                ),
            group("Made by", cx)
                .child(row("arZenox", "Built the Rust version", cx).child(link("arzenox", "GitHub", "https://github.com/arzenoxw8/riff-rust-port")).child(link("problem", "Report a problem", "https://github.com/arzenoxw8/riff-rust-port/issues")))
                .child(
                    row("rootless", "Created the original Riff, its design and its idea", cx)
                        .child(link("original", "GitHub", "https://github.com/rootscripts/riff"))
                        .child(link("rootless", "Telegram", "https://t.me/riffplayer"))
                        .child(link("coffee", "Buy a coffee", "https://ko-fi.com/rootlesszen")),
                ),
            group("Updates", cx).child(self.update_row(cx)),
            group("Help", cx)
                .child(row("Diagnostics", "Copy details to include in a bug report", cx).child(button("copy", "Copy").click(|_, _, cx| files::copy_diagnostics(cx))))
                .child(row("Logs", "Open the folder that holds the log files", cx).child(button("logs", "Open folder").click(|_, _, cx| cx.open_with_system(&logger::dir())))),
        ]
    }

    fn menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let wanted = self.find.read(cx).text().trim().to_lowercase();
        let account = self.tab == Tab::Account;
        let entry = |id: SharedString, on: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(9.0))
                .px(px(11.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .text_size(px(16.0))
                .font_weight(FontWeight::MEDIUM)
                .map(|d| if on { d.bg(t.accent).text_color(t.on_accent) } else { d.hover(|s| s.bg(t.hover)) })
        };
        let list: Vec<AnyElement> = if wanted.is_empty() {
            TABS.iter()
                .map(|&(tab, name, symbol)| {
                    let on = self.tab == tab;
                    entry(name.into(), on)
                        .h(px(34.0))
                        .child(icon(symbol, 16.0).text_color(if on { t.on_accent } else { t.text }))
                        .child(div().truncate().child(name))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(tab, cx)))
                        .into_any_element()
                })
                .collect()
        } else {
            PLACES
                .iter()
                .filter(|(name, _)| name.to_lowercase().contains(&wanted))
                .map(|&(name, tab)| entry(name.into(), false).py(px(7.0)).text_size(px(14.0)).child(name).on_click(cx.listener(move |this, _, _, cx| this.open(tab, cx))).into_any_element())
                .collect()
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .w(px(191.0))
            .p(px(9.0))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(9.0))
                    .h(px(34.0))
                    .mt(px(5.0))
                    .mb(px(10.0))
                    .px(px(11.0))
                    .rounded(px(8.0))
                    .bg(t.text.opacity(0.03))
                    .text_size(px(13.0))
                    .child(icon("search", 16.0).text_color(t.text))
                    .child(self.find.clone()),
            )
            .child(div().id("tabs").flex().flex_col().flex_1().min_h_0().gap(px(4.0)).overflow_y_scroll().children(list))
            .child(
                entry("me".into(), account)
                    .h(px(43.0))
                    .child(face(27.0, cx))
                    .child(div().min_w_0().child(div().truncate().text_size(px(15.5)).font_weight(FontWeight::SEMIBOLD).child(self.nickname(cx))).child(div().text_size(px(12.5)).child("Account")))
                    .on_click(cx.listener(|this, _, _, cx| this.open(Tab::Account, cx))),
            )
            .into_any_element()
    }
}

pub fn face(size: f32, cx: &App) -> Div {
    let (t, core) = (theme(cx), core(cx));
    let store = core.store.read(cx);
    let picture = store.text("riff_user_avatar").trim().to_string();
    let circle = div().flex().flex_none().items_center().justify_center().size(px(size)).rounded_full().overflow_hidden();
    if !picture.is_empty() {
        return circle.child(crate::pictures::portrait(picture, size));
    }
    let deep = gpui::Hsla { h: (t.accent.h + 0.09).fract(), l: t.accent.l * 0.62, ..t.accent };
    let initial = store.text("riff_user_nickname").trim().chars().next().map(|c| c.to_uppercase().to_string());
    circle
        .bg(gpui::linear_gradient(150.0, gpui::linear_color_stop(t.accent, 0.0), gpui::linear_color_stop(deep, 1.0)))
        .text_color(gpui::white())
        .map(|d| match initial {
            Some(letter) => d.child(div().font_family(crate::assets::display_font()).text_size(px(size * 0.42)).line_height(px(size)).font_weight(FontWeight::BOLD).child(letter)),
            None => d.child(icon("user", size * 0.52).text_color(gpui::white())),
        })
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.audio {
            return self.popover(cx);
        }
        let t = theme(cx);
        let (name, body) = match self.tab {
            Tab::Interface => ("Interface", self.interface(cx)),
            Tab::Theme => ("Theme", self.look(cx)),
            Tab::Banners => ("Banners", self.banners(cx)),
            Tab::Tracks => ("Tracks", self.playback(cx).into_iter().chain(self.lyrics(cx)).collect()),
            Tab::Links => ("Integrations", self.connections(cx)),
            Tab::Storage => ("Storage", self.library(cx)),
            Tab::Memory => ("Memory (RAM)", self.memory(cx)),
            Tab::About => ("About", self.about(cx)),
            Tab::Advanced => ("Advanced", self.advanced(cx)),
            Tab::Themes => ("Custom themes", vec![self.themes(cx)]),
            Tab::Account => ("Account", self.account(cx)),
            Tab::Audio => ("Audio", self.sound(cx)),
        };
        div()
            .relative()
            .flex()
            .size_full()
            .child(self.menu(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(t.text.opacity(0.008))
                    .child(div().flex_none().px(px(24.0)).pt(px(26.0)).pb(px(14.0)).text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.text.opacity(0.7)).child(name))
                    .child(div().id(name).flex_1().min_h_0().overflow_y_scroll().pl(px(24.0)).pr(px(72.0)).pb(px(20.0)).child(div().flex().flex_col().max_w(px(900.0)).children(body))),
            )
            .child(
                div()
                    .absolute()
                    .top(px(18.0))
                    .right(px(18.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("shut")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(32.0))
                            .rounded_full()
                            .border_1()
                            .border_color(t.muted)
                            .cursor_pointer()
                            .hover(|s| s.bg(t.hover))
                            .child(icon("close", 13.0).text_color(t.text))
                            .on_click(|_, _, cx| super::shell(cx, |s, cx| s.shut_settings(cx))),
                    )
                    .child(div().text_size(px(9.0)).font_weight(FontWeight::BOLD).text_color(t.muted).child("ESC")),
            )
            .into_any_element()
    }
}
