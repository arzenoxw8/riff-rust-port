use crate::actions;
use crate::phone::{Dialog, Panel, Phone, Sheet, Tab};
use crate::pictures::{cover, logo};
use crate::saved;
use crate::theme::theme;
use crate::ui::settings::face;
use crate::ui::{Page, banners, panels};
use crate::widgets::{Aim, Choice, heading, icon, icon_button, light, spinner, tv};
use crate::remote;
use gpui::{
    AnyElement, AnyView, App, AppContext, Context, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, Window, div, prelude::FluentBuilder, px, relative,
};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

pub fn beat(rate: u128) -> Duration {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    let step = 1_000_000_000 / rate;
    Duration::from_nanos((step - START.elapsed().as_nanos() % step) as u64)
}

pub fn round_button(id: impl Into<ElementId>, name: &'static str, size: f32, mark: f32, color: Hsla, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .aim()
        .active(move |s| s.bg(t.text.opacity(0.1)))
        .child(icon(name, mark).text_color(color))
}

pub fn names(title: SharedString, detail: SharedString, size: f32, color: Hsla, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_size(px(size)).line_height(px(size * 1.35)).font_weight(FontWeight::SEMIBOLD).text_color(color).child(title))
        .child(div().truncate().text_size(px(size * 0.84)).line_height(px(size * 1.2)).text_color(t.muted).child(detail))
}

fn whole(view: impl Into<AnyView>) -> impl IntoElement {
    div().relative().size_full().when(tv(), |d| d.child(remote::area())).child(view.into().cached(StyleRefinement::default().size_full()))
}

impl Phone {
    fn mini(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let player = self.player.read(cx);
        let song = player.current.clone()?;
        let part = if player.duration > 0.0 { (player.position() / player.duration) as f32 } else { 0.0 };
        let (playing, loading) = (player.playing, player.loading);
        Some(
            div()
                .id("mini")
                .aim()
                .relative()
                .flex_none()
                .overflow_hidden()
                .mx(px(if tv() { 16.0 } else { 10.0 }))
                .mb(px(if tv() { 12.0 } else { 0.0 }))
                .h(px(62.0))
                .pl(px(8.0))
                .pr(px(4.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                .rounded(px(18.0))
                .bg(t.raised.opacity(banners::glass(1.0, cx).max(0.85)))
                .child(cover(song.cover(), 46.0).round(12.0))
                .child(names(song.title.clone(), if loading { "Loading…".into() } else { song.artist.clone() }, 15.5, t.text, cx))
                .child(round_button("mini-play", if playing { "pause" } else { "play" }, 46.0, 25.0, t.text, cx).on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.player.update(cx, |p, cx| p.toggle(cx));
                })))
                .child(round_button("mini-next", "next", 46.0, 23.0, t.text, cx).on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.player.update(cx, |p, cx| p.next(cx));
                })))
                .child(div().absolute().left(px(14.0)).right(px(14.0)).bottom_0().h(px(2.5)).rounded_full().bg(t.text.opacity(0.1)).child(div().h_full().rounded_full().w(relative(part.clamp(0.0, 1.0))).bg(t.accent)))
                .on_click(cx.listener(|this, _, _, cx| this.lift_up(cx)))
                .into_any_element(),
        )
    }

    fn working(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let text = actions::downloads(cx).read(cx).text()?;
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.0))
                .mx(px(10.0))
                .mb(px(6.0))
                .pl(px(16.0))
                .pr(px(4.0))
                .h(px(42.0))
                .rounded(px(16.0))
                .bg(t.raised)
                .text_size(px(13.5))
                .child(spinner(15.0, t.accent))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(div().flex_none().text_color(t.muted).child(format!("{}%", saved::percent())))
                .child(icon_button("stop-downloads", "close").size(40.0, 13.0).click(|_, _, cx| actions::downloads(cx).update(cx, |d, cx| d.stop(cx))))
                .into_any_element(),
        )
    }

    fn tabs(&self, bottom: f32, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        div().flex().flex_none().h(px(60.0 + bottom)).pb(px(bottom)).children([("home", "Home", Tab::Home), ("search", "Search", Tab::Search), ("library", "Library", Tab::Library)].map(|(name, label, tab)| {
            let color = if self.tab == tab { t.text } else { t.muted.opacity(0.75) };
            div()
                .id(name)
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .child(icon(name, 23.0).text_color(color))
                .child(div().text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(color).child(label))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.stack.clear();
                    this.tab = tab;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }))
        }))
    }

    fn rail(&self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let settings = self.stack.last().is_some_and(|v| v.settings.is_some());
        let item = |name: &'static str, label: &'static str, on: bool| {
            let color = if on { t.text } else { t.muted.opacity(0.8) };
            div()
                .id(name)
                .aim()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .w(px(68.0))
                .h(px(62.0))
                .rounded(px(18.0))
                .when(on, |d| d.bg(t.text.opacity(0.09)))
                .child(icon(name, 23.0).text_color(color))
                .child(div().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(color).child(label))
        };
        let tab = |name, label, tab: Tab| {
            item(name, label, !settings && self.tab == tab).on_click(cx.listener(move |this, _, window, cx| {
                this.stack.clear();
                this.tab = tab;
                window.focus(&this.focus, cx);
                cx.notify();
            }))
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .w(px(remote::RAIL))
            .h_full()
            .pt(px(18.0))
            .pb(px(14.0))
            .child(div().pb(px(12.0)).child(logo(36.0)))
            .child(tab("home", "Home", Tab::Home))
            .child(tab("search", "Search", Tab::Search))
            .child(tab("library", "Library", Tab::Library))
            .child(div().flex_1())
            .child(item("settings", "Settings", settings).on_click(cx.listener(|this, _, _, cx| {
                if this.stack.last().is_none_or(|v| v.settings.is_none()) {
                    this.stack.clear();
                    this.go(Page::Settings, cx);
                }
            })))
    }

    fn step(&mut self, window: &mut Window) {
        if self.pan.is_some() {
            return;
        }
        let goal = if self.open { 1.0 } else { 0.0 };
        if light() {
            self.lift = goal;
            return;
        }
        let passed = self.moved.elapsed().as_secs_f32().min(0.05);
        self.moved = Instant::now();
        self.lift += (goal - self.lift) * (1.0 - (-passed * 15.0).exp());
        if (goal - self.lift).abs() < 0.002 {
            self.lift = goal;
        } else {
            window.request_animation_frame();
        }
    }

    fn head(&self, title: &'static str, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .h(px(58.0))
            .pl(px(16.0))
            .pr(px(8.0))
            .when(title == "Riff" && !tv(), |d| d.child(logo(32.0)))
            .child(div().flex_1().min_w_0().truncate().child(heading(title).text_size(px(24.0))))
            .children(panels::chips(cx))
            .child(div().id("account").aim().flex_none().rounded_full().when(tv(), |d| d.mr(px(8.0))).child(face(32.0, cx)).on_click(cx.listener(|this, _, _, cx| this.open_account(cx))))
            .when(!tv(), |d| d.child(round_button("settings", "settings", 44.0, 22.0, t.muted, cx).on_click(cx.listener(|this, _, _, cx| this.go(Page::Settings, cx)))))
    }

    fn body(&mut self, top: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let page = div().size_full().flex().flex_col().pt(px(top + 4.0));
        if let Some(view) = self.stack.last() {
            let plain = view.settings.is_some();
            let albums = view.page == Page::Albums;
            let body = div().id(("page", view.id)).flex_1().min_h_0().child(whole(view.body.clone()));
            if plain {
                return page.child(body).into_any_element();
            }
            let back = round_button("back", "left", 44.0, 20.0, t.text, cx).on_click(cx.listener(|this, _, _, cx| this.leave(cx)));
            if albums {
                return page.child(div().flex().flex_none().items_center().gap(px(6.0)).h(px(52.0)).px(px(8.0)).child(back).child(div().child(heading("Albums").text_size(px(22.0))))).child(body).into_any_element();
            }
            if tv() {
                return div().relative().size_full().flex().flex_col().child(body).into_any_element();
            }
            return div().relative().size_full().flex().flex_col().child(body).child(div().absolute().left(px(8.0)).top(px(top + 4.0)).rounded_full().bg(t.window.opacity(0.45)).child(back)).into_any_element();
        }
        match self.tab {
            Tab::Home => page.child(self.head("Riff", cx)).child(div().flex_1().min_h_0().child(whole(self.home.clone()))),
            Tab::Search => {
                let search = self.search.get_or_insert_with(|| cx.new(crate::ui::search::Search::new)).clone();
                page.pt(px(top + 12.0)).child(div().flex_1().min_h_0().child(whole(search)))
            }
            Tab::Library => {
                let library = self.library.get_or_insert_with(|| cx.new(|cx| crate::ui::library::Library::new(false, cx))).clone();
                page.child(self.head("Library", cx)).child(div().flex_1().min_h_0().child(whole(library)))
            }
        }
        .into_any_element()
    }

    fn over(&self, bottom: f32, away: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static, inside: impl IntoElement, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .justify_end()
            .when(tv(), |d| d.items_center().justify_center())
            .child(div().id("scrim").absolute().inset_0().bg(gpui::black().opacity(0.6)).on_click(cx.listener(move |this, _, window, cx| {
                away(this, window, cx);
                window.focus(&this.focus, cx);
                cx.notify();
            })))
            .child(
                div()
                    .relative()
                    .occlude()
                    .max_h(relative(0.86))
                    .flex()
                    .flex_col()
                    .pb(px(bottom + 12.0))
                    .rounded_t(px(28.0))
                    .when(tv(), |d| d.w(px(480.0)).rounded(px(28.0)).pt(px(14.0)))
                    .overflow_hidden()
                    .bg(t.card)
                    .when(!tv(), |d| d.child(div().flex().flex_none().justify_center().pt(px(10.0)).pb(px(8.0)).child(div().w(px(38.0)).h(px(4.0)).rounded_full().bg(t.text.opacity(0.2)))))
                    .child(inside),
            )
            .into_any_element()
    }

    fn choices(&self, choices: &[Choice], bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let rows = choices.iter().enumerate().map(|(i, item)| {
            let (run, this) = (item.run.clone(), cx.weak_entity());
            let color = if item.icon == "trash" { gpui::rgb(if t.dark { 0xff7b7f } else { 0xc62a2f }).into() } else { t.text };
            div()
                .id(("choice", i))
                .aim()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(16.0))
                .h(px(52.0))
                .px(px(24.0))
                .active(move |s| s.bg(t.text.opacity(0.08)))
                .child(icon(item.icon, 20.0).text_color(color.opacity(0.75)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(16.0)).text_color(color).child(item.label.clone()))
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                    run(window, cx);
                })
        });
        let list = div().id("choices").flex().flex_col().min_h_0().overflow_y_scroll().children(rows);
        self.over(bottom, |this, _, _| this.menu = None, list, cx)
    }

    fn asked(&mut self, bottom: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let (title, action, input, detail) = match self.dialog.as_mut()? {
            Dialog::Text { title, action, input, fresh, .. } => {
                if std::mem::take(fresh) {
                    input.update(cx, |i, cx| i.grab(window, cx));
                }
                (title.clone(), action.clone(), Some(input.clone()), None)
            }
            Dialog::Sure { title, detail, action, .. } => (title.clone(), action.clone(), None, Some(detail.clone())),
        };
        let bad = matches!(action.as_ref(), "Delete" | "Remove" | "Clear");
        let ready = input.as_ref().is_none_or(|i| !i.read(cx).text().trim().is_empty());
        let (back, front) = if bad { (gpui::rgb(0xe5484d).into(), gpui::white()) } else { (t.accent, t.on_accent) };
        let wide = |id: &'static str, label: SharedString, back: Hsla, front: Hsla| {
            div().id(id).aim().flex().flex_1().items_center().justify_center().h(px(50.0)).rounded_full().bg(back).text_color(front).text_size(px(15.5)).font_weight(FontWeight::SEMIBOLD).active(|s| s.opacity(0.75)).child(label)
        };
        let paste = input.clone().filter(|_| title.as_ref() == "Playlist link");
        let form = div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .px(px(22.0))
            .pt(px(6.0))
            .child(div().text_size(px(21.0)).font_weight(FontWeight::BOLD).child(title))
            .children(detail.map(|d| div().text_size(px(15.0)).line_height(px(22.0)).text_color(t.muted).child(d)))
            .children(input.map(|i| {
                div().flex().items_center().h(px(54.0)).px(px(18.0)).rounded(px(16.0)).bg(t.text.opacity(0.08)).text_size(px(16.5)).child(div().flex_1().min_w_0().child(i)).when_some(paste, |d, input| {
                    d.child(div().id("paste").aim().flex_none().pl(px(12.0)).text_color(t.accent).font_weight(FontWeight::SEMIBOLD).child("Paste").on_click(move |_, _, cx| {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            input.update(cx, |i, cx| i.set(text.trim().to_string(), cx));
                        }
                    }))
                })
            }))
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(wide("cancel", "Cancel".into(), t.text.opacity(0.08), t.text).on_click(cx.listener(|this, _, window, cx| {
                        this.dialog = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    })))
                    .child(wide("accept", action, back, front).when(!ready, |d| d.opacity(0.4)).on_click(cx.listener(|this, _, _, cx| this.accept(cx)))),
            );
        Some(self.over(bottom, |this, _, _| this.dialog = None, form, cx))
    }

    fn sheet(&self, sheet: Sheet, height: f32, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        let (view, tall) = match sheet {
            Sheet::Sound(v) => (AnyView::from(v), 470.0),
            Sheet::Presets(v) => (AnyView::from(v), height * 0.72),
            Sheet::About(v) => (AnyView::from(v), height * 0.76),
        };
        self.over(bottom, |this, _, _| this.sheet = None, div().h(px(tall)).child(whole(view)), cx)
    }
}

impl Render for Phone {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        self.step(window);
        remote::begin(self.lift != if self.open { 1.0 } else { 0.0 });
        if std::mem::take(&mut self.typed) || window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        if self.dark != Some(t.dark) {
            self.dark = Some(t.dark);
            crate::system::bright(!t.dark);
        }
        let busy = self.player.read(cx).playing || actions::downloads(cx).read(cx).text().is_some();
        self.wake = (busy && window.is_window_active()).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(beat(if light() { 1 } else { 2 })).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
        let insets = window.insets();
        let (top, low, typing) = (f32::from(insets.safe_area.top), f32::from(insets.safe_area.bottom), self.typing);
        let area = window.viewport_size();
        let height = f32::from(area.height);
        let bottom = low.max(typing);
        let playing = self.player.read(cx).current.as_ref().map(|s| s.cover()).unwrap_or_default();
        let page = (self.lift < 1.0).then(|| {
            let body = self.body(top, cx);
            if tv() {
                let side = div().relative().flex_1().min_w_0().h_full().flex().flex_col().child(div().flex_1().min_h_0().child(body)).children(self.working(cx)).children(self.mini(cx));
                return div().relative().size_full().flex().child(self.rail(cx)).child(side);
            }
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(body))
                .when(typing <= low, |d| d.children(self.working(cx)).children(self.mini(cx)).child(self.tabs(low, cx)))
                .when(typing > low, |d| d.pb(px(typing)))
        });
        let behind = if self.lift < 1.0 { banners::behind(playing, area, cx) } else { None };
        let stage = (self.lift > 0.0).then(|| div().absolute().left_0().right_0().h_full().top(px(height * (1.0 - self.lift))).occlude().child(self.stage(top, low, window, cx)));
        if self.lift == 0.0 && !self.open {
            self.visual = None;
            if self.panel != Panel::Cover {
                self.turn(Panel::Cover, cx);
            }
        }
        let sheet = self.sheet.clone().map(|sheet| self.sheet(sheet, height, bottom, cx));
        let plugin = panels::window(cx).map(|w| {
            let shut = |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                crate::plugins::shut(cx);
            };
            self.over(bottom, shut, div().flex().flex_col().min_h_0().child(w.w_full().border_0().rounded_none().bg(t.card)), cx)
        });
        let menu = self.menu.clone().map(|menu| self.choices(&menu, bottom, cx));
        let dialog = self.asked(bottom, window, cx);
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(t.window)
            .text_color(t.text)
            .font_family(crate::assets::text_font())
            .text_size(px(14.0))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.back(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .when(tv(), |d| d.on_key_up(remote::key_up))
            .children(behind)
            .children(page)
            .children(stage)
            .children(sheet)
            .children(plugin)
            .children(dialog)
            .children(menu)
            .when(!self.note.is_empty(), |d| {
                d.child(
                    div().absolute().left_0().right_0().top(px(top + 8.0)).flex().justify_center().child(
                        div().max_w(relative(0.9)).px(px(18.0)).py(px(11.0)).rounded(px(20.0)).bg(t.text).text_color(t.window).text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(self.note.clone()),
                    ),
                )
            })
            .when(tv(), |d| d.child(remote::ring()))
    }
}
