use crate::plugins;
use crate::theme::{Theme, theme};
use crate::widgets::{Look, button, icon, icon_button, tip};
use gpui::{
    AnyElement, App, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder, px, relative,
};
use serde_json::Value;

const MOST: usize = 400;

fn text(value: &Value) -> SharedString {
    match value {
        Value::String(s) => s.clone().into(),
        Value::Number(n) => n.to_string().into(),
        _ => SharedString::default(),
    }
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten().take(MOST)
}

fn symbol(panel: &Value) -> &'static str {
    match panel["icon"].as_str() {
        Some(name) => ["chart", "clock", "disc", "flame", "heart", "history", "info", "lyrics", "mic", "note", "palette", "radio", "tune"].into_iter().find(|n| *n == name).unwrap_or("nav-plugins"),
        None => "nav-plugins",
    }
}

fn click(file: &str, id: &str, index: usize) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static {
    let (file, id) = (file.to_string(), id.to_string());
    move |_, _, cx| plugins::all(cx).read(cx).click(&file, &id, index)
}

pub fn chips(cx: &App) -> Vec<AnyElement> {
    let t = theme(cx);
    let panels = plugins::all(cx).read(cx).panels.read(cx);
    let chip = |(at, (file, panel)): (usize, (&String, &Value))| {
        let open = panels.open.as_ref() == Some(file);
        let (label, owner) = (text(&panel["label"]), file.clone());
        div()
            .id(("plugin-panel", at))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(32.0))
            .px(px(11.0))
            .mr(px(8.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(if open { t.accent.opacity(0.45) } else { t.text.opacity(0.1) })
            .bg(if open { t.accent.opacity(0.2) } else { t.text.opacity(0.06) })
            .cursor_pointer()
            .hover(|s| s.bg(t.accent.opacity(0.16)))
            .child(icon(symbol(panel), 16.0).text_color(t.accent))
            .when(!label.is_empty(), |d| d.child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().child(label)))
            .tooltip(tip(text(&panel["title"])))
            .on_click(move |_, _, cx| plugins::all(cx).update(cx, |p, cx| p.window(&owner, !open, cx)))
            .into_any_element()
    };
    panels.items.iter().take(4).enumerate().map(chip).collect()
}

pub fn window(cx: &App) -> Option<Div> {
    let t = theme(cx);
    let panels = plugins::all(cx).read(cx).panels.read(cx);
    let file = panels.open.as_ref()?;
    let panel = panels.items.get(file)?;
    let owner = file.clone();
    let actions = list(&panel["actions"]).enumerate().map(|(i, action)| {
        let id = action["id"].as_str().unwrap_or("").to_string();
        button(("plugin-action", i), text(&action["label"])).click(click(file, &id, 0))
    });
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(9.0))
        .px(px(16.0))
        .pt(px(14.0))
        .pb(px(10.0))
        .child(icon(symbol(panel), 19.0).text_color(t.accent))
        .child(div().flex_1().min_w_0().truncate().text_size(px(18.0)).font_weight(FontWeight::BOLD).child(text(&panel["title"])))
        .children(actions)
        .child(icon_button("plugin-shut", "close").size(28.0, 11.0).tip("Close").click(move |_, _, cx| plugins::all(cx).update(cx, |p, cx| p.window(&owner, false, cx))));
    Some(
        div()
            .flex()
            .flex_col()
            .w(px(426.0))
            .max_h_full()
            .rounded(px(16.0))
            .overflow_hidden()
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .shadow_lg()
            .child(head)
            .child(
                div().id("plugin-view").flex_1().min_h_0().overflow_y_scroll().child(
                    div().flex().flex_col().gap(px(12.0)).px(px(16.0)).pb(px(16.0)).children(list(&panel["view"]).enumerate().map(|(i, node)| draw(file, node, i, 0, t))),
                ),
            ),
    )
}

fn draw(file: &str, node: &Value, at: usize, depth: usize, t: Theme) -> AnyElement {
    let id = node["id"].as_str().unwrap_or("");
    let key = |part: &str, i: usize| SharedString::from(format!("{part}-{depth}-{at}-{id}-{i}"));
    let inner = || list(&node["items"]).enumerate().filter(|_| depth < 5).map(|(i, node)| draw(file, node, at * 40 + i, depth + 1, t)).collect::<Vec<_>>();
    match node["type"].as_str().unwrap_or("") {
        "text" => {
            let (size, weight) = match node["size"].as_str() {
                Some("big") => (34.0, FontWeight::BOLD),
                Some("title") => (17.0, FontWeight::SEMIBOLD),
                Some("small") => (12.0, FontWeight::MEDIUM),
                _ => (13.5, FontWeight::MEDIUM),
            };
            let color = match node["tone"].as_str() {
                Some("muted") => t.muted,
                Some("accent") => t.accent,
                _ => t.text,
            };
            div().min_w_0().text_size(px(size)).line_height(relative(1.25)).font_weight(weight).text_color(color).when(node["wrap"] != true, |d| d.truncate()).child(text(&node["text"])).into_any_element()
        }
        "row" => div().flex().items_center().justify_between().gap(px(10.0)).children(inner()).into_any_element(),
        "column" => div().flex().flex_col().flex_1().min_w_0().gap(px(2.0)).children(inner()).into_any_element(),
        "card" => {
            let accent = node["tone"] == "accent";
            let back = linear_gradient(115.0, linear_color_stop(t.accent.opacity(0.2), 0.0), linear_color_stop(t.text.opacity(0.04), 1.0));
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .p(px(14.0))
                .rounded(px(13.0))
                .map(|d| if accent { d.bg(back) } else { d.border_1().border_color(t.line) })
                .children(inner())
                .into_any_element()
        }
        "line" => div().h(px(1.0)).w_full().my(px(4.0)).bg(t.line).into_any_element(),
        "button" => {
            let look = if node["look"] == "accent" { Look::Accent } else { Look::Plain };
            div().flex().flex_none().child(button(key("button", 0), text(&node["label"])).look(look).off(node["off"] == true).click(click(file, id, 0))).into_any_element()
        }
        "tabs" => {
            let active = node["active"].as_u64().unwrap_or(0) as usize;
            div()
                .flex()
                .gap(px(2.0))
                .p(px(3.0))
                .rounded(px(11.0))
                .bg(t.text.opacity(0.06))
                .children(list(&node["items"]).enumerate().map(|(i, name)| {
                    div()
                        .id(key("tab", i))
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .h(px(30.0))
                        .rounded(px(9.0))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .map(|d| if i == active { d.bg(t.active).text_color(t.text) } else { d.text_color(t.muted).hover(|s| s.bg(t.hover)) })
                        .child(text(name))
                        .on_click(click(file, id, i))
                }))
                .into_any_element()
        }
        "numbers" => div()
            .flex()
            .children(list(&node["items"]).enumerate().map(|(i, item)| {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .when(i > 0, |d| d.border_l_1().border_color(t.line))
                    .child(div().text_size(px(19.0)).font_weight(FontWeight::BOLD).child(text(&item["value"])))
                    .child(div().text_size(px(12.0)).text_color(t.muted).child(text(&item["label"])))
            }))
            .into_any_element(),
        "bars" => bars(node, &key("bar", 0), t),
        "list" => div()
            .flex()
            .flex_col()
            .children(list(&node["items"]).enumerate().map(|(i, item)| {
                let part = item["part"].as_f64().map(|p| p.clamp(0.01, 1.0) as f32);
                div()
                    .id(key("item", i))
                    .flex()
                    .items_center()
                    .gap(px(11.0))
                    .px(px(8.0))
                    .py(px(7.0))
                    .rounded(px(9.0))
                    .when(!id.is_empty(), |d| d.cursor_pointer().hover(|s| s.bg(t.hover)).on_click(click(file, id, i)))
                    .child(div().flex_none().w(px(18.0)).text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(if i == 0 { t.accent } else { t.muted }).child(format!("{:02}", i + 1)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(text(&item["title"])))
                            .when(!text(&item["subtitle"]).is_empty(), |d| d.child(div().truncate().text_size(px(12.0)).text_color(t.muted).child(text(&item["subtitle"]))))
                            .when_some(part, |d, part| d.child(div().mt(px(4.0)).h(px(3.0)).w_full().rounded_full().bg(t.text.opacity(0.07)).child(div().h_full().w(relative(part)).rounded_full().bg(t.accent)))),
                    )
                    .child(div().flex_none().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(text(&item["value"])))
            }))
            .into_any_element(),
        _ => div().into_any_element(),
    }
}

fn bars(node: &Value, key: &str, t: Theme) -> AnyElement {
    let values: Vec<f64> = list(&node["items"]).map(|b| b["value"].as_f64().unwrap_or(0.0).max(0.0)).collect();
    let top = values.iter().copied().fold(0.0, f64::max);
    let color = |value: f64| -> Hsla {
        match value {
            0.0 => t.text.opacity(0.1),
            v if v == top => t.accent,
            v => t.accent.opacity((0.38 + 0.4 * v / top) as f32),
        }
    };
    let bar = |(i, (item, value)): (usize, (&Value, &f64))| {
        let part = if top > 0.0 { (value / top) as f32 } else { 0.0 };
        div()
            .id(SharedString::from(format!("{key}-{i}")))
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_end()
            .child(div().w_full().h(relative(part)).min_h(px(3.0)).rounded(px(3.0)).bg(color(*value)))
            .tooltip(tip(text(&item["label"])))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(div().flex().h(px(64.0)).gap(px(if values.len() > 14 { 2.0 } else { 5.0 })).children(list(&node["items"]).zip(&values).enumerate().map(bar)))
        .child(div().flex().justify_between().text_size(px(10.5)).text_color(t.muted).children(list(&node["ticks"]).map(|tick| div().child(text(tick)))))
        .into_any_element()
}
