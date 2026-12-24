use crate::net;
use crate::track::{Song, Track};
use riff_core::plugins::Plugin;
use rquickjs::{CatchResultExt, Context, Ctx, Function, IntoJs, Object, Runtime, function::Args};
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

const API: &str = include_str!("api.js");
const MEMORY: usize = 24 * 1024 * 1024;
const STACK: usize = 512 * 1024;
const START: Duration = Duration::from_secs(2);
const TURN: Duration = Duration::from_millis(500);
const TOO_LONG: &str = "It took too long, so Riff stopped it";

#[derive(Default)]
pub struct World {
    pub track: Option<Song>,
    pub playing: bool,
    pub position: f64,
    pub at: Option<Instant>,
    pub rate: f64,
    pub stats: String,
    pub log: String,
    pub duration: f64,
    pub volume: f32,
    pub shuffle: bool,
    pub queue: Vec<Song>,
    pub index: usize,
    pub context: String,
    pub favorites: Vec<Song>,
    pub history: Vec<Song>,
}

impl World {
    fn now(&self) -> f64 {
        let at = self.position + self.at.filter(|_| self.playing).map_or(0.0, |at| at.elapsed().as_secs_f64() * self.rate);
        if self.duration > 0.0 { at.min(self.duration) } else { at }
    }
}

#[derive(Debug)]
pub enum Wish {
    Toast(String),
    Save { key: String, value: Value },
    Append(Vec<Song>),
    Style { file: String, id: u64, css: Option<String> },
    Provider { file: String, on: bool },
    Pick { file: String, after: String, song: Song },
    Panel { file: String, panel: Value },
    SaveFile { file: String, id: u64, name: String, text: String },
    OpenFile { file: String, id: u64 },
    Play,
    Pause,
    Next,
    Previous,
    Seek(f64),
    Volume(f32),
    Problem { file: String, text: String, stopped: bool },
}

pub enum Message {
    Start { plugin: Box<Plugin>, saved: Map<String, Value> },
    Stop(String),
    Quit,
    Event { only: Option<String>, name: &'static str, data: Value },
    Answer { file: String, id: u64, reply: Value },
}

pub struct Scripts {
    send: Sender<Message>,
    pub world: Arc<Mutex<World>>,
}

impl Scripts {
    pub fn start(wishes: UnboundedSender<Wish>) -> Result<Self, String> {
        let (send, inbox) = channel();
        let world = Arc::new(Mutex::new(World::default()));
        let (view, back) = (world.clone(), send.clone());
        std::thread::Builder::new()
            .name("riff-plugins".into())
            .stack_size(2 * 1024 * 1024)
            .spawn(move || serve(&inbox, &view, &wishes, &back))
            .map_err(|e| format!("Plugins could not be started: {e}"))?;
        Ok(Self { send, world })
    }

    pub fn send(&self, message: Message) {
        let _ = self.send.send(message);
    }
}

struct Running {
    context: Context,
    limit: Rc<Cell<Instant>>,
}

fn tracks(songs: &[Song]) -> Value {
    songs.iter().map(|s| s.write()).collect()
}

fn look_up(file: String, id: u64, back: Sender<Message>, work: impl Future<Output = Value> + Send + 'static) {
    net::runtime().spawn(async move {
        let found = work.await;
        let reply = match found["tracks"].is_array() {
            true => json!({ "tracks": found["tracks"] }),
            false => json!({ "error": found["error"].as_str().unwrap_or("No answer") }),
        };
        let _ = back.send(Message::Answer { file, id, reply });
    });
}

struct Desk {
    plugin: Plugin,
    saved: RefCell<Map<String, Value>>,
    world: Arc<Mutex<World>>,
    wishes: UnboundedSender<Wish>,
    back: Sender<Message>,
}

impl Desk {
    fn wish(&self, wish: Wish) -> Value {
        let _ = self.wishes.send(wish);
        Value::Null
    }

    fn serve(&self, op: &str, args: &Value) -> Value {
        let text = |i: usize| args[i].as_str().unwrap_or("").to_string();
        let number = |i: usize| args[i].as_f64().filter(|n| n.is_finite());
        let world = || self.world.lock().unwrap_or_else(PoisonError::into_inner);
        let file = || self.plugin.file.clone();
        match op {
            "toast" => self.wish(Wish::Toast(text(0).chars().take(300).collect())),
            "log" => {
                riff_core::logger::log("info", &format!("Plugin {}: {}", self.plugin.name, text(0).chars().take(2000).collect::<String>()));
                Value::Null
            }
            "error" => self.wish(Wish::Problem { file: file(), text: text(0), stopped: false }),
            "load" => self.saved.borrow().get(&text(0)).cloned().unwrap_or(Value::Null),
            "save" => {
                if args[1].to_string().len() > 2_000_000 {
                    return self.wish(Wish::Problem { file: file(), text: "It tried to save too much data".into(), stopped: false });
                }
                self.saved.borrow_mut().insert(text(0), args[1].clone());
                self.wish(Wish::Save { key: self.plugin.key(&text(0)), value: args[1].clone() })
            }
            "track" => world().track.as_ref().map_or(Value::Null, |t| t.write()),
            "state" => {
                let w = world();
                json!({ "playing": w.playing, "position": w.now(), "rate": w.rate, "duration": w.duration, "volume": w.volume, "shuffle": w.shuffle, "index": w.index, "context": w.context })
            }
            "queue" => tracks(&world().queue),
            "favorites" => tracks(&world().favorites),
            "history" => tracks(&world().history),
            "same" => match (Track::read(&args[0]), Track::read(&args[1])) {
                (Some(a), Some(b)) => a.same(&b).into(),
                _ => false.into(),
            },
            "append" => {
                let mut fresh: Vec<Song> = Vec::new();
                let mut w = world();
                for track in Track::list(&args[0]).into_iter().take(500) {
                    let named = !track.id.is_empty() || !track.url.is_empty();
                    if named && !w.queue.iter().any(|q| q.same(&track)) {
                        w.queue.push(track.clone());
                        fresh.push(track);
                    }
                }
                let added = tracks(&fresh);
                if !fresh.is_empty() {
                    self.wish(Wish::Append(fresh));
                }
                added
            }
            "key" => Track::read(&args[0]).map_or(Value::Null, |t| t.key().into()),
            "stats" => serde_json::from_str(&world().stats).unwrap_or_else(|_| json!({})),
            "log-list" => serde_json::from_str(&world().log).unwrap_or_else(|_| json!([])),
            "style" => self.wish(Wish::Style { file: file(), id: args[0].as_u64().unwrap_or(0), css: args[1].as_str().map(String::from) }),
            "provider" => self.wish(Wish::Provider { file: file(), on: args[0] == true }),
            "pick" => Track::read(&args[1]).map_or(Value::Null, |song| self.wish(Wish::Pick { file: file(), after: text(0), song })),
            "panel" => self.wish(Wish::Panel { file: file(), panel: args[0].clone() }),
            "save-file" => self.wish(Wish::SaveFile { file: file(), id: args[0].as_u64().unwrap_or(0), name: text(1), text: text(2) }),
            "open-file" => self.wish(Wish::OpenFile { file: file(), id: args[0].as_u64().unwrap_or(0) }),
            "play" => self.wish(Wish::Play),
            "pause" => self.wish(Wish::Pause),
            "next" => self.wish(Wish::Next),
            "previous" => self.wish(Wish::Previous),
            "seek" => number(0).map_or(Value::Null, |to| self.wish(Wish::Seek(to))),
            "volume" => number(0).map_or(Value::Null, |to| self.wish(Wish::Volume(to as f32))),
            "search" => {
                let options = &args[2];
                let limit = options["limit"].as_u64().unwrap_or(10).clamp(1, 30);
                let platform = options["platform"].as_str().unwrap_or("ytmusic");
                let target = format!("/api/search?q={}&platform={}&limit={limit}", net::enc(&text(1)), net::enc(platform));
                look_up(file(), args[0].as_u64().unwrap_or(0), self.back.clone(), net::get(target));
                Value::Null
            }
            "vibe" => {
                look_up(file(), args[0].as_u64().unwrap_or(0), self.back.clone(), net::post("/api/vibe", args[1].clone()));
                Value::Null
            }
            _ => Value::Null,
        }
    }
}

fn call<'js>(ctx: &Ctx<'js>, name: &str, args: Args<'js>) -> Result<f64, String> {
    let run = || -> rquickjs::Result<rquickjs::Value<'js>> {
        let api: Object = ctx.globals().get("__riff")?;
        api.get::<_, Function>(name)?.call_arg(args)
    };
    let out = run().catch(ctx).map_err(|e| match e {
        rquickjs::CaughtError::Exception(e) => e.message().unwrap_or_else(|| "Unknown error".into()),
        other => other.to_string(),
    })?;
    Ok(out.as_number().unwrap_or(-1.0))
}

impl Running {
    fn new(desk: Desk) -> Result<Self, String> {
        let broken = |e: rquickjs::Error| format!("The plugin engine could not start: {e}");
        let runtime = Runtime::new().map_err(broken)?;
        runtime.set_memory_limit(MEMORY);
        runtime.set_max_stack_size(STACK);
        let limit = Rc::new(Cell::new(Instant::now() + START));
        let end = limit.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > end.get())));
        let name = desk.plugin.name.clone();
        runtime.set_host_promise_rejection_tracker(Some(Box::new(move |_, _, reason, handled| {
            if !handled {
                let text = reason.as_exception().and_then(|e| e.message()).unwrap_or_else(|| "a promise failed".into());
                riff_core::logger::log("warn", &format!("Plugin {name}: {text}"));
            }
        })));
        let context = Context::full(&runtime).map_err(broken)?;
        let plugin = desk.plugin.clone();
        let file = if plugin.source.is_empty() { &plugin.file } else { &plugin.source };
        let about = json!({ "file": file, "name": plugin.name, "author": plugin.author, "version": plugin.version }).to_string();
        context.with(|ctx| {
            let build = || -> rquickjs::Result<()> {
                let host = Function::new(ctx.clone(), move |op: String, args: String| {
                    desk.serve(&op, &serde_json::from_str(&args).unwrap_or(Value::Null)).to_string()
                })?;
                let make: Function = ctx.eval(API)?;
                let api: Object = make.call((host, ctx.json_parse(about)?, &*plugin.script))?;
                ctx.globals().prop("__riff", api)
            };
            build().catch(&ctx).map_err(|e| format!("The plugin engine could not start: {e}"))
        })?;
        let running = Self { context, limit };
        running.turn(START, "start", |_, _| Ok(()))?;
        Ok(running)
    }

    fn turn(&self, time: Duration, name: &str, fill: impl for<'js> FnOnce(&Ctx<'js>, &mut Args<'js>) -> rquickjs::Result<()>) -> Result<f64, String> {
        self.limit.set(Instant::now() + time);
        self.context.with(|ctx| {
            let mut args = Args::new(ctx.clone(), 2);
            fill(&ctx, &mut args).map_err(|e| e.to_string())?;
            let out = call(&ctx, name, args);
            while Instant::now() < self.limit.get() && ctx.drain_jobs().is_err() {}
            if Instant::now() >= self.limit.get() { Err(TOO_LONG.into()) } else { out }
        })
    }

    fn wait(&self) -> Result<Option<Duration>, String> {
        self.turn(TURN, "wait", |_, _| Ok(())).map(|ms| (ms >= 0.0).then(|| Duration::from_millis(ms as u64)))
    }
}

fn push<'js>(ctx: &Ctx<'js>, args: &mut Args<'js>, first: impl IntoJs<'js>, data: &Value) -> rquickjs::Result<()> {
    args.push_arg(first.into_js(ctx)?)?;
    args.push_arg(data.to_string())
}

fn serve(inbox: &Receiver<Message>, world: &Arc<Mutex<World>>, wishes: &UnboundedSender<Wish>, back: &Sender<Message>) {
    let mut running: HashMap<String, Running> = HashMap::new();
    loop {
        let mut next: Option<Duration> = None;
        let mut failed: Vec<(String, String)> = Vec::new();
        for (file, plugin) in &running {
            match plugin.wait() {
                Ok(wait) => next = [next, wait].into_iter().flatten().min(),
                Err(text) => failed.push((file.clone(), text)),
            }
        }
        let message = match next {
            _ if !failed.is_empty() => Err(RecvTimeoutError::Timeout),
            Some(wait) => inbox.recv_timeout(wait),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let mut check = |file: &str, done: Result<f64, String>| {
            if let Err(text) = done {
                failed.push((file.to_string(), text));
            }
        };
        match message {
            Ok(Message::Start { plugin, saved }) => {
                let file = plugin.file.clone();
                if let Some(old) = running.remove(&file) {
                    let _ = old.turn(TURN, "stop", |_, _| Ok(()));
                }
                let desk = Desk { plugin: *plugin, saved: RefCell::new(saved), world: world.clone(), wishes: wishes.clone(), back: back.clone() };
                match Running::new(desk) {
                    Ok(plugin) => drop(running.insert(file, plugin)),
                    Err(text) => check(&file, Err(text)),
                }
            }
            Ok(Message::Quit) => return,
            Ok(Message::Stop(file)) => {
                if let Some(old) = running.remove(&file) {
                    let _ = old.turn(TURN, "stop", |_, _| Ok(()));
                }
            }
            Ok(Message::Event { only, name, data }) => {
                for (file, plugin) in running.iter().filter(|(f, _)| only.as_ref().is_none_or(|o| o == *f)) {
                    check(file, plugin.turn(TURN, "event", |ctx, args| push(ctx, args, name, &data)));
                }
            }
            Ok(Message::Answer { file, id, reply }) => {
                if let Some(plugin) = running.get(&file) {
                    check(&file, plugin.turn(TURN, "answer", |ctx, args| push(ctx, args, id as f64, &reply)));
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                for (file, plugin) in &running {
                    check(file, plugin.turn(TURN, "tick", |_, _| Ok(())));
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        for (file, text) in failed {
            running.remove(&file);
            let _ = wishes.send(Wish::Problem { file, text, stopped: true });
        }
    }
}

impl Drop for Scripts {
    fn drop(&mut self) {
        self.send(Message::Quit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    fn run(script: &str, saved: Value) -> (Scripts, UnboundedReceiver<Wish>) {
        let (send, wishes) = unbounded_channel();
        let scripts = Scripts::start(send).unwrap();
        let song = |id: &str| Track::read(&json!({ "id": id, "title": format!("Song {id}"), "artist": "Someone", "duration": 200 })).unwrap();
        *scripts.world.lock().unwrap() = World { track: Some(song("a")), queue: vec![song("a")], playing: true, position: 12.0, duration: 200.0, ..World::default() };
        let plugin = Plugin { file: "x.rrpl".into(), source: "x.js".into(), script: script.into(), ..Plugin::new("X".into()) };
        scripts.send(Message::Start { plugin: Box::new(plugin), saved: saved.as_object().cloned().unwrap_or_default() });
        (scripts, wishes)
    }

    fn next(wishes: &mut UnboundedReceiver<Wish>) -> Wish {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            match wishes.try_recv() {
                Ok(wish) => return wish,
                Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
                Err(problem) => panic!("nothing happened: {problem}"),
            }
        }
    }

    fn toast(wishes: &mut UnboundedReceiver<Wish>) -> String {
        match next(wishes) {
            Wish::Toast(text) => text,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_old_plugin_reacts_and_stops() {
        let (scripts, mut wishes) = run("const off = Riff.on('trackchange', t => Riff.toast('Now ' + t.title)); return { stop() { off(); Riff.toast('bye ' + plugin.name); } };", json!({}));
        scripts.send(Message::Event { only: None, name: "trackchange", data: json!({ "title": "Two" }) });
        assert_eq!(toast(&mut wishes), "Now Two");
        scripts.send(Message::Stop("x.rrpl".into()));
        assert_eq!(toast(&mut wishes), "bye X");
    }

    #[test]
    fn state_storage_queue_and_timers_work() {
        let script = "const n = Riff.storage.get('n', 1); Riff.storage.set('n', n + 1);
            const added = Riff.queue.append([{ id: 'a', title: 'Song a' }, { id: 'b', title: 'Song b' }, { title: 'none' }]);
            const t = setInterval(() => { clearInterval(t); Promise.resolve(Riff.audio().currentTime).then(p => Riff.toast([Riff.getTrack().id, Riff.isPlaying(), p, added.length, Riff.queue.get().length].join())); }, 30);";
        let (_scripts, mut wishes) = run(script, json!({ "n": 4 }));
        assert!(matches!(next(&mut wishes), Wish::Save { key, value } if key == "riff_plugin_x.js_n" && value == 5));
        assert!(matches!(next(&mut wishes), Wish::Append(songs) if songs.len() == 1 && songs[0].id == "b"));
        assert_eq!(toast(&mut wishes), "a,true,12,1,2");
    }

    #[test]
    fn a_plugin_cannot_reach_files_or_the_internet() {
        let names = "['fetch','XMLHttpRequest','require','process','std','os','window','document','WebSocket','Deno']";
        let (_scripts, mut wishes) = run(&format!("Riff.toast({names}.filter(n => typeof globalThis[n] !== 'undefined').join() || 'closed')"), json!({}));
        assert_eq!(toast(&mut wishes), "closed");
    }

    #[test]
    fn endless_and_hungry_plugins_are_stopped() {
        for (script, word) in [("while (true) {}", "too long"), ("const a = []; while (true) a.push(new Array(1000).fill('x'));", ""), ("const f = () => { Promise.resolve().then(() => { f(); }); }; f();", "too long")] {
            let (_scripts, mut wishes) = run(script, json!({}));
            assert!(matches!(next(&mut wishes), Wish::Problem { stopped: true, text, .. } if text.contains(word)), "{script}");
        }
    }

    #[test]
    fn a_growing_promise_chain_does_not_block_other_plugins() {
        let (scripts, mut wishes) = run("const f = () => Promise.resolve().then(f); f();", json!({}));
        let other = Plugin { file: "y.rrpl".into(), script: "Riff.toast('alive')".into(), ..Plugin::new("Y".into()) };
        scripts.send(Message::Start { plugin: Box::new(other), saved: Map::new() });
        while !matches!(next(&mut wishes), Wish::Toast(text) if text == "alive") {}
    }

    #[test]
    fn a_plugin_picks_the_next_song_and_styles_the_app() {
        let script = "Riff.on('ready', () => Riff.toast('ready')); Riff.addStyle('a{}')(); Riff.shuffle.setProvider(async ({ queue, current }) => queue.find((t) => !Riff.sameTrack(t, current)));";
        let (scripts, mut wishes) = run(script, json!({}));
        assert!(matches!(next(&mut wishes), Wish::Style { css: Some(css), .. } if css == "a{}"));
        assert!(matches!(next(&mut wishes), Wish::Style { css: None, .. }));
        assert!(matches!(next(&mut wishes), Wish::Provider { on: true, .. }));
        assert_eq!(toast(&mut wishes), "ready");
        let song = |id: &str| json!({ "id": id, "title": id });
        scripts.send(Message::Event { only: None, name: "pick", data: json!({ "key": "k", "queue": [song("a"), song("b")], "current": song("a") }) });
        assert!(matches!(next(&mut wishes), Wish::Pick { after, song, .. } if after == "k" && song.id == "b"));
    }

    #[test]
    fn a_plugin_window_reports_clicks_and_files() {
        let script = "const p = Riff.panel({ label: '1', onOpen: () => p.set({ label: '2' }), onClick: async (id, i) => { const f = await Riff.files.open(); Riff.toast(id + i + f.text); } });
            Riff.audio().addEventListener('pause', () => Riff.toast('paused'));";
        let (scripts, mut wishes) = run(script, json!({}));
        let event = |data: Value| scripts.send(Message::Event { only: None, name: "panel", data });
        assert!(matches!(next(&mut wishes), Wish::Panel { panel, .. } if panel == json!({ "label": "1" })));
        event(json!({ "what": "open" }));
        assert!(matches!(next(&mut wishes), Wish::Panel { panel, .. } if panel["label"] == "2"));
        event(json!({ "what": "click", "id": "x", "index": 3 }));
        let Wish::OpenFile { id, file } = next(&mut wishes) else { panic!() };
        scripts.send(Message::Answer { file, id, reply: json!({ "value": { "text": "!" } }) });
        assert_eq!(toast(&mut wishes), "x3!");
        scripts.send(Message::Event { only: None, name: "pause", data: Value::Null });
        assert_eq!(toast(&mut wishes), "paused");
    }

    #[test]
    fn listening_stats_counts_and_merges() {
        let plugin = riff_core::converter::convert("Listening-Stats.js", "/** @name Listening Stats */ const db = read('index3')").plugin.unwrap();
        let (scripts, mut wishes) = run(&plugin.script, json!({}));
        let click = |id: &str| scripts.send(Message::Event { only: None, name: "panel", data: json!({ "what": "click", "id": id, "index": 0 }) });
        fn view(wishes: &mut UnboundedReceiver<Wish>, has: &str) -> String {
            loop {
                match next(wishes) {
                    Wish::Panel { panel, .. } if panel["view"].to_string().contains(has) => return panel["view"].to_string(),
                    Wish::Problem { text, .. } => panic!("{text}"),
                    _ => {}
                }
            }
        }
        scripts.send(Message::Event { only: None, name: "panel", data: json!({ "what": "open" }) });
        view(&mut wishes, "Listening time");
        click("backups");
        view(&mut wishes, "Export");
        let mut hours = vec![0; 48];
        hours[9] = 60_000;
        let day = json!([{ "origin": "legacy", "tracks": { "0": 60_000 }, "hours": hours }]);
        let mut backup = json!({ "format": "Listening Stats", "version": 1, "totalMs": 7_260_000, "tracks": [["ytmusic:z", "Song Z", "Artist Z", 7_200_000, "stream"]], "days": { "2026-02-03": day } });
        let give = |click_id: &str, backup: &Value, wishes: &mut UnboundedReceiver<Wish>| {
            click(click_id);
            let (file, id) = loop {
                if let Wish::OpenFile { file, id } = next(wishes) {
                    break (file, id);
                }
            };
            scripts.send(Message::Answer { file, id, reply: json!({ "value": { "name": "b.json", "text": backup.to_string() } }) });
        };
        give("import", &backup, &mut wishes);
        view(&mut wishes, "After replacement");
        click("apply");
        assert!(view(&mut wishes, "Stats imported").contains("2h 01m 00s"));
        give("merge", &backup, &mut wishes);
        assert!(view(&mut wishes, "After merge").matches("2h 01m").count() >= 2);
        click("apply");
        view(&mut wishes, "Stats merged");
        backup["totalMs"] = json!(1);
        give("merge", &backup, &mut wishes);
        view(&mut wishes, "not a valid");
        click("stats");
        let shown = view(&mut wishes, "Artist Z");
        assert!(shown.contains("2h 01m") && shown.contains("Last 12 months"));
    }

    #[test]
    fn a_converted_script_counts_and_fills_its_panel() {
        let code = r#"/**
 * @name Counter
 * @version 1.0.0
 */
const audio = Riff.audio();
let heard = Riff.storage.get('heard', 0), before = null, open = false;
const panel = Riff.panel({ icon: 'clock', title: 'Counter', label: '0s', onOpen() { open = true; }, onClose() { open = false; } });
const timer = setInterval(() => {
  const at = audio.currentTime;
  if (before !== null && at > before) heard += at - before;
  before = at;
  Riff.storage.set('heard', heard);
  if (open && heard > 0) panel.set({ label: heard + 's', view: [{ type: 'list', items: [{ title: 'Heard', value: heard + 's', part: 1 }] }] });
}, 50);
return { stop() { clearInterval(timer); } };"#;
        let report = riff_core::converter::convert("Counter.js", code);
        assert!(report.dropped.is_empty(), "{:?}", report.dropped);
        let plugin = report.plugin.unwrap();
        assert_eq!(&*plugin.script, code);
        let (scripts, mut wishes) = run(&plugin.script, json!({}));
        scripts.world.lock().unwrap().at = Some(Instant::now());
        scripts.world.lock().unwrap().rate = 1.0;
        scripts.send(Message::Event { only: None, name: "panel", data: json!({ "what": "open" }) });
        loop {
            match next(&mut wishes) {
                Wish::Panel { panel, .. } if panel["view"].to_string().contains(r#""type":"list""#) => break,
                Wish::Problem { text, .. } => panic!("{text}"),
                _ => {}
            }
        }
    }

    #[test]
    fn mistakes_are_reported_and_the_rest_keeps_running() {
        let (scripts, mut wishes) = run("Riff.on('play', () => missing()); Riff.on('play', () => Riff.toast('fine'));", json!({}));
        scripts.send(Message::Event { only: None, name: "play", data: Value::Null });
        assert!(matches!(next(&mut wishes), Wish::Problem { stopped: false, text, .. } if text.contains("missing")));
        assert_eq!(toast(&mut wishes), "fine");
        let (_scripts, mut wishes) = run("const = 3", json!({}));
        assert!(matches!(next(&mut wishes), Wish::Problem { stopped: true, .. }));
    }
}
