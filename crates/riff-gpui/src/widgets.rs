use crate::theme::theme;
use gpui::{TimedTransformation, Transformation, 
    Anchor, Animation, AnimationExt, AnyElement, AnyView, App, AppContext, Bounds, ClickEvent, Context, Div, DragMoveEvent, ElementId, Empty, EntityId, EventEmitter,
    DispatchPhase, FontWeight, HitboxBehavior, Hsla, InteractiveElement, LongPressEvent, TouchDragEvent, TouchPhase, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, RenderOnce,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Svg, Window, canvas, div, prelude::FluentBuilder, px, relative, svg,
};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const PHONE: bool = cfg!(phone);

#[cfg(phone)]
pub use crate::remote::on as tv;

#[cfg(not(phone))]
pub const fn tv() -> bool {
    false
}

static LIGHT: AtomicBool = AtomicBool::new(false);

pub fn light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

pub fn set_light(on: bool) {
    LIGHT.store(on, Ordering::Relaxed);
}

pub fn here() -> &'static str {
    if tv() {
        "this TV"
    } else if PHONE {
        "this phone"
    } else {
        "this computer"
    }
}

pub fn here_first() -> String {
    here().replacen('t', "T", 1)
}

pub trait Aim: Styled + ParentElement + Sized {
    fn aim(self) -> Self {
        let d = self.cursor_pointer();
        #[cfg(phone)]
        if tv() {
            return d.child(crate::remote::spot());
        }
        d
    }
}

impl<T: Styled + ParentElement> Aim for T {}

pub fn touched(near: impl Fn(Point<Pixels>, Bounds<Pixels>) -> bool + 'static, moved: impl Fn(Point<Pixels>, bool, &mut App) + 'static) -> impl IntoElement {
    canvas(
        |area, window, _| window.insert_hitbox(area, HitboxBehavior::Normal),
        move |area, hitbox, window, _| {
            window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !area.contains(&event.start_position) || !near(event.start_position, area) {
                    return;
                }
                if event.phase == TouchPhase::Started {
                    if !hitbox.is_hovered(window) {
                        return;
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
                moved(event.position, matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled), cx);
            });
        },
    )
    .absolute()
    .inset_0()
}

pub fn pressed(run: impl Fn(Point<Pixels>, &mut App) + 'static) -> impl IntoElement {
    canvas(
        |area, window, _| window.insert_hitbox(area, HitboxBehavior::Normal),
        move |area, hitbox, window, _| {
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                let at = event.start_position;
                if phase == DispatchPhase::Bubble && event.phase == TouchPhase::Started && area.contains(&at) && hitbox.is_hovered(window) {
                    window.prevent_default();
                    cx.stop_propagation();
                    run(at, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

pub fn icon(name: &str, size: f32) -> Svg {
    svg().path(format!("icons/{name}.svg")).flex_none().size(px(size))
}

pub struct Tip(pub SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::ui::menu_open(cx) {
            return div();
        }
        let t = theme(cx);
        div().px(px(10.0)).py(px(5.0)).rounded(px(9.0)).bg(t.raised).border_1().border_color(t.text.opacity(0.08)).shadow_md().text_size(px(12.0)).text_color(t.text).child(self.0.clone())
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
            .when(!self.off, |d| d.aim().hover(|s| s.bg(t.hover)).active(|s| s.bg(t.active)))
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
            Look::Plain => (t.active, t.text),
            Look::Ghost => (gpui::transparent_black(), t.muted),
        };
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.0))
            .h(px(if PHONE { 38.0 } else { 32.0 }))
            .px(px(13.0))
            .rounded(px(if PHONE { 12.0 } else { 9.0 }))
            .bg(back)
            .text_color(front)
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .map(|d| if self.off { d.opacity(0.5) } else { d.aim().hover(|s| s.opacity(0.86)) })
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
        .aim()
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
        .w(px(42.0))
        .h(px(24.0))
        .px(px(3.0))
        .rounded_full()
        .aim()
        .bg(if on { t.accent } else { t.text.opacity(0.16) })
        .child(Knob { on, color: if on { t.on_accent } else { t.text.opacity(0.75) } })
}

#[derive(IntoElement)]
struct Knob {
    on: bool,
    color: Hsla,
}

impl RenderOnce for Knob {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("knob", cx, |_, _| (self.on, 0usize));
        let (was, mut turns) = *state.read(cx);
        if was != self.on {
            turns += 1;
            state.update(cx, |s, _| *s = (self.on, turns));
        }
        let (from, to) = if self.on { (0.0, 18.0) } else { (18.0, 0.0) };
        let dot = div().flex_none().size(px(18.0)).rounded_full().bg(self.color);
        if turns == 0 {
            return dot.ml(px(to)).into_any_element();
        }
        let slide = Animation::new(Duration::from_millis(180)).with_easing(gpui::ease_out_quint());
        dot.with_animation(("knob", turns), slide, move |dot, part| dot.ml(px(from + (to - from) * part))).into_any_element()
    }
}

pub fn play_button(playing: bool, loading: bool, size: f32, back: Hsla, front: Hsla) -> Stateful<Div> {
    div()
        .id("play")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(back)
        .cursor_pointer()
        .map(|d| {
            #[cfg(phone)]
            if tv() {
                return d.child(crate::remote::first());
            }
            d
        })
        .hover(|s| s.opacity(0.88))
        .active(|s| s.opacity(0.7))
        .map(|d| if loading && playing { d.child(spinner(size * 0.44, front)) } else { d.child(icon(if playing { "pause" } else { "play" }, size * 0.48).text_color(front)) })
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().font_family(crate::assets::display_font()).font_weight(if crate::assets::display_font() == "Unbounded" { FontWeight::SEMIBOLD } else { FontWeight::EXTRA_BOLD }).child(text.into())
}

pub fn cap(title: SharedString, window: &Window, cx: &App) -> Div {
    let t = theme(cx);
    let top = f32::from(window.insets().safe_area.top);
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .flex()
        .items_center()
        .h(px(top + 52.0))
        .pt(px(top))
        .pl(px(62.0))
        .pr(px(18.0))
        .bg(t.window)
        .child(heading(title).flex_1().min_w_0().truncate().text_size(px(18.0)))
}

pub fn spinner(size: f32, color: Hsla) -> impl IntoElement {
    icon("spinner", size).text_color(color).with_timed_transformation(TimedTransformation::rotation(Duration::from_millis(900), Transformation::default()).with_max_fps(if light() { 12.0 } else { 30.0 }))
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
    color: Option<Hsla>,
    bounds: Bounds<Pixels>,
}

struct Grip(EntityId);

impl EventEmitter<Slide> for Slider {}

impl Slider {
    pub fn new(value: f32) -> Self {
        Self { value, held: false, thick: 4.0, knob: true, color: None, bounds: Bounds::default() }
    }

    pub fn thick(mut self, thick: f32) -> Self {
        self.thick = thick;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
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
        let color = self.color.unwrap_or(t.text);
        let this = cx.entity();
        let id = this.entity_id();
        div()
            .id("slider")
            .group("slider")
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(if PHONE { 30.0 } else { 18.0 }))
            .cursor_pointer()
            .map(|d| {
                #[cfg(phone)]
                if tv() {
                    let slider = cx.entity().downgrade();
                    return d.child(crate::remote::across(move |by, cx| {
                        let _ = slider.update(cx, |s, cx| {
                            s.value = (s.value + by * 0.05).clamp(0.0, 1.0);
                            cx.emit(Slide::Move(s.value));
                            cx.emit(Slide::Done(s.value));
                            cx.notify();
                        });
                    }));
                }
                d
            })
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
            .child({
                let (slider, value) = (cx.entity().downgrade(), self.value);
                touched(
                    move |at, area| (f32::from(at.x - area.left()) - f32::from(area.size.width) * value).abs() < 32.0,
                    move |at, done, cx| {
                        let _ = slider.update(cx, |s, cx| {
                            s.reach(at, cx);
                            if done {
                                s.release(cx);
                            }
                        });
                    },
                )
            })
            .child(
                canvas(move |bounds, _, cx| this.update(cx, |s, _| s.bounds = bounds), |_, _, _, _| {}).absolute().size_full(),
            )
            .child(
                div()
                    .w_full()
                    .h(px(self.thick))
                    .rounded_full()
                    .bg(color.opacity(0.24))
                    .child(div().h_full().w(relative(self.value)).rounded_full().bg(if self.held && self.color.is_none() { t.accent } else { color })),
            )
            .when(self.knob, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(relative(self.value))
                        .ml(px(-6.0))
                        .size(px(12.0))
                        .rounded_full()
                        .bg(color)
                        .when(!self.held && !PHONE, |d| d.invisible().group_hover("slider", |s| s.visible())),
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
                .p(px(7.0))
                .rounded(px(18.0))
                .bg(t.card)
                .border_1()
                .border_color(t.text.opacity(0.08))
                .shadow_2xl()
                .on_mouse_down_out(move |_, window, cx| away(window, cx))
                .children(choices.iter().enumerate().map(|(i, item)| {
                    let (run, close) = (item.run.clone(), close.clone());
                    let color = if item.icon == "trash" { gpui::rgb(if t.dark { 0xff7b7f } else { 0xc62a2f }).into() } else { t.text };
                    div()
                        .id(i)
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(10.0))
                        .h(px(38.0))
                        .px(px(12.0))
                        .rounded(px(12.0))
                        .text_size(px(14.0))
                        .text_color(color)
                        .aim()
                        .hover(|s| s.bg(color.opacity(0.1)))
                        .child(icon(item.icon, 17.0).text_color(color.opacity(0.75)))
                        .child(div().truncate().child(item.label.clone()))
                        .on_click(move |_, window, cx| {
                            close(window, cx);
                            run(window, cx);
                        })
                })),
        )
        .into_any_element()
}
