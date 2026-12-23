use crate::theme::theme;
use gpui::{
    Anchor, AnyElement, AnyView, App, AppContext, Bounds, ClickEvent, Context, Div, DragMoveEvent, ElementId, Empty, EntityId, EventEmitter,
    FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, RenderOnce,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Svg, Window, canvas, div, prelude::FluentBuilder, px, relative, svg,
};
use std::rc::Rc;

pub fn icon(name: &str, size: f32) -> Svg {
    svg().path(format!("icons/{name}.svg")).flex_none().size(px(size))
}

pub struct Tip(pub SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div().px_2().py_1().rounded(px(6.0)).bg(t.raised).border_1().border_color(t.line).text_size(px(12.0)).text_color(t.text).child(self.0.clone())
    }
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: &'static str,
    size: f32,
    glyph: f32,
    color: Option<Hsla>,
    on: bool,
    off: bool,
    tip: Option<SharedString>,
    click: Option<Click>,
}

pub fn icon_button(id: impl Into<ElementId>, icon: &'static str) -> IconButton {
    IconButton { id: id.into(), icon, size: 34.0, glyph: 18.0, color: None, on: false, off: false, tip: None, click: None }
}

impl IconButton {
    pub fn size(mut self, size: f32, glyph: f32) -> Self {
        (self.size, self.glyph) = (size, glyph);
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    pub fn tip(mut self, text: impl Into<SharedString>) -> Self {
        self.tip = Some(text.into());
        self
    }

    pub fn click(mut self, click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.click = Some(Rc::new(click));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = theme(cx);
        let color = self.color.unwrap_or(if self.off { t.faint } else if self.on { t.accent } else { t.muted });
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(self.size))
            .rounded(px(self.size * 0.3))
            .when(!self.off, |d| d.cursor_pointer().hover(|s| s.bg(t.hover)).active(|s| s.bg(t.active)))
            .child(icon(self.icon, self.glyph).text_color(color))
            .when_some(self.tip, |d, text| d.tooltip(tip(text)))
            .when_some(self.click.filter(|_| !self.off), |d, click| {
                d.on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    click(event, window, cx)
                })
            })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Accent,
    Bright,
    Plain,
    Ghost,
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<&'static str>,
    look: Look,
    off: bool,
    click: Option<Click>,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button { id: id.into(), label: label.into(), icon: None, look: Look::Plain, off: false, click: None }
}

impl Button {
    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    pub fn click(mut self, click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.click = Some(Rc::new(click));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = theme(cx);
        let (back, front) = match self.look {
            Look::Accent => (t.accent, t.on_accent),
            Look::Bright => (t.text, t.window),
            Look::Plain => (t.active, t.text),
            Look::Ghost => (gpui::transparent_black(), t.muted),
        };
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.0))
            .h(px(32.0))
            .px(px(13.0))
            .rounded(px(9.0))
            .bg(back)
            .text_color(front)
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .map(|d| if self.off { d.opacity(0.5) } else { d.cursor_pointer().hover(|s| s.opacity(0.86)) })
            .when_some(self.icon, |d, name| d.child(icon(name, 16.0).text_color(front)))
            .child(self.label)
            .when_some(self.click.filter(|_| !self.off), |d, click| {
                d.on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    click(event, window, cx)
                })
            })
    }
}

pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    tag(id, label, on.then_some((t.accent, t.on_accent)), cx)
}

pub fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    tag(id, label, on.then_some((t.text, t.window)), cx).h(px(25.0))
}

fn tag(id: impl Into<ElementId>, label: impl Into<SharedString>, on: Option<(Hsla, Hsla)>, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(28.0))
        .px(px(11.0))
        .rounded(px(8.0))
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .map(|d| match on {
            Some((back, front)) => d.bg(back).text_color(front),
            None => d.bg(t.raised).text_color(t.text).hover(|s| s.bg(t.active)),
        })
        .child(label.into())
}

pub fn switch(id: impl Into<ElementId>, on: bool, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .w(px(46.0))
        .h(px(28.0))
        .px(px(4.0))
        .rounded_full()
        .cursor_pointer()
        .map(|d| if on { d.justify_end().bg(t.accent) } else { d.border_1().border_color(t.muted) })
        .child(div().size(px(if on { 20.0 } else { 14.0 })).rounded_full().bg(if on { t.on_accent } else { t.muted }))
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().font_family(crate::assets::display_font()).font_weight(if crate::assets::display_font() == "Unbounded" { FontWeight::SEMIBOLD } else { FontWeight::EXTRA_BOLD }).child(text.into())
}

pub fn spinner(size: f32, color: Hsla) -> impl IntoElement {
    use gpui::{Animation, AnimationExt, percentage};
    icon("spinner", size).text_color(color).with_animation("spin", Animation::new(std::time::Duration::from_millis(900)).repeat(), |svg, delta| {
        svg.with_transformation(gpui::Transformation::rotate(percentage(delta)))
    })
}

pub fn note(symbol: &'static str, title: impl Into<SharedString>, detail: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .w_full()
        .py(px(70.0))
        .child(icon(symbol, 34.0).text_color(t.faint))
        .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(div().text_size(px(13.0)).text_color(t.muted).max_w(px(420.0)).text_center().child(detail.into()))
}

pub enum Slide {
    Move(f32),
    Done(f32),
}

pub struct Slider {
    pub value: f32,
    pub held: bool,
    thick: f32,
    knob: bool,
    bounds: Bounds<Pixels>,
}

struct Grip(EntityId);

impl EventEmitter<Slide> for Slider {}

impl Slider {
    pub fn new(value: f32) -> Self {
        Self { value, held: false, thick: 4.0, knob: true, bounds: Bounds::default() }
    }

    pub fn thick(mut self, thick: f32) -> Self {
        self.thick = thick;
        self
    }

    pub fn set(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = value.clamp(0.0, 1.0);
        let step = 1.0 / f32::from(self.bounds.size.width).max(100.0);
        if !self.held && (self.value - value).abs() >= step {
            self.value = value;
            cx.notify();
        }
    }

    fn reach(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let width = f32::from(self.bounds.size.width);
        if width > 0.0 {
            self.held = true;
            self.value = (f32::from(at.x - self.bounds.left()) / width).clamp(0.0, 1.0);
            cx.emit(Slide::Move(self.value));
            cx.notify();
        }
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.held) {
            cx.emit(Slide::Done(self.value));
            cx.notify();
        }
    }
}

impl Render for Slider {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let this = cx.entity();
        let id = this.entity_id();
        div()
            .id("slider")
            .group("slider")
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(18.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.reach(event.position, cx);
                cx.stop_propagation();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
            .on_drag(Grip(id), |_, _, _, cx| cx.new(|_| Empty))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<Grip>, _, cx| {
                if event.drag(cx).0 == id {
                    this.reach(event.event.position, cx);
                }
            }))
            .child(
                canvas(move |bounds, _, cx| this.update(cx, |s, _| s.bounds = bounds), |_, _, _, _| {}).absolute().size_full(),
            )
            .child(
                div()
                    .w_full()
                    .h(px(self.thick))
                    .rounded_full()
                    .bg(t.text.opacity(0.24))
                    .child(div().h_full().w(relative(self.value)).rounded_full().bg(if self.held { t.accent } else { t.text })),
            )
            .when(self.knob, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(relative(self.value))
                        .ml(px(-6.0))
                        .size(px(12.0))
                        .rounded_full()
                        .bg(t.text)
                        .when(!self.held, |d| d.invisible().group_hover("slider", |s| s.visible())),
                )
            })
    }
}

#[derive(Clone)]
pub struct Choice {
    pub icon: &'static str,
    pub label: SharedString,
    pub run: Rc<dyn Fn(&mut Window, &mut App)>,
}

pub fn choice(icon: &'static str, label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Choice {
    Choice { icon, label: label.into(), run: Rc::new(run) }
}

pub fn menu_box(choices: &[Choice], at: Point<Pixels>, close: Rc<dyn Fn(&mut Window, &mut App)>, cx: &App) -> AnyElement {
    let t = theme(cx);
    let away = close.clone();
    gpui::anchored()
        .position(at)
        .anchor(Anchor::TopLeft)
        .snap_to_window_with_margin(px(8.0))
        .child(
            div()
                .id("menu")
                .occlude()
                .flex()
                .flex_col()
                .min_w(px(210.0))
                .max_w(px(300.0))
                .max_h(px(440.0))
                .overflow_y_scroll()
                .p(px(5.0))
                .rounded(px(12.0))
                .bg(t.raised)
                .border_1()
                .border_color(t.line)
                .shadow_lg()
                .on_mouse_down_out(move |_, window, cx| away(window, cx))
                .children(choices.iter().enumerate().map(|(i, item)| {
                    let (run, close) = (item.run.clone(), close.clone());
                    div()
                        .id(i)
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(10.0))
                        .h(px(34.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .text_size(px(13.5))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .child(icon(item.icon, 16.0).text_color(t.muted))
                        .child(div().truncate().child(item.label.clone()))
                        .on_click(move |_, window, cx| {
                            close(window, cx);
                            run(window, cx);
                        })
                })),
        )
        .into_any_element()
}
