use gpui::SharedString;
use serde_json::{Map, Value};
use std::sync::Arc;

pub type Song = Arc<Track>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: SharedString,
    pub title: SharedString,
    pub artist: SharedString,
    pub album: SharedString,
    pub cover: SharedString,
    pub url: SharedString,
    pub platform: SharedString,
    pub duration: f64,
    pub explicit: bool,
    pub extra: Map<String, Value>,
}

fn take(map: &mut Map<String, Value>, key: &str) -> SharedString {
    match map.shift_remove(key) {
        Some(Value::String(s)) => s.into(),
        Some(Value::Number(n)) => n.to_string().into(),
        _ => SharedString::default(),
    }
}

impl Track {
    pub fn read(value: &Value) -> Option<Song> {
        let mut map = value.as_object()?.clone();
        map.retain(|key, _| !key.starts_with("_preloaded") && !key.starts_with("_retry") && key != "_errorRetryStage");
        let duration = map.shift_remove("duration").and_then(|d| d.as_f64().or_else(|| d.as_str()?.parse().ok()));
        let track = Self {
            id: take(&mut map, "id"),
            title: take(&mut map, "title"),
            artist: strip_topic(take(&mut map, "artist")),
            album: take(&mut map, "album"),
            cover: take(&mut map, "thumbnail"),
            url: take(&mut map, "url"),
            platform: take(&mut map, "platform"),
            duration: duration.filter(|d| d.is_finite()).unwrap_or(0.0).max(0.0),
            explicit: map.shift_remove("isExplicit").and_then(|v| v.as_bool()).unwrap_or(false),
            extra: map,
        };
        if track.title.is_empty() {
            return None;
        }
        Some(Arc::new(track))
    }

    pub fn list(value: &Value) -> Vec<Song> {
        value.as_array().map(|items| items.iter().filter_map(Self::read).collect()).unwrap_or_default()
    }

    pub fn write(&self) -> Value {
        let mut map = Map::new();
        for (key, text) in [
            ("id", &self.id),
            ("title", &self.title),
            ("artist", &self.artist),
            ("album", &self.album),
            ("thumbnail", &self.cover),
            ("url", &self.url),
            ("platform", &self.platform),
        ] {
            if !text.is_empty() {
                map.insert(key.into(), Value::from(text.as_ref()));
            }
        }
        let whole = self.duration.fract() == 0.0;
        map.insert("duration".into(), if whole { Value::from(self.duration as u64) } else { Value::from(self.duration) });
        if self.explicit {
            map.insert("isExplicit".into(), Value::Bool(true));
        }
        map.extend(self.extra.iter().map(|(k, v)| (k.clone(), v.clone())));
        Value::Object(map)
    }

    pub fn with(&self, key: &str, value: Value) -> Song {
        let mut track = self.clone();
        track.extra.insert(key.into(), value);
        Arc::new(track)
    }

    pub fn text(&self, key: &str) -> &str {
        self.extra.get(key).and_then(Value::as_str).unwrap_or("")
    }

    pub fn cover(&self) -> SharedString {
        if self.cover.is_empty() { self.text("cover").to_string().into() } else { self.cover.clone() }
    }

    pub fn is_local(&self) -> bool {
        self.platform == "local"
    }

    pub fn key(&self) -> String {
        let platform = if self.platform.is_empty() { "ytmusic" } else { &self.platform };
        if !self.id.is_empty() {
            return format!("{platform}:{}", self.id);
        }
        if !self.url.is_empty() {
            return format!("{platform}:{}", self.url);
        }
        let (title, artist) = (self.title.trim().to_lowercase(), self.artist.trim().to_lowercase());
        format!("{platform}:{title}|{artist}|{}", self.duration.round())
    }

    pub fn name_key(&self) -> String {
        let clean = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        let (title, artist) = (clean(&self.title), clean(&self.artist));
        if title.is_empty() || artist.is_empty() { String::new() } else { format!("{title}::{artist}") }
    }

    pub fn same(&self, other: &Self) -> bool {
        if !self.id.is_empty() && self.id == other.id {
            return true;
        }
        let name = self.name_key();
        (!name.is_empty() && name == other.name_key()) || self.key() == other.key()
    }

    pub fn artists(&self) -> Vec<String> {
        let mut text = self.artist.to_string();
        for mark in [" feat. ", " feat ", " ft. ", " ft ", " x ", " & ", "&"] {
            text = text.replace(mark, ",");
        }
        text.split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
    }
}

fn strip_topic(artist: SharedString) -> SharedString {
    match artist.strip_suffix(" - Topic") {
        Some(name) => name.trim().to_string().into(),
        None => artist,
    }
}

pub fn clock(seconds: f64) -> String {
    let total = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

pub fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_saved_song_comes_back_unchanged() {
        let saved = json!({"id":"a1","title":"One","artist":"Two","thumbnail":"https://x/y.jpg","platform":"youtube",
            "duration":121,"isExplicit":true,"addedAt":1700000000000u64,"_sourceMeta":{"id":"z"}});
        assert_eq!(Track::read(&saved).unwrap().write(), saved);
    }

    #[test]
    fn songs_match_by_id_or_by_name() {
        let song = |v| Track::read(&v).unwrap();
        let a = song(json!({"id":"a","title":"Hello  World","artist":"Me"}));
        assert!(a.same(&song(json!({"id":"b","title":"hello world","artist":"ME"}))));
        assert!(!a.same(&song(json!({"id":"b","title":"hello","artist":"ME"}))));
    }

    #[test]
    fn times_and_numbers_read_well() {
        assert_eq!((clock(61.9), clock(3725.0), clock(f64::NAN)), ("1:01".into(), "1:02:05".into(), "0:00".into()));
        assert_eq!((grouped(999), grouped(1761432)), ("999".into(), "1,761,432".into()));
    }
}
