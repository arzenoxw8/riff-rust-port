use crate::jre;
use crate::plugins::{Crossfade, Filter, Plugin, Setting};
use crate::themes::meta;
use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub name: String,
    pub plugin: Option<Plugin>,
    pub done: Vec<String>,
    pub dropped: Vec<String>,
    pub fonts: Vec<String>,
    pub font_size: f64,
}

struct Source {
    code: String,
    bare: String,
}

fn starts_regex(before: &str) -> bool {
    let before = before.trim_end();
    let word = before.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
    before.is_empty() || before.ends_with(['(', ',', '=', ':', '[', '!', '&', '|', '?', '{', '}', ';', '>']) || ["return", "typeof", "case"].contains(&word)
}

impl Source {
    fn new(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let (mut code, mut bare) = (String::new(), String::new());
        let mut templates: Vec<usize> = Vec::new();
        let mut depth = 0;
        let mut at = 0;
        let quoted = |mut at: usize, code: &mut String| -> (usize, bool) {
            while at < chars.len() {
                match chars[at] {
                    '\\' => {
                        code.extend(&chars[at..(at + 2).min(chars.len())]);
                        at += 2;
                    }
                    '`' => {
                        code.push('`');
                        return (at + 1, false);
                    }
                    '$' if chars.get(at + 1) == Some(&'{') => {
                        code.push_str("${");
                        return (at + 2, true);
                    }
                    c => {
                        code.push(c);
                        at += 1;
                    }
                }
            }
            (at, false)
        };
        while at < chars.len() {
            let (c, next) = (chars[at], chars.get(at + 1).copied());
            match c {
                '/' if next == Some('/') => at = (at..chars.len()).find(|&i| chars[i] == '\n').unwrap_or(chars.len()),
                '/' if next == Some('*') => {
                    at = (at + 2..chars.len()).find(|&i| chars[i] == '*' && chars.get(i + 1) == Some(&'/')).map_or(chars.len(), |i| i + 2);
                    code.push(' ');
                    bare.push(' ');
                }
                '"' | '\'' | '/' if c != '/' || starts_regex(&bare) => {
                    let (from, mut class) = (at, false);
                    at += 1;
                    while at < chars.len() && (chars[at] != c || class) && chars[at] != '\n' {
                        class = c == '/' && (class || chars[at] == '[') && chars[at] != ']';
                        at += if chars[at] == '\\' { 2 } else { 1 };
                    }
                    at = (at + 1).min(chars.len());
                    code.extend(&chars[from..at]);
                    bare.push_str("''");
                }
                '`' => {
                    code.push('`');
                    let (after, open) = quoted(at + 1, &mut code);
                    at = after;
                    bare.push_str("''");
                    if open {
                        templates.push(depth);
                        bare.push('+');
                    }
                }
                '}' if templates.last() == Some(&depth) => {
                    code.push('}');
                    let (after, open) = quoted(at + 1, &mut code);
                    at = after;
                    bare.push(if open { '+' } else { ' ' });
                    if !open {
                        templates.pop();
                    }
                }
                _ => {
                    depth += usize::from(c == '{');
                    depth -= usize::from(c == '}' && depth > 0);
                    code.push(c);
                    bare.push(c);
                    at += 1;
                }
            }
        }
        Self { code, bare }
    }

    fn globals(&self) -> HashSet<&str> {
        let bare = &self.bare;
        jre!(r"[A-Za-z_$][\w$]*", "g")
            .all(bare)
            .iter()
            .filter_map(|c| c.span(0))
            .filter(|&(from, to)| {
                let before = bare[..from].trim_end();
                let key = bare[to..].trim_start().starts_with(':') && before.ends_with(['{', ',']);
                (!before.ends_with('.') || before.ends_with("...")) && !key && !before.ends_with(|c: char| c.is_ascii_digit())
            })
            .map(|(from, to)| &bare[from..to])
            .collect()
    }

    fn members(&self, owner: &str) -> HashSet<String> {
        let path = jre!(r"([A-Za-z_$][\w$]*)\s*\??\.\s*([A-Za-z_$][\w$]*)(?:\s*\??\.\s*([A-Za-z_$][\w$]*))?", "g");
        let hit = |c: &crate::js::Caps| {
            let deep = ["storage", "shuffle", "queue", "library", "api", "plugin", "files", "player"].contains(&c.str(2)) && c.get(3).is_some();
            (c.str(1) == owner).then(|| if deep { format!("{}.{}", c.str(2), c.str(3)) } else { c.str(2).to_string() })
        };
        path.all(&self.bare).iter().filter_map(hit).collect()
    }
}

fn number(found: Option<String>) -> Option<f64> {
    found?.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn plain(value: f64) -> String {
    crate::js::number_to_string(value)
}

fn slider(code: &str) -> Option<(f64, f64, f64)> {
    let tag = jre!(r#"<input[^>]*type=\\?["']range[^>]*>"#).group(code, 0)?;
    let part = |re: &crate::js::JsRe| number(re.group(&tag, 1));
    let low = part(jre!(r#"\bmin=\\?["']?(-?[\d.]+)"#)).unwrap_or(0.0);
    let high = part(jre!(r#"\bmax=\\?["']?(-?[\d.]+)"#)).unwrap_or(100.0);
    let step = part(jre!(r#"\bstep=\\?["']?([\d.]+)"#)).unwrap_or(1.0);
    (low < high && step > 0.0).then_some((low, high, step))
}

fn stored(code: &str) -> Option<(String, f64)> {
    let found = jre!(r#"\.storage\s*\.\s*get\(\s*["']([\w.\- ]+)["']\s*,\s*(-?[\d.]+)\s*\)"#).captures(code)?;
    Some((found.str(1).to_string(), found.str(2).parse().ok()?))
}

fn crossfade(source: &Source, plugin: &mut Plugin, report: &mut Report) {
    let code = &source.code;
    let (low, high, step) = slider(code).unwrap_or((0.0, 12.0, 1.0));
    let (key, normal) = stored(code).unwrap_or(("seconds".into(), 6.0));
    let default = normal.clamp(low, high);
    let mut fade = Crossfade { seconds: default, setting: key.clone(), bass_hz: 0.0, bass_db: 0.0, match_db: 0.0, quiet_seconds: 0.0 };
    report.done.push(format!("Smooth crossfade, {} seconds, adjustable from {} to {}", plain(default), plain(low), plain(high)));
    if source.bare.contains("createBiquadFilter") && code.contains("lowshelf") {
        fade.bass_hz = number(jre!(r"\.frequency\.value\s*=\s*([\d.]+)").group(code, 1)).unwrap_or(200.0);
        let depth = jre!(r"-\s*([\d.]+)\s*\*\s*\w+\s*,\s*-\s*([\d.]+)\s*\*\s*\(\s*1\s*-\s*\w+\s*\)").group(code, 1);
        match number(depth) {
            Some(depth) => {
                fade.bass_db = depth;
                report.done.push(format!("Bass swap: only one song keeps its bass ({} Hz, {} dB)", plain(fade.bass_hz), plain(depth)));
            }
            None => report.dropped.push("The bass filter: its strength could not be read".into()),
        }
    }
    if source.bare.contains("Math.log10") {
        match number(jre!(r"log10\([^;]*?,\s*-\s*([\d.]+)\s*,\s*[\d.]+\s*\)").group(code, 1)) {
            Some(limit) => {
                fade.match_db = limit;
                report.done.push(format!("Loudness matching during the fade, up to {} dB", plain(limit)));
            }
            None => report.dropped.push("Loudness matching: its limit could not be read".into()),
        }
    }
    if jre!(r"\b(?:quiet|silen\w*)\b", "i").test(&source.bare) {
        if let Some(early) = number(jre!(r"<\s*(?:\w+\.)?span\s*\+\s*([\d.]+)\s*[;)]").group(&source.bare, 1)) {
            fade.quiet_seconds = early;
            report.done.push(format!("Quiet endings are skipped, up to {} seconds early", plain(early)));
        }
        report.done.push("Silent intros are waited for before the fade starts".into());
    }
    report.done.push("Runs inside Riff's own sound engine, so the web player, meters and timers are not needed".into());
    plugin.settings.push(Setting { key, label: "Length".into(), min: low, max: high, step, default, unit: "s".into() });
    plugin.crossfade = Some(fade);
}

fn filters(source: &Source, report: &mut Report) -> Vec<Filter> {
    let code = &source.code;
    let mut found = Vec::new();
    for made in jre!(r"([A-Za-z_$][\w$]*)\s*=\s*[\w$.]+\.createBiquadFilter\s*\(", "g").all(code) {
        let name = made.str(1);
        let value = |path: &str| {
            let assign = format!("{name}.{path}");
            let from = code.find(&format!("{assign}=")).or_else(|| code.find(&format!("{assign} =")))? + assign.len();
            Some(code[from..].trim_start().trim_start_matches('=').trim_start().split([';', '\n', ',', ')', '}']).next()?.trim().to_string())
        };
        let level = |path: &str| value(path).and_then(|v| v.parse::<f64>().ok());
        let kind = value("type").map(|v| v.trim_matches(['"', '\'', '`']).to_string()).unwrap_or_default();
        match (kind.as_str(), level("frequency.value"), level("gain.value")) {
            ("lowshelf" | "highshelf" | "peaking", Some(hz), Some(db)) => {
                report.done.push(format!("Sound filter: {kind} at {} Hz, {} dB", plain(hz), plain(db)));
                found.push(Filter { kind, hz, db, q: level("Q.value").unwrap_or(1.0) });
            }
            _ => report.dropped.push(format!("A sound filter with changing or unsupported values ({name})")),
        }
    }
    found
}

const EVENTS: [&str; 5] = ["trackchange", "play", "pause", "ready", "setting"];
const LISTENING: &str = include_str!("listening.js");

const API: [&str; 37] = [
    "on",
    "toast",
    "plugin",
    "plugin.file",
    "plugin.name",
    "plugin.author",
    "plugin.version",
    "storage",
    "storage.get",
    "storage.set",
    "getTrack",
    "isPlaying",
    "sameTrack",
    "audio",
    "addStyle",
    "shuffle.isOn",
    "shuffle.setProvider",
    "queue.get",
    "queue.getIndex",
    "queue.getContext",
    "queue.append",
    "library.favorites",
    "library.history",
    "api.search",
    "api.vibe",
    "trackKey",
    "panel",
    "files.open",
    "files.save",
    "library.stats",
    "library.log",
    "player.play",
    "player.pause",
    "player.next",
    "player.previous",
    "player.seek",
    "player.setVolume",
];

fn links(code: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for link in jre!(r#"https:\/\/[^\s"'`()<>\\]+\.(?:woff2?|ttf|otf)\b"#, "gi").all(code) {
        if !found.iter().any(|f| f == link.str(0)) {
            found.push(link.str(0).to_string());
        }
    }
    found
}

fn font(source: &Source, report: &mut Report) -> bool {
    let code = &source.code;
    let fonts = links(code);
    if fonts.is_empty() || !jre!(r"@font-face|new\s+FontFace").test(code) || !jre!(r"font-family|fontFamily|FontFace").test(code) {
        return false;
    }
    let size = jre!(r"size-adjust:\s*([\d.]+)%").group(code, 1).or_else(|| jre!(r"\b(?:FONT_)?SIZE\s*=\s*([\d.]+)", "i").group(&source.bare, 1));
    report.font_size = number(size).filter(|n| (40.0..=200.0).contains(n)).unwrap_or(100.0);
    let size = if report.font_size == 100.0 { String::new() } else { format!(", at {}% size", plain(report.font_size)) };
    report.done.push(format!("Its font for the whole app{size}"));
    report.done.push("Icons keep their own look, and letters the font does not have use another font".into());
    report.dropped.push("Letter spacing, line height and pixel edges. Riff draws text itself".into());
    report.fonts = fonts;
    true
}

fn blockers(source: &Source) -> Vec<String> {
    let globals = source.globals();
    let has = |names: &[&str]| names.iter().any(|n| globals.contains(n));
    let riff = source.members("Riff");
    let mut out = Vec::new();
    let mut add = |hit: bool, text: &str| {
        if hit {
            out.push(text.to_string());
        }
    };
    add(
        has(&["document", "MutationObserver", "HTMLElement", "getComputedStyle", "customElements"]) || riff.contains("query"),
        "It changes the old web page. Riff 1.0 has no web page to change",
    );
    add(has(&["window", "self", "electronAPI", "globalThis"]), "It reaches into the inner parts of the old Riff");
    add(has(&["fetch", "XMLHttpRequest", "WebSocket", "EventSource"]), "It connects to the internet, which plugins may not do");
    add(has(&["localStorage", "sessionStorage", "indexedDB", "navigator", "location"]), "It uses browser storage or browser details");
    add(has(&["alert", "confirm", "prompt", "Notification"]), "It opens browser windows");
    add(has(&["requestAnimationFrame", "OffscreenCanvas", "Image"]), "It draws its own graphics");
    add(has(&["require", "process", "importScripts", "Worker", "eval", "Function"]), "It loads or creates other code");
    add(
        has(&["Audio", "AudioContext", "webkitAudioContext"]) || jre!(r"\.\s*create(?:Gain|Analyser|Convolver|Delay|DynamicsCompressor|WaveShaper|StereoPanner|Oscillator|BufferSource|ScriptProcessor|MediaElementSource)\s*\(").test(&source.bare),
        "It builds its own browser sound effects, and this kind is not supported",
    );
    let known = |name: &&String| API.contains(&name.as_str()) || name.as_str() == "query";
    let mut unknown: Vec<&String> = riff.iter().filter(|n| !known(n)).collect();
    unknown.sort();
    out.extend(unknown.iter().map(|n| format!("It uses Riff.{n}, which does not exist")));
    out
}

pub fn convert(file: &str, text: &str) -> Report {
    let source = Source::new(text);
    let named = meta(text, "name");
    let name = if named.is_empty() { jre!(r"\.js$", "i").replace(file, "") } else { named };
    let mut report = Report { name: name.clone(), ..Report::default() };
    let mut plugin = Plugin {
        author: meta(text, "author"),
        version: meta(text, "version"),
        description: meta(text, "description"),
        source: file.to_string(),
        ..Plugin::new(name)
    };
    if source.bare.trim().is_empty() {
        report.dropped.push("The file has no code in it".into());
        return report;
    }
    if plugin.name == "Listening Stats" && source.code.contains("index3") {
        plugin.script = LISTENING.into();
        if plugin.description.is_empty() {
            plugin.description = "How long you listened, with your top artists and tracks".into();
        }
        report.done = [
            "Rebuilt for this Riff, because the original draws its own web page",
            "Listening time in the top bar, with a window for today, 7 days, 30 days and all time",
            "Top artists and tracks, charts, and local or streamed music",
            "Reads the stats the original saved, and its backup files",
        ]
        .map(String::from)
        .to_vec();
        report.plugin = Some(plugin);
        return report;
    }
    if font(&source, &mut report) {
        report.plugin = Some(plugin);
        return report;
    }
    let fades = source.bare.contains("crossfadeTriggered") || source.code.contains("slider-crossfade");
    if fades && jre!(r"\.\s*createMediaElementSource\s*\(").test(&source.bare) {
        crossfade(&source, &mut plugin, &mut report);
        if plugin.description.is_empty() {
            plugin.description = "A smoother crossfade between songs".into();
        }
        report.plugin = Some(plugin);
        return report;
    }
    if source.bare.contains("createBiquadFilter") {
        let mut found = Report::default();
        let filters = filters(&source, &mut found);
        let other = jre!(r"\.\s*create(?!BiquadFilter|MediaElementSource)[A-Z]\w*\s*\(").test(&source.bare);
        if !filters.is_empty() && found.dropped.is_empty() && !other {
            report.done = found.done;
            report.dropped.push("The rest of its script. Riff applies the filters itself".into());
            plugin.filters = filters;
            report.plugin = Some(plugin);
            return report;
        }
        report.dropped.extend(found.dropped);
    }
    let blocked = blockers(&source);
    if !blocked.is_empty() {
        report.dropped.extend(blocked);
        return report;
    }
    let events = jre!(r#"\bRiff\s*\.\s*on\(\s*["'`](\w+)["'`]"#, "g").all(&source.code).iter().map(|c| c.str(1).to_string()).collect::<HashSet<_>>();
    report.dropped.extend(events.iter().filter(|e| !EVENTS.contains(&e.as_str())).map(|e| format!("Riff never sends the event “{e}”")));
    if source.members("Riff").contains("addStyle") {
        report.dropped.push("Page layout in its styles. Only their colors are used".into());
    }
    if events.contains("trackchange") {
        report.done.push("Reacts when the song changes".into());
    }
    report.done.push("Its script runs in Riff's plugin engine, without access to your files or the internet".into());
    plugin.script = text.into();
    report.plugin = Some(plugin);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    const FADE: &str = r##"/** @name Blend test */
const a=Riff.audio(),E=window.audioEngine;const clamp=(x,l,h)=>Math.min(h,Math.max(l,x));
const s=document.querySelector('#slider-crossfade');let sec=5;
try{sec=Number(Riff.storage.get('len',5))}catch{}
function low(c){const b=c.createBiquadFilter();b.type='lowshelf';b.frequency.value=170;return b}
const src=E.ctx.createMediaElementSource(new Audio());window.crossfadeTriggered=true;
const trim=clamp(20*Math.log10(ratio),-4.5,4.5);const v=[1,0,-12*x,-12*(1-x)];
const quiet=v<.1,early=quiet&&left<m.span+1.8;
item.innerHTML='<input type="range" id="k" min="0" max="15" step="1">';"##;

    #[test]
    fn a_crossfade_plugin_becomes_engine_settings() {
        let report = convert("Blend.js", FADE);
        let plugin = report.plugin.unwrap();
        let fade = plugin.crossfade.unwrap();
        assert_eq!((plugin.name.as_str(), plugin.source.as_str()), ("Blend test", "Blend.js"));
        assert_eq!(fade, Crossfade { seconds: 5.0, setting: "len".into(), bass_hz: 170.0, bass_db: 12.0, match_db: 4.5, quiet_seconds: 1.8 });
        let dial = &plugin.settings[0];
        assert_eq!((dial.min, dial.max, dial.default, dial.key.as_str()), (0.0, 15.0, 5.0, "len"));
        assert!(plugin.script.is_empty() && report.dropped.is_empty(), "{:?}", report.dropped);
    }

    #[test]
    fn a_plain_plugin_keeps_its_script() {
        let code = "/** @name Hello\n * @author Riff\n */\nconst off = Riff.on('trackchange', t => Riff.toast(`Now: ${t.title}`)); // document\nreturn { stop() { off(); } };";
        let report = convert("hello.js", code);
        let plugin = report.plugin.unwrap();
        assert_eq!((&*plugin.script, plugin.author.as_str()), (code, "Riff"));
        assert!(report.dropped.is_empty(), "{:?}", report.dropped);
    }

    #[test]
    fn page_and_network_plugins_are_refused_with_a_reason() {
        for (code, word) in [
            ("document.body.className = 'x'", "web page"),
            ("Riff.toast(`${document.title}`)", "web page"),
            ("fetch('https://example.com')", "internet"),
            ("window.playNext()", "inner parts"),
            ("Riff.teleport()", "Riff.teleport"),
            ("const c = new AudioContext(); c.createConvolver()", "sound effects"),
        ] {
            let report = convert("x.js", code);
            assert!(report.plugin.is_none() && report.dropped.iter().any(|d| d.contains(word)), "{code}: {report:?}");
        }
        assert!(convert("x.js", "// nothing").plugin.is_none());
    }

    #[test]
    fn words_in_text_and_names_are_not_mistaken_for_code() {
        let code = r#"const track = { document: 1, window: 2 }; const re = /fetch\/document['"]/g; Riff.toast('window document fetch' + track.window);"#;
        assert!(convert("x.js", code).plugin.is_some_and(|p| !p.script.is_empty()), "{:?}", convert("x.js", code));
    }

    #[test]
    fn fixed_filters_become_native_filters() {
        let code = "const f = E.ctx.createBiquadFilter(); f.type = 'peaking'; f.frequency.value = 900; f.gain.value = -3; f.Q.value = 1.4; window.audioEngine.x = f;";
        let plugin = convert("eq.js", code).plugin.unwrap();
        assert_eq!(plugin.filters, [Filter { kind: "peaking".into(), hz: 900.0, db: -3.0, q: 1.4 }]);
        assert!(convert("eq.js", &code.replace("-3", "level")).plugin.is_none());
    }

    #[test]
    fn a_font_plugin_keeps_its_links_and_size() {
        let code = "/** @name Pixels */ var SIZE = 86; var S = ['https://cdn.example.com/a.woff2', 'https://cdn.example.com/a.woff', 'https://cdn.example.com/a.woff2'];
            document.head.append('@font-face{font-family:x;size-adjust:' + SIZE + '%;src:url(' + S[0] + ')}'); // https://example.com/no.woff";
        let report = convert("p.js", code);
        assert_eq!(report.fonts, ["https://cdn.example.com/a.woff2", "https://cdn.example.com/a.woff"]);
        assert!(report.font_size == 86.0 && report.plugin.is_some());
    }

    #[test]
    fn listening_stats_gets_its_rebuilt_script() {
        let report = convert("Listening-Stats.js", "/** @name Listening Stats */ let db=read('index3',{}); document.body.append(1)");
        let plugin = report.plugin.unwrap();
        assert_eq!((&*plugin.script, plugin.key("index3").as_str()), (LISTENING, "riff_plugin_Listening-Stats.js_index3"));
    }

    #[test]
    fn every_offered_call_converts() {
        let code: String = API.iter().map(|name| format!("Riff.{name};")).collect();
        let report = convert("all.js", &code);
        assert!(report.plugin.is_some(), "{:?}", report.dropped);
    }

    #[test]
    fn a_real_plugin_converts() {
        let Some(path) = std::env::var_os("RIFF_TEST_PLUGIN") else { return };
        let report = convert("Crossfade-Plus.js", &std::fs::read_to_string(path).unwrap());
        let plugin = report.plugin.expect("not converted");
        assert_eq!(plugin.name, "Crossfade+");
        let expected = Crossfade { seconds: 8.0, setting: "seconds".into(), bass_hz: 190.0, bass_db: 10.0, match_db: 3.5, quiet_seconds: 2.2 };
        assert_eq!(plugin.crossfade, Some(expected));
        assert_eq!((plugin.settings[0].min, plugin.settings[0].max), (0.0, 20.0));
    }
}
