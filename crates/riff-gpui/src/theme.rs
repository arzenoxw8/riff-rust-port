use std::sync::{PoisonError, RwLock};
use gpui::{App, Global, Hsla, rgb, rgba};

#[derive(Clone, Copy)]
pub struct Theme {
    pub window: Hsla,
    pub panel: Hsla,
    pub card: Hsla,
    pub raised: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub line: Hsla,
    pub shade: Hsla,
    pub dark: bool,
}

impl Global for Theme {}

pub static STYLES: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub fn theme(cx: &App) -> Theme {
    *cx.global::<Theme>()
}

pub fn parse_color(text: &str) -> Option<Hsla> {
    let text = text.trim().to_lowercase();
    if let Some(hex) = text.strip_prefix('#') {
        let long = if hex.len() < 5 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.to_string() };
        return match long.len() {
            6 => Some(rgb(u32::from_str_radix(&long, 16).ok()?).into()),
            8 => Some(rgba(u32::from_str_radix(&long, 16).ok()?).into()),
            _ => None,
        };
    }
    let inside = text.strip_prefix("rgba(").or(text.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<f32> = inside
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .map(|p| p.strip_suffix('%').map_or_else(|| p.parse().ok(), |n| n.parse::<f32>().ok().map(|n| n / 100.0)))
        .collect::<Option<_>>()?;
    let [r, g, b, ref rest @ ..] = parts[..] else { return None };
    Some(gpui::Rgba { r: r / 255.0, g: g / 255.0, b: b / 255.0, a: rest.first().copied().unwrap_or(1.0) }.into())
}

fn variable<'a>(css: &'a str, name: &str) -> Option<&'a str> {
    css.match_indices(name).filter_map(|(at, _)| css[at + name.len()..].trim_start().strip_prefix(':')).last().map(|rest| {
        rest.split([';', '}']).next().unwrap_or("").trim().trim_end_matches("!important").trim()
    })
}

fn color_in(css: &str, name: &str, depth: usize) -> Option<Hsla> {
    let value = variable(css, name)?;
    match value.strip_prefix("var(").and_then(|v| v.strip_suffix(')')) {
        Some(other) if depth < 5 => color_in(css, other.split(',').next()?.trim(), depth + 1),
        _ => parse_color(value),
    }
}

impl Theme {
    pub fn from_css(css: &str) -> Option<Self> {
        let find = |names: &[&str]| names.iter().find_map(|n| color_in(css, &format!("--md-sys-color-{n}"), 0));
        let window = find(&["background", "surface-dim", "surface"]);
        let panel = find(&["surface-container-low", "surface", "surface-container"]);
        let text = find(&["on-surface", "on-background"]);
        let accent = find(&["primary"]);
        let ground = window.or(panel);
        if ground.is_none() && accent.is_none() && text.is_none() {
            return None;
        }
        let dark = ground.map_or(text.is_none_or(|t| t.l > 0.5), |g| g.l < 0.5);
        let mut theme = Self::build(dark, accent);
        let set = |slot: &mut Hsla, found: Option<Hsla>| *slot = found.unwrap_or(*slot);
        set(&mut theme.window, ground);
        set(&mut theme.panel, panel.or(ground));
        set(&mut theme.raised, find(&["surface-container-high", "surface-container-highest", "surface-container"]));
        set(&mut theme.card, find(&["surface-container", "surface-container-high"]));
        set(&mut theme.text, text);
        set(&mut theme.muted, find(&["on-surface-variant"]));
        set(&mut theme.on_accent, find(&["on-primary"]));
        set(&mut theme.line, find(&["outline-variant"]));
        theme.faint = theme.muted.opacity(0.6);
        (theme.window.a, theme.panel.a, theme.card.a, theme.raised.a) = (1.0, 1.0, 1.0, 1.0);
        Some(theme)
    }

    fn over(self, css: &str) -> Self {
        let find = |names: &[&str]| names.iter().find_map(|n| color_in(css, &format!("--md-sys-color-{n}"), 0));
        if find(&["background", "surface-dim", "surface", "surface-container-low", "surface-container"]).is_some() {
            return Self::from_css(css).unwrap_or(self);
        }
        let accent = find(&["primary"]);
        Self {
            text: find(&["on-surface", "on-background"]).unwrap_or(self.text),
            muted: find(&["on-surface-variant"]).unwrap_or(self.muted),
            accent: accent.unwrap_or(self.accent),
            on_accent: find(&["on-primary"]).unwrap_or_else(|| accent.map_or(self.on_accent, |a| Self::build(self.dark, Some(a)).on_accent)),
            ..self
        }
    }

    pub fn chosen(mode: &str, accent: &str) -> Self {
        let styles = STYLES.read().unwrap_or_else(PoisonError::into_inner);
        styles.iter().fold(Self::saved(mode, accent), |theme, css| theme.over(css))
    }

    fn saved(mode: &str, accent: &str) -> Self {
        let own = riff_core::themes::list();
        let enabled = own.as_array().into_iter().flatten().filter(|t| t["enabled"] == true);
        enabled.filter_map(|t| Self::from_css(t["css"].as_str()?)).last().unwrap_or_else(|| Self::build(mode != "light", parse_color(accent)))
    }

    pub fn build(dark: bool, accent: Option<Hsla>) -> Self {
        let accent = accent.unwrap_or_else(|| rgb(if dark { 0xa199e8 } else { 0x5247d1 }).into());
        let on_accent = if accent.l > 0.6 { rgb(0x15131f) } else { rgb(0xffffff) }.into();
        if dark {
            Self {
                window: rgb(0x050505).into(),
                panel: rgb(0x0c0c0c).into(),
                card: rgb(0x141414).into(),
                raised: rgb(0x1e1e1e).into(),
                hover: rgba(0xffffff12).into(),
                active: rgba(0xffffff1f).into(),
                text: rgb(0xe6e6e8).into(),
                muted: rgb(0x9d9da3).into(),
                faint: rgb(0x606066).into(),
                accent,
                on_accent,
                line: rgba(0xffffff14).into(),
                shade: rgba(0x000000b0).into(),
                dark,
            }
        } else {
            Self {
                window: rgb(0xf1f1f4).into(),
                panel: rgb(0xfafafc).into(),
                card: rgb(0xffffff).into(),
                raised: rgb(0xe6e6eb).into(),
                hover: rgba(0x0000000d).into(),
                active: rgba(0x0000001a).into(),
                text: rgb(0x1a1a1e).into(),
                muted: rgb(0x5f5f68).into(),
                faint: rgb(0xa0a0a8).into(),
                accent,
                on_accent,
                line: rgba(0x00000014).into(),
                shade: rgba(0x00000066).into(),
                dark,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_of_old_theme_files_are_used() {
        let css = ":root{--md-sys-color-background:#101820;--mine:rgb(255, 0, 0);--md-sys-color-primary: var(--mine) !important;--md-sys-color-on-surface:#fff}";
        let theme = Theme::from_css(css).unwrap();
        assert!(theme.dark);
        assert_eq!((theme.window, theme.accent, theme.text), (rgb(0x101820).into(), rgb(0xff0000).into(), rgb(0xffffff).into()));
        assert!(!Theme::from_css("body{--md-sys-color-surface:#fafafa}").unwrap().dark);
        let tinted = Theme::build(true, None).over(":root{--md-sys-color-primary:#ff0000 !important}");
        assert_eq!((tinted.accent, tinted.window), (rgb(0xff0000).into(), Theme::build(true, None).window));
        assert!(Theme::from_css(".x{color:red}").is_none());
        assert!(parse_color("rgba(0, 0, 0, 50%)").unwrap().a == 0.5 && parse_color("#12").is_none() && parse_color("blue").is_none());
    }
}
