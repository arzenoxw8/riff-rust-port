use super::addons::{Addons, Turn};
use super::equalizer::{Changed, Equalizer};
use super::graph::{Graph, Part, Range, legend, segments, slot};
use super::{Core, ask_sure, ask_text, core, open_menu, toast};
use crate::input::{TextInput, Typed};
use crate::motion::{ease, hover, rise};
use crate::pictures::{self, Paint, backdrop, logo};
use crate::player::{read_sound, write_sound};
use crate::theme::{Theme, parse_color, theme};
use crate::updater::{self, State};
use crate::widgets::{Aim, here, here_first, Look, PHONE, Slide, Slider, button, chip, choice, heading, icon, icon_button, spinner, switch, tip, tv};
use crate::{actions, files, net};
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px, relative, rgb,
};
use riff_core::{discord, google, lan, launcher, logger, memory, outputs, paths, storage, themes};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Home,
    Interface,
    Theme,
    Banners,
    Tracks,
    Links,
    Storage,
    Memory,
    About,
    Advanced,
    Plugins,
    Converter,
    Account,
    Audio,
}

type Section = (Tab, &'static str, &'static str, &'static str, u32);

const SECTIONS: [Section; 13] = [
    (Tab::Account, "Account", "You, your devices and your backup", "user", 0xf0527a),
    (Tab::Theme, "Theme", "Colors for the whole app", "nav-theme", 0xa56bff),
    (Tab::Banners, "Banners", if PHONE { "Pictures behind your playlists" } else { "Pictures behind your playlists and the window" }, "nav-banners", 0xff8a3d),
    (Tab::Interface, "Interface", if PHONE { "How the player looks" } else { "The window, the mini player and shortcuts" }, "nav-interface", 0x4c8dff),
    (Tab::Audio, "Sound", "Equalizer, speed and effects", "audio", 0x2fb98a),
    (Tab::Tracks, "Tracks", "How songs play, and their lyrics", "nav-tracks", 0xe2b33c),
    (Tab::Links, "Integrations", "Other services Riff can work with", "nav-links", 0x5b6cff),
    (Tab::Plugins, "Plugins", "Add new things to Riff", "nav-plugins", 0xe05fc0),
    (Tab::Converter, "Plugin Converter", "Turns plugins from the old Riff into .rrpl files", "nav-convert", 0x35b5c9),
    (Tab::Storage, "Storage", if PHONE { "What Riff keeps here" } else { "What Riff keeps on this computer" }, "nav-storage", 0x3f9fe0),
    (Tab::Memory, "Memory", "Live, updated every second", "nav-memory", 0x7bb342),
    (Tab::Advanced, "Advanced", "Quality, accounts and network", "nav-advanced", 0x8790a5),
    (Tab::About, "About", "The project and its people", "nav-about", 0xfa6b1f),
];

fn shown(tab: Tab) -> &'static Section {
    SECTIONS.iter().find(|s| s.0 == tab).unwrap_or(&SECTIONS[0])
}

fn paint(color: u32) -> gpui::Hsla {
    rgb(color).into()
}

const PLACES: [(&str, Tab); 46] = [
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
    ("Theme files", Tab::Theme),
    ("Riff plugins (.rrpl)", Tab::Plugins),
    ("Open plugins folder", Tab::Plugins),
    ("Convert old .js plugins", Tab::Converter),
    ("Nickname", Tab::Account),
    ("Wi-Fi sync", Tab::Account),
    ("Riff account file (.rfacc)", Tab::Account),
    ("Equalizer, speed, reverb, sleep timer", Tab::Audio),
];

const DESKTOP_ONLY: [&str; 14] = [
    "Mini player when minimized",
    "Keyboard shortcuts",
    "Audio output device",
    "Show lyrics only in fullscreen mode",
    "Show table columns",
    "Discord",
    "Download format",
    "Download folder",
    "Music folder",
    "Create app menu shortcut",
    "YouTube account",
    "Minimize to tray on close",
    "Allow multiple instances",
    "Open plugins folder",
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
    addons: Entity<Addons>,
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

#[derive(IntoElement)]
pub struct Group {
    title: SharedString,
    plain: bool,
    tall: f32,
    children: Vec<AnyElement>,
}

pub fn group(title: impl Into<SharedString>) -> Group {
    Group { title: title.into(), plain: false, tall: 0.0, children: Vec::new() }
}

fn loose(child: impl IntoElement) -> Group {
    Group { title: SharedString::default(), plain: true, tall: 0.0, children: vec![child.into_any_element()] }
}

impl Group {
    fn tall(mut self, rows: f32) -> Self {
        self.tall = rows;
        self
    }
}

fn columns(groups: Vec<Group>, two: bool) -> Div {
    let mut page = div().flex().flex_col().w_full();
    let mut wait: Vec<Group> = Vec::new();
    let flush = |page: Div, wait: &mut Vec<Group>| {
        if !two || wait.len() < 2 {
            return page.children(wait.drain(..));
        }
        let mut sides: [(f32, Vec<Group>); 2] = [(0.0, Vec::new()), (0.0, Vec::new())];
        for group in wait.drain(..) {
            let side = usize::from(sides[1].0 < sides[0].0);
            sides[side].0 += 1.0 + group.children.len() as f32 + group.tall;
            sides[side].1.push(group);
        }
        page.child(div().flex().items_start().gap(px(24.0)).children(sides.map(|(_, list)| div().flex().flex_col().flex_1().min_w_0().children(list))))
    };
    for group in groups {
        if group.plain {
            page = flush(page, &mut wait).child(group);
        } else {
            wait.push(group);
        }
    }
    flush(page, &mut wait)
}

impl ParentElement for Group {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Group {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = theme(cx);
        let whole = div().flex().flex_none().flex_col().mb(px(28.0));
        if self.plain {
            return whole.children(self.children);
        }
        whole.child(heading(self.title).ml(px(6.0)).mb(px(11.0)).text_size(px(17.0))).child(
            card(cx).p(px(6.0)).children(self.children.into_iter().map(|child| div().rounded(px(14.0)).hover(|s| s.bg(t.text.opacity(0.04))).child(child))),
        )
    }
}

fn card(cx: &App) -> Div {
    let t = theme(cx);
    div().flex().flex_none().flex_col().rounded(px(20.0)).bg(t.text.opacity(0.055))
}

fn boxed(row: Div, cx: &App) -> AnyElement {
    row.flex_none().rounded(px(16.0)).bg(theme(cx).text.opacity(0.05)).into_any_element()
}

fn segmented(cx: &App) -> Div {
    div().flex().flex_none().gap(px(2.0)).p(px(3.0)).rounded_full().bg(theme(cx).text.opacity(0.07))
}

fn segment(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(28.0))
        .px(px(13.0))
        .rounded_full()
        .aim()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .map(|d| if on { d.bg(t.accent).text_color(t.on_accent) } else { d.text_color(t.muted).hover(|s| s.text_color(t.text)) })
        .child(label.into())
}

fn panel() -> Div {
    div().flex().flex_none().flex_col().gap(px(14.0)).p(px(14.0))
}

pub fn row(title: impl Into<SharedString>, hint: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    let hint = hint.into();
    div()
        .flex()
        .items_center()
        .gap(px(14.0))
        .min_h(px(58.0))
        .px(px(14.0))
        .py(px(10.0))
        .when(PHONE, |d| d.flex_wrap().gap_y(px(8.0)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .map(|d| if PHONE { d.min_w(px(176.0)) } else { d.min_w_0() })
                .gap(px(1.0))
                .child(div().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).child(title.into()))
                .when(!hint.is_empty(), |d| d.child(div().text_size(px(13.0)).text_color(t.muted).child(hint))),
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

struct Preset {
    name: String,
    settings: Value,
    own: Option<Value>,
}

fn presets(core: &Core, cx: &App) -> Vec<Preset> {
    let ready = PRESETS.iter().map(|(name, settings)| Preset { name: name.to_string(), settings: serde_json::from_str(settings).unwrap_or(Value::Null), own: None });
    let own = core.store.read(cx).parsed("devsize_custom_presets");
    let own = own.as_array().into_iter().flatten().map(|p| Preset { name: p["name"].as_str().unwrap_or("Preset").to_string(), settings: p["settings"].clone(), own: Some(p["id"].clone()) });
    ready.chain(own).collect()
}

fn delete_preset(core: &Core, id: &Value, cx: &mut App) {
    core.store.update(cx, |s, cx| {
        let mut list = s.parsed("devsize_custom_presets").as_array().cloned().unwrap_or_default();
        list.retain(|p| p["id"] != *id);
        s.set("devsize_custom_presets", Value::Array(list), cx);
    });
}

fn describe(sound: &crate::sound::Settings) -> String {
    let times = |n: f32| format!("{}\u{d7}", (n * 100.0).round() / 100.0);
    let mut parts = Vec::new();
    if sound.speed != 1.0 {
        parts.push(format!("{} speed, same pitch", times(sound.speed)));
    }
    if sound.speed_pitch != 1.0 {
        parts.push(format!("{} speed", times(sound.speed_pitch)));
    }
    if sound.pitch != 0.0 {
        parts.push(format!("pitch {:+}", sound.pitch));
    }
    for (name, level) in [("reverb", sound.reverb), ("echo", sound.echo), ("distortion", sound.distortion)] {
        if level > 0.0 {
            parts.push(format!("{level:.0}% {name}"));
        }
    }
    if sound.eq != [0.0; 3] || sound.bands != [0.0; 10] {
        parts.push("own equalizer".into());
    }
    if sound.volume != 1.0 {
        parts.push(format!("{:.0}% volume", sound.volume * 100.0));
    }
    if parts.is_empty() { "The song as it is".into() } else { parts.join(", ") }
}

pub fn presets_height(cx: &App) -> f32 {
    142.0 + presets(&core(cx), cx).len() as f32 * 66.0
}

pub fn preset_cards(core: &Core, cx: &App) -> Vec<AnyElement> {
    const LOOKS: [(&str, u32); 7] =
        [("note", 0x8790a5), ("fx-tempo", 0x4c8dff), ("flame", 0xff8a3d), ("fx-sleep", 0x5b6cff), ("fx-enhance", 0xe05fc0), ("fx-effects", 0xf0527a), ("save-preset", 0x2fb98a)];
    let now = core.player.read(cx).sound.clone();
    presets(core, cx)
        .into_iter()
        .enumerate()
        .map(|(at, preset)| {
            let sound = read_sound(&preset.settings);
            let (symbol, color) = LOOKS[at.min(LOOKS.len() - 1)];
            let (on, about, color) = (sound == now, describe(&sound), paint(color));
            let (use_core, drop_core) = (core.clone(), core.clone());
            let (name, own, settings) = (preset.name, preset.own, preset.settings);
            hover(("preset-card", at), move |part, window, cx| {
                let t = theme(cx);
                let lit = ease(("preset-lit", at), if on { 1.0 } else { 0.0 }, 220, window, cx);
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(13.0))
                    .h(px(60.0))
                    .px(px(9.0))
                    .rounded(px(16.0))
                    .aim()
                    .bg(t.card.blend(t.text.opacity(0.035 + 0.045 * part)).blend(color.opacity(0.26 * lit)))
                    .child(div().flex().flex_none().items_center().justify_center().size(px(42.0)).rounded(px(13.0)).bg(t.card.blend(color.opacity(0.35 + 0.4 * lit.max(part * 0.5)))).child(icon(symbol, 20.0).text_color(if t.dark { gpui::white() } else { t.text })))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(name))
                            .child(div().truncate().text_size(px(12.5)).text_color(t.text.opacity(0.62)).child(about)),
                    )
                    .when_some(own.filter(|_| part > 0.0), |d, id| {
                        d.child(div().opacity(part).child(icon_button(("preset-gone", at), "trash").size(30.0, 14.0).tip("Delete preset").click(move |_, _, cx| {
                            cx.stop_propagation();
                            delete_preset(&drop_core, &id, cx)
                        })))
                    })
                    .when(lit > 0.0, |d| d.child(div().flex_none().mr(px(6.0)).opacity(lit).child(icon("check", 15.0).text_color(t.text))))
            })
            .click(move |_, _, cx| use_preset(&use_core, &settings, cx))
            .into_any_element()
        })
        .collect()
}

pub fn refresh_theme(core: &Core, cx: &mut App) {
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
        let addons = cx.new(Addons::new);
        watch.push(cx.subscribe(&addons, |this, _, turn: &Turn, cx| {
            let tab = if matches!(turn, Turn::Converter) { Tab::Converter } else { Tab::Plugins };
            this.open(tab, cx);
        }));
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
        let mut page = Self {
            core,
            tab: if audio { Tab::Audio } else { Tab::Home },
            audio,
            panel: 1,
            find,
            dials,
            bands,
            memory: Value::Null,
            ram,
            computer,
            disk,
            addons,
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
        };
        if !audio {
            page.open(Tab::Home, cx);
        }
        page
    }

    fn refresh_dials(&self, cx: &mut Context<Self>) {
        for (dial, slider) in &self.dials {
            let at = dial.part(dial.read(&self.core, cx));
            slider.update(cx, |s, cx| s.set(at, cx));
        }
        cx.notify();
    }

    pub fn show_sound(&mut self, cx: &mut Context<Self>) {
        self.open(Tab::Audio, cx);
    }

    pub fn show_account(&mut self, cx: &mut Context<Self>) {
        self.open(Tab::Account, cx);
    }

    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.audio || self.tab == Tab::Home {
            return false;
        }
        self.open(Tab::Home, cx);
        true
    }

    fn open(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.find.update(cx, |f, cx| f.set("", cx));
        cx.notify();
        match tab {
            Tab::Home => {
                cx.spawn(async move |this, cx| {
                    let used = net::run(async { tokio::task::spawn_blocking(memory::usage).await.unwrap_or(Value::Null) }).await.unwrap_or(Value::Null);
                    let sizes = cx.background_executor().spawn(async { storage::breakdown() }).await;
                    let _ = this.update(cx, |this, cx| {
                        (this.memory, this.sizes) = (used, sizes);
                        cx.notify();
                    });
                })
                .detach();
            }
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

    fn themes(&self, cx: &mut Context<Self>) -> Group {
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
        group("Your own themes")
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

    fn banners(&self, cx: &mut Context<Self>) -> Vec<Group> {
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
            group("Banners")
                .child(self.flag("riff_adv_banners", true, "Playlist & Now Playing banners", "The cover as a banner on top of playlists and albums", redraw, cx))
                .when(banners, |d| {
                    d.child(self.flag("riff_adv_track_banners", false, "Now Playing cover banner", if PHONE { "The same behind the song details" } else { "The same behind the panel on the right" }, redraw, cx))
                        .child(row("Custom banner picture", "Used instead of the cover everywhere", cx).child(choose_media))
                        .child(row("Banner fit", "", cx).child(self.options("riff_banner_fit", "zoom", FITS, |_, cx| cx.refresh_windows(), cx)))
                        .children([Dial::BannerBlur, Dial::BannerOpacity, Dial::BannerFade].into_iter().filter_map(|d| self.dial(d, cx)))
                }),
            group("Background")
                .child(self.flag("riff_adv_cover_bg", true, "Blurred cover background", if PHONE { "Colors the app with the cover of the song that is playing" } else { "Colors the window with the cover of the song that is playing" }, redraw, cx))
                .when(cover, |d| d.children([Dial::CoverBright, Dial::CoverBlur].into_iter().filter_map(|d| self.dial(d, cx))))
                .child(row("Custom app background", behind, cx).child(choose_back))
                .when(own && !cover, |d| d.children([Dial::BackBlur, Dial::BackOpacity].into_iter().filter_map(|d| self.dial(d, cx)))),
        ]
    }

    fn youtube(&self, cx: &mut Context<Self>) -> Group {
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
        if PHONE {
            return group("YouTube").child(self.saver(cx));
        }
        group("YouTube")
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

    fn sharing(&self, cx: &mut Context<Self>) -> Group {
        let on = self.core.store.read(cx).flag("riff_lan_on", false);
        let ip = self.devices["localIp"].as_str().unwrap_or("");
        let hint = if on && !ip.is_empty() { format!("{} is {ip}", here_first()) } else { "Anyone running Riff on your network can then read and add to your library, and play songs here".into() };
        let core = self.core.clone();
        let list = self.devices["devices"].as_array().cloned().unwrap_or_default();
        group("Other devices on this Wi-Fi")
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

    fn proxy(&self, cx: &mut Context<Self>) -> Group {
        let store = self.core.store.read(cx);
        let on = store.text("riff_proxy_enabled") == "true";
        let list = store.parsed("riff_proxy_list").as_array().cloned().unwrap_or_default();
        let active = list.iter().find(|p| p["id"].as_str() == Some(store.text("riff_proxy_active_id"))).or(list.first());
        let url = active.and_then(|p| p["url"].as_str()).unwrap_or("").to_string();
        let shown = url.rsplit('@').next().unwrap_or("").to_string();
        let (core, other) = (self.core.clone(), self.core.clone());
        let old = url.clone();
        group("Proxy").child(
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
        if PHONE {
            return Some(
                row(dial.about().0, "", cx)
                    .child(div().flex_none().text_size(px(13.0)).child(dial.label(value)))
                    .child(div().id(dial.about().0).w_full().child(slider.clone())),
            );
        }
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
                .aim()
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
                .rounded(px(16.0))
                .bg(t.text.opacity(0.05))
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
        let keep = boxed(self.flag("riff_persist_sound_settings", false, "Save sound settings", "", |core, on, cx| if on { core.player.update(cx, |p, cx| p.save_sound(cx)) }, cx), cx);
        match self.panel {
            0 => {
                body.push(boxed(row("Clear sound", "", cx).child(switch("hq", hq, cx).on_click(cx.listener(move |this, _, _, cx| this.core.player.update(cx, |p, cx| {
                    p.apply_sound(cx, |p| p.hq_on = !hq);
                    p.save_sound(cx);
                })))), cx));
                if hq {
                    body.extend(knobs(&[Dial::Vocal, Dial::Air, Dial::Bass], cx));
                }
                body.push(boxed(row("Normalize volume", "", cx).child(switch("even", auto, cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.core.store.update(cx, |s, cx| s.set_flag("riff_audio_normalize", !auto, cx));
                    this.core.player.update(cx, |p, cx| p.apply_options(cx));
                }))), cx));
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
                                .aim()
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
                body.push(div().flex().flex_none().justify_center().gap(px(8.0)).child(button("sleep", if sleeping { "Change" } else { "Set timer" }).look(Look::Accent).click(|event, _, cx| super::rows::sleep_menu(event.position(), cx))).when(sleeping, |d| {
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
        let short = list.len() < 8;
        let choices = list.iter().map(|(value, label)| {
            let (core, on) = (self.core.clone(), own == *value);
            let item = if short { segment(*value, *label, on, cx) } else { chip(*value, *label, on, cx) };
            item.on_click(move |_, _, cx| {
                core.store.update(cx, |s, cx| s.set(key, value, cx));
                after(&core, cx);
            })
        });
        if short { segmented(cx).children(choices) } else { div().flex().flex_wrap().gap(px(6.0)).children(choices) }
    }

    fn sound(&self, cx: &mut Context<Self>) -> Vec<Group> {
        let player = self.core.player.read(cx);
        let (hq_on, engine) = (player.hq_on, player.hq.engine.clone());
        let presets = div().flex().flex_col().gap(px(6.0)).children(preset_cards(&self.core, cx)).child(div().flex().mt(px(6.0)).child(button("save", "Save this sound").icon("plus").click(cx.listener(|this, _, _, cx| save_preset(&this.core, cx)))));
        let sleep = player.sleep_label().unwrap_or_else(|| "Off".into());
        let core = self.core.clone();
        let dials = |list: &[Dial]| list.iter().filter_map(|d| self.dial(*d, cx)).collect::<Vec<_>>();
        vec![
            group("Presets").tall(6.0).child(panel().child(presets)),
            group("Equalizer").tall(4.0)
                .child(panel().child(self.bands.clone()))
                .children(dials(&[Dial::Low, Dial::Mid, Dial::High])),
            group("Effects").children(dials(&[Dial::SpeedPitch, Dial::Speed, Dial::Pitch, Dial::Gain, Dial::Reverb, Dial::Echo, Dial::Distortion])),
            group("HQ enhancer")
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
            group("Sleep timer").child(row("Stop the music", sleep, cx).child(button("sleep", "Set").icon("clock").click(|event, _, cx| super::rows::sleep_menu(event.position(), cx)))),
            group("Keep").child(self.flag(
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

    fn playback(&self, cx: &mut Context<Self>) -> Vec<Group> {
        let fading = crate::plugins::all(cx).read(cx).crossfade().map(|p| p.name.clone());
        let device = self.core.store.read(cx).text("riff_audio_output_device");
        let device = self.outputs.iter().find(|(id, _)| id == device).map_or("System default".to_string(), |(_, name)| name.clone());
        vec![
            group("Songs")
                .child(self.flag("riff_audio_normalize", false, "Same loudness for every song", "Turns loud songs down and quiet songs up", |core, _, cx| {
                    core.player.update(cx, |p, cx| p.apply_options(cx))
                }, cx)),
            group("Between songs")
                .map(|d| match &fading {
                    Some(name) => d.child(row("Crossfade", format!("Handled by the plugin {name}"), cx).child(button("fade-plugin", "Plugin settings").click(cx.listener(|this, _, _, cx| this.open(Tab::Plugins, cx))))),
                    None => d.children(self.dial(Dial::Crossfade, cx)),
                })
                .child(self.flag("riff_autoplay", true, "Keep playing similar songs", "When the queue ends, Riff adds songs like the last one", |_, _, _| {}, cx)),
            group("Output").child(
                row("Audio output device", device, cx).child(button("output", "Change").off(self.outputs.is_empty()).click(cx.listener(|this, e, _, cx| this.pick_output(e, cx)))),
            ),
        ]
        .into_iter()
        .take(if PHONE { 2 } else { 3 })
        .collect()
    }

    fn look(&self, cx: &mut Context<Self>) -> Vec<Group> {
        let t = theme(cx);
        let own = self.core.store.read(cx).text("riff_theme_accent").to_string();
        let swatches = div()
            .flex()
            .flex_wrap()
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
                    .size(px(34.0))
                    .rounded_full()
                    .border_2()
                    .border_color(if on { t.text } else { gpui::transparent_black() })
                    .aim()
                    .hover(|s| s.opacity(0.8))
                    .child(div().size(px(24.0)).rounded_full().bg(rgb(color)))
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
            group("Mode").tall(2.0).child(panel().child(div().flex().gap(px(14.0)).children([(true, "Dark"), (false, "Light")].map(|(dark, name)| self.preview(dark, name, cx))))),
            group("Accent color").child(panel().gap(px(10.0)).child(div().text_size(px(13.0)).text_color(t.muted).child("Buttons, sliders and the playing song")).child(swatches)),
            self.themes(cx),
        ]
    }

    fn preview(&self, dark: bool, name: &'static str, cx: &App) -> impl IntoElement + use<> {
        let now = theme(cx);
        let t = Theme::build(dark, parse_color(self.core.store.read(cx).text("riff_theme_accent")));
        let (on, core) = (now.dark == dark, self.core.clone());
        let bar = |w: f32, h: f32, color: gpui::Hsla| div().flex_none().w(px(w)).h(px(h)).rounded(px(h / 2.0)).bg(color);
        let line = |w: f32| div().flex().items_center().gap(px(7.0)).child(div().flex_none().size(px(16.0)).rounded(px(4.0)).bg(t.active)).child(bar(w, 5.0, t.muted));
        div()
            .id(name)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(9.0))
            .aim()
            .child(
                div()
                    .flex()
                    .gap(px(7.0))
                    .h(px(132.0))
                    .p(px(8.0))
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .bg(t.window)
                    .border_2()
                    .border_color(if on { now.text } else { now.text.opacity(0.1) })
                    .when(!PHONE, |d| d.child(div().flex().flex_col().flex_none().w(px(74.0)).gap(px(8.0)).p(px(8.0)).rounded(px(7.0)).bg(t.card).children([30.0, 38.0, 24.0].map(line))))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .justify_between()
                            .p(px(10.0))
                            .rounded(px(7.0))
                            .bg(t.panel)
                            .child(div().flex().flex_col().gap(px(7.0)).child(bar(76.0, 8.0, t.text)).child(bar(if PHONE { 100.0 } else { 116.0 }, 5.0, t.muted)))
                            .child(div().flex().items_center().gap(px(8.0)).child(div().size(px(20.0)).rounded_full().bg(t.accent)).child(div().flex_1().h(px(4.0)).rounded_full().bg(t.active).child(div().w(relative(0.55)).h_full().rounded_full().bg(t.accent)))),
                    ),
            )
            .child(div().flex().items_center().gap(px(7.0)).text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(if on { now.text } else { now.muted }).child(name).when(on, |d| d.child(icon("check", 13.0).text_color(now.text))))
            .on_click(move |_, _, cx| {
                core.store.update(cx, |s, cx| s.set("riff_theme_mode", if dark { "dark" } else { "light" }, cx));
                refresh_theme(&core, cx);
            })
    }

    fn interface(&self, cx: &mut Context<Self>) -> Vec<Group> {
        let t = theme(cx);
        if PHONE {
            let bars = self.flag("riff_stage_visualizer", true, "Visualizer in the player", "Moves with the music under the cover", |_, _, _| {}, cx);
            let fewer = tv().then(|| {
                let after = |_: &Core, on: bool, cx: &mut App| {
                    crate::widgets::set_light(on);
                    cx.refresh_windows();
                };
                self.flag("riff_tv_light", crate::widgets::light(), "Light mode", "Fewer effects and less memory, for slower TVs", after, cx)
            });
            return vec![group("Player").children(fewer).child(bars)];
        }
        vec![
            group("Window")
                .child(self.flag("riff_auto_mini_minimize", false, "Auto-show miniplayer on minimize", "It sits at the top of the screen and opens when you point at it", |_, _, _| {}, cx))
                .child(self.flag("riff_stage_visualizer", true, "Visualizer in the full-screen player", "", |_, _, _| {}, cx)),
            group("Keyboard shortcuts").tall(7.0).child(div().flex().flex_wrap().py(px(8.0)).children(SHORTCUTS.map(|(keys, what)| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w(relative(0.5))
                    .h(px(36.0))
                    .px(px(18.0))
                    .text_size(px(13.5))
                    .child(div().truncate().child(what))
                    .child(div().flex().flex_none().gap(px(4.0)).children(keys.split(' ').map(|key| {
                        div().flex().items_center().justify_center().min_w(px(24.0)).h(px(23.0)).px(px(7.0)).rounded(px(6.0)).border_1().border_color(t.text.opacity(0.1)).bg(t.text.opacity(0.05)).text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).child(key)
                    })))
            }))),
        ]
    }

    fn advanced(&self, cx: &mut Context<Self>) -> Vec<Group> {
        const QUALITY: &[(&str, &str)] = &[("low", "Low"), ("medium", "Medium"), ("high", "High"), ("max", "Max")];
        if PHONE {
            let quality = row("Song quality", "Used from the next song on", cx).child(self.options("riff_audio_quality", "medium", QUALITY, |_, _| {}, cx));
            return vec![group("Riff").child(quality), self.youtube(cx), self.proxy(cx)];
        }
        let many = paths::startup_flag("multiInstance");
        let shortcut = launcher::info()["installed"] == true;
        vec![
            group("Riff")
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

    fn account(&self, cx: &mut Context<Self>) -> Vec<Group> {
        let t = theme(cx);
        let name = self.nickname(cx);
        let (old, core) = (name.clone(), self.core.clone());
        vec![
            loose(
                card(cx).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(18.0))
                        .p(px(20.0))
                        .when(PHONE, |d| d.flex_wrap())
                        .child(div().id("avatar").flex_none().aim().child(face(76.0, cx)).tooltip(tip("Change picture")).on_click(cx.listener(|_, _, _, cx| files::choose_avatar(cx))))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(if PHONE { 190.0 } else { 0.0 }))
                                .gap(px(2.0))
                                .child(
                                    div().flex().items_center().gap(px(6.0)).child(div().truncate().text_size(px(24.0)).font_weight(FontWeight::BOLD).child(name)).child(icon_button("rename", "edit").size(30.0, 14.0).tip("Change nickname").click(move |_, _, cx| {
                                        let core = core.clone();
                                        ask_text("Nickname", old.clone(), "Save", move |name, cx| core.store.update(cx, |s, cx| s.set("riff_user_nickname", name.trim(), cx)), cx)
                                    })),
                                )
                                .child(div().text_size(px(13.0)).text_color(t.muted).child(format!("Your name and picture stay on {}", here()))),
                        )
                        .when(!self.core.store.read(cx).text("riff_user_avatar").is_empty(), |d| d.child(button("no-picture", "Remove").look(Look::Ghost).click(|_, _, cx| files::set_avatar("", cx))))
                        .child(button("picture", "Change picture").click(|_, _, cx| files::choose_avatar(cx))),
                ),
            ),
            self.sharing(cx),
            group("Riff account")
                .child(row("Export Riff account (.rfacc)", "Save your playlists, favorites, history, and settings to a file", cx).child(button("account-out", "Export").look(Look::Accent).click(|_, _, cx| files::export_account(cx))))
                .child(row("Import Riff account (.rfacc)", "Restore your entire Riff account from a .rfacc backup file", cx).child(button("account-in", "Import").click(|_, _, cx| files::import_account(cx)))),
            loose(div()
                .flex()
                .px(px(6.0))
                .text_size(px(13.0))
                .text_color(t.muted)
                .child("Riff made by rootless, support me:")
                .child(div().id("support").ml(px(4.0)).aim().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child("t.me/riffplayer").on_click(|_, _, cx| cx.open_url("https://t.me/riffplayer")))
                .child(div().flex_1())
                .child(format!("v{}", updater::VERSION))),
        ]
    }

    fn nickname(&self, cx: &App) -> SharedString {
        let name = self.core.store.read(cx).text("riff_user_nickname").trim().to_string();
        if name.is_empty() { "User".into() } else { name.into() }
    }

    fn lyrics(&self, cx: &mut Context<Self>) -> Vec<Group> {
        const SOURCES: &[(&str, &str)] =
            &[("auto", "Auto"), ("lrclib", "LRCLIB"), ("musixmatch", "Musixmatch"), ("kugou", "KuGou"), ("netease", "NetEase"), ("genius", "Genius")];
        let lists = group("Lists").child(self.flag("riff_sp_table_cols", true, "Show table columns", "Album, plays and date added in playlists and liked songs, when there is room", |_, _, _| {}, cx));
        let panel = self.flag("riff_lyrics_fullscreen_only", true, "Show lyrics only in fullscreen mode", "Turn off to open them in the Now Playing panel too", |_, _, _| {}, cx);
        let words = group("Lyrics").when(!PHONE, |g| g.child(panel)).child(row("Lyrics source", "Used from the next song on", cx).flex_col().items_start().child(self.options("riff_lyrics_source", "auto", SOURCES, |_, _| {}, cx))).child(row("Translate into", "Turn translation on under the lyrics", cx).flex_col().items_start().child(self.options("riff_tr_lang", "en", LANGUAGES, |_, _| {}, cx)));
        if PHONE { vec![words] } else { vec![lists, words] }
    }

    fn library(&self, cx: &mut Context<Self>) -> Vec<Group> {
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
        let parts: Vec<Part> = parts.into_iter().filter(|p| !PHONE || !p.name.starts_with("Tools")).collect();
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
            segment(name, name, limit == gb, cx).on_click(cx.listener(move |_, _, _, cx| {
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
            group("Used by Riff").tall(3.0).child(
                panel()
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(14.0))
                            .when(PHONE, |d| d.flex_wrap())
                            .child(div().flex_1().child(heading(if self.sizes.is_null() { "Measuring…".to_string() } else { size(total) }).text_size(px(34.0))).child(div().text_size(px(13.0)).text_color(t.muted).child(moved)))
                            .child(button("clear", "Clear cache").click(clear)),
                    )
                    .child(segments(&parts, total))
                    .child(legend(&parts, |v| size(v as u64), t.muted)),
            ),
            group("Size over time").tall(3.0).child(panel().child(self.disk.clone())),
            group("Limits")
                .child(
                    panel()
                        .child(div().flex().items_center().when(PHONE, |d| d.flex_wrap().gap(px(10.0))).child(div().flex_1().when(PHONE, |d| d.min_w(px(230.0))).child(div().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).child("Cache limit")).child(div().text_size(px(13.0)).text_color(t.muted).child(room))).child(segmented(cx).children(limits)))
                        .when(limit > 0, |d| d.child(meter(kept as f64 / (limit as f64 * 1e9)))),
                )
                .when(disk > 0, |d| {
                    d.child(panel().child(div().child(div().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).child(if PHONE { "This phone" } else { "This disk" })).child(div().text_size(px(13.0)).text_color(t.muted).child(format!("{} free of {}", size(free), size(disk))))).child(meter(1.0 - free as f64 / disk as f64)))
                }),
            group("Your music")
                .child(
                    row(format!("Songs on {}", here()), "They show up in My files", cx)
                        .when(!PHONE, |d| d.child(button("files", "Add files").click(|_, _, cx| files::add_music(false, cx))))
                        .child(button("folder", if PHONE { "Find songs" } else { "Add folder" }).click(|_, _, cx| files::add_music(true, cx))),
                )
                .child(
                    row("Playlists", "Saved as one JSON file", cx)
                        .child(button("in", "Import").click(|_, _, cx| files::import_playlists(cx)))
                        .child(button("out", "Export").click(|_, _, cx| files::export_playlists(cx))),
                ),
            group("Folders")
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
            group("Tools").child(row("Required tools", format!("yt-dlp {}, ffmpeg {}", ready("ytDlp"), ready("ffmpeg")), cx)),
        ]
        .into_iter()
        .take(if PHONE { 4 } else { 6 })
        .collect()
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

    fn connections(&self, cx: &mut Context<Self>) -> Vec<Group> {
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
        let discord = group("Discord")
                .child(row("Show what you play", "Discord has to be running on this computer", cx).child(switch("discord", on, cx).on_click(cx.listener(move |this, _, _, cx| this.share_song(!on, cx)))))
                .child(self.flag("riff_discord_artist_status", true, "Show the artist in your status", "", again, cx))
                .child(self.flag("riff_discord_rpc_source_icon", true, "Show where the song comes from", "", again, cx));
        vec![
            group("Import").child(
                row("Playlist from a link", "Spotify, Apple Music, YouTube, SoundCloud, Deezer, Yandex Music, VK, TikTok", cx).child(button("link", "Import").look(Look::Accent).click(|_, _, cx| actions::import_link(cx))),
            ),
            discord,
            group("Last.fm")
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
        .into_iter()
        .enumerate()
        .filter(|(at, _)| !PHONE || *at != 1)
        .map(|(_, g)| g)
        .collect()
    }

    fn memory(&self, cx: &mut Context<Self>) -> Vec<Group> {
        let t = theme(cx);
        let bytes = |key: &str| self.memory[key].as_u64().unwrap_or(0);
        let (total, used, whole) = (bytes("total"), bytes("systemUsed"), bytes("systemTotal").max(1));
        let helpers = bytes("other") + bytes("page") + bytes("network");
        let held = (self.pictures as u64).min(bytes("app"));
        let part = |name, value, color| Part { name, value, color: slot(color, t.dark) };
        let parts = [part("Riff itself", bytes("app") - held, 0), part("Pictures ready to draw", held, 1), part("Helpers, like yt-dlp", helpers, 2)];
        let parts = &parts[..if PHONE { 2 } else { 3 }];
        let ram = self.ram.read(cx);
        let stat = |name: &'static str, value: f64| {
            div().flex().flex_col().items_end().child(div().text_size(px(13.0)).text_color(t.muted).child(name)).child(div().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child(size(value as u64)))
        };
        let (average, peak) = (stat("Average", ram.average()), stat("Peak", ram.peak()));
        vec![
            group("Used by Riff").tall(5.0)
                .child(
                    panel()
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .gap(px(28.0))
                                .child(div().flex_1().child(heading(size(total)).text_size(px(34.0))).child(div().text_size(px(13.0)).text_color(t.muted).child(format!("{:.1}% of {}'s memory", total as f64 / whole as f64 * 100.0, here()))))
                                .child(average)
                                .child(peak),
                        )
                        .child(self.ram.clone()),
                )
                .child(panel().child(segments(parts, total)).child(legend(parts, |v| size(v as u64), t.muted))),
            group(here_first()).tall(3.0).child(
                panel()
                    .child(div().child(heading(format!("{:.0}% in use", used as f64 / whole as f64 * 100.0)).text_size(px(22.0))).child(div().text_size(px(13.0)).text_color(t.muted).child(format!("{} of {}, all {} together", size(used), size(whole), if PHONE { "apps" } else { "programs" }))))
                    .child(self.computer.clone()),
            ),
            group("Free memory").child(row("Clear the RAM cache", "Drops pictures that are not on screen. They load again when needed.", cx).child(button("free", "Clear").click(cx.listener(|_, _, _, cx| {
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

    fn about(&self, cx: &mut Context<Self>) -> Vec<Group> {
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
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(t.text.opacity(0.04))
                .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(name))
                .child(div().text_size(px(13.0)).text_color(t.muted).child(what))
        };
        vec![
            loose(div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(if PHONE { 16.0 } else { 22.0 }))
                .p(px(if PHONE { 18.0 } else { 24.0 }))
                .rounded(px(14.0))
                .border_1()
                .border_color(rust.opacity(0.22))
                .bg(rust.opacity(0.1))
                .child(logo(if PHONE { 64.0 } else { 92.0 }))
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
                )),
            group("The project").tall(2.0).child(panel()
                .child(div().text_size(px(14.5)).line_height(px(22.0)).child("Riff began as an Electron app. This version is rebuilt from scratch in Rust, with no browser inside. In our tests it used about a quarter of the memory."))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(tile("Rust", "The language the whole app is written in"))
                        .child(tile("GPUI", if PHONE { "Draws the interface with the graphics chip. Made for the Zed editor." } else { "Draws the interface on your graphics card. Made for the Zed editor." }))
                        .child(tile("Symphonia", "Decodes the music for Riff's own sound engine")),
                )),
            group("Made by")
                .child(row("arZenox", "Built the Rust version", cx).child(link("arzenox", "GitHub", "https://github.com/arzenoxw8/riff-rust-port")).child(link("problem", "Report a problem", "https://github.com/arzenoxw8/riff-rust-port/issues")))
                .child(
                    row("rootless", "Created the original Riff, its design and its idea", cx)
                        .child(link("original", "GitHub", "https://github.com/rootscripts/riff"))
                        .child(link("rootless", "Telegram", "https://t.me/riffplayer"))
                        .child(link("coffee", "Buy a coffee", "https://ko-fi.com/rootlesszen")),
                )
                .when(PHONE, |g| g.child(row("gpui-mobile", "Makes GPUI work on Android", cx).child(link("mobile", "GitHub", "https://github.com/itsbalamurali/gpui-mobile")))),
            group("Updates").child(self.update_row(cx)),
            group("Help")
                .child(row("Diagnostics", "Copy details to include in a bug report", cx).child(button("copy", "Copy").click(|_, _, cx| files::copy_diagnostics(cx))))
                .when(!PHONE, |g| g.child(row("Logs", "Open the folder that holds the log files", cx).child(button("logs", "Open folder").click(|_, _, cx| cx.open_with_system(&logger::dir()))))),
        ]
    }

    fn share_song(&self, on: bool, cx: &mut Context<Self>) {
        {
            let _guard = net::runtime().enter();
            storage::set_discord_enabled(on);
            discord::set_enabled(on);
        }
        self.core.store.update(cx, |s, cx| s.set_flag("riff_discord_rpc", on, cx));
        self.core.player.update(cx, |p, cx| p.presence(cx));
        cx.notify();
    }

    fn bar(&self, room: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        if PHONE {
            let title = if self.tab == Tab::Home { "Settings" } else { shown(self.tab).1 };
            return div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .pl(px(6.0))
                .pr(px(16.0))
                .pb(px(8.0))
                .when(tv(), |d| d.pl(px(16.0)).pt(px(10.0)))
                .when(!tv(), |d| {
                    d.child(icon_button("settings-back", "left").size(44.0, 20.0).color(t.text).click(cx.listener(|this, _, _, cx| {
                        if !this.back(cx) {
                            cx.defer(super::leave_settings);
                        }
                    })))
                })
                .child(heading(title).flex_1().truncate().text_size(px(22.0)))
                .when(self.tab == Tab::Home, |d| {
                    d.child(div().flex().flex_none().items_center().gap(px(9.0)).w(px(168.0)).h(px(42.0)).px(px(14.0)).rounded_full().bg(t.text.opacity(0.07)).text_size(px(14.0)).child(icon("search", 15.0).text_color(t.muted)).child(self.find.clone()))
                });
        }
        let tabs = std::iter::once((Tab::Home, "Settings", "settings", t.text)).chain(SECTIONS.iter().map(|s| (s.0, s.1, s.3, paint(s.4))));
        let tabs: Vec<_> = tabs
            .map(|(tab, name, symbol, color)| {
                let on = self.tab == tab;
                let part = ease((name, 7usize), if on { 1.0 } else { 0.0 }, 240, window, cx);
                div()
                    .id(name)
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(40.0))
                    .px(px(11.0))
                    .rounded_full()
                    .aim()
                    .bg(if tab == Tab::Home { t.text.opacity(0.12 * part) } else { color.opacity(0.24 * part) })
                    .hover(|s| s.bg(if on { color.opacity(0.24) } else { t.text.opacity(0.08) }))
                    .child(icon(symbol, 18.0).text_color(t.text.opacity(0.62 + 0.38 * part)))
                    .when(part > 0.0, |d| {
                        d.child(div().flex_none().overflow_hidden().max_w(px(150.0 * part)).opacity(part).child(div().pl(px(9.0)).pr(px(4.0)).whitespace_nowrap().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(name)))
                    })
                    .when(!on, |d| d.tooltip(tip(name)))
                    .on_click(cx.listener(move |this, _, _, cx| this.open(tab, cx)))
            })
            .collect();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.0))
            .px(px(22.0))
            .pt(px(16.0))
            .pb(px(12.0))
            .child(div().id("tabs").flex().flex_1().min_w_0().gap(px(2.0)).overflow_x_scroll().children(tabs))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(9.0))
                    .w(px(if room > 960.0 { 220.0 } else { 150.0 }))
                    .h(px(38.0))
                    .px(px(14.0))
                    .rounded_full()
                    .bg(t.text.opacity(0.07))
                    .text_size(px(13.5))
                    .child(icon("search", 15.0).text_color(t.muted))
                    .child(self.find.clone()),
            )
    }

    fn found(&self, wanted: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let list: Vec<_> = PLACES.iter().filter(|(name, _)| !PHONE || !DESKTOP_ONLY.contains(name)).filter(|(name, tab)| name.to_lowercase().contains(wanted) || shown(*tab).1.to_lowercase().contains(wanted)).collect();
        if list.is_empty() {
            return crate::widgets::note("search", "Nothing found", "Try another word", cx).into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(list.into_iter().map(|&(name, tab)| {
                let &(_, section, _, symbol, color) = shown(tab);
                div()
                    .id(name)
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .h(px(58.0))
                    .px(px(10.0))
                    .rounded(px(15.0))
                    .aim()
                    .hover(|s| s.bg(t.text.opacity(0.07)))
                    .child(badge(symbol, 40.0, paint(color), cx))
                    .child(div().flex_1().min_w_0().child(div().truncate().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(name)).child(div().text_size(px(12.5)).text_color(t.muted).child(section)))
                    .child(icon("right", 15.0).text_color(t.muted))
                    .on_click(cx.listener(move |this, _, _, cx| this.open(tab, cx)))
            }))
            .into_any_element()
    }

    fn quick(&self, room: f32, cx: &mut Context<Self>) -> Div {
        let store = self.core.store.read(cx);
        let own = [
            ("Same loudness", "For every song", "volume", store.flag("riff_audio_normalize", false)),
            ("Endless music", "Adds similar songs", "radio", store.flag("riff_autoplay", true)),
            ("Cover colors", if PHONE { "Behind the app" } else { "Behind the window" }, "palette", store.flag("riff_adv_cover_bg", true)),
            if PHONE {
                ("Translate lyrics", "Under each line", "lyrics", store.flag("riff_lyrics_translate", false))
            } else {
                ("Discord status", "Shows your song", "nav-links", storage::discord_enabled())
            },
        ];
        let cols = if room > 860.0 { 4.0 } else { 2.0 };
        let wide = ((room - 12.0 * (cols - 1.0)) / cols).floor();
        div().flex().flex_wrap().gap(px(12.0)).children(own.into_iter().enumerate().map(|(at, (name, what, symbol, on))| {
            hover(("quick", at), move |part, window, cx| {
                let t = theme(cx);
                let lit = ease(("lit", at), if on { 1.0 } else { 0.0 }, 240, window, cx);
                let front = if lit > 0.5 { t.on_accent } else { t.text };
                div()
                    .flex()
                    .items_center()
                    .gap(px(13.0))
                    .w(px(wide))
                    .h(px(76.0))
                    .px(px(16.0))
                    .rounded(px(22.0 + 8.0 * lit))
                    .aim()
                    .bg(t.card.blend(t.text.opacity(0.05 + 0.05 * part)).blend(t.accent.opacity(lit * (1.0 - 0.1 * part))))
                    .text_color(front)
                    .child(icon(symbol, 23.0).text_color(front))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(name))
                            .child(div().truncate().text_size(px(12.5)).text_color(front.opacity(0.7)).child(if on { what } else { "Off" })),
                    )
            })
            .click(cx.listener(move |this, _, _, cx| {
                let core = this.core.clone();
                match at {
                    0 => {
                        core.store.update(cx, |s, cx| s.set_flag("riff_audio_normalize", !on, cx));
                        core.player.update(cx, |p, cx| p.apply_options(cx));
                    }
                    1 => core.store.update(cx, |s, cx| s.set_flag("riff_autoplay", !on, cx)),
                    2 => {
                        core.store.update(cx, |s, cx| s.set_flag("riff_adv_cover_bg", !on, cx));
                        cx.refresh_windows();
                    }
                    _ if PHONE => core.store.update(cx, |s, cx| s.set_flag("riff_lyrics_translate", !on, cx)),
                    _ => this.share_song(!on, cx),
                }
            }))
        }))
    }

    fn person(&self, room: f32, cx: &mut Context<Self>) -> Div {
        let store = self.core.store.read(cx);
        let picture = self.core.player.read(cx).current.as_ref().or(store.history.first()).map(|s| s.cover()).unwrap_or_default();
        let t = theme(cx);
        let stat = |number: usize, name: &'static str| {
            div().flex().flex_col().items_center().min_w(px(84.0)).child(heading(number.to_string()).text_size(px(23.0))).child(div().text_size(px(12.5)).text_color(gpui::white().opacity(0.7)).child(name))
        };
        let stats = [stat(store.favorites.len(), "liked"), stat(store.playlists.len(), "playlists"), stat(store.history.len(), "played")];
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(20.0))
            .h(px(148.0))
            .px(px(28.0))
            .rounded(px(24.0))
            .overflow_hidden()
            .text_color(gpui::white())
            .bg(if picture.is_empty() { gpui::black().blend(t.accent.opacity(0.3)) } else { gpui::black() })
            .child(div().absolute().inset_0().opacity(0.8).child(backdrop(picture, room, 148.0, 24.0, Paint::Haze)))
            .child(div().absolute().inset_0().rounded(px(24.0)).bg(gpui::black().opacity(0.3)))
            .child(div().id("face").relative().flex_none().aim().child(face(84.0, cx)).tooltip(tip("Change picture")).on_click(cx.listener(|_, _, _, cx| files::choose_avatar(cx))))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(heading(self.nickname(cx)).truncate().text_size(px(32.0)).line_height(px(42.0)))
                    .child(div().text_size(px(14.0)).text_color(gpui::white().opacity(0.72)).child("Make Riff yours")),
            )
            .when(room > 720.0, |d| d.child(div().relative().flex().flex_none().children(stats)))
    }

    fn home(&self, room: f32, cx: &mut Context<Self>) -> AnyElement {
        let bytes = |v: &Value| if v.is_null() { SharedString::from("…") } else { size(v["total"].as_u64().unwrap_or(0)).into() };
        let (stored, held) = (bytes(&self.sizes), bytes(&self.memory));
        let bands = self.core.player.read(cx).sound.bands;
        let plugins = crate::plugins::all(cx).read(cx).list.len();
        let cols = if room > 1000.0 { 4 } else if room > 700.0 { 3 } else { 2 };
        let one = ((room - 12.0 * (cols - 1) as f32) / cols as f32).floor();
        let tiles = SECTIONS.iter().enumerate().map(|(at, &(tab, name, about, symbol, color))| {
            let big = cols == 4 && matches!(tab, Tab::Theme | Tab::Audio | Tab::About);
            let wide = if big { one * 2.0 + 12.0 } else { one };
            let figure = match tab {
                Tab::Storage => Some(stored.clone()),
                Tab::Memory => Some(held.clone()),
                Tab::Plugins if plugins > 0 => Some(plugins.to_string().into()),
                _ => None,
            };
            let color = paint(color);
            hover(("section", at), move |part, _, cx| {
                let t = theme(cx);
                let art = match tab {
                    Tab::Theme => div().absolute().right(px(22.0)).top(px(22.0)).flex().children(ACCENTS.iter().take(6).enumerate().map(|(i, c)| {
                        div().size(px(if PHONE { 28.0 } else { 34.0 })).ml(px(if i == 0 { 0.0 } else { -14.0 + 8.0 * part })).rounded_full().border_2().border_color(t.card).bg(rgb(*c))
                    })),
                    Tab::Audio => div().absolute().right(px(24.0)).top(px(if PHONE { 14.0 } else { 22.0 })).h(px(58.0)).flex().items_end().gap(px(5.0)).children(bands.iter().enumerate().map(|(i, level)| {
                        let sway = 0.22 * part * (i as f32 * 1.7 + part * 4.0).sin();
                        div().w(px(8.0)).h(px(58.0 * ((level + 12.0) / 24.0 + sway).clamp(0.1, 1.0))).rounded_full().bg(color.opacity(0.6 + 0.4 * part))
                    })),
                    _ => div().absolute().right(px(16.0)).top(px(18.0 - 5.0 * part)).child(icon(symbol, if PHONE { 40.0 } else { 58.0 } + 6.0 * part).text_color(color.opacity(0.24 + 0.3 * part))),
                };
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .w(px(wide))
                    .h(px(136.0))
                    .p(px(18.0))
                    .rounded(px(22.0))
                    .overflow_hidden()
                    .aim()
                    .bg(t.card.blend(color.opacity(0.13 + 0.13 * part)))
                    .child(art)
                    .children(figure.map(|f| heading(f).absolute().left(px(18.0)).top(px(16.0)).text_size(px(if PHONE { 19.0 } else { 24.0 }))))
                    .child(heading(name).relative().text_size(px(if PHONE { 15.0 } else { 17.0 })))
                    .child(div().relative().truncate().text_size(px(12.5)).text_color(t.text.opacity(0.68)).child(about))
            })
            .click(cx.listener(move |this, _, _, cx| this.open(tab, cx)))
            .into_any_element()
        });
        let tiles = div().flex().flex_wrap().gap(px(12.0)).children(tiles.collect::<Vec<_>>());
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(rise("person", 0, self.person(room, cx)))
            .child(rise("quick", 1, self.quick(room, cx)))
            .child(rise("sections", 2, tiles))
            .into_any_element()
    }
}

fn badge(symbol: &'static str, size: f32, color: gpui::Hsla, cx: &App) -> Div {
    let t = theme(cx);
    div().flex().flex_none().items_center().justify_center().size(px(size)).rounded(px(size * 0.3)).bg(t.card.blend(color.opacity(0.3))).child(icon(symbol, size * 0.48).text_color(t.text))
}

fn banner(section: &'static Section, cx: &App) -> Div {
    let t = theme(cx);
    let &(_, name, about, symbol, color) = section;
    let color = paint(color);
    let back = t.card.blend(color.opacity(0.3));
    div()
        .relative()
        .flex()
        .flex_none()
        .flex_col()
        .justify_end()
        .h(px(if PHONE { 96.0 } else { 124.0 }))
        .mb(px(26.0))
        .p(px(24.0))
        .rounded(px(24.0))
        .overflow_hidden()
        .bg(gpui::linear_gradient(90.0, gpui::linear_color_stop(back, 0.0), gpui::linear_color_stop(t.card.blend(color.opacity(0.08)), 1.0)))
        .child(div().absolute().right(px(if PHONE { 18.0 } else { 34.0 })).top(px(14.0)).child(icon(symbol, if PHONE { 52.0 } else { 96.0 }).text_color(color.opacity(0.5))))
        .child(heading(name).relative().text_size(px(if PHONE { 22.0 } else { 32.0 })).line_height(px(if PHONE { 30.0 } else { 42.0 })))
        .child(div().relative().text_size(px(14.0)).text_color(t.text.opacity(0.74)).child(about))
}

pub fn face(size: f32, cx: &App) -> Div {
    let (t, core) = (theme(cx), core(cx));
    let store = core.store.read(cx);
    let picture = store.text("riff_user_avatar").trim().to_string();
    let circle = div().flex().flex_none().items_center().justify_center().size(px(size)).rounded_full().overflow_hidden();
    if !picture.is_empty() {
        return circle.child(crate::pictures::portrait(picture, size));
    }
    let initial = store.text("riff_user_nickname").trim().chars().next().map(|c| c.to_uppercase().to_string());
    circle.bg(t.raised.blend(t.text.opacity(0.1))).text_color(t.text).map(|d| match initial {
        Some(letter) => d.child(div().text_size(px(size * 0.44)).line_height(px(size)).font_weight(FontWeight::SEMIBOLD).child(letter)),
        None => d.child(icon("user", size * 0.5).text_color(t.text)),
    })
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.audio {
            return self.popover(cx);
        }
        let side = if PHONE { 16.0 } else { 26.0 };
        let room = super::shell::room(window, cx) - 2.0 * side;
        let wanted = self.find.read(cx).text().trim().to_lowercase();
        let groups = match self.tab {
            Tab::Home => Vec::new(),
            Tab::Interface => self.interface(cx),
            Tab::Theme => self.look(cx),
            Tab::Banners => self.banners(cx),
            Tab::Tracks => self.playback(cx).into_iter().chain(self.lyrics(cx)).collect(),
            Tab::Links => self.connections(cx),
            Tab::Storage => self.library(cx),
            Tab::Memory => self.memory(cx),
            Tab::About => self.about(cx),
            Tab::Advanced => self.advanced(cx),
            Tab::Plugins | Tab::Converter => {
                let converting = self.tab == Tab::Converter;
                self.addons.update(cx, |a, _| a.converting = converting);
                vec![loose(self.addons.clone())]
            }
            Tab::Account => self.account(cx),
            Tab::Audio => self.sound(cx),
        };
        let body = if !wanted.is_empty() {
            self.found(&wanted, cx)
        } else if self.tab == Tab::Home {
            self.home(room, cx)
        } else {
            let page = div().w_full().when(self.tab != Tab::About, |d| d.child(banner(shown(self.tab), cx))).child(columns(groups, room > 1060.0));
            let slide = Animation::new(Duration::from_millis(260)).with_easing(gpui::ease_out_quint());
            page.with_animation(("page", self.tab as usize), slide, |page, part| page.opacity(part).pt(px(16.0 * (1.0 - part)))).into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.bar(room, window, cx))
            .child(div().id(("body", self.tab as usize)).flex_1().min_h_0().overflow_y_scroll().px(px(side)).pt(px(6.0)).pb(px(24.0)).child(body))
            .into_any_element()
    }
}
