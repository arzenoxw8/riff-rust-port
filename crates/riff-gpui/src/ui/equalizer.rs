use crate::theme::theme;
use crate::widgets::touched;
use gpui::{prelude::FluentBuilder, 
    AppContext, Bounds, Context, DragMoveEvent, Empty, EventEmitter, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, PathBuilder, Pixels,
    Point, Render, StatefulInteractiveElement, Styled, Window, canvas, div, linear_color_stop, linear_gradient, point, px,
};

const LABELS: [&str; 10] = ["32", "64", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];
const RANGE: f32 = 12.0;
const EDGE: f32 = 9.0;

pub struct Changed {
    pub done: bool,
}

pub struct Equalizer {
    pub bands: [f32; 10],
    held: Option<usize>,
    bounds: Bounds<Pixels>,
}

struct Grip;

impl EventEmitter<Changed> for Equalizer {}

impl Equalizer {
    pub fn new(bands: [f32; 10]) -> Self {
        Self { bands, held: None, bounds: Bounds::default() }
    }

    fn reach(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (width, height) = (f32::from(self.bounds.size.width), f32::from(self.bounds.size.height));
        if width <= 0.0 || height <= 2.0 * EDGE {
            return;
        }
        let band = *self.held.get_or_insert(((f32::from(at.x - self.bounds.left()) / width * 10.0) as usize).min(9));
        let level = 1.0 - ((f32::from(at.y - self.bounds.top()) - EDGE) / (height - 2.0 * EDGE)).clamp(0.0, 1.0);
        self.bands[band] = ((level * 2.0 - 1.0) * RANGE * 2.0).round() / 2.0;
        cx.emit(Changed { done: false });
        cx.notify();
    }

    #[cfg(phone)]
    fn nudge(&mut self, band: usize, by: f32, cx: &mut Context<Self>) {
        self.bands[band] = (self.bands[band] + by).clamp(-RANGE, RANGE);
        cx.emit(Changed { done: true });
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if self.held.take().is_some() {
            cx.emit(Changed { done: true });
            cx.notify();
        }
    }
}

fn spots(bands: &[f32; 10], bounds: Bounds<Pixels>) -> Vec<Point<Pixels>> {
    let (width, height) = (bounds.size.width, bounds.size.height - px(2.0 * EDGE));
    let spot = |(i, gain): (usize, &f32)| point(bounds.left() + width * ((i as f32 + 0.5) / 10.0), bounds.top() + px(EDGE) + height * (0.5 - gain / (2.0 * RANGE)));
    bands.iter().enumerate().map(spot).collect()
}

impl Render for Equalizer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let this = cx.entity();
        let (bands, held) = (self.bands, self.held);
        let plot = canvas(
            move |bounds, _, cx| this.update(cx, |s, _| s.bounds = bounds),
            move |bounds, _, window, _| {
                let middle = bounds.top() + bounds.size.height * 0.5;
                window.paint_quad(gpui::fill(Bounds::new(point(bounds.left(), middle), gpui::size(bounds.size.width, px(1.0))), t.line));
                let spots = spots(&bands, bounds);
                for spot in &spots {
                    window.paint_quad(gpui::fill(Bounds::new(point(spot.x, bounds.top()), gpui::size(px(1.0), bounds.size.height)), t.line));
                }
                let trace = |path: &mut PathBuilder| {
                    for pair in spots.windows(2) {
                        let bend = (pair[1].x - pair[0].x) * 0.5;
                        path.cubic_bezier_to(pair[1], point(pair[0].x + bend, pair[0].y), point(pair[1].x - bend, pair[1].y));
                    }
                };
                let mut area = PathBuilder::fill();
                area.move_to(point(spots[0].x, bounds.bottom()));
                area.line_to(spots[0]);
                trace(&mut area);
                area.line_to(point(spots[9].x, bounds.bottom()));
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(path, linear_gradient(180.0, linear_color_stop(t.accent.opacity(0.35), 0.0), linear_color_stop(t.accent.opacity(0.0), 1.0)));
                }
                let mut line = PathBuilder::stroke(px(2.5));
                line.move_to(spots[0]);
                trace(&mut line);
                if let Ok(path) = line.build() {
                    window.paint_path(path, t.accent);
                }
                for (i, spot) in spots.iter().enumerate() {
                    let radius = px(if held == Some(i) { 7.0 } else { 5.0 });
                    let dot = Bounds::new(point(spot.x - radius, spot.y - radius), gpui::size(radius * 2.0, radius * 2.0));
                    window.paint_quad(gpui::fill(dot, if held == Some(i) { t.accent } else { t.text }).corner_radii(radius));
                }
            },
        );
        let (whole, places) = (cx.entity().downgrade(), self.bands);
        let finger = touched(
            move |at, area| spots(&places, area).iter().any(|s| f32::from(s.x - at.x).abs() < 17.0 && f32::from(s.y - at.y).abs() < 32.0),
            move |at, done, cx| {
                let _ = whole.update(cx, |e, cx| {
                    e.reach(at, cx);
                    if done {
                        e.release(cx);
                    }
                });
            },
        );
        let row = |names: Vec<String>| div().flex().w_full().children(names.into_iter().map(|n| div().flex_1().flex().justify_center().child(n)));
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_size(px(11.0))
            .text_color(t.muted)
            .child(row(self.bands.iter().map(|b| if *b == 0.0 { "0".into() } else { format!("{b:+}") }).collect()))
            .child(
                div()
                    .id("bands")
                    .relative()
                    .h(px(150.0))
                    .w_full()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.held = None;
                        this.reach(event.position, cx);
                        cx.stop_propagation();
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
                    .on_drag(Grip, |_, _, _, cx| cx.new(|_| Empty))
                    .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Grip>, _, cx| {
                        if this.held.is_some() {
                            this.reach(event.event.position, cx);
                        }
                    }))
                    .child(plot.size_full())
                    .child(finger)
                    .map(|d| {
                        #[cfg(phone)]
                        if crate::widgets::tv() {
                            let whole = cx.entity().downgrade();
                            let bar = |i: usize| {
                                let whole = whole.clone();
                                div().id(("band", i)).relative().flex_1().h_full().child(crate::remote::upright(move |by, cx| {
                                    let _ = whole.update(cx, |e, cx| e.nudge(i, by, cx));
                                }))
                            };
                            return d.child(div().absolute().inset_0().flex().gap(px(6.0)).children((0..10).map(bar)));
                        }
                        d
                    }),
            )
            .child(row(LABELS.map(String::from).to_vec()))
    }
}
