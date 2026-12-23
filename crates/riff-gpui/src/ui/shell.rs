use super::artist::ArtistPage;
use super::bar::Bar;
use super::drawer::{Drawer, Kind};
use super::home::Home;
use super::library::Library;
use super::search::Search;
use super::settings::SettingsPage;
use super::side::{Mode, Side};
use super::sidebar::Sidebar;
use super::songs::Songs;
use super::stage::Stage;
use super::{Page, core};
use crate::desktop::{close, minimize};
use crate::input::{TextInput, Typed};
use crate::{actions, net};
use crate::pictures::logo;
use crate::player::Said;
use crate::theme::theme;
use crate::widgets::{Choice, Look, button, icon, choice, icon_button, menu_box, spinner, tip};
use gpui::{
    AnyView, App, AppContext, Context, CursorStyle, Decorations, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, ParentElement, Pixels, Point, Render, ResizeEdge, SharedString, StatefulInteractiveElement, StyleRefinement,
    Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use serde_json::Value;
use std::rc::Rc;
use std::time::Duration;

gpui::actions!(riff, [Find, PlayPause, NextSong, PreviousSong, Louder, Quieter, Mute, Shuffle, Repeat, Escape, Back, Forward, Like, ToggleSide, OpenSettings, FullScreen, FullPlayer, Mini, Quit]);

pub fn bind(cx: &mut App) {
    let free = Some("Riff && !TextInput");
    cx.bind_keys([
        KeyBinding::new("ctrl-k", Find, None),
        KeyBinding::new("ctrl-f", Find, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("f11", FullScreen, None),
        KeyBinding::new("f", FullPlayer, free),
        KeyBinding::new("ctrl-m", Mini, None),
        KeyBinding::new("escape", Escape, None),
        KeyBinding::new("space", PlayPause, free),
        KeyBinding::new("ctrl-right", NextSong, free),
        KeyBinding::new("ctrl-left", PreviousSong, free),
        KeyBinding::new("ctrl-up", Louder, free),
        KeyBinding::new("ctrl-down", Quieter, free),
        KeyBinding::new("m", Mute, free),
        KeyBinding::new("s", Shuffle, free),
        KeyBinding::new("r", Repeat, free),
        KeyBinding::new("l", Like, free),
        KeyBinding::new("alt-left", Back, None),
        KeyBinding::new("alt-right", Forward, None),
        KeyBinding::new("ctrl-b", ToggleSide, None),
    ]);
}

type TextDone = Rc<dyn Fn(String, &mut App)>;
type SureDone = Rc<dyn Fn(&mut App)>;

enum Dialog {
    Text { title: SharedString, action: SharedString, input: Entity<TextInput>, done: TextDone, fresh: bool, _typed: Subscription },
    Sure { title: SharedString, detail: SharedString, action: SharedString, done: SureDone },
}

#[derive(Default)]
struct Tools {
    missing: bool,
    hidden: bool,
    percent: Option<f64>,
}

pub struct Shell {
    focus: FocusHandle,
    page: Page,
    view: AnyView,
    back: Vec<(Page, AnyView)>,
    forward: Vec<(Page, AnyView)>,
    bar: Entity<Bar>,
    side: Option<Entity<Side>>,
    search: Option<Entity<Search>>,
    stage: Option<Entity<Stage>>,
    settings: Option<Entity<SettingsPage>>,
    sidebar: Option<Entity<Sidebar>>,
    drawer: Option<Entity<Drawer>>,
    menu: Option<(Point<Pixels>, Vec<Choice>)>,
    toast: Option<SharedString>,
    toast_timer: Option<Task<()>>,
    dialog: Option<Dialog>,
    tools: Tools,
    _watch: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let watch = vec![cx.observe(&actions::downloads(cx), |_, _, cx| cx.notify()), cx.subscribe(&core.player, |this, _, said: &Said, cx| {
            match said {
                Said::Notice(text) => this.toast(text.clone(), cx),
                _ => cx.notify(),
            }
        })];
        let mut shell = Self {
            focus,
            page: Page::Home,
            view: cx.new(Home::new).into(),
            back: Vec::new(),
            forward: Vec::new(),
            bar: cx.new(Bar::new),
            side: core.store.read(cx).flag("riff_side_open", false).then(|| cx.new(Side::new)),
            search: None,
            stage: None,
            settings: None,
            sidebar: core.store.read(cx).flag("riff_sidebar_open", false).then(|| cx.new(|cx| Sidebar::new(Page::Home, cx))),
            drawer: None,
            menu: None,
            toast: None,
            toast_timer: None,
            dialog: None,
            tools: Tools::default(),
            _watch: watch,
        };
        shell.check_tools(cx);
        shell
    }

    fn check_tools(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let status = net::get("/api/tools-status".into()).await;
                let busy = this.update(cx, |this, cx| {
                    let progress = &status["progress"];
                    let busy = !matches!(progress["status"].as_str(), None | Some("idle" | "done" | "error" | "cancelled"));
                    let was = this.tools.percent.is_some();
                    this.tools.missing = status["ytDlp"] == false || status["ffmpeg"] == false;
                    this.tools.percent = busy.then(|| progress["percent"].as_f64().unwrap_or(0.0));
                    if was && !busy {
                        let problem = progress["error"].as_str().unwrap_or("");
                        this.toast(if this.tools.missing { format!("Download failed. {problem}") } else { "Playback tools are ready".into() }.into(), cx);
                    }
                    cx.notify();
                    busy
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
        })
        .detach();
    }

    fn install_tools(&mut self, cx: &mut Context<Self>) {
        self.tools.percent = Some(0.0);
        cx.notify();
        cx.spawn(async move |this, cx| {
            net::post("/api/tools-install", Value::Null).await;
            let _ = this.update(cx, |this, cx| this.check_tools(cx));
        })
        .detach();
    }

    fn build(page: &Page, cx: &mut Context<Self>) -> AnyView {
        match page.clone() {
            Page::Home => cx.new(Home::new).into(),
            Page::Library | Page::Albums => {
                let albums = *page == Page::Albums;
                cx.new(|cx| Library::new(albums, cx)).into()
            }
            Page::Artist(name) => cx.new(|cx| ArtistPage::new(name, cx)).into(),
            page => cx.new(|cx| Songs::new(page, cx)).into(),
        }
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.search = None;
        self.stage = None;
        match page {
            Page::Settings => return self.open_settings(false, cx),
            Page::Queue => return self.toggle_drawer(Kind::Queue, cx),
            Page::History => return self.toggle_drawer(Kind::History, cx),
            _ => (self.settings, self.drawer) = (None, None),
        }
        if page != self.page {
            let view = Self::build(&page, cx);
            let old = (std::mem::replace(&mut self.page, page), std::mem::replace(&mut self.view, view));
            self.back.push(old);
            if self.back.len() > 12 {
                self.back.remove(0);
            }
            self.forward.clear();
        }
        self.mark(cx);
    }

    fn mark(&mut self, cx: &mut Context<Self>) {
        if let Some(sidebar) = &self.sidebar {
            let page = self.page.clone();
            sidebar.update(cx, |s, cx| {
                s.page = page;
                cx.notify();
            });
        }
        cx.notify();
    }

    pub fn open_settings(&mut self, audio: bool, cx: &mut Context<Self>) {
        self.drawer = None;
        self.settings = Some(cx.new(|cx| SettingsPage::new(audio, cx)));
        cx.notify();
    }

    pub fn shut_settings(&mut self, cx: &mut Context<Self>) {
        self.settings = None;
        cx.notify();
    }

    pub fn open_account(&mut self, cx: &mut Context<Self>) {
        self.open_settings(false, cx);
        if let Some(settings) = &self.settings {
            settings.update(cx, |s, cx| s.show_account(cx));
        }
    }

    pub fn toggle_drawer(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let same = self.drawer.as_ref().is_some_and(|d| d.read(cx).kind == kind);
        self.settings = None;
        self.drawer = (!same).then(|| cx.new(|cx| Drawer::new(kind, cx)));
        cx.notify();
    }

    pub fn shut_drawer(&mut self, cx: &mut Context<Self>) {
        self.drawer = None;
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        let page = self.page.clone();
        self.sidebar = if self.sidebar.is_some() { None } else { Some(cx.new(|cx| Sidebar::new(page, cx))) };
        let open = self.sidebar.is_some();
        core(cx).store.update(cx, |s, cx| s.set_flag("riff_sidebar_open", open, cx));
        cx.notify();
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        if let Some((page, view)) = from.pop() {
            to.push((std::mem::replace(&mut self.page, page), std::mem::replace(&mut self.view, view)));
            self.mark(cx);
        }
    }

    pub fn toast(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self.toast = Some(text);
        self.toast_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(3200)).await;
            let _ = this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn open_menu(&mut self, at: Point<Pixels>, choices: Vec<Choice>, cx: &mut Context<Self>) {
        self.menu = Some((at, choices));
        cx.notify();
    }

    pub fn ask_text(&mut self, title: SharedString, value: SharedString, action: SharedString, done: TextDone, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Name", cx);
            input.set(value, cx);
            input
        });
        let typed = cx.subscribe(&input, |this, _, event: &Typed, cx| {
            if matches!(event, Typed::Submitted) {
                this.accept(cx);
            }
        });
        self.dialog = Some(Dialog::Text { title, action, input, done, fresh: true, _typed: typed });
        cx.notify();
    }

    pub fn ask_sure(&mut self, title: SharedString, detail: SharedString, action: SharedString, done: SureDone, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::Sure { title, detail, action, done });
        cx.notify();
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        match self.dialog.take() {
            Some(Dialog::Text { input, done, .. }) => {
                let text = input.read(cx).text().trim().to_string();
                if !text.is_empty() {
                    cx.defer(move |cx| done(text, cx));
                }
            }
            Some(Dialog::Sure { done, .. }) => cx.defer(move |cx| done(cx)),
            None => {}
        }
        cx.notify();
    }

    pub fn toggle_side(&mut self, mode: Mode, cx: &mut Context<Self>) {
        match &self.side {
            Some(side) if side.read(cx).mode != mode => side.update(cx, |s, cx| s.show(mode, cx)),
            Some(_) => self.side = None,
            None => {
                let side = cx.new(Side::new);
                side.update(cx, |s, cx| s.show(mode, cx));
                self.side = Some(side);
            }
        }
        let open = self.side.is_some();
        core(cx).store.update(cx, |s, cx| s.set_flag("riff_side_open", open, cx));
        cx.notify();
    }

    pub fn side_state(&self, cx: &App) -> Option<Mode> {
        self.side.as_ref().map(|s| s.read(cx).mode)
    }

    pub fn toggle_stage(&mut self, cx: &mut Context<Self>) {
        self.stage = if self.stage.is_some() { None } else { Some(cx.new(Stage::new)) };
        cx.notify();
    }

    pub fn close_stage(&mut self, cx: &mut Context<Self>) {
        self.stage = None;
        cx.notify();
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.search.get_or_insert_with(|| cx.new(Search::new)).clone();
        search.update(cx, |s, cx| s.grab(window, cx));
        cx.notify();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_none() && self.dialog.take().is_none() {
            if self.search.take().is_none() && self.settings.take().is_none() && self.drawer.take().is_none() {
                self.stage = None;
            }
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let maximized = window.is_maximized();
        let home = self.page == Page::Home;
        let bright = t.text.opacity(0.86);
        let menu = |id: &'static str| {
            held(icon_button(id, "dots").color(bright).tip("Menu").click(|event, _, cx| {
                let choices = vec![
                    choice("settings", "Settings", |_, cx| super::go(Page::Settings, cx)),
                    choice("user", "Account", |_, cx| super::shell(cx, |s, cx| s.open_account(cx))),
                ];
                super::open_menu(event.position(), choices, cx);
            }))
        };
        div()
            .id("header")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(58.0))
            .pl(px(14.0))
            .pr(px(13.0))
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                if event.click_count == 2 { window.zoom_window() } else { window.start_window_move() }
            })
            .on_mouse_down(MouseButton::Right, |event, window, _| window.show_window_menu(event.position))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(1.0))
                    .child(menu("menu"))
                    .child(held(icon_button("back", "left-fill").size(34.0, 16.0).color(if self.back.is_empty() { t.faint } else { t.text }).off(self.back.is_empty()).tip("Go back").click(cx.listener(|this, _, _, cx| this.step(true, cx)))))
                    .child(held(
                        icon_button("forward", "right-fill").size(34.0, 16.0).color(if self.forward.is_empty() { t.faint } else { t.text }).off(self.forward.is_empty()).tip("Go forward").click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                    )),
            )
            .child(
                held(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .id("go-home")
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(38.0))
                                .rounded_full()
                                .bg(t.panel)
                                .cursor_pointer()
                                .hover(|s| s.bg(t.raised))
                                .child(icon("home", 16.0).text_color(if home { t.text } else { bright }))
                                .tooltip(tip("Home"))
                                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Home, cx))),
                        )
                        .child(
                            div()
                                .id("search-box")
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(10.0))
                                .h(px(38.0))
                                .pl(px(14.0))
                                .pr(px(14.0))
                                .rounded(px(10.0))
                                .bg(t.panel)
                                .cursor_pointer()
                                .hover(|s| s.bg(t.raised))
                                .child(icon("search", 17.0).text_color(t.muted))
                                .child(div().flex_1().truncate().text_size(px(18.5)).text_color(t.muted).child("Search tracks, artists, or albums..."))
                                .child(
                                    div().flex_none().px(px(6.0)).py(px(2.0)).rounded(px(5.0)).bg(t.active).text_size(px(10.5)).font_weight(FontWeight::BOLD).text_color(t.text).child("CTRL K"),
                                )
                                .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
                        ),
                )
                .flex_shrink(1.0)
                .min_w(px(190.0))
                .w(px(504.0)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(228.0))
                    .items_center()
                    .justify_end()
                    .child(held(
                        div()
                            .id("avatar")
                            .flex_none()
                            .mr(px(6.0))
                            .cursor_pointer()
                            .child(super::settings::face(34.0, cx))
                            .tooltip(tip("Account"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_account(cx))),
                    ))
                    .child(menu("menu-right"))
                    .child(div().w(px(6.0)))
                    .child(held(icon_button("mini", "mini").size(32.0, 15.0).color(bright).tip("Compact mini player").click(|_, window, cx| crate::desktop::shrink(window, cx))))
                    .child(held(icon_button("minimize", "minimize").size(32.0, 15.0).color(bright).click(|_, window, cx| minimize(window, cx))))
                    .child(held(icon_button("maximize", "maximize").size(32.0, 15.0).color(bright).on(maximized).click(|_, window, _| window.zoom_window())))
                    .child(held(icon_button("close", "close").size(32.0, 15.0).color(bright).click(|_, window, cx| close(window, cx)))),
            )
    }

    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let drawer = self.drawer.as_ref().map(|d| d.read(cx).kind);
        let item = |symbol: &'static str, name: &'static str, on: bool| {
            icon_button(symbol, symbol).size(48.0, if on { 24.0 } else { 20.0 }).color(if on { t.text } else { t.text.opacity(0.84) }).tip(name)
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .w(px(76.0))
            .pt(px(11.0))
            .pb(px(12.0))
            .rounded(px(12.0))
            .bg(t.panel.opacity(super::banners::glass(0.86, cx)))
            .child(div().id("home").flex().items_center().justify_center().size(px(52.0)).cursor_pointer().child(logo(41.0)).on_click(cx.listener(|this, _, _, cx| this.go(Page::Home, cx))))
            .child(item("panel", "Expand Your Library", false).click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))))
            .child(item("library", "Library", self.page == Page::Library).click(cx.listener(|this, _, _, cx| this.go(Page::Library, cx))))
            .child(item("queue", "Queue", drawer == Some(Kind::Queue)).click(cx.listener(|this, _, _, cx| this.toggle_drawer(Kind::Queue, cx))))
            .child(item("history", "History", drawer == Some(Kind::History)).click(cx.listener(|this, _, _, cx| this.toggle_drawer(Kind::History, cx))))
            .child(div().flex_1())
            .child(item("presets", "Audio presets", drawer == Some(Kind::Presets)).click(cx.listener(|this, _, _, cx| this.toggle_drawer(Kind::Presets, cx))))
            .child(item("settings", "Settings", false).click(cx.listener(|this, _, _, cx| this.go(Page::Settings, cx))))
    }

    fn banner(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = theme(cx);
        if !self.tools.missing || self.tools.hidden {
            return None;
        }
        let bar = div()
            .absolute()
            .top(px(8.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .py(px(9.0))
                    .rounded(px(13.0))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.line)
                    .shadow_lg()
                    .text_size(px(14.0))
                    .child(icon("download", 17.0).text_color(t.accent))
                    .map(|d| match self.tools.percent {
                        Some(percent) => d.child(format!("Downloading playback tools… {percent:.0}%")).child(spinner(16.0, t.accent)),
                        None => d
                            .child("Download yt-dlp and ffmpeg for playback")
                            .child(button("get", "Download").look(Look::Accent).click(cx.listener(|this, _, _, cx| this.install_tools(cx)))),
                    })
                    .child(button("hide", "Hide").look(Look::Ghost).click(cx.listener(|this, _, _, cx| {
                        this.tools.hidden = true;
                        cx.notify();
                    }))),
            );
        Some(bar)
    }

    fn working(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = theme(cx);
        let text = actions::downloads(cx).read(cx).text()?;
        Some(
            div()
                .absolute()
                .left(px(100.0))
                .bottom(px(92.0))
                .occlude()
                .flex()
                .items_center()
                .gap(px(10.0))
                .max_w(px(420.0))
                .pl(px(14.0))
                .pr(px(6.0))
                .py(px(6.0))
                .rounded(px(12.0))
                .bg(t.raised)
                .border_1()
                .border_color(t.line)
                .shadow_lg()
                .text_size(px(13.0))
                .child(spinner(15.0, t.accent))
                .child(div().min_w_0().truncate().child(text))
                .child(icon_button("stop-downloads", "close").size(26.0, 13.0).tip("Stop after this song").click(|_, _, cx| actions::downloads(cx).update(cx, |d, cx| d.stop(cx)))),
        )
    }

    fn dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = theme(cx);
        let dialog = self.dialog.as_mut()?;
        let (title, action) = match dialog {
            Dialog::Text { title, action, input, fresh, .. } => {
                if std::mem::take(fresh) {
                    input.update(cx, |i, cx| i.grab(window, cx));
                }
                (title.clone(), action.clone())
            }
            Dialog::Sure { title, action, .. } => (title.clone(), action.clone()),
        };
        let body = match dialog {
            Dialog::Text { input, .. } => {
                div().px(px(12.0)).py(px(9.0)).rounded(px(9.0)).bg(t.raised).border_1().border_color(t.line).child(input.clone())
            }
            Dialog::Sure { detail, .. } => div().text_color(t.muted).child(detail.clone()),
        };
        let cancel = cx.listener(|this, _, window, cx| this.escape(window, cx));
        Some(
            shade(cx).justify_center().items_center().child(
                div()
                    .occlude()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .w(px(400.0))
                    .p(px(20.0))
                    .rounded(px(16.0))
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.line)
                    .shadow_lg()
                    .text_size(px(14.0))
                    .child(div().text_size(px(17.0)).font_weight(FontWeight::BOLD).child(title))
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .child(button("cancel", "Cancel").look(Look::Ghost).click(cancel))
                            .child(button("accept", action).look(Look::Accent).click(cx.listener(|this, _, _, cx| this.accept(cx)))),
                    ),
            ),
        )
    }
}

pub fn held(child: impl IntoElement) -> gpui::Div {
    div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(child)
}

fn shade(cx: &App) -> gpui::Div {
    div().absolute().inset_0().occlude().flex().bg(theme(cx).shade)
}

fn edge(at: Point<Pixels>, window: &Window) -> Option<ResizeEdge> {
    let size = window.viewport_size();
    let (grab, corner) = (px(5.0), px(14.0));
    let (left, right) = (at.x < grab, at.x > size.width - grab);
    let (top, bottom) = (at.y < grab, at.y > size.height - grab);
    if !(left || right || top || bottom) {
        return None;
    }
    let (near_left, near_right) = (at.x < corner, at.x > size.width - corner);
    let (near_top, near_bottom) = (at.y < corner, at.y > size.height - corner);
    Some(match () {
        _ if near_top && near_left => ResizeEdge::TopLeft,
        _ if near_top && near_right => ResizeEdge::TopRight,
        _ if near_bottom && near_left => ResizeEdge::BottomLeft,
        _ if near_bottom && near_right => ResizeEdge::BottomRight,
        _ if left => ResizeEdge::Left,
        _ if right => ResizeEdge::Right,
        _ if top => ResizeEdge::Top,
        _ => ResizeEdge::Bottom,
    })
}

fn borders() -> impl IntoElement {
    let strip = |name: &'static str, cursor: CursorStyle| {
        div().id(name).absolute().cursor(cursor).on_mouse_down(MouseButton::Left, |event, window, cx| {
            if let Some(edge) = edge(event.position, window) {
                cx.stop_propagation();
                window.start_window_resize(edge);
            }
        })
    };
    div()
        .absolute()
        .inset_0()
        .child(strip("n", CursorStyle::ResizeUpDown).top_0().left_0().right_0().h(px(5.0)))
        .child(strip("s", CursorStyle::ResizeUpDown).bottom_0().left_0().right_0().h(px(5.0)))
        .child(strip("w", CursorStyle::ResizeLeftRight).left_0().top_0().bottom_0().w(px(5.0)))
        .child(strip("e", CursorStyle::ResizeLeftRight).right_0().top_0().bottom_0().w(px(5.0)))
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let player = core(cx).player;
        let framed = matches!(window.window_decorations(), Decorations::Client { .. }) && !window.is_maximized() && !window.is_fullscreen();
        let fill = StyleRefinement::default().size_full();
        let dialog = self.dialog(window, cx);
        let playing = player.read(cx).current.as_ref().map(|s| s.cover()).unwrap_or_default();
        let behind = super::banners::behind(playing, window.viewport_size(), cx);
        let close_menu: Rc<dyn Fn(&mut Window, &mut App)> = {
            let this = cx.entity().downgrade();
            Rc::new(move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
        };
        macro_rules! player_action {
            ($act:expr) => {{
                let player = player.clone();
                move |_: &_, _: &mut Window, cx: &mut App| player.update(cx, $act)
            }};
        }
        div()
            .key_context("Riff")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .when(framed, |d| d.rounded(px(12.0)).border_1().border_color(t.line))
            .bg(t.window)
            .text_color(t.text)
            .font_family("Inter Display")
            .text_size(px(14.0))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_search(window, cx)))
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_action(cx.listener(|this, _: &Back, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &Forward, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &ToggleSide, _, cx| this.toggle_side(Mode::Now, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.go(Page::Settings, cx)))
            .on_action(|_: &FullScreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(|this, _: &FullPlayer, _, cx| this.toggle_stage(cx)))
            .on_action(|_: &Mini, window, cx| crate::desktop::shrink(window, cx))
            .on_action(|_: &Quit, _, cx| cx.defer(crate::desktop::quit))
            .on_action::<PlayPause>(player_action!(|p, cx| p.toggle(cx)))
            .on_action::<NextSong>(player_action!(|p, cx| p.next(cx)))
            .on_action::<PreviousSong>(player_action!(|p, cx| p.previous(cx)))
            .on_action::<Mute>(player_action!(|p, cx| p.toggle_mute(cx)))
            .on_action::<Shuffle>(player_action!(|p, cx| p.toggle_shuffle(cx)))
            .on_action::<Repeat>(player_action!(|p, cx| p.cycle_repeat(cx)))
            .on_action::<Louder>(player_action!(|p, cx| p.set_volume(p.volume + 0.05, cx)))
            .on_action::<Quieter>(player_action!(|p, cx| p.set_volume(p.volume - 0.05, cx)))
            .on_action(|_: &Like, _, cx| {
                if let Some(song) = core(cx).player.read(cx).current.clone() {
                    super::rows::like(&song, cx);
                }
            })
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this, _, _, cx| this.step(true, cx)))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Forward), cx.listener(|this, _, _, cx| this.step(false, cx)))
            .children(behind)
            .child(self.header(window, cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(7.0))
                    .px(px(7.0))
                    .map(|d| match &self.sidebar {
                        Some(sidebar) => d.child(
                            div().flex_none().w(px(260.0)).rounded(px(12.0)).overflow_hidden().bg(t.panel.opacity(super::banners::glass(0.86, cx))).child(AnyView::from(sidebar.clone()).cached(fill.clone())),
                        ),
                        None => d.child(self.rail(cx)),
                    })
                    .child(div().flex_1().min_w_0().overflow_hidden().child(self.view.clone().cached(fill.clone())))
                    .when_some(self.side.clone(), |d, side| {
                        d.child(div().flex_none().w(px(351.0)).rounded(px(12.0)).overflow_hidden().bg(t.panel.opacity(super::banners::glass(0.7, cx))).child(AnyView::from(side).cached(fill.clone())))
                    })
                    .when_some(self.drawer.clone(), |d, drawer| {
                        let kind = drawer.read(cx).kind;
                        let presets = kind == Kind::Presets;
                        let left = if self.sidebar.is_some() { 274.0 } else if presets { 90.0 } else { 78.0 };
                        d.child(
                            div()
                                .absolute()
                                .map(|d| match kind {
                                    Kind::Next => d.right(px(15.0)).top(px(7.0)).bottom_0().w(px(375.0)),
                                    Kind::Presets => d.left(px(left)).top_0().bottom_0().w(px(198.0)),
                                    _ => d.left(px(left)).top(px(3.0)).bottom(px(66.0)).w(px(331.0)),
                                })
                                .occlude()
                                .rounded(px(12.0))
                                .overflow_hidden()
                                .bg(t.panel)
                                .shadow_lg()
                                .child(AnyView::from(drawer).cached(fill.clone())),
                        )
                    }),
            )
            .when_some(self.stage.clone(), |d, stage| d.child(div().absolute().inset_0().occlude().child(stage)))
            .child(div().relative().flex_none().h(px(74.0)).mt(px(7.0)).mx(px(7.0)).mb(px(9.0)).rounded(px(12.0)).overflow_hidden().when(self.stage.is_none(), |d| d.bg(t.panel.opacity(super::banners::glass(0.92, cx)))).when(self.stage.is_some(), |d| d.invisible()).child(AnyView::from(self.bar.clone()).cached(fill.clone())))
            .when_some(self.settings.clone(), |d, settings| {
                let away = cx.listener(|this, _, window, cx| this.escape(window, cx));
                if settings.read(cx).audio {
                    return d.child(
                        div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, away).child(
                            div()
                                .absolute()
                                .right(px(59.0))
                                .bottom(px(104.0))
                                .w(px(351.0))
                                .h(px(395.0))
                                .occlude()
                                .rounded(px(12.0))
                                .overflow_hidden()
                                .bg(t.panel)
                                .shadow_lg()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(settings),
                        ),
                    );
                }
                d.child(
                    shade(cx).justify_center().items_center().p(px(39.0)).on_mouse_down(MouseButton::Left, away).child(
                        div()
                            .occlude()
                            .size_full()
                            .max_w(px(1062.0))
                            .max_h(px(860.0))
                            .rounded(px(12.0))
                            .overflow_hidden()
                            .bg(t.panel)
                            .shadow_lg()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(settings),
                    ),
                )
            })
            .children(self.banner(cx))
            .children(self.working(cx))
            .when_some(self.search.clone(), |d, search| {
                let away = cx.listener(|this, _, window, cx| this.escape(window, cx));
                d.child(shade(cx).justify_center().pt(px(128.0)).on_mouse_down(MouseButton::Left, away).child(search))
            })
            .children(dialog)
            .when_some(self.toast.clone(), |d, text| {
                d.child(
                    div().absolute().bottom(px(96.0)).left_0().right_0().flex().justify_center().child(
                        div().max_w(px(560.0)).truncate().px(px(16.0)).py(px(10.0)).rounded(px(11.0)).bg(t.raised).border_1().border_color(t.line).shadow_lg().child(text),
                    ),
                )
            })
            .when_some(self.menu.clone(), |d, (at, choices)| d.child(gpui::deferred(menu_box(&choices, at, close_menu, cx)).with_priority(2)))
            .when(framed, |d| d.child(borders()))
    }
}
