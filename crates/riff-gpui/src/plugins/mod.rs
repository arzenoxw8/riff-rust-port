mod script;

use crate::player::{Player, Said};
use crate::sound::{Blend, Filter, Shape};
use crate::store::Store;
use crate::ui::{core, refresh_theme, toast};
use gpui::{App, AppContext, Context, Entity, Global, SharedString, Subscription, Task};
use riff_core::plugins::{self, Plugin, Setting};
use script::{Message, Scripts, Wish};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::unbounded_channel;

#[derive(Default)]
pub struct Panels {
    pub items: BTreeMap<String, Value>,
    pub open: Option<String>,
}

pub struct Plugins {
    pub panels: Entity<Panels>,
    pub list: Vec<Plugin>,
    pub broken: Vec<(String, String)>,
    pub problems: HashMap<String, String>,
    player: Entity<Player>,
    store: Entity<Store>,
    scripts: Option<Scripts>,
    running: HashSet<String>,
    playing: bool,
    shuffled: (bool, usize),
    styles: BTreeMap<(String, u64), String>,
    provider: Option<String>,
    fonts: Vec<(Arc<str>, SharedString)>,
    font: Option<SharedString>,
    work: Vec<Task<()>>,
    _watch: [Subscription; 2],
}

const LARGEST: u64 = 16 * 1024 * 1024;

struct Shared(Entity<Plugins>);

impl Global for Shared {}

pub fn all(cx: &App) -> Entity<Plugins> {
    cx.global::<Shared>().0.clone()
}

pub fn shut(cx: &mut App) -> bool {
    let plugins = all(cx);
    let open = plugins.read(cx).panels.read(cx).open.clone();
    open.is_some_and(|file| {
        plugins.update(cx, |p, cx| p.window(&file, false, cx));
        true
    })
}

pub fn start(cx: &mut App) {
    let core = core(cx);
    let plugins = cx.new(|cx| Plugins {
        list: Vec::new(),
        broken: Vec::new(),
        problems: HashMap::new(),
        panels: cx.new(|_| Panels::default()),
        _watch: [
            cx.observe(&core.player, |this: &mut Plugins, _, cx| this.follow(cx)),
            cx.subscribe(&core.player, |this: &mut Plugins, _, said: &Said, cx| this.said(said, cx)),
        ],
        player: core.player,
        store: core.store,
        scripts: None,
        running: HashSet::new(),
        playing: false,
        shuffled: (false, 0),
        styles: BTreeMap::new(),
        provider: None,
        fonts: Vec::new(),
        font: None,
        work: Vec::new(),
    });
    plugins.update(cx, |p, cx| p.reload(cx));
    cx.set_global(Shared(plugins));
}

fn shape(kind: &str, q: f64) -> Shape {
    match kind {
        "lowshelf" => Shape::Low,
        "highshelf" => Shape::High,
        _ => Shape::Peak(q as f32),
    }
}

impl Plugins {
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        for file in std::mem::take(&mut self.running) {
            self.end(file, cx);
        }
        self.problems.clear();
        self.sync(cx);
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        (self.list, self.broken) = plugins::list();
        let wanted: HashSet<String> = self.list.iter().filter(|p| p.enabled && !p.script.is_empty()).map(|p| p.file.clone()).collect();
        let gone: Vec<String> = self.running.difference(&wanted).cloned().collect();
        for file in gone {
            self.running.remove(&file);
            self.end(file, cx);
        }
        if !wanted.is_empty() && self.scripts.is_none() {
            self.open(cx);
        }
        self.show_world(true, cx);
        if let Some(scripts) = &self.scripts {
            let store = self.store.read(cx);
            let mut world = scripts.world.lock().unwrap_or_else(PoisonError::into_inner);
            (world.stats, world.log) = (store.text("riff_track_stats").into(), store.text("riff_recap_log").into());
        }
        for plugin in self.list.iter().filter(|p| wanted.contains(&p.file) && !self.running.contains(&p.file)) {
            let saved = self.saved(plugin, cx);
            self.tell(Message::Start { plugin: Box::new(plugin.clone()), saved });
        }
        self.running = wanted;
        if self.running.is_empty() {
            self.scripts = None;
            self.work.clear();
        }
        self.apply(cx);
        self.show_font(cx);
        cx.notify();
    }

    fn end(&mut self, file: String, cx: &mut Context<Self>) {
        self.styles.retain(|(owner, _), _| *owner != file);
        self.show_styles(cx);
        if self.provider.as_ref() == Some(&file) {
            self.provider = None;
        }
        self.panels.update(cx, |p, cx| {
            p.items.remove(&file);
            p.open.take_if(|open| *open == file);
            cx.notify();
        });
        self.tell(Message::Stop(file));
    }

    fn show_styles(&self, cx: &mut Context<Self>) {
        let mut styles = crate::theme::STYLES.write().unwrap_or_else(PoisonError::into_inner);
        let now: Vec<String> = self.styles.values().cloned().collect();
        if *styles != now {
            *styles = now;
            cx.defer(|cx| refresh_theme(&core(cx), cx));
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let (send, mut inbox) = unbounded_channel();
        match Scripts::start(send) {
            Ok(scripts) => self.scripts = Some(scripts),
            Err(problem) => return riff_core::logger::log("error", &problem),
        }
        let wishes = cx.spawn(async move |this, cx| {
            while let Some(wish) = inbox.recv().await {
                if this.update(cx, |this, cx| this.grant(wish, cx)).is_err() {
                    break;
                }
            }
        });
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |this, cx| this.show_world(false, cx)).is_err() {
                    break;
                }
            }
        });
        self.work = vec![wishes, clock];
    }

    fn tell(&self, message: Message) {
        if let Some(scripts) = &self.scripts {
            scripts.send(message);
        }
    }

    fn saved(&self, plugin: &Plugin, cx: &App) -> Map<String, Value> {
        let mut saved: Map<String, Value> = plugin.settings.iter().map(|s| (s.key.clone(), json!(s.default))).collect();
        saved.extend(self.store.read(cx).starting(&plugin.key("")));
        saved
    }

    fn show_world(&self, whole: bool, cx: &App) {
        let Some(scripts) = &self.scripts else { return };
        let (player, store) = (self.player.read(cx), self.store.read(cx));
        let mut world = scripts.world.lock().unwrap_or_else(PoisonError::into_inner);
        world.position = player.position();
        world.at = (!player.loading).then(Instant::now);
        world.rate = (player.sound.speed * player.sound.speed_pitch) as f64;
        world.duration = player.duration;
        world.playing = player.playing;
        world.volume = player.volume;
        if whole {
            world.track = player.current.clone();
            world.shuffle = player.shuffle;
            world.queue = player.queue.clone();
            world.index = player.index;
            world.context = player.context.to_string();
            world.favorites = store.favorites.clone();
            world.history = store.history.clone();
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let player = self.player.read(cx);
        let switched = player.playing != self.playing;
        let shuffled = (player.shuffle, player.queue.len());
        let reordered = shuffled != self.shuffled;
        self.playing = player.playing;
        self.shuffled = shuffled;
        if self.scripts.is_none() {
            return;
        }
        self.show_world(true, cx);
        if switched {
            self.event(if self.playing { "play" } else { "pause" }, Value::Null);
        }
        if reordered {
            self.ask_pick(cx);
        }
    }

    fn event(&self, name: &'static str, data: Value) {
        self.tell(Message::Event { only: None, name, data });
    }

    fn said(&mut self, said: &Said, cx: &mut Context<Self>) {
        if self.scripts.is_none() {
            return;
        }
        self.show_world(true, cx);
        match said {
            Said::Song => {
                if let Some(track) = &self.player.read(cx).current {
                    self.event("trackchange", track.write());
                }
                self.ask_pick(cx);
            }
            Said::Moved => self.event("seeked", Value::Null),
            Said::Notice(_) => {}
        }
    }

    fn ask_pick(&self, cx: &App) {
        let player = self.player.read(cx);
        let (Some(file), Some(current), true) = (&self.provider, &player.current, player.shuffle) else { return };
        let queue: Value = player.queue.iter().map(|t| t.write()).collect();
        let data = json!({ "key": current.key(), "queue": queue, "queueIndex": player.index, "context": player.context.as_ref(), "current": current.write() });
        self.tell(Message::Event { only: Some(file.clone()), name: "pick", data });
    }

    pub fn window(&self, file: &str, open: bool, cx: &mut Context<Self>) {
        let old = self.panels.update(cx, |p, cx| {
            cx.notify();
            std::mem::replace(&mut p.open, open.then(|| file.to_string()))
        });
        if let Some(old) = old.filter(|old| !open || old != file) {
            self.tell(Message::Event { only: Some(old), name: "panel", data: json!({ "what": "close" }) });
        }
        if open {
            self.tell(Message::Event { only: Some(file.into()), name: "panel", data: json!({ "what": "open" }) });
        }
    }

    pub fn click(&self, file: &str, id: &str, index: usize) {
        self.tell(Message::Event { only: Some(file.into()), name: "panel", data: json!({ "what": "click", "id": id, "index": index }) });
    }

    fn save_file(&self, file: String, id: u64, name: String, text: String, cx: &mut Context<Self>) {
        let name = name.replace(['/', '\\'], "-");
        #[cfg(phone)]
        {
            let _ = cx;
            let reply = match crate::system::save(&name, text.as_bytes()) {
                Ok(()) => json!({ "value": true }),
                Err(problem) => json!({ "error": problem }),
            };
            return self.tell(Message::Answer { file, id, reply });
        }
        #[cfg(not(phone))]
        {
        let asked = cx.prompt_for_new_path(&riff_core::paths::home(), Some(&name));
        cx.spawn(async move |this, cx| {
            let reply = match asked.await {
                Ok(Ok(Some(path))) => match std::fs::write(path, text) {
                    Ok(()) => json!({ "value": true }),
                    Err(problem) => json!({ "error": problem.to_string() }),
                },
                Ok(Err(problem)) => json!({ "error": problem.to_string() }),
                _ => json!({ "value": false }),
            };
            let _ = this.update(cx, |this, _| this.tell(Message::Answer { file, id, reply }));
        })
        .detach();
        }
    }

    fn open_file(&self, file: String, id: u64, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Open".into()) });
        cx.spawn(async move |this, cx| {
            let path = match asked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let read = |path: std::path::PathBuf| match std::fs::metadata(&path) {
                Ok(about) if about.len() > LARGEST => json!({ "error": "The file is larger than 16 MB" }),
                _ => match std::fs::read_to_string(&path) {
                    Ok(text) => json!({ "value": { "name": path.file_name().map(|n| n.to_string_lossy()), "text": text } }),
                    Err(problem) => json!({ "error": problem.to_string() }),
                },
            };
            let reply = path.map_or(json!({ "value": null }), read);
            let _ = this.update(cx, |this, _| this.tell(Message::Answer { file, id, reply }));
        })
        .detach();
    }

    fn grant(&mut self, wish: Wish, cx: &mut Context<Self>) {
        let player = self.player.clone();
        match wish {
            Wish::Toast(text) => cx.defer(move |cx| toast(text, cx)),
            Wish::Save { key, value } => {
                self.store.update(cx, |s, cx| s.set(&key, value, cx));
                if self.list.iter().any(|p| p.settings.iter().any(|s| p.key(&s.key) == key)) {
                    self.apply(cx);
                    cx.notify();
                }
            }
            Wish::Style { file, id, css } => {
                match css {
                    Some(css) => self.styles.insert((file, id), css),
                    None => self.styles.remove(&(file, id)),
                };
                self.show_styles(cx);
            }
            Wish::Provider { file, on } => {
                if on {
                    self.provider = Some(file);
                    self.ask_pick(cx);
                } else if self.provider.as_ref() == Some(&file) {
                    self.provider = None;
                }
            }
            Wish::Pick { file, after, song } => {
                if self.provider.as_ref() == Some(&file) {
                    player.update(cx, |p, cx| if p.current.as_ref().is_some_and(|t| t.key() == after) { p.choose_next(&song, cx) });
                }
            }
            Wish::Panel { file, panel } => self.panels.update(cx, |p, cx| {
                if panel.is_object() {
                    p.items.insert(file, panel);
                } else {
                    p.items.remove(&file);
                    p.open.take_if(|open| *open == file);
                }
                cx.notify();
            }),
            Wish::SaveFile { file, id, name, text } => self.save_file(file, id, name, text, cx),
            Wish::OpenFile { file, id } => self.open_file(file, id, cx),
            Wish::Append(songs) => player.update(cx, |p, cx| if p.current.is_some() { p.enqueue(songs, cx) } else { p.queue.extend(songs) }),
            Wish::Play => player.update(cx, |p, cx| if !p.playing { p.resume(cx) }),
            Wish::Pause => player.update(cx, |p, cx| if p.playing { p.pause(cx) }),
            Wish::Next => player.update(cx, |p, cx| p.next(cx)),
            Wish::Previous => player.update(cx, |p, cx| p.previous(cx)),
            Wish::Seek(to) => player.update(cx, |p, cx| p.seek(to, cx)),
            Wish::Volume(to) => player.update(cx, |p, cx| p.set_volume(to, cx)),
            Wish::Problem { file, text, stopped } => {
                let name = self.list.iter().find(|p| p.file == file).map_or(file.clone(), |p| p.name.clone());
                riff_core::logger::log("warn", &format!("Plugin {name}: {text}"));
                let fresh = self.problems.get(&file) != Some(&text);
                if fresh {
                    let note = format!("{name}: {text}");
                    cx.defer(move |cx| toast(note, cx));
                }
                self.problems.insert(file.clone(), text);
                if stopped {
                    plugins::set_enabled(&file, false);
                    self.sync(cx);
                }
                cx.notify();
            }
        }
    }

    pub fn value(&self, plugin: &Plugin, setting: &Setting, cx: &App) -> f64 {
        self.store.read(cx).number(&plugin.key(&setting.key)).unwrap_or(setting.default).clamp(setting.min, setting.max)
    }

    pub fn set_value(&mut self, plugin: &Plugin, setting: &Setting, value: f64, cx: &mut Context<Self>) {
        if self.value(plugin, setting, cx) == value {
            return;
        }
        self.store.update(cx, |s, cx| s.set(&plugin.key(&setting.key), value, cx));
        if self.running.contains(&plugin.file) {
            self.tell(Message::Event { only: Some(plugin.file.clone()), name: "setting", data: json!({ "key": setting.key, "value": value }) });
        }
        self.apply(cx);
        cx.notify();
    }

    pub fn crossfade(&self) -> Option<&Plugin> {
        self.list.iter().find(|p| p.enabled && p.crossfade.is_some())
    }

    fn show_font(&mut self, cx: &mut Context<Self>) {
        let wanted = self.list.iter().filter(|p| p.enabled).filter_map(|p| p.font.as_ref()).next_back();
        let family = wanted.and_then(|font| {
            if let Some((_, family)) = self.fonts.iter().find(|(data, _)| *data == font.data) {
                return Some(family.clone());
            }
            let (family, bytes) = font.load().ok()?;
            cx.text_system().add_fonts(vec![bytes.into()]).ok()?;
            let family = SharedString::from(family);
            self.fonts.push((font.data.clone(), family.clone()));
            Some(family)
        });
        if family != self.font {
            self.font = family.clone();
            crate::assets::use_font(family, cx);
        }
    }

    fn apply(&self, cx: &mut Context<Self>) {
        let blend = self.crossfade().and_then(|plugin| {
            let fade = plugin.crossfade.as_ref()?;
            let dial = plugin.settings.iter().find(|s| s.key == fade.setting);
            Some(Blend {
                seconds: dial.map_or(fade.seconds, |s| self.value(plugin, s, cx)),
                bass_hz: fade.bass_hz as f32,
                bass_db: fade.bass_db as f32,
                match_db: fade.match_db as f32,
                quiet: fade.quiet_seconds,
            })
        });
        let filters = self.list.iter().filter(|p| p.enabled).flat_map(|p| &p.filters).map(|f| Filter { shape: shape(&f.kind, f.q), hz: f.hz as f32, db: f.db as f32 }).collect();
        self.player.update(cx, |p, cx| p.use_plugins(blend, filters, cx));
    }

    pub fn enable(&mut self, file: &str, on: bool, cx: &mut Context<Self>) {
        if let Some(chosen) = self.list.iter().find(|p| on && p.file == file) {
            let clash = |p: &&Plugin| (p.crossfade.is_some() && chosen.crossfade.is_some()) || (p.font.is_some() && chosen.font.is_some());
            for other in self.list.iter().filter(|p| p.enabled && p.file != file).filter(clash) {
                plugins::set_enabled(&other.file, false);
            }
        }
        plugins::set_enabled(file, on);
        self.problems.remove(file);
        self.sync(cx);
    }

    pub fn remove(&mut self, file: &str, cx: &mut Context<Self>) {
        plugins::remove(file);
        self.problems.remove(file);
        self.sync(cx);
    }

    pub fn install(&mut self, plugin: &Plugin, cx: &mut Context<Self>) -> Result<String, String> {
        let file = plugins::install(plugin)?;
        if self.running.remove(&file) {
            self.tell(Message::Stop(file.clone()));
        }
        self.enable(&file, true, cx);
        Ok(file)
    }
}
