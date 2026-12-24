use crate::net;
use crate::track::{Song, Track};
use gpui::{Context, Task};
use riff_core::storage;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const HISTORY: usize = 100;

#[derive(Clone, Default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<Song>,
    pub extra: Map<String, Value>,
}

impl Playlist {
    fn read(value: &Value) -> Option<Self> {
        let mut map = value.as_object()?.clone();
        let tracks = Track::list(&map.shift_remove("tracks").unwrap_or(Value::Null));
        let text = |v: Option<Value>| v.map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string)).unwrap_or_default();
        Some(Self { id: text(map.shift_remove("id")), name: text(map.shift_remove("name")), tracks, extra: map })
    }

    pub fn write(&self) -> Value {
        let mut map = Map::new();
        map.insert("id".into(), json!(self.id));
        map.insert("name".into(), json!(self.name));
        map.insert("tracks".into(), self.tracks.iter().map(|t| t.write()).collect());
        map.extend(self.extra.clone());
        Value::Object(map)
    }

    pub fn cover(&self) -> gpui::SharedString {
        let own = self.extra.get("cover").and_then(Value::as_str).unwrap_or("");
        if own.is_empty() { self.tracks.first().map(|t| t.cover()).unwrap_or_default() } else { own.to_string().into() }
    }
}

pub struct Store {
    values: Map<String, Value>,
    pub favorites: Vec<Song>,
    pub playlists: Vec<Playlist>,
    pub history: Vec<Song>,
    pub albums: Vec<Value>,
    liked: HashSet<String>,
    pending: HashSet<&'static str>,
    saving: Option<Task<()>>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn unique(prefix: &str) -> String {
    use std::hash::{BuildHasher, RandomState};
    format!("{prefix}_{:x}{:04x}", now(), RandomState::new().hash_one(prefix) as u16)
}

fn same_name(artist: &Value, name: &str) -> bool {
    artist.as_str().or(artist["name"].as_str()).unwrap_or("").trim().to_lowercase() == name.trim().to_lowercase()
}

fn add_missing(songs: &mut Vec<Song>, found: Vec<Song>) -> usize {
    let mut known: HashSet<String> = songs.iter().flat_map(|t| [t.key(), t.name_key()]).collect();
    known.remove("");
    let before = songs.len();
    for song in found {
        let keys = [song.key(), song.name_key()];
        if !keys.iter().any(|k| known.contains(k)) {
            known.extend(keys.into_iter().filter(|k| !k.is_empty()));
            songs.push(song);
        }
    }
    songs.len() - before
}

impl Store {
    pub fn load() -> Self {
        Self::from(storage::all())
    }

    fn from(saved: Value) -> Self {
        let Value::Object(values) = saved else { return Self::from(json!({})) };
        let parse = |key: &str| {
            values.get(key).and_then(Value::as_str).and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or(Value::Null)
        };
        let mut store = Self {
            favorites: Track::list(&parse("devsize_favorites")),
            playlists: parse("devsize_playlists").as_array().map(|p| p.iter().filter_map(Playlist::read).collect()).unwrap_or_default(),
            history: Track::list(&parse("devsize_history")),
            albums: parse("riff_saved_albums").as_array().cloned().unwrap_or_default(),
            liked: HashSet::new(),
            pending: HashSet::new(),
            saving: None,
            values,
        };
        store.apply_renames();
        store.index();
        store
    }

    fn index(&mut self) {
        self.liked = self.favorites.iter().flat_map(|t| [t.id.to_string(), t.name_key()]).filter(|k| !k.is_empty()).collect();
    }

    pub fn text(&self, key: &str) -> &str {
        self.values.get(key).and_then(Value::as_str).unwrap_or("")
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        self.text(key).trim().parse().ok().filter(|n: &f64| n.is_finite())
    }

    pub fn flag(&self, key: &str, normal: bool) -> bool {
        match self.text(key) {
            "" => normal,
            "0" | "false" => false,
            _ => true,
        }
    }

    pub fn parsed(&self, key: &str) -> Value {
        serde_json::from_str(self.text(key)).unwrap_or(Value::Null)
    }

    pub fn starting(&self, prefix: &str) -> Map<String, Value> {
        let read = |v: &Value| serde_json::from_str(v.as_str()?).ok();
        self.values.iter().filter_map(|(k, v)| Some((k.strip_prefix(prefix)?.to_string(), read(v)?))).collect()
    }

    pub fn set(&mut self, key: &str, value: impl ToString, cx: &mut Context<Self>) {
        let value = value.to_string();
        if self.values.get(key).and_then(Value::as_str) != Some(&value) {
            self.values.insert(key.into(), Value::String(value));
            self.schedule(cx);
        }
    }

    pub fn set_flag(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        self.set(key, if on { "1" } else { "0" }, cx);
    }

    fn touch(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.pending.insert(key);
        self.schedule(cx);
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.saving.is_none() {
            self.saving = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                let _ = this.update(cx, |this, _| {
                    this.saving = None;
                    let data = this.snapshot();
                    let _guard = net::runtime().enter();
                    storage::save_soon(data);
                });
            }));
        }
    }

    fn snapshot(&mut self) -> Value {
        for key in std::mem::take(&mut self.pending) {
            let list: Value = match key {
                "devsize_favorites" => self.favorites.iter().map(|t| t.write()).collect(),
                "devsize_playlists" => self.playlists.iter().map(Playlist::write).collect(),
                "devsize_history" => self.history.iter().map(|t| t.write()).collect(),
                _ => Value::Array(self.albums.clone()),
            };
            self.values.insert(key.into(), Value::String(list.to_string()));
        }
        Value::Object(self.values.clone())
    }

    pub fn all(&mut self) -> Value {
        self.snapshot()
    }

    pub fn adopt(&mut self, values: Map<String, Value>, cx: &mut Context<Self>) -> Result<(), String> {
        let old = self.snapshot().to_string();
        let copy = riff_core::paths::user_data_dir().join(format!("storage-before-import-{}.json", now()));
        std::fs::write(copy, old).map_err(|e| e.to_string())?;
        storage::save_now(Value::Object(values));
        *self = Self::load();
        cx.notify();
        Ok(())
    }

    pub fn add_local(&mut self, found: Vec<Song>, cx: &mut Context<Self>) -> usize {
        let key = if self.parsed("devsize_local_tracks").as_array().is_some_and(|l| !l.is_empty()) { "devsize_local_tracks" } else { "devsize_local_files" };
        let mut songs = Track::list(&self.parsed(key));
        let before = songs.len();
        for song in found {
            if !songs.iter().any(|s| s.id == song.id || (!song.url.is_empty() && s.url == song.url)) {
                songs.push(song);
            }
        }
        let added = songs.len() - before;
        if added > 0 {
            let list: Value = songs.iter().map(|t| t.write()).collect();
            self.set("devsize_local_tracks", &list, cx);
            self.set("devsize_local_files", &list, cx);
        }
        added
    }

    pub fn flush(&mut self) {
        if self.saving.take().is_some() || !self.pending.is_empty() {
            let data = self.snapshot();
            storage::save_now(data);
        }
        storage::flush();
    }

    pub fn is_favorite(&self, track: &Track) -> bool {
        (!track.id.is_empty() && self.liked.contains(track.id.as_ref())) || self.liked.contains(&track.name_key())
    }

    pub fn toggle_favorite(&mut self, track: &Song, cx: &mut Context<Self>) -> bool {
        let had = self.is_favorite(track);
        if had {
            self.favorites.retain(|t| !t.same(track));
        } else {
            self.favorites.insert(0, track.with("addedAt", json!(now())));
        }
        self.index();
        self.touch("devsize_favorites", cx);
        !had
    }

    pub fn played(&mut self, track: &Song, cx: &mut Context<Self>) {
        self.history.retain(|t| !t.same(track));
        self.history.insert(0, track.with("playedAt", json!(now())));
        self.history.truncate(HISTORY);
        self.touch("devsize_history", cx);
    }

    pub fn forget_history(&mut self, only: Option<&Song>, cx: &mut Context<Self>) {
        self.history.retain(|t| only.is_some_and(|o| !o.same(t)));
        self.touch("devsize_history", cx);
    }

    pub fn playlist(&self, id: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|p| p.id == id)
    }

    pub fn create_playlist(&mut self, name: &str, tracks: Vec<Song>, extra: Map<String, Value>, cx: &mut Context<Self>) -> String {
        let id = unique("pl");
        let stamp = json!(now());
        let tracks = tracks.iter().map(|t| if t.extra.contains_key("addedAt") { t.clone() } else { t.with("addedAt", stamp.clone()) }).collect();
        self.playlists.push(Playlist { id: id.clone(), name: name.trim().into(), tracks, extra });
        self.touch("devsize_playlists", cx);
        id
    }

    pub fn edit_playlist(&mut self, id: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Playlist)) {
        if let Some(playlist) = self.playlists.iter_mut().find(|p| p.id == id) {
            change(playlist);
            self.touch("devsize_playlists", cx);
        }
    }

    pub fn add_to_playlist(&mut self, id: &str, track: &Song, cx: &mut Context<Self>) -> bool {
        if self.playlist(id).is_none_or(|p| p.tracks.iter().any(|t| t.same(track))) {
            return false;
        }
        let track = track.with("addedAt", json!(now()));
        self.edit_playlist(id, cx, |p| p.tracks.push(track));
        true
    }

    pub fn delete_playlist(&mut self, id: &str, cx: &mut Context<Self>) {
        self.playlists.retain(|p| p.id != id);
        self.touch("devsize_playlists", cx);
    }

    pub fn is_saved_album(&self, id: &str) -> bool {
        self.albums.iter().any(|a| a["id"].as_str() == Some(id))
    }

    pub fn toggle_album(&mut self, album: &Value, cx: &mut Context<Self>) -> bool {
        let id = album["id"].as_str().unwrap_or("").to_string();
        let had = self.is_saved_album(&id);
        if had {
            self.albums.retain(|a| a["id"].as_str() != Some(&id));
        } else {
            self.albums.insert(0, album.clone());
        }
        self.touch("riff_saved_albums", cx);
        !had
    }

    fn list(&self, key: &str) -> Vec<Value> {
        self.parsed(key).as_array().cloned().unwrap_or_default()
    }

    fn entry(&mut self, key: &str, name: String, value: Option<Value>, cx: &mut Context<Self>) {
        let mut map = self.parsed(key).as_object().cloned().unwrap_or_default();
        match value {
            Some(value) => map.insert(name, value),
            None => map.shift_remove(&name),
        };
        self.set(key, Value::Object(map), cx);
    }

    pub fn pinned(&self) -> Vec<String> {
        self.list("riff_pinned_playlists").iter().filter_map(Value::as_str).map(str::to_string).collect()
    }

    pub fn toggle_pin(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut pins = self.pinned();
        let before = pins.len();
        pins.retain(|p| p != id);
        if pins.len() == before {
            pins.insert(0, id.into());
        }
        self.set("riff_pinned_playlists", json!(pins), cx);
    }

    pub fn folders(&self) -> Vec<Value> {
        self.list("riff_playlist_folders").into_iter().filter(|f| f["id"].is_string()).collect()
    }

    pub fn save_folders(&mut self, folders: Vec<Value>, cx: &mut Context<Self>) {
        self.set("riff_playlist_folders", Value::Array(folders), cx);
    }

    pub fn create_folder(&mut self, name: &str, playlist: Option<&str>, cx: &mut Context<Self>) {
        let id = unique("fld");
        let mut folders = self.folders();
        folders.push(json!({ "id": id, "name": name.trim(), "collapsed": false, "playlistIds": [] }));
        self.save_folders(folders, cx);
        if let Some(playlist) = playlist {
            self.move_to_folder(playlist, Some(&id), cx);
        }
    }

    pub fn move_to_folder(&mut self, playlist: &str, folder: Option<&str>, cx: &mut Context<Self>) {
        let mut folders = self.folders();
        for f in &mut folders {
            let mut ids = f["playlistIds"].as_array().cloned().unwrap_or_default();
            ids.retain(|i| i.as_str() != Some(playlist));
            if f["id"].as_str() == folder {
                ids.push(json!(playlist));
            }
            f["playlistIds"] = Value::Array(ids);
        }
        self.save_folders(folders, cx);
    }

    pub fn follows(&self) -> Vec<Value> {
        self.list("riff_favorite_artists").into_iter().map(|a| if a.is_string() { json!({ "name": a }) } else { a }).collect()
    }

    pub fn is_followed(&self, name: &str) -> bool {
        self.follows().iter().any(|a| same_name(a, name))
    }

    pub fn toggle_follow(&mut self, name: &str, picture: &str, fans: u64, cx: &mut Context<Self>) -> bool {
        let (mut followed, mut left) = (self.list("riff_favorite_artists"), self.list("riff_unfollowed_artists"));
        let had = followed.iter().any(|a| same_name(a, name));
        followed.retain(|a| !same_name(a, name));
        left.retain(|a| !same_name(a, name));
        if had {
            left.push(json!(name));
        } else {
            followed.push(json!({ "name": name, "avatar": picture, "fans": fans }));
        }
        self.set("riff_favorite_artists", Value::Array(followed), cx);
        self.set("riff_unfollowed_artists", Value::Array(left), cx);
        !had
    }

    pub fn set_trim(&mut self, track: &Track, start: f64, end: Option<f64>, cx: &mut Context<Self>) {
        let value = (start > 0.0 || end.is_some()).then(|| json!({ "start": start, "end": end }));
        self.entry("riff_track_trims", track.key(), value, cx);
    }

    pub fn rename(&mut self, track: &Track, title: Option<&str>, artist: Option<&str>, cx: &mut Context<Self>) {
        let mut entry = self.parsed("riff_track_renames")[track.key().as_str()].as_object().cloned().unwrap_or_default();
        entry.extend([("title", title), ("artist", artist)].into_iter().filter_map(|(k, v)| Some((k.to_string(), json!(v?.trim())))));
        entry.insert("updatedAt".into(), json!(now()));
        self.entry("riff_track_renames", track.key(), Some(Value::Object(entry)), cx);
        self.apply_renames();
        self.index();
        for key in ["devsize_favorites", "devsize_playlists", "devsize_history"] {
            self.touch(key, cx);
        }
    }

    fn apply_renames(&mut self) {
        let names = self.parsed("riff_track_renames");
        if names.as_object().is_none_or(Map::is_empty) {
            return;
        }
        let lists = self.playlists.iter_mut().map(|p| &mut p.tracks).chain([&mut self.favorites, &mut self.history]);
        for song in lists.flatten() {
            let new = &names[song.key().as_str()];
            let text = |key: &str, old: &gpui::SharedString| new[key].as_str().filter(|t| !t.is_empty() && *t != old.as_ref()).map(str::to_string);
            let (title, artist) = (text("title", &song.title), text("artist", &song.artist));
            if title.is_some() || artist.is_some() {
                let song = std::sync::Arc::make_mut(song);
                song.title = title.map_or(song.title.clone(), Into::into);
                song.artist = artist.map_or(song.artist.clone(), Into::into);
            }
        }
    }

    pub fn merge(&mut self, favorites: &Value, playlists: &Value, cx: &mut Context<Self>) -> (usize, usize) {
        let result = self.join(favorites, playlists);
        self.index();
        self.touch("devsize_favorites", cx);
        self.touch("devsize_playlists", cx);
        result
    }

    fn join(&mut self, favorites: &Value, playlists: &Value) -> (usize, usize) {
        let mut added = add_missing(&mut self.favorites, Track::list(favorites));
        let mut lists = 0;
        for found in playlists.as_array().into_iter().flatten() {
            let named = ["name", "title"].iter().find_map(|k| found[*k].as_str()).unwrap_or("").trim().to_string();
            let Some(mut found) = Playlist::read(found) else { continue };
            found.name = named;
            if found.name.is_empty() && found.id.is_empty() {
                continue;
            }
            let known = self.playlists.iter_mut().find(|p| (!found.id.is_empty() && p.id == found.id) || p.name.trim().to_lowercase() == found.name.to_lowercase());
            match known {
                Some(known) => added += add_missing(&mut known.tracks, found.tracks),
                None => {
                    if found.id.is_empty() {
                        found.id = unique("pl");
                    }
                    added += found.tracks.len();
                    lists += 1;
                    self.playlists.push(found);
                }
            }
        }
        (added, lists)
    }

    pub fn block_song(&mut self, track: &Track, cx: &mut Context<Self>) {
        let mut list = self.list("riff_blocked_tracks");
        list.push(json!(track.key()));
        self.set("riff_blocked_tracks", Value::Array(list), cx);
    }

    pub fn forget_local(&mut self, track: &Track, cx: &mut Context<Self>) {
        for key in ["devsize_local_tracks", "devsize_local_files"] {
            let songs: Value = Track::list(&self.parsed(key)).iter().filter(|t| !t.same(track)).map(|t| t.write()).collect();
            self.set(key, songs, cx);
        }
    }

    pub fn stats(&self) -> Value {
        self.parsed("riff_track_stats")
    }

    pub fn listened(&mut self, track: &Track, played: bool, ms: u64, cx: &mut Context<Self>) {
        let mut map = self.stats().as_object().cloned().unwrap_or_default();
        let entry = map.entry(track.key()).or_insert_with(|| json!({ "plays": 0, "lastPlayed": 0, "totalMs": 0 }));
        *entry = json!({
            "plays": entry["plays"].as_u64().unwrap_or(0) + played as u64,
            "lastPlayed": now(),
            "totalMs": entry["totalMs"].as_u64().unwrap_or(0) + ms
        });
        self.set("riff_track_stats", Value::Object(map), cx);
    }

    pub fn trim(&self, track: &Track) -> (f64, Option<f64>) {
        let trims = self.parsed("riff_track_trims");
        let trim = &trims[track.key().as_str()];
        (trim["start"].as_f64().unwrap_or(0.0), trim["end"].as_f64().filter(|e| *e > 0.0))
    }

    pub fn is_blocked(&self, track: &Track) -> bool {
        if self.text("riff_blocked_tracks").len() < 3 && self.text("riff_blocked_artists").len() < 3 {
            return false;
        }
        let names = |key: &str| self.parsed(key).as_array().cloned().unwrap_or_default();
        let key = track.key();
        names("riff_blocked_tracks").iter().any(|v| v.as_str().or(v["key"].as_str()).or(v["id"].as_str()) == Some(&key))
            || names("riff_blocked_artists").iter().any(|v| {
                let name = v.as_str().or(v["name"].as_str()).unwrap_or("").to_lowercase();
                !name.is_empty() && track.artists().iter().any(|a| a.to_lowercase() == name)
            })
    }

    pub fn block_artist(&mut self, name: &str, cx: &mut Context<Self>) {
        let mut list = self.parsed("riff_blocked_artists").as_array().cloned().unwrap_or_default();
        list.push(json!(name));
        self.set("riff_blocked_artists", Value::Array(list), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_saved_data_is_read_and_unknown_fields_survive() {
        let lists = json!([{ "id": "pl_1", "name": "Mix", "cover": "c", "folder": 3, "tracks": [{ "id": "a", "title": "T", "artist": "A", "duration": 5, "addedAt": 9 }] }]);
        let saved = json!({ "devsize_playlists": lists.to_string(), "devsize_favorites": "not json", "riff_volume": "0.4", "own_key": "kept" });
        let mut store = Store::from(saved);
        assert_eq!((store.playlists.len(), store.favorites.len(), store.number("riff_volume")), (1, 0, Some(0.4)));
        store.pending.insert("devsize_playlists");
        let out = store.snapshot();
        let back: Value = serde_json::from_str(out["devsize_playlists"].as_str().unwrap()).unwrap();
        assert_eq!((back, &out["own_key"], &out["devsize_favorites"]), (lists, &json!("kept"), &json!("not json")));
    }

    #[test]
    fn merging_twice_adds_nothing_new() {
        let song = |id: &str| json!({ "id": id, "title": format!("T{id}"), "artist": "A" });
        let mut store = Store::from(json!({ "devsize_playlists": json!([{ "id": "p", "name": "Mix", "tracks": [song("1")] }]).to_string() }));
        let (likes, lists) = (json!([song("1"), song("2")]), json!([{ "id": "x", "name": " mix ", "tracks": [song("1"), song("3")] }, { "id": "", "title": "New", "tracks": [song("4")] }]));
        assert_eq!(store.join(&likes, &lists), (4, 1));
        assert_eq!(store.join(&likes, &lists), (0, 0));
        assert_eq!(store.playlists.iter().map(|p| (p.name.as_str(), p.tracks.len())).collect::<Vec<_>>(), [("Mix", 2), ("New", 1)]);
    }

    #[test]
    fn renames_reach_every_list() {
        let song = json!([{ "id": "1", "title": "Old", "artist": "A" }]).to_string();
        let store = Store::from(json!({ "devsize_favorites": song, "devsize_history": song, "riff_track_renames": json!({ "ytmusic:1": { "title": "New" } }).to_string() }));
        assert_eq!((store.favorites[0].title.as_ref(), store.history[0].title.as_ref(), store.favorites[0].artist.as_ref()), ("New", "New", "A"));
    }

    #[test]
    fn missing_data_gives_an_empty_library() {
        let store = Store::from(Value::Null);
        assert!(store.playlists.is_empty() && store.flag("riff_autoplay", true) && !store.flag("riff_shuffle", false));
    }
}
