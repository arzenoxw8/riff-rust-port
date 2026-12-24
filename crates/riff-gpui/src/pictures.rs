use crate::net;
use crate::theme::theme;
use crate::widgets::{PHONE, light};
use bytes::Bytes;
use gpui::{App, EntityId, Global, IntoElement, ObjectFit, ParentElement, Pixels, RenderImage, RenderOnce, SharedString, Styled, Window, div, prelude::FluentBuilder, px, svg};
use image::{DynamicImage, RgbaImage, imageops::FilterType};
use riff_core::server::direct;
use smallvec::SmallVec;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const LOGO: &str = "app:logo";
const KEEP_BYTES: usize = if PHONE { 20 } else { 14 } * 1024 * 1024;
const KEEP_LIGHT: usize = 10 * 1024 * 1024;

enum State {
    Loading(Vec<EntityId>),
    Ready(Arc<RenderImage>, usize),
    Missing(Instant),
}

struct Entry {
    state: State,
    used: u64,
    tries: u32,
}

#[derive(Default)]
pub struct Pictures {
    entries: HashMap<(SharedString, u32, Paint), Entry>,
    clock: u64,
    bytes: usize,
    tidy: Option<gpui::Task<()>>,
    sweep: Option<gpui::Task<()>>,
}

impl Global for Pictures {}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fit {
    Whole,
    Zoom,
    Stretch,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Paint {
    Sharp,
    Haze,
    Wash { blur: u8, strength: u8 },
    Banner { blur: u8, fade: u8, fit: Fit, panel: bool },
    Back { blur: u8 },
    Hero,
}

fn finish(mut pixels: RgbaImage) -> RenderImage {
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    RenderImage::new(SmallVec::from_elem(image::Frame::new(pixels), 1))
}

fn shade(pixels: &mut RgbaImage, alpha: impl Fn(f32) -> f32) {
    let last = pixels.height().saturating_sub(1).max(1) as f32;
    for (_, y, pixel) in pixels.enumerate_pixels_mut() {
        pixel[3] = (f32::from(pixel[3]) * alpha(y as f32 / last).clamp(0.0, 1.0)).round() as u8;
    }
}

fn soften(bytes: &[u8], blur: f32) -> Option<RgbaImage> {
    let small = image::load_from_memory(bytes).ok()?.resize_to_fill(96, 96, FilterType::Triangle).into_rgba8();
    Some(image::imageops::blur(&small, blur.max(0.5)))
}

fn crop(picture: &DynamicImage, w: u32, h: u32, focus: f32) -> RgbaImage {
    let (pw, ph) = (picture.width().max(1), picture.height().max(1));
    let ratio = (w as f32 / pw as f32).max(h as f32 / ph as f32);
    let (cw, ch) = (((w as f32 / ratio).round() as u32).clamp(1, pw), ((h as f32 / ratio).round() as u32).clamp(1, ph));
    let top = ((ph - ch) as f32 * focus) as u32;
    picture.crop_imm((pw - cw) / 2, top, cw, ch).resize_exact(w, h, FilterType::Triangle).into_rgba8()
}

fn feather(whole: &mut RgbaImage, across: bool) {
    let long = if across { whole.width() } else { whole.height() };
    let edge = (long as f32 * 0.18).max(1.0);
    for (x, y, pixel) in whole.enumerate_pixels_mut() {
        let at = if across { x } else { y };
        let near = at.min(long - 1 - at) as f32 / edge;
        pixel[3] = (f32::from(pixel[3]) * near.min(1.0)).round() as u8;
    }
}

fn banner(bytes: &[u8], width: u32, height: u32, blur: f32, fade: f32, fit: Fit, panel: bool) -> Option<RgbaImage> {
    let picture = image::load_from_memory(bytes).ok()?;
    let scale = (720.0 / width.max(height).max(1) as f32).min(1.0);
    let part = |n: u32| ((n as f32 * scale).round() as u32).max(1);
    let (w, h) = (part(width), part(height));
    let mut out = match fit {
        Fit::Zoom => crop(&picture, w, h, if panel { 0.5 } else { 0.3 }),
        Fit::Stretch => picture.resize_exact(w, h, FilterType::Triangle).into_rgba8(),
        Fit::Whole => {
            let mut whole = picture.resize(w, h, FilterType::Triangle).into_rgba8();
            if whole.dimensions() != (w, h) {
                let across = whole.width() < w;
                feather(&mut whole, across);
            }
            let ground = image::imageops::blur(&picture.resize_to_fill(96, 96, FilterType::Triangle).into_rgba8(), 12.0);
            let mut canvas = image::imageops::resize(&ground, w, h, FilterType::Triangle);
            image::imageops::overlay(&mut canvas, &whole, (w - whole.width()) as i64 / 2, (h - whole.height()) as i64 / 2);
            canvas
        }
    };
    if blur > 0.0 {
        out = image::imageops::blur(&out, (blur * scale).max(0.3));
    }
    shade(&mut out, |y| {
        if panel {
            let shown = if y < fade * 0.55 { 1.0 } else { (fade - y) / (fade * 0.45) };
            let veil = if y < 0.45 { 0.15 + 0.4 * y / 0.45 } else { 0.55 + 0.2 * (y - 0.45) / 0.55 };
            shown.clamp(0.0, 1.0) * (1.0 - veil)
        } else {
            let y = y / fade;
            if y < 0.55 { 1.0 - y } else { 0.45 * (1.0 - y) / 0.45 }
        }
    });
    Some(out)
}

fn prepare(bytes: &[u8], width: u32, height: u32, paint: Paint) -> Option<RenderImage> {
    match paint {
        Paint::Hero => {
            let scale = (1440.0 / width.max(1) as f32).min(1.0);
            let mut out = crop(&image::load_from_memory(bytes).ok()?, (width as f32 * scale) as u32, ((height as f32 * scale) as u32).max(1), 0.3);
            shade(&mut out, |y| if y < 0.3 { 0.92 } else { 0.92 * (1.0 - (y - 0.3) / 0.7).powf(1.2) });
            Some(finish(out))
        }
        Paint::Sharp => decode(bytes, width, height),
        Paint::Haze => soften(bytes, 9.0).map(finish),
        Paint::Wash { blur, strength } => {
            let mut soft = soften(bytes, f32::from(blur) * 9.0 / 32.0)?;
            shade(&mut soft, |y| f32::from(strength) / 100.0 * (0.9 - 0.9 * y / 0.92));
            Some(finish(soft))
        }
        Paint::Banner { blur, fade, fit, panel } => banner(bytes, width, height, f32::from(blur), f32::from(fade) / 100.0, fit, panel).map(finish),
        Paint::Back { blur: 0 } => decode(bytes, width, height),
        Paint::Back { blur } => {
            let small = image::load_from_memory(bytes).ok()?.resize_to_fill(width / 4, height / 4, FilterType::Triangle).into_rgba8();
            Some(finish(image::imageops::blur(&small, f32::from(blur) / 4.0)))
        }
    }
}

fn decode(bytes: &[u8], width: u32, height: u32) -> Option<RenderImage> {
    let picture = image::load_from_memory(bytes).ok()?;
    let (w, h) = (picture.width().max(1), picture.height().max(1));
    let scale = (width as f32 / w as f32).max(height as f32 / h as f32).min(1.0);
    let (tw, th) = (((w as f32 * scale).round() as u32).max(1), ((h as f32 * scale).round() as u32).max(1));
    let mut small = if scale < 1.0 { picture.resize_exact(tw, th, FilterType::Triangle).into_rgba8() } else { picture.into_rgba8() };
    let (cw, ch) = (tw.min(width.max(1)), th.min(height.max(1)));
    if (cw, ch) != (tw, th) {
        small = image::imageops::crop_imm(&small, (tw - cw) / 2, (th - ch) / 2, cw, ch).to_image();
    }
    Some(finish(small))
}

async fn fetch(url: SharedString, width: u32, height: u32, paint: Paint) -> Option<RenderImage> {
    let bytes = if url == LOGO {
        Bytes::from_static(include_bytes!("../assets/logo.png"))
    } else if let Some(path) = url.strip_prefix("file://") {
        match tokio::fs::read(path).await {
            Ok(bytes) => bytes.into(),
            Err(_) => tokio::fs::read(crate::player::unescape(path)).await.ok()?.into(),
        }
    } else if let Some(at) = url.find("/api/") {
        direct::bytes(&url[at..]).await?
    } else {
        direct::bytes(&format!("/api/image-proxy?url={}", net::enc(&url))).await?
    };
    tokio::task::spawn_blocking(move || prepare(&bytes, width, height, paint)).await.ok()?
}

const TRIES: u32 = 5;

fn pause(tries: u32) -> Duration {
    Duration::from_secs(4 * 3u64.pow(tries.saturating_sub(1).min(4)))
}

fn picture(url: &SharedString, width: u32, height: u32, paint: Paint, owner: EntityId, cx: &mut App) -> Option<Arc<RenderImage>> {
    let key = (url.clone(), width << 16 | height, paint);
    let store = cx.default_global::<Pictures>();
    store.clock += 1;
    let clock = store.clock;
    let mut tries = 0;
    if let Some(entry) = store.entries.get_mut(&key) {
        entry.used = clock;
        match &mut entry.state {
            State::Ready(image, _) => return Some(image.clone()),
            State::Loading(waiting) => {
                if !waiting.contains(&owner) {
                    waiting.push(owner);
                }
                return None;
            }
            State::Missing(since) if entry.tries >= TRIES || since.elapsed() < pause(entry.tries) => return None,
            State::Missing(_) => tries = entry.tries,
        }
    }
    store.entries.insert(key.clone(), Entry { state: State::Loading(vec![owner]), used: clock, tries });
    cx.spawn(async move |cx| {
        let image = net::run(fetch(key.0.clone(), width, height, paint)).await.flatten();
        let again = cx.update(|cx| {
            let store = cx.default_global::<Pictures>();
            let entry = store.entries.get_mut(&key)?;
            let next = match image {
                Some(image) => {
                    let size = image.as_bytes(0).map_or(0, <[u8]>::len);
                    store.bytes += size;
                    State::Ready(Arc::new(image), size)
                }
                None => {
                    entry.tries += 1;
                    State::Missing(Instant::now())
                }
            };
            let State::Loading(waiting) = std::mem::replace(&mut entry.state, next) else { return None };
            if matches!(entry.state, State::Missing(_)) {
                return (entry.tries < TRIES).then(|| (waiting, pause(entry.tries)));
            }
            for view in waiting {
                cx.notify(view);
            }
            trim(if light() { KEEP_LIGHT } else { KEEP_BYTES }, cx);
            let tidy = crate::desktop::tidy(cx);
            cx.default_global::<Pictures>().tidy = Some(tidy);
            None
        });
        if let Some((waiting, wait)) = again {
            cx.background_executor().timer(wait + Duration::from_millis(50)).await;
            cx.update(|cx| waiting.into_iter().for_each(|view| cx.notify(view)));
        }
    })
    .detach();
    None
}

pub fn trim(limit: usize, cx: &mut App) {
    let store = cx.default_global::<Pictures>();
    if store.bytes <= limit || store.sweep.is_some() {
        return;
    }
    let mark = store.clock;
    cx.refresh_windows();
    let sweep = cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(250)).await;
        cx.update(|cx| {
            cx.default_global::<Pictures>().sweep = None;
            drop_unseen(limit, mark, cx);
        });
    });
    cx.default_global::<Pictures>().sweep = Some(sweep);
}

fn drop_unseen(limit: usize, mark: u64, cx: &mut App) {
    let store = cx.default_global::<Pictures>();
    if store.clock == mark {
        return;
    }
    let mut order: Vec<_> = store
        .entries
        .iter()
        .filter(|(_, e)| matches!(e.state, State::Ready(..)) && e.used <= mark)
        .map(|(key, e)| (e.used, key.clone()))
        .collect();
    order.sort_unstable_by_key(|(used, _)| *used);
    let mut dropped = Vec::new();
    for (_, key) in order {
        if store.bytes <= limit * 3 / 4 {
            break;
        }
        if let Some(Entry { state: State::Ready(image, size), .. }) = store.entries.remove(&key) {
            store.bytes -= size;
            dropped.push(image);
        }
    }
    if dropped.is_empty() {
        return;
    }
    for image in dropped {
        cx.drop_image(image, None);
    }
    cx.refresh_windows();
}

pub fn clear(cx: &mut App) {
    let store = cx.default_global::<Pictures>();
    let mut dropped = Vec::new();
    store.entries.retain(|_, entry| match &entry.state {
        State::Ready(image, size) => {
            store.bytes -= size;
            dropped.push(image.clone());
            false
        }
        _ => true,
    });
    for image in dropped {
        cx.drop_image(image, None);
    }
    cx.refresh_windows();
}

pub fn held(cx: &mut App) -> usize {
    cx.default_global::<Pictures>().bytes
}

#[derive(IntoElement)]
pub struct Cover {
    url: SharedString,
    width: Pixels,
    height: Pixels,
    radius: Pixels,
    symbol: &'static str,
    bare: bool,
    soft: bool,
    detail: Option<f32>,
}

pub fn logo(size: f32) -> Cover {
    Cover { bare: true, ..cover(LOGO, size) }
}

pub fn haze(url: impl Into<SharedString>, width: f32, height: f32) -> Cover {
    Cover { bare: true, soft: true, ..cover(url, width * 1.05) }.tall(height * 1.05).round(0.0)
}

#[derive(IntoElement)]
pub struct Backdrop {
    url: SharedString,
    width: f32,
    height: f32,
    radius: f32,
    paint: Paint,
}

pub fn backdrop(url: impl Into<SharedString>, width: f32, height: f32, radius: f32, paint: Paint) -> Backdrop {
    Backdrop { url: url.into(), width, height, radius, paint }
}

impl RenderOnce for Backdrop {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let owner = window.current_view();
        let step = |n: f32, by: u32| (n.max(1.0).ceil() as u32).next_multiple_of(by).min(4096);
        let scale = window.scale_factor();
        let (width, height) = match self.paint {
            Paint::Back { .. } => (step(self.width * scale, 320), step(self.height * scale, 180)),
            Paint::Banner { .. } | Paint::Hero => (step(self.width, 80), step(self.height, 40)),
            _ => (0, 0),
        };
        let ready = (!self.url.is_empty()).then(|| picture(&self.url, width, height, self.paint, owner, cx)).flatten();
        let fit = if matches!(self.paint, Paint::Back { .. }) { ObjectFit::Cover } else { ObjectFit::Fill };
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(self.height))
            .children(ready.map(|image| {
                gpui::canvas(
                    |_, _, _| (),
                    move |area, _, window, _| {
                        let pixels = image.size(0);
                        let mut shown = fit.get_bounds(area, pixels);
                        let spare = gpui::size(shown.size.width / pixels.width.0.max(1) as f32, shown.size.height / pixels.height.0.max(1) as f32);
                        shown.origin -= gpui::point(spare.width, spare.height);
                        shown.size = gpui::size(shown.size.width + spare.width * 2.0, shown.size.height + spare.height * 2.0);
                        let _ = window.paint_image(area, shown, gpui::Corners::all(px(self.radius)), image.clone(), 0, false);
                    },
                )
                .size_full()
            }))
    }
}

pub fn portrait(url: impl Into<SharedString>, size: f32) -> Cover {
    cover(url, size).round(size / 2.0).symbol("person")
}

pub fn cover(url: impl Into<SharedString>, size: f32) -> Cover {
    Cover { url: url.into(), width: px(size), height: px(size), radius: px(6.0), symbol: "note", bare: false, soft: false, detail: None }
}

impl Cover {
    pub fn round(mut self, radius: f32) -> Self {
        self.radius = px(radius);
        self
    }

    pub fn detail(mut self, size: f32) -> Self {
        self.detail = Some(size);
        self
    }

    pub fn tall(mut self, height: f32) -> Self {
        self.height = px(height);
        self
    }

    pub fn symbol(mut self, name: &'static str) -> Self {
        self.symbol = name;
        self
    }
}

impl RenderOnce for Cover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = if PHONE && self.width < px(300.0) { window.scale_factor().min(if light() { 1.5 } else { 2.0 }) } else { window.scale_factor() };
        let pixels = |p: Pixels| ((f32::from(p) * scale).round() as u32).clamp(1, 4096);
        let owner = window.current_view();
        let (width, height, paint) = if self.soft { (0, 0, Paint::Haze) } else { (pixels(self.detail.map_or(self.width, px)), pixels(self.detail.map_or(self.height, px)), Paint::Sharp) };
        let ready = matches!(cx.default_global::<Pictures>().entries.get(&(self.url.clone(), width << 16 | height, paint)), Some(Entry { state: State::Ready(..), .. }));
        let t = theme(cx);
        let mark = f32::from(self.width.min(self.height)) * 0.4;
        let seen = (!self.url.is_empty()).then(|| {
            let (url, radius) = (self.url.clone(), self.radius);
            gpui::canvas(
                move |area, window, cx| {
                    let view = window.content_mask().bounds.dilate(px(300.0));
                    view.intersects(&area).then(|| picture(&url, width, height, paint, owner, cx)).flatten()
                },
                move |area, image, window, _| {
                    if let Some(image) = image {
                        let shown = ObjectFit::Cover.get_bounds(area, image.size(0));
                        let _ = window.paint_image(area, shown, gpui::Corners::all(radius), image, 0, false);
                    }
                },
            )
            .absolute()
            .inset_0()
        });
        div()
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .w(self.width)
            .h(self.height)
            .rounded(self.radius)
            .when(self.soft, |d| d.ml(self.width * -0.025).mt(self.height * -0.025))
            .overflow_hidden()
            .when(!self.bare, |d| d.bg(t.raised))
            .when(!self.bare && !ready, |d| d.child(svg().path(format!("icons/{}.svg", self.symbol)).size(px(mark)).text_color(t.faint)))
            .children(seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(200, 100, image::Rgba([200, 40, 10, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_missing_picture_is_asked_for_again() {
        assert_eq!((1..=5).map(|n| pause(n).as_secs()).collect::<Vec<_>>(), [4, 12, 36, 108, 324]);
    }

    #[test]
    fn banners_fade_to_nothing() {
        for (fit, panel) in [(Fit::Zoom, false), (Fit::Stretch, true)] {
            let out = banner(&sample(), 1440, 360, 3.0, 1.0, fit, panel).unwrap();
            assert_eq!(out.dimensions(), (720, 180));
            assert!(out.get_pixel(360, 0)[3] > 200);
            assert_eq!(out.get_pixel(360, 179)[3], 0);
        }
        let short = banner(&sample(), 400, 400, 0.0, 0.5, Fit::Zoom, false).unwrap();
        assert_eq!(short.get_pixel(200, 220)[3], 0);
    }

    #[test]
    fn a_whole_banner_has_no_bare_sides() {
        let out = banner(&sample(), 1000, 200, 0.0, 1.0, Fit::Whole, false).unwrap();
        let row: Vec<u8> = (0..out.width()).map(|x| out.get_pixel(x, 20)[3]).collect();
        assert!(row.iter().all(|a| *a > 180), "{row:?}");
    }

    #[test]
    fn a_hero_ends_without_a_line() {
        let image = prepare(&sample(), 1440, 320, Paint::Hero).unwrap();
        let bytes = image.as_bytes(0).unwrap();
        let alpha = |y: usize| bytes[(y * 1440 + 700) * 4 + 3];
        assert_eq!(alpha(319), 0);
        assert!((1..320).all(|y| alpha(y - 1).abs_diff(alpha(y)) <= 2));
    }

    #[test]
    fn a_wash_has_no_hard_edge() {
        let image = prepare(&sample(), 0, 0, Paint::Wash { blur: 32, strength: 60 }).unwrap();
        let bytes = image.as_bytes(0).unwrap();
        let alpha = |y: usize| bytes[(y * 96 + 48) * 4 + 3];
        assert!(alpha(0) > 120 && alpha(95) == 0);
        assert!((1..96).all(|y| alpha(y - 1) - alpha(y) <= 3));
    }
}
