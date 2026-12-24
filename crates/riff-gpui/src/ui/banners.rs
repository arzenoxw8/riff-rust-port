use super::core;
use crate::pictures::{Fit, Paint, backdrop};
use crate::theme::theme;
use gpui::{App, Div, ParentElement, Pixels, SharedString, Size, Styled, div};

fn level(key: &str, normal: u8, cx: &App) -> u8 {
    core(cx).store.read(cx).number(key).map_or(normal, |n| n.clamp(0.0, 200.0) as u8)
}

fn paint(panel: bool, cx: &App) -> Paint {
    let fit = match core(cx).store.read(cx).text("riff_banner_fit") {
        "fit" => Fit::Whole,
        "stretch" => Fit::Stretch,
        _ => Fit::Zoom,
    };
    Paint::Banner { blur: level("riff_banner_blur", 3, cx), fade: level("riff_banner_fade", 100, cx).max(20), fit, panel }
}

fn media(cover: SharedString, cx: &App) -> SharedString {
    match core(cx).store.read(cx).text("riff_banner_media") {
        "" => cover,
        own => own.to_string().into(),
    }
}

fn strength(cx: &App) -> f32 {
    f32::from(level("riff_banner_opacity", 100, cx)) / 100.0
}

pub fn header(cover: SharedString, width: f32, height: f32, cx: &App) -> Div {
    let layer = div().absolute().inset_0();
    if core(cx).store.read(cx).flag("riff_adv_banners", true) {
        return layer.opacity(strength(cx)).child(backdrop(media(cover, cx), width, 330.0, 12.0, paint(false, cx)));
    }
    let strength = if theme(cx).dark { 62 } else { 40 };
    layer.child(backdrop(cover, width, height, 12.0, Paint::Wash { blur: 32, strength }))
}

pub fn panel(cover: SharedString, height: f32, cx: &App) -> Option<Div> {
    let store = core(cx).store.read(cx);
    let on = store.flag("riff_adv_banners", true) && store.flag("riff_adv_track_banners", false);
    on.then(|| div().absolute().inset_0().opacity(strength(cx)).child(backdrop(media(cover, cx), if cfg!(phone) { 440.0 } else { 351.0 }, height, 12.0, paint(true, cx))))
}

pub fn glass(normal: f32, cx: &App) -> f32 {
    if busy(cx) { 0.6 } else { normal }
}

pub fn busy(cx: &App) -> bool {
    let store = core(cx).store.read(cx);
    !store.flag("riff_adv_cover_bg", true) && !store.text("riff_bg_url").is_empty()
}

pub fn hero(picture: SharedString, width: f32, height: f32) -> crate::pictures::Backdrop {
    backdrop(picture, width, height, 12.0, Paint::Hero)
}

pub fn behind(cover: SharedString, area: Size<Pixels>, cx: &App) -> Option<Div> {
    if crate::widgets::light() {
        return None;
    }
    let store = core(cx).store.read(cx);
    let (width, height) = (f32::from(area.width), f32::from(area.height));
    let layer = div().absolute().inset_0().overflow_hidden();
    if store.flag("riff_adv_cover_bg", true) {
        if cover.is_empty() || !theme(cx).dark {
            return None;
        }
        let strength = (u32::from(level("riff_cover_bg_brightness", 55, cx)) * 42 / 55) as u8;
        let paint = Paint::Wash { blur: level("riff_cover_bg_blur", 32, cx), strength };
        return Some(layer.child(backdrop(cover, width, height * 0.72, 0.0, paint)));
    }
    let own = SharedString::from(store.text("riff_bg_url").to_string());
    let opacity = f32::from(level("riff_bg_opacity", 100, cx)) / 100.0;
    (!own.is_empty()).then(|| layer.opacity(opacity).child(backdrop(own, width, height, 0.0, Paint::Back { blur: level("riff_bg_blur", 0, cx) })))
}
