use crate::js::{self, Js};
use crate::jre;
use crate::search_text::tokenize_search;
use serde_json::{json, Value};
use std::collections::HashSet;

pub fn strip_topic(artist: &str) -> String {
    artist.strip_suffix(" - Topic").map_or_else(|| artist.to_string(), |a| js::trim(a).to_string())
}

pub fn duration_seconds(s: &str) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let parts: Vec<f64> = s.split(':').map(js::to_number).collect();
    match parts[..] {
        [m, s] => m * 60.0 + s,
        [h, m, s] => h * 3600.0 + m * 60.0 + s,
        _ => 0.0,
    }
}

pub fn is_spam(title: &str, duration: f64, channel: &str) -> bool {
    if duration != 0.0 && !(90.0..=420.0).contains(&duration) {
        return true;
    }
    let combined = format!("{} {}", title.to_lowercase(), channel.to_lowercase());
    if jre!(r"\b(?:lecture|talk|conversation|in conversation|academy|masterclass|documentary|behind the scenes|making of|explained|history of|how to|news|live stream|livestream|full concert|full set|live at|official video essay)\b", "i").test(&combined)
        || jre!(r"\bepisode\s*\d+|\bseason\s*\d+|\bs\d+e\d+\b|\bep\s*\.?\s*\d+\b|\b(?:series|trailer|teaser|full movie|short film|podcast|gameplay|walkthrough|playthrough|review|reaction|interview|audiobook|vlog|unboxing|tutorial|parody)\b", "i").test(&combined)
    {
        return true;
    }
    const BAD: &[&str] = &[
        "1 hour", "2 hours", "10 hours", "hour loop", "hours loop", "full album", "discography", "ost compilation",
        "soundtrack compilation", "playlist mix", "dj set", "type beat", "slowed + reverb", "slowed down", "sped up",
        "bass boosted", "nightcore", "reaction to", "reacting to",
    ];
    BAD.iter().any(|b| combined.contains(b))
}

pub fn track_is_spam(track: &Value) -> bool {
    is_spam(track.at("title").text(), track.at("duration").number_or_zero(), track.at("artist").text())
}

fn squash(s: &str) -> String {
    js::trim(&jre!(r"\s+").replace_all(s, " ")).to_string()
}

pub fn letters_only(s: &str) -> String {
    squash(&jre!(r"[^\p{L}\p{N}\s]").replace_all(s, " "))
}

fn yo(s: &str) -> String {
    s.replace(['ё', 'Ё'], "е")
}

pub fn title_only_key(title: &str) -> String {
    tokenize_search(title).join(" ")
}

pub fn primary_artist(artist: &str) -> String {
    let a = jre!(r"-\s*topic\b", "i").replace_all(&yo(artist), "");
    let a = jre!(r"\b(vevo|official|records|topic)\b", "i").replace_all(&a, "");
    let parts = jre!(r"[,;&\/]|\s+(?:feat\.?|ft\.?|with|x|×)\s+", "i").split(&a);
    let first = parts.into_iter().find(|p| !js::trim(p).is_empty()).unwrap_or("");
    letters_only(&js::trim(first).to_lowercase())
}

pub fn track_key(artist: &str, title: &str) -> String {
    format!("{}::{}", primary_artist(artist), title_only_key(&yo(title)))
}

pub fn key_of(track: &Value) -> String {
    track_key(&track.at("artist").string_or_empty(), &track.at("title").string_or_empty())
}

pub fn core_title(title: &str) -> String {
    let t = yo(&title.to_lowercase());
    let t = jre!(r"\s*(feat\.?|ft\.?)\s+[^(\[-]+", "i").replace_all(&t, " ");
    let t = jre!(r"\([^)]*\)").replace_all(&t, " ");
    let t = jre!(r"\[[^\]]*\]").replace_all(&t, " ");
    let t = jre!(r"\b(slowed|reverb|sped\s+up|speed\s+up|nightcore|remix|edit|version|prod|feat|ft|official|audio|video|lyrics)\b", "i").replace_all(&t, " ");
    letters_only(&t)
}

pub struct Identity {
    artist: String,
    root: String,
}

impl Identity {
    pub fn new(artist: &str, title: &str) -> Self {
        Self { artist: primary_artist(artist), root: core_title(title) }
    }

    pub fn of(track: &Value) -> Self {
        Self::new(&track.at("artist").string_or_empty(), &track.at("title").string_or_empty())
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let (artist, title) = key.split_once("::")?;
        Some(Self::new(artist, title))
    }

    pub fn same(&self, other: &Self) -> bool {
        if self.artist.is_empty() || self.artist != other.artist || self.root.is_empty() || other.root.is_empty() {
            return false;
        }
        let (a, b) = (&self.root, &other.root);
        if a == b {
            return true;
        }
        if js::len(a).min(js::len(b)) >= 6 && (a.contains(b.as_str()) || b.contains(a.as_str())) {
            return true;
        }
        let sa: HashSet<&str> = a.split(' ').filter(|t| !t.is_empty()).collect();
        let sb: HashSet<&str> = b.split(' ').filter(|t| !t.is_empty()).collect();
        let common = sa.intersection(&sb).count() as f64;
        common / sa.len().max(sb.len()) as f64 >= 0.65 || 2.0 * common / (sa.len() + sb.len()) as f64 >= 0.65
    }
}

pub fn same_track(a: &Value, b: &Value) -> bool {
    Identity::of(a).same(&Identity::of(b))
}

fn or<'a>(value: &'a Value, fallback: &'a str) -> Value {
    if value.truthy() { value.clone() } else { json!(fallback) }
}

pub fn normalize_track(track: &Value) -> Option<Value> {
    if !track.is_object() {
        return None;
    }
    let title = js::trim(&track.at("title").string_or_empty()).to_string();
    let artist = js::trim(&track.at("artist").string_or_empty()).to_string();
    let id = track.first(&["id", "url"]);
    let id = if id.truthy() { id.string() } else { format!("{}:{}", artist.to_lowercase(), title.to_lowercase()) };
    Some(json!({
        "id": js::trim(&id),
        "title": if title.is_empty() { "untitled" } else { &title },
        "artist": if artist.is_empty() { "unknown artist" } else { &artist },
        "duration": js::num(track.at("duration").number_or_zero()),
        "thumbnail": or(track.at("thumbnail"), ""),
        "url": or(track.at("url"), ""),
        "platform": or(track.at("platform"), "soundcloud"),
        "searchQuery": or(track.at("searchQuery"), "")
    }))
}

pub fn artist_name(name: &str) -> String {
    let s = jre!(r"\b(official|vevo|records|topic)\b", "i").replace_all(name, "");
    squash(&jre!(r"[^\w\s&-]").replace_all(&s, " ")).to_lowercase()
}

pub fn clean_results(tracks: &[Value]) -> Vec<Value> {
    let mut ids = HashSet::new();
    let mut prints = HashSet::new();
    tracks
        .iter()
        .filter(|track| {
            let Some(clean) = normalize_track(track) else { return false };
            if is_long_mix(clean.at("title").text()) {
                return false;
            }
            let id = format!("{}:{}", clean.at("platform").string(), clean.at("id").text());
            let print = key_of(&clean);
            if ids.contains(&id) || prints.contains(&print) {
                return false;
            }
            ids.insert(id);
            prints.insert(print);
            true
        })
        .cloned()
        .collect()
}

pub fn is_long_mix(title: &str) -> bool {
    jre!(r"\b\d+\s*(?:hours?|hrs?)\b", "i").test(title)
        || jre!(r"\b(?:playlist|compilation)\s+of\b", "i").test(title)
}

pub fn soundcloud_url(raw: &str) -> String {
    js::decode_component(raw)
        .and_then(|d| jre!(r"soundcloud:tracks:(\d+)", "i").group(&d, 1))
        .map_or_else(|| raw.to_string(), |id| format!("https://api.soundcloud.com/tracks/{id}"))
}

pub fn is_yt_id(id: &str) -> bool {
    let s = js::trim(id);
    jre!(r"^[a-zA-Z0-9_-]{11}$").test(s)
        && !jre!(r"^\d{11}$").test(s)
        && !jre!(r"^(cand_|dz_|it_|sp_|ym_|alb_|local_|track_|dz-|it-|gn_|lfm_|mb_|ia_|tt_|vk_|trk_)", "i").test(s)
}

pub fn looks_like_yt_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn extract_yt_id(value: &str) -> String {
    let s = js::trim(value);
    if is_yt_id(s) {
        return s.to_string();
    }
    jre!(r"(?:v=|youtu\.be\/|\/embed\/|\/v\/)([a-zA-Z0-9_-]{11})")
        .group(s, 1)
        .filter(|id| is_yt_id(id))
        .unwrap_or_default()
}

pub fn clean_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for unit in id.encode_utf16() {
        match u8::try_from(unit) {
            Ok(b) if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' => out.push(char::from(b)),
            _ => out.push('_'),
        }
    }
    out
}

pub fn is_lyrics_explicit(lyrics: &str) -> bool {
    jre!(r"\b(fuck|fucking|fucked|fucker|fucks|shit|bitch|bitches|bitching|asshole|cunt|nigger|nigga|dick|pussy)\b|ху[йеяёюи]|пизд|залуп|муда[кч]|мудил|г[ао]ндон|дерьм|дроч|(?:^|[^а-яё])(?:бля[а-яё]*|сук[аиуео]|суч[екьяа][а-яё]*)|(?:^|[^а-яё])(?:[её]б[а-яё]+|[её]б\b|(?:вы|за|на|до|по|пере|про|разъ|раз|съ|въ|под|от|у)[её]б[а-яё]*)", "i").test(lyrics)
}

pub fn is_text_explicit(text: &str) -> bool {
    !text.is_empty()
        && (jre!(r"\bexplicit\b|\[e\]|\(e\)|\b18\+\b|\[18\+\]|\(18\+\)|\b\+18\b|\[\+18\]|\(\+18\)|\buncensored\b|\bdirty\b|без\s+цензуры|нецензурн|\bмат\b", "i").test(text)
            || is_lyrics_explicit(text))
}

pub fn ytm_duration(text: &str) -> f64 {
    let t = js::trim(text);
    if !jre!(r"^\d+(:\d{1,2}){1,2}$").test(t) {
        return 0.0;
    }
    t.split(':').fold(0.0, |acc, n| acc * 60.0 + js::to_number(n))
}

fn spaces(s: &str) -> String {
    squash(&jre!(r"[\u00a0\u202f\s]+").replace_all(s, " "))
}

fn positive_round(s: &str, multiplier: f64) -> f64 {
    js::parse_float(s).map(|v| v * multiplier).filter(|v| v.is_finite() && *v > 0.0).map_or(0.0, js::math_round)
}

pub fn listener_count(raw: &Value) -> f64 {
    if let Some(n) = raw.as_f64() {
        return if n > 0.0 { js::math_round(n) } else { 0.0 };
    }
    if !raw.truthy() {
        return 0.0;
    }
    listener_count_str(&raw.string())
}

pub fn listener_count_str(raw: &str) -> f64 {
    let s = spaces(raw);
    let Some(m) = jre!(r"(\d+(?:[.,\s]\d{3})*(?:[.,]\d+)?|\d+(?:[.,]\d+)?)\s*(k|m|b|тыс\.?|млн|млрд)?", "i").captures(&s) else {
        return 0.0;
    };
    let n = js::trim(m.str(1));
    let suffix = m.str(2).to_lowercase();
    let multiplier = if suffix.starts_with('k') || suffix.starts_with("тыс") {
        1e3
    } else if suffix.starts_with('m') || suffix.starts_with("млн") {
        1e6
    } else if suffix.starts_with('b') || suffix.starts_with("млрд") {
        1e9
    } else {
        1.0
    };
    let bare = |s: &str| jre!(r"\s+").replace_all(s, "");
    if multiplier > 1.0 {
        let value = if jre!(r"^\d{1,3}(?:,\d{3})+(?:\.\d+)?$").test(n) {
            n.replace(',', "")
        } else if jre!(r"^\d{1,3}(?:\.\d{3})+(?:,\d+)?$").test(n) {
            n.replace('.', "").replacen(',', ".", 1)
        } else if jre!(r"^\d{1,3}(?:\s\d{3})+$").test(n) {
            bare(n)
        } else {
            bare(n).replacen(',', ".", 1)
        };
        return positive_round(&value, multiplier);
    }
    if jre!(r"^\d{1,3}(?:(?:,\d{3})+|(?:\.\d{3})+|(?:\s\d{3})+)$").test(n) {
        return positive_round(&jre!(r"[.,\s]").replace_all(n, ""), 1.0);
    }
    if jre!(r"^\d{1,3}(?:,\d{3})+\.\d+$").test(n) {
        return positive_round(&n.replace(',', ""), 1.0);
    }
    if jre!(r"^\d{1,3}(?:\.\d{3})+,\d+$").test(n) {
        return positive_round(&n.replace('.', "").replacen(',', ".", 1), 1.0);
    }
    positive_round(&bare(n).replacen(',', ".", 1), 1.0)
}

pub fn parse_plays(text: &str) -> f64 {
    let s = spaces(text);
    jre!(r"(\d+(?:[.,\s]\d{3})*(?:[.,]\d+)?|\d+(?:[.,]\d+)?)\s*(k|m|b|тыс\.?|млн|млрд)?\s*(?:plays?|views?|listeners?|прослуш\S*|просмотр\S*|слушател\S*|слухач\S*)", "i")
        .captures(&s)
        .or_else(|| jre!(r"^(\d+(?:[.,\s]\d{3})*(?:[.,]\d+)?|\d+(?:[.,]\d+)?)\s*(k|m|b|тыс\.?|млн|млрд)$", "i").captures(&s))
        .map_or(0.0, |m| listener_count_str(&format!("{}{}", m.str(1), m.str(2))))
}

pub fn title_for_matching(t: &str) -> String {
    let t = t.to_lowercase();
    let t = jre!(r"\s*[\(\[][^\)\]]*(?:official|audio|video|lyrics|клип|трек|prod|feat|ft|slowed|reverb|remix)[^\)\]]*[\)\]]", "i").replace_all(&t, "");
    squash(&jre!(r#"[\(\)\[\]\{\}\-–—_\/\\\"\'ᐸ><,.:;!?]"#).replace_all(&t, " "))
}

pub fn format_listeners(n: f64) -> String {
    let n = js::math_round(n).max(0.0);
    if n >= 1e6 {
        let m = format!("{:.1}", n / 1e6);
        return format!("{}M", m.strip_suffix(".0").unwrap_or(&m));
    }
    if n >= 1e3 {
        return format!("{}K", js::math_round(n / 1000.0) as i64);
    }
    js::number_to_string(n)
}

fn cyr_lat(c: char) -> Option<&'static str> {
    Some(match c {
        'а' => "a", 'б' => "b", 'в' => "v", 'г' | 'ґ' => "g", 'д' => "d", 'е' | 'ё' | 'э' | 'є' => "e",
        'ж' => "zh", 'з' => "z", 'и' | 'й' | 'і' | 'ї' => "i", 'к' => "k", 'л' => "l", 'м' => "m", 'н' => "n",
        'о' => "o", 'п' => "p", 'р' => "r", 'с' => "s", 'т' => "t", 'у' => "u", 'ф' => "f", 'х' => "h",
        'ц' => "ts", 'ч' => "ch", 'ш' => "sh", 'щ' => "shch", 'ъ' | 'ь' => "", 'ы' => "y", 'ю' => "yu", 'я' => "ya",
        _ => return None,
    })
}

pub fn fold(text: &str) -> String {
    let s = text.to_lowercase();
    let s = jre!(r"\s*-\s*topic$", "i").replace(&s, "");
    let s = jre!(r"\bvevo$", "i").replace(&s, "").replace('$', "s");
    let mut latin = String::with_capacity(s.len());
    for c in s.chars() {
        match cyr_lat(c) {
            Some(t) => latin.push_str(t),
            None => latin.push(c),
        }
    }
    let mut s = latin.replace("ks", "x");
    for (digit, letter) in [('1', 'i'), ('0', 'o'), ('3', 'e'), ('4', 'a')] {
        s = leet(&s, digit, letter);
    }
    squash(&jre!(r"[^a-z0-9\s]").replace_all(&s, " "))
}

fn leet(s: &str, digit: char, letter: char) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if i + 2 < chars.len() && chars[i].is_ascii_lowercase() && chars[i + 1] == digit && chars[i + 2].is_ascii_lowercase() {
            out.extend([chars[i], letter, chars[i + 2]]);
            i += 3;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

pub fn edit_distance(a: &str, b: &str) -> usize {
    if a == b {
        return 0;
    }
    let (a, b): (Vec<u16>, Vec<u16>) = (a.encode_utf16().collect(), b.encode_utf16().collect());
    if a.is_empty() || b.is_empty() {
        return a.len().max(b.len());
    }
    if a.len().abs_diff(b.len()) > 2 {
        return 9;
    }
    let mut dp: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = dp[0];
        dp[0] = i;
        for j in 1..=b.len() {
            let tmp = dp[j];
            dp[j] = if a[i - 1] == b[j - 1] { prev } else { 1 + prev.min(dp[j]).min(dp[j - 1]) };
            prev = tmp;
        }
    }
    dp[b.len()]
}

pub fn same_name(a: &str, b: &str) -> bool {
    let (fa, fb) = (fold(a), fold(b));
    if fa.is_empty() || fb.is_empty() {
        return false;
    }
    let (ca, cb) = (fa.replace(' ', ""), fb.replace(' ', ""));
    ca == cb || (ca.len().min(cb.len()) >= 5 && edit_distance(&ca, &cb) <= 1)
}

pub fn artist_has(track_artist: &str, target: &str) -> bool {
    if track_artist.is_empty() || target.is_empty() {
        return false;
    }
    same_name(track_artist, target)
        || jre!(r"[,;&\/×]|\s+(?:feat\.?|ft\.?|with|x)\s+", "i")
            .split(track_artist)
            .iter()
            .map(|s| js::trim(s))
            .any(|p| !p.is_empty() && same_name(p, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_variants() {
        assert_eq!(track_key("Artist VEVO, Other", "Song (Live)"), "artist::song live");
        let a = json!({"artist": "A feat. B", "title": "My Song (Slowed)"});
        let b = json!({"artist": "A", "title": "My Song"});
        assert!(same_track(&a, &b));
        assert!(!same_track(&a, &json!({"artist": "C", "title": "My Song"})));
    }

    #[test]
    fn counts() {
        assert_eq!(parse_plays("1.2M plays"), 1_200_000.0);
        assert_eq!(parse_plays("12 тыс. прослушиваний"), 12000.0);
        assert_eq!(listener_count_str("1,234,567"), 1_234_567.0);
        assert_eq!(format_listeners(1_000_000.0), "1M");
        assert_eq!(format_listeners(1_540.0), "2K");
    }

    #[test]
    fn folding() {
        assert_eq!(fold("Скриптонит"), "scriptonit".replace('c', "k"));
        assert!(same_name("P1nk", "Pink"));
        assert!(artist_has("A$AP Rocky feat. Drake", "drake"));
    }

    #[test]
    fn ids() {
        assert_eq!(extract_yt_id("https://youtu.be/dQw4w9WgXcQ?t=1"), "dQw4w9WgXcQ");
        assert_eq!(extract_yt_id("12345678901"), "");
        assert_eq!(clean_id("a/б😀"), "a____");
        assert_eq!(soundcloud_url("https://api.soundcloud.com/tracks/soundcloud%3Atracks%3A42"), "https://api.soundcloud.com/tracks/42");
    }
}
