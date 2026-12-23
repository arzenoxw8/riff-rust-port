use crate::{app, emit, window};
use gtk::gdk::{self, prelude::*};
use gtk::gdk_pixbuf::{InterpType, Pixbuf, PixbufLoader};
use gtk::glib::{self, ControlFlow, Propagation};
use gtk::pango::{self, AttrColor, AttrInt, AttrList, EllipsizeMode, FontDescription, Weight};
use gtk::prelude::*;
use gtk::cairo::{self, Context, RectangleInt, Region};
use riff_core::js::Js;
use riff_core::net::Request;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const SURFACE: (i32, i32) = (480, 176);
const CLOSED: (f64, f64) = (236.0, 34.0);
const OPEN: (f64, f64) = (440.0, 150.0);
const EAR: f64 = 10.0;
const ART: f64 = 110.0;
const TEXT_X: f64 = 146.0;
const LINE: (f64, f64, f64) = (TEXT_X, 76.0, 276.0);
const RUST: (f64, f64, f64) = (0.98, 0.42, 0.12);
const OPEN_DELAY: Duration = Duration::from_millis(60);
const CLOSE_DELAY: Duration = Duration::from_millis(240);

static AVAILABLE: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static ART_TURN: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    App,
    Favorite,
    Previous,
    Play,
    Next,
    Seek,
}

const BUTTONS: [(Hit, f64, f64, f64); 5] = [
    (Hit::App, 396.0, 33.0, 18.0),
    (Hit::Favorite, 162.0, 120.0, 15.0),
    (Hit::Previous, 237.0, 120.0, 17.0),
    (Hit::Play, 284.0, 120.0, 19.0),
    (Hit::Next, 331.0, 120.0, 17.0),
];

#[derive(Default)]
struct Track {
    title: String,
    artist: String,
    art: String,
    playing: bool,
    favorite: bool,
    position: f64,
    duration: f64,
}

struct Motion {
    from: f64,
    to: f64,
    since: Instant,
    seconds: f64,
}

impl Motion {
    fn still(at: f64) -> Self {
        Self { from: at, to: at, since: Instant::now(), seconds: 0.001 }
    }

    fn value(&self) -> f64 {
        let t = (self.since.elapsed().as_secs_f64() / self.seconds).min(1.0);
        self.from + (self.to - self.from) * (1.0 - (1.0 - t).powi(4))
    }

    fn done(&self) -> bool {
        self.since.elapsed().as_secs_f64() >= self.seconds
    }

    fn aim(&mut self, to: f64, seconds: f64) {
        *self = Self { from: self.value(), to, since: Instant::now(), seconds: seconds.max(0.001) };
    }
}

struct Notch {
    window: gtk::Window,
    track: RefCell<Track>,
    synced: Cell<Instant>,
    art: RefCell<Option<Pixbuf>>,
    mark: Option<Pixbuf>,
    grow: RefCell<Motion>,
    drop: RefCell<Motion>,
    open: Cell<bool>,
    inside: Cell<bool>,
    hover: Cell<Option<Hit>>,
    pressed: Cell<Option<Hit>>,
    animating: Cell<bool>,
    ticking: Cell<bool>,
    turn: Cell<u64>,
}

thread_local! {
    static NOTCH: RefCell<Option<Rc<Notch>>> = const { RefCell::new(None) };
}

struct LayerShell {
    init: unsafe extern "C" fn(*mut gtk::ffi::GtkWindow),
    layer: unsafe extern "C" fn(*mut gtk::ffi::GtkWindow, c_int),
    anchor: unsafe extern "C" fn(*mut gtk::ffi::GtkWindow, c_int, c_int),
    namespace: unsafe extern "C" fn(*mut gtk::ffi::GtkWindow, *const c_char),
}

fn layer_shell() -> Option<LayerShell> {
    unsafe {
        let library = libc::dlopen(c"libgtk-layer-shell.so.0".as_ptr(), libc::RTLD_NOW);
        if library.is_null() {
            return None;
        }
        let find = |name: &CStr| Some(libc::dlsym(library, name.as_ptr())).filter(|p| !p.is_null());
        let supported: unsafe extern "C" fn() -> c_int =
            std::mem::transmute::<*mut c_void, _>(find(c"gtk_layer_is_supported")?);
        if supported() == 0 {
            return None;
        }
        Some(LayerShell {
            init: std::mem::transmute::<*mut c_void, _>(find(c"gtk_layer_init_for_window")?),
            layer: std::mem::transmute::<*mut c_void, _>(find(c"gtk_layer_set_layer")?),
            anchor: std::mem::transmute::<*mut c_void, _>(find(c"gtk_layer_set_anchor")?),
            namespace: std::mem::transmute::<*mut c_void, _>(find(c"gtk_layer_set_namespace")?),
        })
    }
}

fn on_x11() -> bool {
    gdk::Display::default().is_some_and(|d| d.type_().name() == "GdkX11Display")
}

pub fn prepare() {
    let composited = gdk::Screen::default().is_some_and(|s| s.is_composited() && s.rgba_visual().is_some());
    AVAILABLE.store(composited && (on_x11() || layer_shell().is_some()), Ordering::Relaxed);
}

pub fn available() -> bool {
    AVAILABLE.load(Ordering::Relaxed)
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn on_main(work: impl FnOnce() + Send + 'static) {
    if let Some(app) = app() {
        let _ = app.run_on_main_thread(work);
    }
}

fn with(work: impl FnOnce(&Rc<Notch>)) {
    let notch = NOTCH.with(|n| n.borrow().clone());
    if let Some(notch) = notch {
        work(&notch);
    }
}

pub fn show() {
    ACTIVE.store(true, Ordering::Relaxed);
    on_main(|| {
        let notch = NOTCH.with(|n| n.borrow_mut().get_or_insert_with(Notch::new).clone());
        notch.appear();
    });
    emit("notch", &json!({ "active": true }));
}

pub fn hide() {
    if ACTIVE.swap(false, Ordering::Relaxed) {
        emit("notch", &json!({ "active": false }));
        on_main(|| with(|n| n.window.hide()));
    }
}

pub fn update(info: &Value) {
    let info = info.clone();
    let art = info.at("art").string_or_empty();
    on_main(move || with(|n| n.set_track(&info)));
    tauri::async_runtime::spawn(async move {
        let turn = ART_TURN.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let wanted = art.clone();
        on_main(move || with(|n| {
            let _ = tx.send(n.track.borrow().art != wanted);
        }));
        if !rx.await.unwrap_or(false) {
            return;
        }
        let bytes = load(&art).await;
        if ART_TURN.load(Ordering::Relaxed) == turn {
            on_main(move || with(|n| n.set_art(art, bytes)));
        }
    });
}

async fn load(source: &str) -> Option<Vec<u8>> {
    if let Some((_, data)) = source.strip_prefix("data:").and_then(|d| d.split_once(";base64,")) {
        return Some(glib::base64_decode(data));
    }
    if source.starts_with("file:") {
        let path = tauri::Url::parse(source).ok()?.to_file_path().ok()?;
        return tokio::task::spawn_blocking(move || std::fs::read(path).ok()).await.ok()?;
    }
    if !source.starts_with("http") {
        return None;
    }
    let reply = Request::get(source).timeout(8000).send().await.ok().filter(|r| r.ok())?;
    reply.limited(8 * 1024 * 1024).await.ok()
}

fn decode(bytes: &[u8], size: i32) -> Option<Pixbuf> {
    let loader = PixbufLoader::new();
    let written = loader.write(bytes);
    let closed = loader.close();
    written.and(closed).ok()?;
    let image = loader.pixbuf()?;
    let side = image.width().min(image.height());
    let square = image.new_subpixbuf((image.width() - side) / 2, (image.height() - side) / 2, side, side);
    square.scale_simple(size, size, InterpType::Bilinear)
}

fn clock(seconds: f64) -> String {
    let s = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

fn outline(cr: &Context, w: f64, h: f64, r: f64) {
    cr.new_path();
    cr.move_to(-EAR, 0.0);
    cr.arc(-EAR, EAR, EAR, -FRAC_PI_2, 0.0);
    cr.arc_negative(r, h - r, r, PI, FRAC_PI_2);
    cr.arc_negative(w - r, h - r, r, FRAC_PI_2, 0.0);
    cr.arc(w + EAR, EAR, EAR, PI, PI + FRAC_PI_2);
    cr.close_path();
}

fn picture(cr: &Context, image: &Pixbuf, x: f64, y: f64, size: f64, radius: f64) {
    let _ = cr.save();
    rounded(cr, x, y, size, size, radius);
    cr.clip();
    cr.translate(x, y);
    let scale = size / f64::from(image.width());
    cr.scale(scale, scale);
    cr.set_source_pixbuf(image, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn triangle(cr: &Context, x: f64, y: f64, w: f64, h: f64) {
    cr.move_to(x, y - h / 2.0);
    cr.line_to(x + w, y);
    cr.line_to(x, y + h / 2.0);
    cr.close_path();
}

fn heart(cr: &Context, x: f64, y: f64, s: f64) {
    cr.move_to(x, y + s * 0.85);
    cr.curve_to(x - s * 1.5, y - s * 0.1, x - s * 0.75, y - s * 1.15, x, y - s * 0.4);
    cr.curve_to(x + s * 0.75, y - s * 1.15, x + s * 1.5, y - s * 0.1, x, y + s * 0.85);
    cr.close_path();
}

impl Notch {
    fn new() -> Rc<Self> {
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_title("Riff mini player");
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_app_paintable(true);
        window.set_accept_focus(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_size_request(SURFACE.0, SURFACE.1);
        let visual = WidgetExt::screen(&window).and_then(|s| s.rgba_visual());
        window.set_visual(visual.as_ref());
        if on_x11() {
            window.set_type_hint(gdk::WindowTypeHint::Dock);
            window.set_keep_above(true);
            window.stick();
        } else if let Some(shell) = layer_shell() {
            const TOP: c_int = 2;
            let raw = window.as_ptr();
            unsafe {
                (shell.init)(raw);
                (shell.namespace)(raw, c"riff-mini-player".as_ptr());
                (shell.layer)(raw, TOP);
                (shell.anchor)(raw, TOP, 1);
            }
        }
        window.add_events(
            gdk::EventMask::POINTER_MOTION_MASK
                | gdk::EventMask::ENTER_NOTIFY_MASK
                | gdk::EventMask::LEAVE_NOTIFY_MASK
                | gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK
                | gdk::EventMask::SCROLL_MASK,
        );
        let notch = Rc::new(Self {
            window: window.clone(),
            track: RefCell::default(),
            synced: Cell::new(Instant::now()),
            art: RefCell::default(),
            mark: decode(include_bytes!("../icons/mark.png"), 96),
            grow: RefCell::new(Motion::still(0.0)),
            drop: RefCell::new(Motion::still(0.0)),
            open: Cell::new(false),
            inside: Cell::new(false),
            hover: Cell::new(None),
            pressed: Cell::new(None),
            animating: Cell::new(false),
            ticking: Cell::new(false),
            turn: Cell::new(0),
        });
        let n = notch.clone();
        window.connect_draw(move |_, cr| {
            n.draw(cr);
            Propagation::Stop
        });
        let n = notch.clone();
        window.connect_enter_notify_event(move |_, _| {
            n.pointer(true);
            Propagation::Stop
        });
        let n = notch.clone();
        window.connect_leave_notify_event(move |_, _| {
            n.point_at(None);
            n.pointer(false);
            Propagation::Stop
        });
        let n = notch.clone();
        window.connect_motion_notify_event(move |_, event| {
            n.pointer(true);
            n.point_at(n.hit(event.position()));
            Propagation::Stop
        });
        let n = notch.clone();
        window.connect_button_press_event(move |_, event| {
            if event.button() == 1 {
                n.pressed.set(n.hit(event.position()));
                n.window.queue_draw();
            }
            Propagation::Stop
        });
        let n = notch.clone();
        window.connect_button_release_event(move |_, event| {
            let hit = n.hit(event.position());
            if let Some(pressed) = n.pressed.take().filter(|p| Some(*p) == hit) {
                n.press(pressed, event.position().0);
            }
            n.window.queue_draw();
            Propagation::Stop
        });
        let n = notch.clone();
        window.connect_realize(move |_| n.accept_input());
        window.connect_delete_event(|_, _| Propagation::Stop);
        notch
    }

    fn appear(self: &Rc<Self>) {
        self.open.set(false);
        self.inside.set(false);
        *self.grow.borrow_mut() = Motion::still(0.0);
        *self.drop.borrow_mut() = Motion::still(0.0);
        if on_x11() {
            if let Some(monitor) = gdk::Display::default().and_then(|d| d.primary_monitor().or_else(|| d.monitor(0))) {
                let area = monitor.workarea();
                self.window.move_(area.x() + (area.width() - SURFACE.0) / 2, area.y());
            }
        }
        self.window.show_all();
        self.accept_input();
        self.drop.borrow_mut().aim(1.0, self.pace(0.42));
        self.animate();
        self.tick();
    }

    fn pace(&self, seconds: f64) -> f64 {
        let animated = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations());
        if animated { seconds } else { 0.0 }
    }

    fn accept_input(&self) {
        let (w, h) = if self.open.get() { OPEN } else { CLOSED };
        let x = (f64::from(SURFACE.0) - w) / 2.0;
        if let Some(surface) = self.window.window() {
            let area = RectangleInt::new(x as i32, 0, w as i32, h as i32);
            surface.input_shape_combine_region(&Region::create_rectangle(&area), 0, 0);
        }
    }

    fn pointer(self: &Rc<Self>, inside: bool) {
        if self.inside.replace(inside) == inside {
            return;
        }
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        let n = self.clone();
        glib::timeout_add_local_once(if inside { OPEN_DELAY } else { CLOSE_DELAY }, move || {
            if n.turn.get() == turn && n.open.replace(inside) != inside {
                let (to, seconds) = if inside { (1.0, 0.38) } else { (0.0, 0.32) };
                n.grow.borrow_mut().aim(to, n.pace(seconds));
                n.accept_input();
                n.animate();
            }
        });
    }

    fn animate(self: &Rc<Self>) {
        self.window.queue_draw();
        if self.animating.replace(true) {
            return;
        }
        let n = self.clone();
        self.window.add_tick_callback(move |window, _| {
            window.queue_draw();
            if n.grow.borrow().done() && n.drop.borrow().done() {
                n.animating.set(false);
                return ControlFlow::Break;
            }
            ControlFlow::Continue
        });
    }

    fn tick(self: &Rc<Self>) {
        if !self.track.borrow().playing || !self.window.is_visible() || self.ticking.replace(true) {
            return;
        }
        let n = self.clone();
        let count = Cell::new(0u32);
        glib::timeout_add_local(Duration::from_millis(90), move || {
            if !n.track.borrow().playing || !n.window.is_visible() {
                n.ticking.set(false);
                return ControlFlow::Break;
            }
            count.set(count.get() + 1);
            if !n.open.get() {
                let right = (f64::from(SURFACE.0) + CLOSED.0) / 2.0;
                n.window.queue_draw_area(right as i32 - 34, 6, 24, 22);
            } else if count.get() % 6 == 0 {
                let left = (f64::from(SURFACE.0) - OPEN.0) / 2.0;
                n.window.queue_draw_area((left + LINE.0) as i32 - 6, LINE.1 as i32 - 6, LINE.2 as i32 + 12, 32);
            }
            ControlFlow::Continue
        });
    }

    fn set_track(self: &Rc<Self>, info: &Value) {
        {
            let mut track = self.track.borrow_mut();
            track.title = info.at("title").string_or_empty();
            track.artist = info.at("artist").string_or_empty();
            track.playing = info.at("playing").truthy();
            track.favorite = info.at("favorite").truthy();
            track.position = info.at("position").number_or_zero();
            track.duration = info.at("duration").number_or_zero();
        }
        self.synced.set(Instant::now());
        self.window.queue_draw();
        self.tick();
    }

    fn set_art(&self, source: String, bytes: Option<Vec<u8>>) {
        let size = ART as i32 * self.window.scale_factor().max(1);
        *self.art.borrow_mut() = bytes.and_then(|b| decode(&b, size));
        self.track.borrow_mut().art = source;
        self.window.queue_draw();
    }

    fn position(&self) -> f64 {
        let track = self.track.borrow();
        let moved = if track.playing { self.synced.get().elapsed().as_secs_f64() } else { 0.0 };
        (track.position + moved).min(track.duration.max(0.0))
    }

    fn hit(&self, (x, y): (f64, f64)) -> Option<Hit> {
        if !self.open.get() {
            return None;
        }
        let x = x - (f64::from(SURFACE.0) - OPEN.0) / 2.0;
        let near = |bx: f64, by: f64, r: f64| (x - bx).hypot(y - by) <= r + 2.0;
        if let Some(button) = BUTTONS.iter().find(|b| near(b.1, b.2, b.3)) {
            return Some(button.0);
        }
        let on_line = (LINE.0..=LINE.0 + LINE.2).contains(&x) && (y - LINE.1 - 2.0).abs() <= 8.0;
        (on_line && self.track.borrow().duration > 0.0).then_some(Hit::Seek)
    }

    fn point_at(&self, hit: Option<Hit>) {
        if self.hover.replace(hit) == hit {
            return;
        }
        if let Some(surface) = self.window.window() {
            let name = if hit.is_some() { "pointer" } else { "default" };
            surface.set_cursor(gdk::Cursor::from_name(&surface.display(), name).as_ref());
        }
        self.window.queue_draw();
    }

    fn press(self: &Rc<Self>, hit: Hit, x: f64) {
        match hit {
            Hit::App => window::leave_mini(),
            Hit::Favorite => emit("notch", &json!({ "favorite": true })),
            Hit::Previous => emit("media-control", &json!("prev")),
            Hit::Play => emit("media-control", &json!("play-pause")),
            Hit::Next => emit("media-control", &json!("next")),
            Hit::Seek => {
                let ratio = ((x - (f64::from(SURFACE.0) - OPEN.0) / 2.0 - LINE.0) / LINE.2).clamp(0.0, 1.0);
                let position = self.track.borrow().duration * ratio;
                self.track.borrow_mut().position = position;
                self.synced.set(Instant::now());
                emit("notch", &json!({ "seek": position }));
            }
        }
    }

    fn text(&self, cr: &Context, text: &str, (x, y): (f64, f64), width: f64, size: f64, weight: Weight, shade: (f64, f64)) -> f64 {
        let layout = self.window.create_pango_layout(Some(text));
        let mut font = FontDescription::from_string("Inter, SF Pro Display, Ubuntu, Noto Sans, sans-serif");
        font.set_absolute_size(size * f64::from(pango::SCALE));
        font.set_weight(weight);
        layout.set_font_description(Some(&font));
        layout.set_width((width * f64::from(pango::SCALE)) as i32);
        layout.set_ellipsize(EllipsizeMode::End);
        layout.set_single_paragraph_mode(true);
        let channel = |v: f64| (v * 65535.0) as u16;
        let colors = AttrList::new();
        colors.insert(AttrColor::new_foreground(channel(shade.0), channel(shade.0), channel(shade.0)));
        colors.insert(AttrInt::new_foreground_alpha(channel(shade.1)));
        layout.set_attributes(Some(&colors));
        gtk::render_layout(&self.window.style_context(), cr, x, y, &layout);
        f64::from(layout.pixel_size().0)
    }

    fn cover(&self, cr: &Context, x: f64, y: f64, size: f64, radius: f64) {
        if let Some(art) = &*self.art.borrow() {
            return picture(cr, art, x, y, size, radius);
        }
        rounded(cr, x, y, size, size, radius);
        cr.set_source_rgb(0.17, 0.09, 0.06);
        let _ = cr.fill();
        if let Some(mark) = &self.mark {
            let inner = size * 0.74;
            picture(cr, mark, x + (size - inner) / 2.0, y + (size - inner) / 2.0, inner, 0.0);
        }
    }

    fn draw(&self, cr: &Context) {
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.set_operator(cairo::Operator::Over);
        let (grow, drop) = (self.grow.borrow().value(), self.drop.borrow().value());
        let (w, h) = (mix(CLOSED.0, OPEN.0, grow), mix(CLOSED.1, OPEN.1, grow));
        cr.translate((f64::from(SURFACE.0) - w) / 2.0, -(1.0 - drop) * (h + 4.0));
        outline(cr, w, h, mix(15.0, 28.0, grow));
        cr.set_source_rgb(0.035, 0.035, 0.04);
        let _ = cr.fill_preserve();
        cr.clip();
        for (alpha, open) in [(1.0 - grow * 2.6, false), ((grow - 0.35) / 0.65, true)] {
            if alpha <= 0.0 {
                continue;
            }
            if alpha >= 1.0 {
                self.contents(cr, w, open);
            } else {
                cr.push_group();
                self.contents(cr, w, open);
                if cr.pop_group_to_source().is_ok() {
                    let _ = cr.paint_with_alpha(alpha);
                }
            }
        }
    }

    fn contents(&self, cr: &Context, width: f64, open: bool) {
        let _ = cr.save();
        cr.translate((width - if open { OPEN.0 } else { CLOSED.0 }) / 2.0, 0.0);
        if open { self.expanded(cr) } else { self.collapsed(cr) }
        let _ = cr.restore();
    }

    fn title(&self) -> String {
        let title = &self.track.borrow().title;
        if title.is_empty() { "Nothing playing".into() } else { title.clone() }
    }

    fn collapsed(&self, cr: &Context) {
        self.cover(cr, 12.0, 6.0, 22.0, 6.0);
        self.text(cr, &self.title(), (43.0, 8.5), 152.0, 12.5, Weight::Semibold, (1.0, 0.95));
        let playing = self.track.borrow().playing;
        let t = self.synced.get().elapsed().as_secs_f64() * 5.0;
        cr.set_source_rgb(RUST.0, RUST.1, RUST.2);
        for i in 0..4 {
            let phase = f64::from(i) * 1.7;
            let level = if playing { 0.35 + 0.65 * ((t + phase).sin() * (t * 0.63 + phase).cos()).abs() } else { 0.22 };
            let height = 13.0 * level;
            rounded(cr, 206.0 + f64::from(i) * 4.5, 17.0 - height / 2.0, 3.0, height, 1.45);
            let _ = cr.fill();
        }
    }

    fn expanded(&self, cr: &Context) {
        self.cover(cr, 20.0, 20.0, ART, 16.0);
        self.text(cr, &self.title(), (TEXT_X, 18.0), 220.0, 15.0, Weight::Bold, (1.0, 1.0));
        let artist = self.track.borrow().artist.clone();
        self.text(cr, &artist, (TEXT_X, 40.0), 220.0, 12.5, Weight::Normal, (1.0, 0.62));

        let duration = self.track.borrow().duration;
        let position = self.position();
        let done = if duration > 0.0 { position / duration } else { 0.0 };
        let thick = if self.hover.get() == Some(Hit::Seek) { 6.0 } else { 4.0 };
        let top = LINE.1 + 2.0 - thick / 2.0;
        rounded(cr, LINE.0, top, LINE.2, thick, thick / 2.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.18);
        let _ = cr.fill();
        rounded(cr, LINE.0, top, (LINE.2 * done).max(thick), thick, thick / 2.0);
        cr.set_source_rgb(RUST.0, RUST.1, RUST.2);
        let _ = cr.fill();
        self.text(cr, &clock(position), (LINE.0, 84.0), 60.0, 10.5, Weight::Medium, (1.0, 0.55));
        let total = clock(duration);
        let space = 6.6 * total.len() as f64;
        self.text(cr, &total, (LINE.0 + LINE.2 - space + 2.0, 84.0), 60.0, 10.5, Weight::Medium, (1.0, 0.55));
        for (hit, x, y, r) in BUTTONS {
            self.button(cr, hit, x, y, r);
        }
    }

    fn button(&self, cr: &Context, hit: Hit, x: f64, y: f64, r: f64) {
        let hover = self.hover.get() == Some(hit);
        let _ = cr.save();
        cr.translate(x, y);
        if self.pressed.get() == Some(hit) {
            cr.scale(0.92, 0.92);
        }
        let fill = match hit {
            Hit::Play => if hover { 1.0 } else { 0.94 },
            Hit::App => if hover { 0.24 } else { 0.12 },
            _ => if hover { 0.14 } else { 0.0 },
        };
        cr.new_sub_path();
        cr.arc(0.0, 0.0, r, 0.0, TAU);
        cr.set_source_rgba(1.0, 1.0, 1.0, fill);
        let _ = cr.fill();
        cr.set_line_join(cairo::LineJoin::Round);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_width(2.0);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        let track = self.track.borrow();
        match hit {
            Hit::App => {
                if let Some(mark) = &self.mark {
                    picture(cr, mark, -12.0, -12.0, 24.0, 0.0);
                }
                cr.new_sub_path();
                cr.arc(12.5, 12.0, 7.5, 0.0, TAU);
                cr.set_source_rgb(1.0, 1.0, 1.0);
                let _ = cr.fill();
                cr.set_source_rgb(0.05, 0.05, 0.06);
                cr.set_line_width(1.7);
                cr.move_to(10.0, 14.5);
                cr.line_to(15.0, 9.5);
                cr.move_to(11.2, 9.5);
                cr.line_to(15.0, 9.5);
                cr.line_to(15.0, 13.3);
                let _ = cr.stroke();
            }
            Hit::Favorite => {
                heart(cr, 0.0, 0.5, 7.4);
                if track.favorite {
                    cr.set_source_rgb(RUST.0, RUST.1, RUST.2);
                    let _ = cr.fill();
                } else {
                    cr.set_line_width(1.7);
                    let _ = cr.stroke();
                }
            }
            Hit::Previous | Hit::Next => {
                if hit == Hit::Previous {
                    cr.scale(-1.0, 1.0);
                }
                triangle(cr, -8.0, 0.0, 8.0, 11.0);
                triangle(cr, 0.5, 0.0, 8.0, 11.0);
                let _ = cr.fill_preserve();
                cr.set_line_width(1.2);
                let _ = cr.stroke();
            }
            Hit::Play => {
                cr.set_source_rgb(0.05, 0.05, 0.06);
                if track.playing {
                    rounded(cr, -6.5, -7.5, 4.6, 15.0, 1.6);
                    rounded(cr, 1.9, -7.5, 4.6, 15.0, 1.6);
                    let _ = cr.fill();
                } else {
                    triangle(cr, -4.5, 0.0, 12.0, 14.0);
                    let _ = cr.fill_preserve();
                    let _ = cr.stroke();
                }
            }
            Hit::Seek => {}
        }
        let _ = cr.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_like_the_player() {
        assert_eq!((clock(0.0), clock(65.4), clock(3725.0)), ("0:00".into(), "1:05".into(), "1:02:05".into()));
        assert_eq!(clock(f64::NAN), "0:00");
    }

    #[test]
    fn motion_can_turn_around_midway() {
        let mut motion = Motion::still(0.0);
        motion.aim(1.0, 0.0);
        std::thread::sleep(Duration::from_millis(3));
        assert_eq!(motion.value(), 1.0);
        motion.aim(0.0, 10.0);
        assert!(motion.value() > 0.9 && !motion.done());
    }
}
