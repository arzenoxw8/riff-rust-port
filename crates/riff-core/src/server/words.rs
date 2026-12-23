use crate::jre;
use crate::js::{self, Js};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub words: Vec<Word>,
}

pub struct Token {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub space_after: bool,
}

#[derive(Clone, Debug)]
pub struct Timed {
    pub provider: String,
    pub lines: Vec<Line>,
}

impl Timed {
    pub fn new(provider: &str, lines: Vec<Line>) -> Option<Self> {
        (lines.len() >= 3).then(|| Self { provider: provider.into(), lines })
    }

    pub fn to_json(&self) -> Value {
        let word = |w: &Word| json!({ "text": w.text, "start": js::num(w.start), "end": js::num(w.end) });
        self.lines
            .iter()
            .map(|l| {
                json!({
                    "start": js::num(l.start),
                    "end": js::num(l.end),
                    "text": l.text,
                    "words": l.words.iter().map(word).collect::<Vec<_>>()
                })
            })
            .collect()
    }
}

pub fn join(words: &[Word]) -> String {
    js::trim(&words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).to_string()
}

pub fn line(start: f64, end: f64, words: Vec<Word>) -> Option<Line> {
    let text = join(&words);
    (!text.is_empty()).then_some(Line { start, end, text, words })
}

pub fn merge(tokens: Vec<Token>) -> Vec<Word> {
    let cjk = jre!(r"[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]");
    let mut words: Vec<Word> = Vec::new();
    let mut current: Option<Word> = None;
    for token in tokens {
        let trimmed = js::trim(&token.text);
        if trimmed.is_empty() {
            words.extend(current.take());
            continue;
        }
        let end = if token.end.is_nan() || token.end == 0.0 { token.start + 0.25 } else { token.end };
        let end = end.max(token.start + 0.05);
        let is_cjk = cjk.test(trimmed);
        let leading = token.text.starts_with(js::is_space);
        if leading || is_cjk || current.as_ref().is_some_and(|c| cjk.test(&c.text)) {
            words.extend(current.take());
        }
        match &mut current {
            Some(word) => {
                word.text.push_str(trimmed);
                word.end = word.end.max(end);
            }
            None => current = Some(Word { text: trimmed.into(), start: token.start, end }),
        }
        if token.space_after || token.text.ends_with(js::is_space) || is_cjk {
            words.extend(current.take());
        }
    }
    words.extend(current);
    words
}

fn ms(s: &str) -> f64 {
    s.parse::<f64>().unwrap_or(0.0) / 1000.0
}

fn end_ms(start: &str, length: &str) -> f64 {
    (start.parse::<f64>().unwrap_or(0.0) + length.parse::<f64>().unwrap_or(0.0)) / 1000.0
}

fn timed_rows(text: &str) -> impl Iterator<Item = (f64, f64, String)> + '_ {
    text.lines().filter_map(|raw| {
        let c = jre!(r"^\[(\d+),(\d+)\](.*)$").captures(js::trim(raw))?;
        Some((ms(c.str(1)), ms(c.str(2)), c.str(3).to_string()))
    })
}

fn yrc_words(rest: &str) -> Vec<Word> {
    let cjk = jre!(r"[\u4e00-\u9fa5\u3040-\u30ff]");
    let mut words: Vec<Word> = Vec::new();
    let mut current: Option<Word> = None;
    let flush = |current: &mut Option<Word>, words: &mut Vec<Word>| {
        if let Some(mut w) = current.take() {
            w.text = js::trim(&w.text).to_string();
            if !w.text.is_empty() {
                words.push(w);
            }
        }
    };
    for c in jre!(r"\((\d+),(\d+)(?:,\d+)?\)([^\(]*)", "g").all(rest) {
        let (start, end, raw) = (ms(c.str(1)), end_ms(c.str(1), c.str(2)), c.str(3));
        let is_cjk = cjk.test(raw);
        if is_cjk || current.as_ref().is_some_and(|w| cjk.test(&w.text)) {
            flush(&mut current, &mut words);
        }
        match &mut current {
            Some(w) => {
                w.text.push_str(raw);
                w.end = w.end.max(end);
            }
            None => current = Some(Word { text: raw.into(), start, end }),
        }
        if is_cjk || raw.contains(js::is_space) {
            flush(&mut current, &mut words);
        }
    }
    flush(&mut current, &mut words);
    words
}

pub fn parse_yrc(text: &str) -> Vec<Line> {
    text.lines()
        .filter_map(|raw| {
            let c = jre!(r"^\[(\d+),(\d+)\](.*)$").captures(js::trim(raw))?;
            line(ms(c.str(1)), end_ms(c.str(1), c.str(2)), yrc_words(c.str(3)))
        })
        .filter(|l| !["作词", "作曲", "制作人"].iter().any(|p| l.text.starts_with(p)))
        .collect()
}

pub fn parse_qrc(text: &str) -> Vec<Line> {
    timed_rows(text)
        .filter_map(|(start, length, rest)| {
            let tokens = jre!(r"([^\(\r\n]+?)\((\d+),(\d+)\)", "g").all(&rest).into_iter().map(|c| {
                let at = ms(c.str(2));
                Token { text: c.str(1).into(), start: at, end: at + ms(c.str(3)).max(0.05), space_after: false }
            });
            line(start, start + length.max(0.1), merge(tokens.collect()))
        })
        .collect()
}

pub fn parse_krc(text: &str) -> Vec<Line> {
    timed_rows(text)
        .filter_map(|(start, length, rest)| {
            let tokens = jre!(r"<(\d+),(\d+),\d+>([^<]*)", "g").all(&rest).into_iter().map(|c| {
                let at = start + ms(c.str(1));
                Token { text: c.str(3).into(), start: at, end: at + ms(c.str(2)).max(0.05), space_after: false }
            });
            line(start, start + length.max(0.1), merge(tokens.collect()))
        })
        .collect()
}

fn xml_text(s: &str) -> String {
    let mut out = jre!(r"<[^>]+>").replace_all(s, "");
    for (from, to) in [("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'")] {
        out = out.replace(from, to);
    }
    let char_of = |n: Option<u32>| n.and_then(char::from_u32).map(String::from).unwrap_or_default();
    out = jre!(r"&#x([0-9a-f]+);", "gi").replace_all_with(&out, |c| char_of(u32::from_str_radix(c.str(1), 16).ok()));
    jre!(r"&#(\d+);").replace_all_with(&out, |c| char_of(c.str(1).parse().ok()))
}

fn ttml_time(raw: &str) -> Option<f64> {
    let s = js::trim(raw).to_ascii_lowercase();
    if let Some(n) = s.strip_suffix("ms") {
        return n.parse::<f64>().ok().map(|n| n / 1000.0);
    }
    if let Some(n) = s.strip_suffix('s') {
        return n.parse().ok();
    }
    s.split(':').try_fold(0.0, |total, part| js::parse_float(part).map(|n| total * 60.0 + n))
}

fn close_of(text: &str, from: usize, open: &str, close: &str) -> Option<(usize, usize)> {
    let mut depth = 1;
    let mut at = from;
    loop {
        let end = at + text[at..].find(close)?;
        match text[at..end].find(open) {
            Some(next) => {
                depth += 1;
                at += next + open.len();
            }
            None => {
                depth -= 1;
                at = end + close.len();
                if depth == 0 {
                    return Some((end, at));
                }
            }
        }
    }
}

fn without_roles(xml: &str) -> String {
    let re = jre!(r#"<span\b[^>]*\bttm:role=["']x-(?:translation|roman|bg)["'][^>]*>"#, "i");
    let mut out = xml.to_string();
    for _ in 0..500 {
        let Some((from, to, _)) = re.find(&out) else { break };
        let end = close_of(&out, to, "<span", "</span>").map_or(out.len(), |c| c.1);
        out.replace_range(from..end, "");
    }
    out
}

pub fn parse_ttml(xml: &str) -> Vec<Line> {
    let clean = jre!(r"<br\s*\/?>", "gi").replace_all(&without_roles(xml), " ");
    let begin = |attrs: &str| jre!(r#"\bbegin\s*=\s*["']([^"']+)["']"#, "i").group(attrs, 1).and_then(|t| ttml_time(&t));
    let finish = |attrs: &str| jre!(r#"\bend\s*=\s*["']([^"']+)["']"#, "i").group(attrs, 1).and_then(|t| ttml_time(&t));
    let mut lines = Vec::new();
    for p in jre!(r"<p\b([^>]*)>([\s\S]*?)<\/p>", "gi").all(&clean) {
        let inner = p.str(2);
        let mut tokens: Vec<Token> = Vec::new();
        let mut last = 0;
        for span in jre!(r"<span\b([^>]*)>([\s\S]*?)<\/span>", "gi").all(inner) {
            let Some((from, to)) = span.span(0) else { continue };
            let gap = jre!(r"<[^>]+>").replace_all(&inner[last..from], "");
            last = to;
            if jre!("x-(?:translation|roman|bg)", "i").test(span.str(1)) {
                continue;
            }
            if let Some(previous) = tokens.last_mut().filter(|_| gap.contains(js::is_space)) {
                previous.space_after = true;
            }
            let text = xml_text(span.str(2));
            if let Some(start) = begin(span.str(1)).filter(|_| !text.is_empty()) {
                let end = finish(span.str(1)).filter(|e| *e > start).unwrap_or(start + 0.25);
                tokens.push(Token { text, start, end, space_after: false });
            }
        }
        let words = merge(tokens);
        if let (Some(first), Some(tail)) = (words.first(), words.last()) {
            let start = begin(p.str(1)).map_or(first.start, |b| b.min(first.start));
            let end = tail.end.max(first.start + 0.05);
            lines.extend(line(start, end, words));
        }
    }
    if lines.len() >= 3 { lines } else { vec![] }
}

fn stamp(seconds: f64) -> String {
    let safe = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
    let minutes = (safe / 60.0).floor();
    let rest = safe - minutes * 60.0;
    let whole = rest.floor();
    let hundredths = js::math_round((rest - whole) * 100.0).min(99.0);
    format!("{minutes:02.0}:{whole:02.0}.{hundredths:02.0}")
}

pub fn to_lrc(lines: &[Line]) -> String {
    let rows = lines.iter().map(|l| {
        let words = l.words.iter().map(|w| {
            let end = if w.end > w.start { w.end.max(w.start + 0.05) } else { w.start + 0.25 };
            format!("<{}>{}<{}>", stamp(w.start), w.text, stamp(end))
        });
        let body = if l.words.is_empty() { l.text.clone() } else { words.collect::<Vec<_>>().join(" ") };
        format!("[{}]{body}", stamp(l.start))
    });
    rows.collect::<Vec<_>>().join("\n")
}

pub fn from_syllables(lyrics: &Value) -> Vec<Line> {
    let sec = |v: &Value| v.number() / 1000.0;
    let mut out = Vec::new();
    for item in lyrics.items() {
        let start = sec(item.at("time"));
        if start.is_nan() {
            continue;
        }
        let length = sec(item.at("duration"));
        let end = start + if length > 0.0 { length } else { 3.0 };
        let parts: Vec<&Value> = item
            .at("syllabus")
            .items()
            .iter()
            .filter(|s| !s.at("isBackground").truthy() && s.at("text").is_string())
            .collect();
        let tokens = parts.iter().enumerate().map(|(i, s)| {
            let at = Some(sec(s.at("time"))).filter(|t| !t.is_nan()).unwrap_or(start);
            let next = parts.get(i + 1).map(|n| sec(n.at("time"))).filter(|n| *n > at);
            let fallback = next.unwrap_or(if end > at { end } else { at + 0.4 });
            let length = sec(s.at("duration"));
            Token {
                text: s.at("text").text().into(),
                start: at,
                end: if length > 0.0 { at + length } else { fallback },
                space_after: false,
            }
        });
        let words = merge(tokens.collect());
        if let Some(tail) = words.last().map(|w| w.end) {
            out.extend(line(start, end.max(tail), words));
        }
    }
    out
}

pub fn from_richsync(rows: &Value) -> Vec<Line> {
    let mut out = Vec::new();
    for row in rows.items() {
        let (start, end) = (row.at("ts").number(), row.at("te").number());
        if start.is_nan() {
            continue;
        }
        let parts = row.at("l").items();
        let tokens = parts.iter().enumerate().filter(|(_, s)| s.at("c").is_string()).map(|(i, s)| {
            let text = s.at("c").text();
            let at = start + s.at("o").number_or_zero();
            let stop = match parts.get(i + 1) {
                Some(next) => start + next.at("o").number_or_zero(),
                None => {
                    let tail = if end > at { end - at } else { 0.35 };
                    let longest = (js::len(js::trim(text)) as f64 * 0.22).min(2.2).max(0.45);
                    at + if tail > 2.2 { longest } else { tail }
                }
            };
            Token { text: text.into(), start: at, end: stop.max(at + 0.05), space_after: false }
        });
        let words = merge(tokens.collect());
        if let Some(tail) = words.last().map(|w| w.end) {
            let end = if end > 0.0 { end } else { start + 0.5 };
            out.extend(line(start, end.max(tail), words));
        }
    }
    out
}

pub fn genius_page(html: &str) -> String {
    let marker = "data-lyrics-container=\"true\"";
    let mut blocks: Vec<&str> = Vec::new();
    let mut pos = 0;
    while let Some(found) = html[pos..].find(marker) {
        let Some(open) = html[pos + found..].find('>') else { break };
        let start = pos + found + open + 1;
        let Some((end, after)) = close_of(html, start, "<div", "</div>") else { break };
        blocks.push(&html[start..end]);
        pos = after;
    }
    let text = blocks.join("\n");
    let text = jre!(r#"<div[^>]*data-exclude-from-selection="true"[^>]*>[\s\S]*?<\/div>"#, "gi").replace_all(&text, "");
    let text = jre!(r"<br\s*\/?>", "gi").replace_all(&text, "\n");
    let text = xml_text(&text).replace("&nbsp;", " ");
    let text = jre!(r"\[(?!(?:instrumental|music|intro|outro|solo)\b)[^\]]*\]", "gi").replace_all(&text, "");
    let keep = |l: &&str| {
        !l.is_empty()
            && !jre!(r"Read More|\b(?:Contributors|Translations|Romanization)\b|^\d*\s*Contributors|(?:Lyrics|Текст песни)\s*$|^You might also like$|^\d*\s*Embed$", "i").test(l)
            && !(js::len(l) > 40 && jre!(r"\b(?:Lyrics|Текст песни)\b", "i").test(l))
    };
    let lines: Vec<&str> = text.split('\n').map(js::trim).filter(keep).collect();
    let joined = lines.join("\n");
    let clean = jre!(r"^[^\n]*\b(?:Lyrics|Текст песни)\b[^\n]*\n+", "i").replace(js::trim(&joined), "");
    let lines: Vec<&str> = js::trim(&clean).split('\n').collect();
    let (first, second) = lines.split_at(lines.len() / 2);
    let whole = if lines.len() >= 8 && first == second { first } else { &lines };
    js::trim(&whole.join("\n")).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let krc = "[1000,2000]<0,500,0>Hel<500,500,0>lo <1000,500,0>you";
        let lines = parse_krc(krc);
        assert_eq!(lines[0].text, "Hello you");
        assert_eq!(to_lrc(&lines), "[00:01.00]<00:01.00>Hello<00:02.00> <00:02.00>you<00:02.50>");
        assert_eq!(parse_qrc("[1000,2000]Hi (1000,200)all(1200,300)")[0].text, "Hi all");
        assert_eq!(parse_yrc("[0,900](0,300,0)One (300,300,0)two\n[0,1](0,1,0)作词 x").len(), 1);
    }

    #[test]
    fn ttml() {
        let row = r#"<p begin="1.0" end="3s"><span begin="1.0" end="1.5">Hey</span> <span begin="1.5" end="2">you</span><span ttm:role="x-bg"><span begin="2" end="3">ooh</span></span></p>"#;
        let lines = parse_ttml(&row.repeat(3));
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "Hey you");
        assert_eq!(ttml_time("1:02.5"), Some(62.5));
        assert_eq!(ttml_time("250ms"), Some(0.25));
    }

    #[test]
    fn genius() {
        let html = r#"<div data-lyrics-container="true"><div data-exclude-from-selection="true">x Lyrics</div>[Verse 1]<br/>One &amp; two<br>Three</div>"#;
        assert_eq!(genius_page(html), "One & two\nThree");
    }
}
