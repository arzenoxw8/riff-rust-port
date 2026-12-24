use crate::net;
use crate::player::Player;
use crate::store::Store;
use crate::track::{Song, Track};
use crate::ui::{Page, ask_sure, ask_text, core, go, toast};
use gpui::{App, AppContext, Context, Entity, Global, SharedString};
use riff_core::{Emit, google, lan};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::mpsc::unbounded_channel;

struct Job {
    song: Song,
    folder: String,
}

#[derive(Default)]
pub struct Downloads {
    waiting: VecDeque<Job>,
    now: Option<SharedString>,
    done: usize,
    failed: usize,
    total: usize,
}

#[derive(Clone)]
struct Held(Entity<Downloads>);

impl Global for Held {}

pub fn start(cx: &mut App) {
    let downloads = cx.new(|_| Downloads::default());
    cx.set_global(Held(downloads));
    use_proxy(cx);
    if core(cx).store.read(cx).flag("riff_lan_on", false) {
        share(true, cx);
    }
    let player = core(cx).player;
    cx.subscribe(&player, |player, _: &crate::player::Said, cx| tell_devices(&player, cx)).detach();
}

#[cfg(phone)]
pub use crate::saved::{discard, is_kept};

#[cfg(not(phone))]
pub fn is_kept(_: &Song, _: &App) -> bool {
    false
}

#[cfg(not(phone))]
pub fn discard(_: &Song, _: &mut App) {}

pub fn downloads(cx: &App) -> Entity<Downloads> {
    cx.global::<Held>().0.clone()
}

impl Downloads {
    pub fn text(&self) -> Option<SharedString> {
        let now = self.now.as_ref()?;
        Some(if self.total > 1 { format!("Downloading {} of {}: {now}", self.done + self.failed + 1, self.total).into() } else { format!("Downloading {now}").into() })
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.total -= self.waiting.len();
        self.waiting.clear();
        cx.notify();
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.waiting.pop_front() else {
            let (done, failed) = (self.done, self.failed);
            *self = Self::default();
            cx.notify();
            let text = match (done, failed) {
                (1, 0) => "Download finished".into(),
                (_, 0) => format!("{done} songs downloaded"),
                (0, 1) => "The song could not be downloaded".into(),
                _ => format!("{done} songs downloaded, {failed} failed"),
            };
            return cx.defer(move |cx| toast(text, cx));
        };
        self.now = Some(job.song.title.clone());
        cx.notify();
        let store = core(cx).store;
        let store = store.read(cx);
        let (start, end) = store.trim(&job.song);
        let format = match store.text("riff_download_format") {
            "" => "mp3",
            own => own,
        };
        let target = download_target(&job.song, format, &job.folder, start, end);
        #[cfg(phone)]
        let _ = target;
        cx.spawn(async move |this, cx| {
            #[cfg(phone)]
            let reply = crate::saved::fetch(job.song, cx).await;
            #[cfg(not(phone))]
            let reply = net::long(target).await;
            let _ = this.update(cx, |this, cx| {
                if reply["success"] == true {
                    this.done += 1;
                } else {
                    this.failed += 1;
                    riff_core::logger::log("warn", &format!("Download: {}", reply["error"].as_str().unwrap_or("no answer")));
                }
                this.next(cx);
            });
        })
        .detach();
    }
}

fn download_target(song: &Track, format: &str, folder: &str, start: f64, end: Option<f64>) -> String {
    let e = net::enc;
    let mut target = format!(
        "/api/download?url={}&id={}&title={}&artist={}&thumbnail={}&format={}",
        e(&song.url), e(&song.id), e(&song.title), e(&song.artist), e(&song.cover()), e(format)
    );
    if !folder.is_empty() {
        target.push_str(&format!("&subfolder={}", e(folder)));
    }
    if start > 0.0 {
        target.push_str(&format!("&start={start}"));
    }
    if let Some(end) = end {
        target.push_str(&format!("&end={end}"));
    }
    target
}

pub fn download(songs: Vec<Song>, folder: &str, cx: &mut App) {
    let songs: Vec<Song> = songs.into_iter().filter(|s| !s.is_local()).collect();
    if songs.is_empty() {
        return toast(format!("These songs are already on {}", crate::widgets::here()), cx);
    }
    downloads(cx).update(cx, |d, cx| {
        d.total += songs.len();
        d.waiting.extend(songs.into_iter().map(|song| Job { song, folder: folder.into() }));
        if d.now.is_none() {
            d.next(cx);
        }
        cx.notify();
    });
}

fn import_target(link: &str) -> Option<String> {
    let link = link.trim();
    let link = if link.contains("://") { link.to_string() } else { format!("https://{link}") };
    let host = link.split_once("://")?.1.split(['/', '?', '#']).next()?.to_lowercase();
    if !host.contains('.') || host.contains(' ') {
        return None;
    }
    let is = |name: &str| host == name || host.ends_with(&format!(".{name}"));
    let service = match () {
        _ if is("spotify.com") => "spotify",
        _ if is("music.apple.com") => "apple",
        _ if host.contains("yandex.") => "yandex",
        _ if is("vk.com") || is("vk.ru") => "vk",
        _ if is("tiktok.com") => "tiktok",
        _ => "playlist",
    };
    Some(format!("/api/{service}-import?url={}", net::enc(&link)))
}

pub fn import_link(cx: &mut App) {
    ask_text("Playlist link", "", "Import", |link, cx| {
        let Some(target) = import_target(&link) else { return toast("That is not a link", cx) };
        toast("Reading the playlist…", cx);
        cx.spawn(async move |cx| {
            let reply = net::long(target).await;
            cx.update(|cx| {
                let tracks = Track::list(&reply["tracks"]);
                if tracks.is_empty() {
                    let problem = reply["error"].as_str().filter(|e| !e.is_empty()).unwrap_or("no songs were found behind that link");
                    return toast(format!("Import failed: {problem}"), cx);
                }
                let name = reply["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("Imported playlist").to_string();
                let mut extra = Map::new();
                if let Some(cover) = reply["cover"].as_str().filter(|c| c.starts_with("http")) {
                    extra.insert("cover".into(), json!(cover));
                }
                let (count, all) = (tracks.len(), reply["total"].as_u64().unwrap_or(0) as usize);
                let id = core(cx).store.update(cx, |s, cx| s.create_playlist(&name, tracks, extra, cx));
                go(Page::Playlist(id), cx);
                toast(if all > count { format!("Imported {count} of {all} songs") } else { format!("Imported {count} songs") }, cx);
            });
        })
        .detach();
    }, cx);
}

pub fn wave(cx: &mut App) {
    let core = core(cx);
    let store = core.store.read(cx);
    let list = |songs: &[Song]| songs.iter().take(30).map(|t| t.write()).collect::<Value>();
    let body = json!({ "platform": "youtube", "limit": 25, "refresh": true, "history": list(&store.history), "favorites": list(&store.favorites) });
    toast("Building My Wave…", cx);
    cx.spawn(async move |cx| {
        let songs = Track::list(&net::post("/api/vibe", body).await["tracks"]);
        cx.update(|cx| {
            let store = core.store.read(cx);
            let songs: Vec<Song> = songs.into_iter().filter(|s| !store.is_blocked(s)).collect();
            if songs.is_empty() {
                return toast("My Wave found nothing to play. Check your internet connection.", cx);
            }
            core.player.update(cx, |p, cx| p.play_wave(songs, cx));
        });
    })
    .detach();
}

pub fn use_proxy(cx: &mut App) {
    let store = core(cx).store.read(cx);
    let list = store.parsed("riff_proxy_list");
    let list = list.as_array().cloned().unwrap_or_default();
    let active = list.iter().find(|p| p["id"].as_str() == Some(store.text("riff_proxy_active_id"))).or(list.first());
    let url = active.and_then(|p| p["url"].as_str()).unwrap_or("").to_string();
    let on = store.text("riff_proxy_enabled") == "true" && !url.is_empty();
    net::runtime().spawn(async move { net::post("/api/proxy-config", json!({ "enabled": on, "proxyUrl": url })).await });
}

pub fn borrow_login(cx: &mut App, done: impl Fn(&mut App) + 'static) {
    let done = std::rc::Rc::new(done);
    let detail = "Riff reads the YouTube cookies from a browser on this computer where you are signed in, and keeps them in its own data folder. They are only used to talk to YouTube. Other cookies are not kept.";
    ask_sure("Use the YouTube login from your browser?", detail, "Use it", move |cx| {
        let done = done.clone();
        toast("Looking for a YouTube login…", cx);
        cx.spawn(async move |cx| {
            google::allow_login();
            let reply = net::long_post("/api/yt-cookies-from-browser", json!({})).await;
            cx.update(|cx| {
                toast(if reply["success"] == true { "YouTube is connected".into() } else { reply["error"].as_str().unwrap_or("No YouTube login was found").to_string() }, cx);
                done(cx);
            });
        })
        .detach();
    }, cx);
}

pub fn import_youtube(cx: &mut App) {
    toast("Reading your YouTube library…", cx);
    cx.spawn(async move |cx| {
        let found = net::run(google::import_library(json!({ "platform": "ytmusic" }))).await.unwrap_or_default();
        cx.update(|cx| {
            if found["success"] != true {
                return toast(found["error"].as_str().unwrap_or("YouTube did not answer").to_string(), cx);
            }
            let (songs, lists) = core(cx).store.update(cx, |s, cx| s.merge(&found["likes"], &found["playlists"], cx));
            toast(format!("Added {songs} songs and {lists} playlists"), cx);
        });
    })
    .detach();
}

fn playback(player: &Player) -> Value {
    json!({
        "track": player.current.as_ref().map_or(Value::Null, |t| t.write()),
        "currentTime": player.position(),
        "isPlaying": player.playing,
        "queue": player.queue.iter().map(|t| t.write()).collect::<Value>(),
        "queueIndex": player.index(),
        "updatedAt": crate::store::now()
    })
}

fn tell_devices(player: &Entity<Player>, cx: &App) {
    if core(cx).store.read(cx).flag("riff_lan_on", false) {
        lan::set_playback(&playback(player.read(cx)));
    }
}

fn answer(channel: &str, body: &Value, cx: &mut App) {
    let core = core(cx);
    match channel {
        "lanSync:stateRequest" => lan::reply(&json!({ "requestId": body["requestId"], "state": playback(core.player.read(cx)) }), "state"),
        "lanSync:remoteHandoff" => take_over(body, cx),
        "lanSync:mergeRequest" => {
            let name = body["sourceDevice"]["name"].as_str().unwrap_or("Another device").to_string();
            let id = body["requestId"].clone();
            let (songs, lists) = core.store.update(cx, |s, cx| s.merge(&body["favorites"], &body["playlists"], cx));
            let result = library(core.store.read(cx), songs, lists);
            lan::reply(&json!({ "requestId": id, "result": result }), "result");
            toast(format!("{name} added {songs} songs and {lists} playlists"), cx);
        }
        _ => {}
    }
}

fn library(store: &Store, songs: usize, lists: usize) -> Value {
    json!({
        "favorites": store.favorites.iter().map(|t| t.write()).collect::<Value>(),
        "playlists": store.playlists.iter().map(|p| p.write()).collect::<Value>(),
        "addedTracks": songs, "addedPlaylists": lists
    })
}

fn take_over(state: &Value, cx: &mut App) {
    let Some(song) = Track::read(&state["track"]) else { return };
    let mut queue = Track::list(&state["queue"]);
    let index = queue.iter().position(|s| s.same(&song)).unwrap_or_else(|| {
        queue.insert(0, song);
        0
    });
    let at = state["currentTime"].as_f64().unwrap_or(0.0);
    let playing = state["isPlaying"] != false;
    core(cx).player.update(cx, |p, cx| p.take_over(queue, index, at, playing, cx));
    let name = ["deviceName", "name", "ip"].iter().find_map(|k| state[*k].as_str()).unwrap_or("another device").to_string();
    toast(format!("Playing from {name}"), cx);
}

pub fn share(on: bool, cx: &mut App) {
    #[cfg(phone)]
    crate::system::hear(on);
    if !on {
        let _guard = net::runtime().enter();
        return lan::stop();
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let (asks, mut inbox) = unbounded_channel::<(String, Value)>();
        let emit: Emit = Arc::new(move |channel: &str, body: Value| {
            let _ = asks.send((channel.to_string(), body));
        });
        let _ = EMIT.set(emit);
        cx.spawn(async move |cx| {
            while let Some((channel, body)) = inbox.recv().await {
                cx.update(|cx| answer(&channel, &body, cx));
            }
        })
        .detach();
    });
    if let Some(emit) = EMIT.get().cloned() {
        net::runtime().spawn(lan::start(emit));
    }
}

static EMIT: std::sync::OnceLock<Emit> = std::sync::OnceLock::new();

#[derive(Clone, Copy)]
pub enum Send {
    Song,
    Library,
    Fetch,
}

pub fn with_device(device: &Value, what: Send, cx: &mut App) {
    let core = core(cx);
    let mut body = match what {
        Send::Song if core.player.read(cx).current.is_none() => return toast("Play a song first", cx),
        Send::Song => playback(core.player.read(cx)),
        Send::Library => library(core.store.read(cx), 0, 0),
        Send::Fetch => json!({}),
    };
    (body["ip"], body["port"]) = (device["ip"].clone(), device["port"].clone());
    let name = device["name"].as_str().unwrap_or("the device").to_string();
    cx.spawn(async move |cx| {
        let reply = net::run(async move {
            match what {
                Send::Song => lan::handoff(&body).await,
                Send::Library => lan::merge(&body).await,
                Send::Fetch => lan::pull(&body).await,
            }
        });
        let reply = reply.await.unwrap_or_default();
        cx.update(|cx| {
            if reply["ok"] != true {
                return toast(format!("{name}: {}", reply["error"].as_str().unwrap_or("no answer")), cx);
            }
            match what {
                Send::Song => {
                    core.player.update(cx, |p, cx| p.pause(cx));
                    toast(format!("Now playing on {name}"), cx);
                }
                Send::Library => {
                    let (songs, lists) = core.store.update(cx, |s, cx| s.merge(&reply["favorites"], &reply["playlists"], cx));
                    toast(format!("Added {songs} songs and {lists} playlists from {name}"), cx);
                }
                Send::Fetch if reply["state"]["track"].is_object() => take_over(&reply["state"], cx),
                Send::Fetch => toast(format!("Nothing is playing on {name}"), cx),
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_go_to_the_right_importer() {
        for (link, service) in [
            ("https://open.spotify.com/playlist/1?si=2", "spotify"),
            ("music.apple.com/us/playlist/x", "apple"),
            ("https://music.yandex.ru/album/1", "yandex"),
            ("https://vk.com/music/playlist/1", "vk"),
            ("https://vm.tiktok.com/abc", "tiktok"),
            ("https://notspotify.com/x", "playlist"),
            ("https://music.youtube.com/playlist?list=PL1", "playlist"),
        ] {
            assert!(import_target(link).unwrap().starts_with(&format!("/api/{service}-import?url=https%3A%2F%2F")), "{link}");
        }
        assert_eq!((import_target("hello"), import_target("two words.")), (None, None));
    }

    #[test]
    fn downloads_carry_trim_and_folder() {
        let song = Track::read(&json!({ "id": "a", "title": "T & U", "artist": "X", "url": "https://s.c/a" })).unwrap();
        let plain = download_target(&song, "mp3", "", 0.0, None);
        assert_eq!(plain, "/api/download?url=https%3A%2F%2Fs.c%2Fa&id=a&title=T%20%26%20U&artist=X&thumbnail=&format=mp3");
        assert_eq!(download_target(&song, "mp3", "Mix", 1.5, Some(9.0)), format!("{plain}&subfolder=Mix&start=1.5&end=9"));
    }
}
