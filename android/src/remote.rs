use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, KeyUpEvent, KeystrokeEvent, LayoutId, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, Position, ScrollDelta, ScrollEvent, Size, Style, TouchPhase, Window, fill, outline, point, px, relative,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const RAIL: f32 = 88.0;
const LONG: Duration = Duration::from_millis(550);

static TV: AtomicBool = AtomicBool::new(false);

pub fn on() -> bool {
    TV.load(Ordering::Relaxed)
}

pub fn turn_on() {
    TV.store(true, Ordering::Relaxed);
}

pub type Nudge = Rc<dyn Fn(f32, &mut App)>;

#[derive(Clone)]
enum Kind {
    Press,
    First,
    Across(Nudge),
    Upright(Nudge),
    Area,
}

#[derive(Clone)]
struct Place {
    id: GlobalElementId,
    view: gpui::EntityId,
    drawn: u64,
    hitbox: Hitbox,
    kind: Kind,
}

impl Place {
    fn seen(&self) -> Bounds<Pixels> {
        self.hitbox.bounds.intersect(&self.hitbox.content_mask.bounds)
    }

    fn live(&self, window: &Window) -> bool {
        let seen = self.seen();
        !matches!(self.kind, Kind::Area) && seen.size.width > px(3.0) && seen.size.height > px(3.0) && self.hitbox.is_hovered_at(seen.center(), window)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Lost {
    First,
    Past,
    Near,
}

struct Remote {
    places: Vec<Place>,
    drawn: u64,
    at: Option<GlobalElementId>,
    center: Point<Pixels>,
    past: Vec<GlobalElementId>,
    lost: Lost,
    held: Option<Instant>,
    grabbed: bool,
    flow: (f32, f32),
    again: Option<Way>,
    tried: Option<(Point<Pixels>, u8)>,
    busy: bool,
}

thread_local! {
    static REMOTE: RefCell<Remote> = const { RefCell::new(Remote { places: Vec::new(), drawn: 0, at: None, center: Point { x: Pixels::ZERO, y: Pixels::ZERO }, past: Vec::new(), lost: Lost::First, held: None, grabbed: false, flow: (0.0, 0.0), again: None, tried: None, busy: false }) };
    static CHECKING: Cell<bool> = const { Cell::new(false) };
}

fn with<R>(act: impl FnOnce(&mut Remote) -> R) -> R {
    REMOTE.with_borrow_mut(act)
}

pub struct Spot(Kind);

pub fn spot() -> Spot {
    Spot(Kind::Press)
}

pub fn area() -> Spot {
    Spot(Kind::Area)
}

pub fn first() -> Spot {
    Spot(Kind::First)
}

pub fn across(nudge: impl Fn(f32, &mut App) + 'static) -> Spot {
    Spot(Kind::Across(Rc::new(nudge)))
}

pub fn upright(nudge: impl Fn(f32, &mut App) + 'static) -> Spot {
    Spot(Kind::Upright(Rc::new(nudge)))
}

fn cover_parent() -> Style {
    let mut style = Style { position: Position::Absolute, ..Default::default() };
    style.inset.top = px(0.0).into();
    style.inset.left = px(0.0).into();
    style.size = Size { width: relative(1.0).into(), height: relative(1.0).into() };
    style
}

impl Element for Spot {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some("spot".into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(cover_parent(), [], cx), ())
    }

    fn prepaint(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) {
        let Some(id) = id.cloned() else { return };
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let view = window.current_view();
        with(|r| {
            let drawn = r.drawn;
            r.places.retain(|p| p.view != view || p.drawn == drawn);
            r.places.push(Place { id, view, drawn, hitbox, kind: self.0.clone() });
        });
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), _: &mut Window, _: &mut App) {}
}

pub fn begin(busy: bool) {
    with(|r| (r.drawn, r.busy) = (r.drawn + 1, busy));
}

pub struct Ring;

pub fn ring() -> Ring {
    Ring
}

impl Element for Ring {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(cover_parent(), [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        if !CHECKING.replace(true) {
            window.defer(cx, |window, cx| {
                CHECKING.set(false);
                settle(window, cx);
            });
        }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let Some((place, grabbed)) = with(|r| r.current().map(|p| (p, r.grabbed))) else { return };
        let t = crate::theme::theme(cx);
        let area = place.hitbox.bounds;
        let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
        let round = if (width - height).abs() < 4.0 && width < 80.0 || height < 44.0 { height / 2.0 } else { 18.0 };
        let mask = gpui::ContentMask { bounds: place.hitbox.content_mask.bounds.dilate(px(4.0)) };
        window.with_content_mask(Some(mask), |window| {
            let color = if grabbed { t.accent } else { t.text };
            window.paint_quad(fill(area.dilate(px(2.0)), t.text.opacity(0.1)).corner_radii(px(round + 2.0)));
            window.paint_quad(outline(area.dilate(px(3.0)), color, gpui::BorderStyle::Solid).border_widths(px(2.5)).corner_radii(px(round + 3.0)));
        });
    }
}

impl Remote {
    fn current(&self) -> Option<Place> {
        let id = self.at.as_ref()?;
        self.places.iter().filter(|p| p.id == *id).min_by(|a, b| far(a.hitbox.center(), self.center).total_cmp(&far(b.hitbox.center(), self.center))).cloned()
    }

    fn take(&mut self, place: &Place) {
        if self.at.as_ref() != Some(&place.id) {
            if let Some(old) = self.at.replace(place.id.clone()) {
                self.past.retain(|p| *p != old);
                self.past.push(old);
                if self.past.len() > 24 {
                    self.past.remove(0);
                }
            }
            self.grabbed = false;
        }
        self.center = place.hitbox.center();
    }
}

fn far(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    f32::from(a.x - b.x).hypot(f32::from(a.y - b.y))
}

fn alive(window: &Window) -> Vec<Place> {
    with(|r| r.places.clone()).into_iter().filter(|p| p.live(window)).collect()
}

fn settle(window: &mut Window, cx: &mut App) {
    if with(|r| r.busy) {
        return;
    }
    let (now, flow) = with(|r| (r.current(), r.flow));
    match now.filter(|p| p.live(window)) {
        Some(place) => with(|r| r.center = place.hitbox.center()),
        None => {
            let live = alive(window);
            let inside = || live.iter().filter(|p| f32::from(p.hitbox.left()) >= RAIL);
            let topmost = || inside().min_by(|a, b| (f32::from(a.hitbox.top()) * 8.0 + f32::from(a.hitbox.left())).total_cmp(&(f32::from(b.hitbox.top()) * 8.0 + f32::from(b.hitbox.left()))));
            let next = with(|r| match r.lost {
                Lost::First => inside().find(|p| matches!(p.kind, Kind::First)).or_else(topmost),
                Lost::Past => r.past.iter().rev().find_map(|id| live.iter().find(|p| p.id == *id)).or_else(topmost),
                Lost::Near => live.iter().min_by(|a, b| far(a.hitbox.center(), r.center).total_cmp(&far(b.hitbox.center(), r.center))),
            }
            .cloned());
            if let Some(place) = next {
                with(|r| {
                    r.take(&place);
                    r.lost = Lost::Near;
                    r.flow = reveal(&place, &r.places);
                });
                window.refresh();
            }
            return;
        }
    }
    if let Some(way) = with(|r| r.again.take()) {
        return step(way, window, cx);
    }
    if flow != (0.0, 0.0) {
        let share = if crate::widgets::light() { 1.0 } else { 0.4 };
        let part = |v: f32| if v.abs() < 3.0 { v } else { v * share };
        let step = (part(flow.0), part(flow.1));
        with(|r| r.flow = (flow.0 - step.0, flow.1 - step.1));
        scroll(step, window, cx);
        window.refresh();
    }
}

fn room(place: &Place, places: &[Place]) -> Option<Bounds<Pixels>> {
    let area = place.hitbox.bounds;
    let clipped = |mask: &Bounds<Pixels>| mask.size.width < area.size.width + px(1.0) || mask.size.height < area.size.height + px(1.0);
    let middle = place.seen().center();
    let wide = |b: &Bounds<Pixels>| f32::from(b.size.width) * f32::from(b.size.height);
    Some(place.hitbox.content_mask.bounds).filter(|m| !clipped(m)).or_else(|| {
        let masks = places.iter().map(|p| if matches!(p.kind, Kind::Area) { p.seen() } else { p.hitbox.content_mask.bounds });
        masks.filter(|m| m.contains(&middle) && !clipped(m)).min_by(|a, b| wide(a).total_cmp(&wide(b)))
    })
}

fn reveal(place: &Place, places: &[Place]) -> (f32, f32) {
    let (area, Some(mask)) = (place.hitbox.bounds, room(place, places)) else { return (0.0, 0.0) };
    let along = |low: Pixels, high: Pixels, from: Pixels, to: Pixels, room: f32| {
        let (low, high, from, to) = (f32::from(low), f32::from(high), f32::from(from), f32::from(to));
        let room = room.min(((to - from) - (high - low)) / 2.0).max(0.0);
        if high - low >= to - from || low - room < from {
            from + room - low
        } else if high + room > to {
            to - room - high
        } else {
            0.0
        }
    };
    (along(area.left(), area.right(), mask.left(), mask.right(), 84.0), along(area.top(), area.bottom(), mask.top(), mask.bottom(), 96.0))
}

fn scroll(by: (f32, f32), window: &mut Window, cx: &mut App) {
    let Some(place) = with(|r| r.current()) else { return };
    let position = place.seen().center();
    for delta in [point(px(by.0), px(0.001)), point(px(0.001), px(by.1))] {
        if f32::from(delta.x).abs().max(f32::from(delta.y).abs()) > 0.01 {
            let event = ScrollEvent { position, delta: ScrollDelta::Pixels(delta), modifiers: Modifiers::default(), touch_phase: TouchPhase::Moved, source: Default::default() };
            window.dispatch_event(PlatformInput::Scroll(event), cx);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    Left,
    Right,
    Up,
    Down,
}

fn cost(way: Way, from: Bounds<Pixels>, to: Bounds<Pixels>) -> Option<f32> {
    let turn = |b: Bounds<Pixels>| {
        let (l, t, r, d) = (f32::from(b.left()), f32::from(b.top()), f32::from(b.right()), f32::from(b.bottom()));
        match way {
            Way::Right => (l, r, t, d),
            Way::Left => (-r, -l, t, d),
            Way::Down => (t, d, l, r),
            Way::Up => (-d, -t, l, r),
        }
    };
    let ((near, end, low, high), (start, stop, under, over)) = (turn(from), turn(to));
    let ahead = (start + stop) / 2.0 - (near + end) / 2.0;
    if ahead <= 3.0 {
        return None;
    }
    let gap = (start - end).max(0.0);
    let aside = (under - high).max(low - over).max(0.0);
    let inside = start >= near && stop <= end && under >= low && over <= high;
    if matches!(way, Way::Up | Way::Down) && (inside || start < end - (end - near) * 0.5) {
        return None;
    }
    let across = matches!(way, Way::Left | Way::Right);
    if across && aside > 120.0 && f32::from(to.right()) > RAIL {
        return None;
    }
    let bonus = if across && inside { 200.0 } else { 0.0 };
    let lean = ((under + over) / 2.0 - (low + high) / 2.0).abs();
    let start_apart = (under - low).abs();
    Some(gap + aside * 3.0 + ahead * 0.15 + lean.min(start_apart) * 0.12 - bonus)
}

fn railed(area: Bounds<Pixels>) -> bool {
    f32::from(area.left()) < 20.0 && f32::from(area.right()) <= RAIL
}

fn step(way: Way, window: &mut Window, cx: &mut App) {
    let rest = with(|r| std::mem::take(&mut r.flow));
    if rest != (0.0, 0.0) {
        scroll(rest, window, cx);
        with(|r| r.again = Some(way));
        return window.refresh();
    }
    let live = alive(window);
    let (at, center) = with(|r| {
        r.places.retain(|p| matches!(p.kind, Kind::Area) || live.iter().any(|l| l.hitbox.id == p.hitbox.id));
        r.lost = Lost::Near;
        (r.current(), r.center)
    });
    let Some(at) = at else {
        if let Some(place) = live.iter().min_by(|a, b| far(a.hitbox.center(), center).total_cmp(&far(b.hitbox.center(), center))) {
            with(|r| r.take(place));
            window.refresh();
        }
        return;
    };
    let grabbed = with(|r| r.grabbed);
    let turned = match (&at.kind, way) {
        (Kind::Across(nudge), Way::Left | Way::Right) => Some((nudge.clone(), if way == Way::Left { -1.0 } else { 1.0 })),
        (Kind::Upright(nudge), Way::Up | Way::Down) if grabbed => Some((nudge.clone(), if way == Way::Down { -1.0 } else { 1.0 })),
        _ => None,
    };
    if let Some((nudge, by)) = turned {
        nudge(by, cx);
        window.refresh();
        return;
    }
    let from = at.seen();
    let (rail, upright) = (railed(from), matches!(way, Way::Up | Way::Down));
    let next = live.iter().filter(|p| p.id != at.id || p.hitbox.id != at.hitbox.id).filter(|p| !upright || railed(p.seen()) == rail).filter_map(|p| cost(way, from, p.seen()).map(|c| (c, p))).min_by(|a, b| a.0.total_cmp(&b.0));
    let tried = with(|r| r.tried.take());
    let further = match way {
        Way::Up => 180.0,
        Way::Down => -180.0,
        _ => 0.0,
    };
    let leaves = with(|r| room(&at, &r.places)).is_some_and(|area| next.is_none_or(|(_, p)| !area.contains(&p.seen().center())));
    let stuck = tried.is_some_and(|(old, count)| count > 5 || far(old, center) < 1.0);
    if further != 0.0 && leaves && !stuck && !rail {
        scroll((0.0, further), window, cx);
        with(|r| {
            r.tried = Some((center, tried.map_or(1, |(_, count)| count + 1)));
            r.again = Some(way);
        });
    } else if let Some((_, place)) = next {
        with(|r| {
            r.take(place);
            r.flow = reveal(place, &r.places);
        });
    }
    window.refresh();
}

fn click(button: MouseButton, window: &mut Window, cx: &mut App) {
    let Some(place) = with(|r| r.current()).filter(|p| p.live(window)) else { return };
    match place.kind {
        Kind::Upright(_) => {
            with(|r| r.grabbed = !r.grabbed);
            return window.refresh();
        }
        Kind::Across(_) => return,
        _ => {}
    }
    with(|r| (r.lost, r.again, r.tried) = (Lost::First, None, None));
    let (position, modifiers) = (place.seen().center(), Modifiers::default());
    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }), cx);
    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }), cx);
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }), cx);
    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: point(px(-9.0), px(-9.0)), pressed_button: None, modifiers }), cx);
}

pub fn listen(cx: &mut App) {
    cx.intercept_keystrokes(|event: &KeystrokeEvent, window, cx| {
        let way = match event.keystroke.key.as_str() {
            "left" => Way::Left,
            "right" => Way::Right,
            "up" => Way::Up,
            "down" => Way::Down,
            "enter" => {
                cx.stop_propagation();
                let long = with(|r| match r.held {
                    None => {
                        r.held = Some(Instant::now());
                        false
                    }
                    Some(since) if since.elapsed() >= LONG && since.elapsed() < Duration::from_secs(60) => {
                        r.held = Some(Instant::now() - Duration::from_secs(100));
                        true
                    }
                    _ => false,
                });
                if long {
                    window.defer(cx, |window, cx| click(MouseButton::Right, window, cx));
                }
                return;
            }
            "menu" => {
                cx.stop_propagation();
                return window.defer(cx, |window, cx| click(MouseButton::Right, window, cx));
            }
            "escape" => {
                if with(|r| std::mem::take(&mut r.grabbed)) {
                    cx.stop_propagation();
                    return window.refresh();
                }
                return with(|r| r.lost = Lost::Past);
            }
            _ => return,
        };
        cx.stop_propagation();
        window.defer(cx, move |window, cx| step(way, window, cx));
    })
    .detach();
}

pub fn key_up(event: &KeyUpEvent, window: &mut Window, cx: &mut App) {
    if event.keystroke.key != "enter" {
        return;
    }
    if let Some(since) = with(|r| r.held.take()) {
        cx.stop_propagation();
        if since.elapsed() < Duration::from_secs(60) {
            window.defer(cx, |window, cx| click(MouseButton::Left, window, cx));
        }
    }
}
