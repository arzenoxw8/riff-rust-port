use super::settings::{group, row};
use super::{ask_sure, toast};
use crate::files;
use crate::plugins::{self, Plugins};
use crate::theme::theme;
use crate::widgets::{Aim, Look, PHONE, Slide, Slider, button, icon, icon_button, note, switch};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, EventEmitter, ExternalPaths, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px, rgb,
};
use riff_core::converter::{self, Report};
use riff_core::paths;
use riff_core::plugins::{Font, Plugin, Setting};
use riff_core::fonts;
use std::path::{Path, PathBuf};

pub enum Turn {
    Plugins,
    Converter,
}

struct Item {
    report: Report,
    added: bool,
    loading: bool,
    problem: Option<String>,
}

impl Item {
    fn waits(&self) -> bool {
        !self.report.fonts.is_empty() && self.report.plugin.as_ref().is_some_and(|p| p.font.is_none())
    }
}

fn hosts(links: &[String]) -> String {
    let mut hosts: Vec<&str> = links.iter().filter_map(|l| l.split('/').nth(2)).collect();
    hosts.dedup();
    hosts.join(", ")
}

struct Knob {
    file: String,
    setting: Setting,
    slider: Entity<Slider>,
    _watch: Subscription,
}

pub struct Addons {
    plugins: Entity<Plugins>,
    pub converting: bool,
    items: Vec<Item>,
    old: Vec<PathBuf>,
    knobs: Vec<Knob>,
    _watch: Subscription,
}

impl EventEmitter<Turn> for Addons {}

fn part(setting: &Setting, value: f64) -> f32 {
    ((value - setting.min) / (setting.max - setting.min)) as f32
}

fn ending(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn kinds(plugin: &Plugin) -> String {
    let mut kinds = Vec::new();
    if plugin.crossfade.is_some() {
        kinds.push("Crossfade");
    }
    if !plugin.filters.is_empty() {
        kinds.push("Sound filter");
    }
    if plugin.font.is_some() {
        kinds.push("Font");
    }
    if !plugin.script.is_empty() {
        kinds.push("Script");
    }
    kinds.join(", ")
}

fn about(plugin: &Plugin) -> String {
    let author = if plugin.author.is_empty() { String::new() } else { format!("by {}", plugin.author) };
    [author, kinds(plugin), plugin.file.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn title(plugin: &Plugin, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(div().text_size(px(15.5)).font_weight(FontWeight::MEDIUM).truncate().child(plugin.name.clone()))
        .when(!plugin.version.is_empty(), |d| {
            d.child(div().flex_none().px(px(7.0)).py(px(1.0)).rounded(px(6.0)).bg(t.text.opacity(0.07)).text_size(px(11.5)).text_color(t.muted).child(format!("v{}", plugin.version)))
        })
}

fn tile(symbol: &'static str, color: Hsla) -> Div {
    div().flex().flex_none().items_center().justify_center().size(px(42.0)).rounded(px(11.0)).bg(color.opacity(0.14)).child(icon(symbol, 21.0).text_color(color))
}

fn card() -> Div {
    div().flex().flex_none().flex_col().gap(px(12.0)).p(px(18.0))
}

fn point(symbol: &'static str, color: Hsla, text: &str, cx: &App) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(9.0))
        .child(div().flex_none().mt(px(3.0)).child(icon(symbol, 13.0).text_color(color)))
        .child(div().flex_1().min_w_0().text_size(px(13.5)).text_color(theme(cx).muted).child(SharedString::from(text.to_string())))
}

fn bad(cx: &App) -> Hsla {
    rgb(if theme(cx).dark { 0xf28b82 } else { 0xb3261e }).into()
}

fn good(cx: &App) -> Hsla {
    rgb(if theme(cx).dark { 0x7ccf8a } else { 0x1e7a34 }).into()
}

impl Addons {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let plugins = plugins::all(cx);
        let watch = cx.observe(&plugins, |this: &mut Self, _, cx| this.refresh(cx));
        let mut page = Self { plugins, converting: false, items: Vec::new(), old: Vec::new(), knobs: Vec::new(), _watch: watch };
        page.refresh(cx);
        page
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.old = riff_core::plugins::old();
        let plugins = self.plugins.read(cx);
        let wanted: Vec<(Plugin, Setting, f64)> =
            plugins.list.iter().flat_map(|p| p.settings.iter().map(|s| (p.clone(), s.clone(), plugins.value(p, s, cx)))).collect();
        self.knobs.retain(|k| wanted.iter().any(|(p, s, _)| p.file == k.file && *s == k.setting));
        for (plugin, setting, value) in wanted {
            let at = part(&setting, value);
            if let Some(knob) = self.knobs.iter().find(|k| k.file == plugin.file && k.setting == setting) {
                knob.slider.update(cx, |s, cx| s.set(at, cx));
                continue;
            }
            let slider = cx.new(|_| Slider::new(at));
            let (file, own) = (plugin.file.clone(), setting.clone());
            let watch = cx.subscribe(&slider, move |this, _, event, cx| {
                let (Slide::Move(at) | Slide::Done(at)) = event;
                let steps = (*at as f64 * (own.max - own.min) / own.step).round();
                let value = ((own.min + steps * own.step).min(own.max) * 1000.0).round() / 1000.0;
                this.plugins.update(cx, |p, cx| p.set_value(&plugin, &own, value, cx));
            });
            self.knobs.push(Knob { file, setting, slider, _watch: watch });
        }
        cx.notify();
    }

    pub fn take(&mut self, picked: &[PathBuf], cx: &mut Context<Self>) {
        let mut added = Vec::new();
        let mut converted = false;
        for path in picked {
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if ["woff2", "woff", "ttf", "otf"].contains(&ending(path).as_str()) {
                let Some(at) = self.items.iter().position(Item::waits) else {
                    toast("Convert the plugin that uses this font first", cx);
                    continue;
                };
                self.fill(at, std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| fonts::unpack(&b)), cx);
                continue;
            }
            let text = match ending(path).as_str() {
                "rrpl" | "js" => riff_core::plugins::open(path),
                _ => Err("Only .js and .rrpl files work here".into()),
            };
            match text {
                Ok(text) if ending(path) == "js" => {
                    let report = converter::convert(&file, &text);
                    let source = |r: &Report| r.plugin.as_ref().map_or(r.name.clone(), |p| p.source.clone());
                    self.items.retain(|i| source(&i.report) != source(&report));
                    self.items.insert(0, Item { report, added: false, loading: false, problem: None });
                    converted = true;
                }
                Ok(text) => {
                    let done = Plugin::read(&text).and_then(|p| self.plugins.update(cx, |all, cx| all.install(&p, cx)).map(|_| p.name));
                    match done {
                        Ok(name) => added.push(name),
                        Err(problem) => toast(format!("{file}: {problem}"), cx),
                    }
                }
                Err(problem) => toast(format!("{file}: {problem}"), cx),
            }
        }
        if !added.is_empty() {
            toast(format!("{} added and switched on", added.join(", ")), cx);
        }
        if converted {
            cx.emit(Turn::Converter);
        } else if !added.is_empty() {
            cx.emit(Turn::Plugins);
        }
        cx.notify();
    }

    fn fill(&mut self, at: usize, font: Result<Vec<u8>, String>, cx: &mut Context<Self>) {
        let Some(item) = self.items.get_mut(at) else { return };
        item.loading = false;
        match (font, &mut item.report.plugin) {
            (Ok(bytes), Some(plugin)) => {
                plugin.font = Some(Font::new(&bytes, item.report.font_size));
                item.problem = None;
            }
            (Err(problem), _) => item.problem = Some(problem),
            _ => {}
        }
        cx.notify();
    }

    fn fetch(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(item) = self.items.get_mut(at).filter(|i| !i.loading) else { return };
        item.loading = true;
        item.problem = None;
        let links = item.report.fonts.clone();
        let asked = links.clone();
        let work = crate::net::runtime().spawn(async move { fonts::download(&asked).await });
        cx.spawn(async move |this, cx| {
            let font = work.await.unwrap_or_else(|_| Err("The font could not be loaded".into()));
            let _ = this.update(cx, |this, cx| {
                if let Some(at) = this.items.iter().position(|i| i.loading && i.report.fonts == links) {
                    this.fill(at, font, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn pick(&self, prompt: &'static str, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        files::pick(false, true, prompt, cx, move |picked, cx| {
            let _ = this.update(cx, |this, cx| this.take(&picked, cx));
        });
    }

    fn save(&self, plugin: &Plugin, cx: &mut Context<Self>) {
        let name = format!("{}.rrpl", plugin.name.replace(['/', '\\'], "-"));
        let asked = cx.prompt_for_new_path(&paths::home(), Some(&name));
        let text = plugin.write();
        cx.spawn(async move |_, cx| {
            let said = match asked.await {
                Ok(Ok(Some(path))) => match std::fs::write(&path, text) {
                    Ok(()) => format!("Saved to {}", path.display()),
                    Err(problem) => format!("Could not save the file: {problem}"),
                },
                Ok(Err(problem)) => format!("The file window could not be opened: {problem}"),
                _ => return,
            };
            cx.update(|cx| toast(said, cx));
        })
        .detach();
    }

    fn add(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(plugin) = self.items.get(at).and_then(|i| i.report.plugin.clone()) else { return };
        match self.plugins.update(cx, |p, cx| p.install(&plugin, cx)) {
            Ok(_) => {
                self.items[at].added = true;
                toast(format!("{} added and switched on", plugin.name), cx);
            }
            Err(problem) => toast(problem, cx),
        }
        cx.notify();
    }

    fn drop_zone(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .id("plugin-drop")
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .h(px(176.0))
            .mb(px(26.0))
            .rounded(px(14.0))
            .border_1()
            .border_dashed()
            .border_color(t.text.opacity(0.22))
            .bg(t.text.opacity(0.02))
            .aim()
            .hover(|s| s.bg(t.text.opacity(0.045)))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(t.accent).bg(t.accent.opacity(0.12)))
            .on_click(cx.listener(|this, _, _, cx| this.pick("Convert plugins", cx)))
            .child(tile("nav-convert", t.accent))
            .child(div().mt(px(4.0)).text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(if PHONE { "Choose a .js plugin" } else { "Drop a .js plugin here" }))
            .child(div().text_size(px(13.5)).text_color(t.muted).child(if PHONE { "Tap to open your files" } else { "or click to choose a file" }))
    }

    fn result(&self, at: usize, item: &Item, cx: &mut Context<Self>) -> Div {
        let (t, good, bad) = (theme(cx), good(cx), bad(cx));
        let report = &item.report;
        let name = report.plugin.as_ref().map_or_else(|| Plugin::new(report.name.clone()), Clone::clone);
        let partly = report.plugin.is_some() && !report.dropped.is_empty();
        let (state, color) = match (&report.plugin, item.added) {
            (None, _) => ("Can't be converted", bad),
            (_, true) => ("Added to Riff", good),
            _ if item.loading => ("Downloading the font…", t.accent),
            _ if item.waits() => ("One step left: get its font", t.accent),
            (_, _) if partly => ("Converted, with some parts left out", t.accent),
            _ => ("Converted", good),
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(13.0))
            .when(PHONE, |d| d.flex_wrap())
            .child(tile("nav-plugins", if report.plugin.is_some() { t.accent } else { t.muted }))
            .child(div().flex().flex_col().flex_1().min_w(px(if PHONE { 230.0 } else { 0.0 })).child(title(&name, cx)).child(div().text_size(px(13.0)).text_color(color).child(state)))
            .when(item.waits(), |d| {
                d.child(button(("convert-font", at), "Download font").look(Look::Accent).off(item.loading).click(cx.listener(move |this, _, _, cx| this.fetch(at, cx))))
            })
            .when_some(report.plugin.clone().filter(|_| !item.waits()), |d, plugin| {
                let added = item.added;
                d.child(button(("convert-save", at), "Save .rrpl").click(cx.listener(move |this, _, _, cx| this.save(&plugin, cx)))).child(if added {
                    button(("convert-open", at), "Show in Plugins").look(Look::Accent).click(cx.listener(|_, _, _, cx| cx.emit(Turn::Plugins)))
                } else {
                    button(("convert-add", at), "Add to Riff").look(Look::Accent).click(cx.listener(move |this, _, _, cx| this.add(at, cx)))
                })
            })
            .child(icon_button(("convert-shut", at), "close").size(28.0, 11.0).tip("Clear").click(cx.listener(move |this, _, _, cx| {
                this.items.remove(at);
                cx.notify();
            })));
        let list = div()
            .flex()
            .flex_col()
            .gap(px(7.0))
            .children(report.done.iter().map(|text| point("check", good, text, cx)))
            .children(report.dropped.iter().map(|text| point("close", bad, text, cx)))
            .when(item.waits(), |d| d.child(point("info", t.accent, &format!("The font comes from {}. You can also drop the font file here.", hosts(&report.fonts)), cx)))
            .when_some(item.problem.as_ref(), |d, text| d.child(point("info", bad, text, cx)));
        card().child(head).child(list)
    }

    fn converter(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![self.drop_zone(cx).into_any_element()];
        if !self.items.is_empty() {
            let cards: Vec<Div> = self.items.iter().enumerate().map(|(i, item)| self.result(i, item, cx)).collect();
            out.push(group("Results").children(cards).into_any_element());
        }
        out.push(
            group("What works")
                .child(row("Crossfade plugins", "Rebuilt for Riff's own sound engine, with the plugin's numbers", cx))
                .child(row("Sound filters", "Bass, treble and tone filters with fixed values", cx))
                .child(row("Font plugins", "The plugin's font for the whole app, kept inside the .rrpl file", cx))
                .child(row("Script plugins", "Song changes, shuffle, the queue, your library, search, playback and theme colors", cx))
                .child(row("Listening Stats", "Rebuilt with its own button and window", cx))
                .child(row("Not possible", "Plugins that change the look of the old web page. Riff says so instead of adding something broken.", cx))
                .into_any_element(),
        );
        out
    }

    fn entry(&self, at: usize, plugin: &Plugin, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let (file, on) = (plugin.file.clone(), plugin.enabled);
        let (gone, name) = (file.clone(), plugin.name.clone());
        let problem = self.plugins.read(cx).problems.get(&file).cloned();
        let head = div()
            .flex()
            .items_center()
            .gap(px(13.0))
            .child(tile("nav-plugins", if on { t.accent } else { t.muted }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(title(plugin, cx))
                    .child(div().text_size(px(13.0)).text_color(t.muted).truncate().child(about(plugin))),
            )
            .child(icon_button(("plugin-out", at), "trash").size(32.0, 16.0).tip("Remove").click(cx.listener(move |this, _, _, cx| {
                let (plugins, gone) = (this.plugins.clone(), gone.clone());
                ask_sure(format!("Remove {name}?"), "Its file is deleted from the plugins folder.", "Remove", move |cx| plugins.update(cx, |p, cx| p.remove(&gone, cx)), cx);
            })))
            .child(switch(("plugin", at), on, cx).on_click(cx.listener(move |this, _, _, cx| this.plugins.update(cx, |p, cx| p.enable(&file, !on, cx)))));
        let knobs = self.knobs.iter().filter(|k| on && k.file == plugin.file).map(|knob| {
            let value = self.plugins.read(cx).value(plugin, &knob.setting, cx);
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .child(div().w(px(110.0)).flex_none().text_size(px(14.0)).child(knob.setting.label.clone()))
                .child(div().flex_1().min_w_0().child(knob.slider.clone()))
                .child(div().flex_none().w(px(56.0)).flex().justify_end().text_size(px(13.0)).child(format!("{value} {}", knob.setting.unit)))
        });
        card()
            .child(head)
            .when(!plugin.description.is_empty(), |d| d.child(div().text_size(px(13.5)).text_color(t.muted).child(plugin.description.clone())))
            .children(knobs)
            .when_some(problem, |d, text| d.child(point("info", bad(cx), &text, cx)))
    }

    fn list(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (list, broken) = {
            let plugins = self.plugins.read(cx);
            (plugins.list.clone(), plugins.broken.clone())
        };
        let waiting: Vec<String> = self.old.iter().filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned())).collect();
        let tools = row("Riff plugins (.rrpl)", "Scripts only see files you pick, and can't go online", cx)
            .child(button("plugin-reload", "Reload").look(Look::Ghost).click(cx.listener(|this, _, _, cx| {
                this.plugins.update(cx, |p, cx| p.reload(cx));
                toast("Plugins reloaded", cx);
            })))
            .when(!PHONE, |d| d.child(button("plugin-folder", "Open folder").click(|_, _, cx| cx.open_with_system(&riff_core::plugins::dir()))))
            .child(button("plugin-add", "Add").look(Look::Accent).click(cx.listener(|this, _, _, cx| this.pick("Add plugins", cx))));
        let convert = if waiting.is_empty() {
            row("Have an old .js plugin?", "The converter turns it into a .rrpl file for this Riff", cx)
                .child(button("plugin-convert", "Open converter").click(cx.listener(|_, _, _, cx| cx.emit(Turn::Converter))))
        } else {
            row("Plugins from the old Riff", waiting.join(", "), cx).child(button("plugin-convert", "Convert").look(Look::Accent).click(cx.listener(|this, _, _, cx| {
                let old = this.old.clone();
                this.take(&old, cx);
            })))
        };
        let mut yours = group("Your plugins");
        if list.is_empty() && broken.is_empty() {
            yours = yours.child(note("nav-plugins", "No plugins yet", if PHONE { "Add a .rrpl file, or convert a .js plugin from the old Riff." } else { "Drop a .rrpl file here, or convert a .js plugin from the old Riff." }, cx));
        }
        let cards: Vec<Div> = list.iter().enumerate().map(|(i, plugin)| self.entry(i, plugin, cx)).collect();
        let broken = broken.into_iter().enumerate().map(|(i, (file, problem))| {
            let gone = file.clone();
            row(file, problem, cx).child(button(("plugin-bad", i), "Remove").look(Look::Ghost).click(cx.listener(move |this, _, _, cx| this.plugins.update(cx, |p, cx| p.remove(&gone, cx)))))
        });
        let broken: Vec<Div> = broken.collect();
        vec![group("Add plugins").child(tools).child(convert).into_any_element(), yours.children(cards).children(broken).into_any_element()]
    }
}

impl Render for Addons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let body = if self.converting { self.converter(cx) } else { self.list(cx) };
        div()
            .id("addons")
            .flex()
            .flex_col()
            .rounded(px(20.0))
            .min_h(px(420.0))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(t.accent.opacity(0.08)))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| this.take(dropped.paths(), cx)))
            .children(body)
    }
}
