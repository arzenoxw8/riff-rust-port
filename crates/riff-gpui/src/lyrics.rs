use crate::net;
use crate::player::Said;
use crate::store::Store;
use crate::motion::{beat, smooth};
use crate::theme::theme;
use crate::track::Song;
use crate::ui::{Core, core};
use crate::widgets::{Aim, note, spinner};
use gpui::{
    App, Bounds, ClickEvent, ContentMask, Context, Div, Font, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render, ScrollDelta,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, TextAlign, TextRun, Window, canvas, div, fill, point,
    prelude::FluentBuilder, px,
};
use std::time::{Duration, Instant};

const LEADING: f32 = 1.24;
const TURN: f32 = 0.42;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub at: f64,
    pub text: String,
    pub words: Vec<(f64, usize)>,
}

fn stamp(text: &str) -> Option<f64> {
    let (minutes, seconds) = text.split_once(':')?;
    let (minutes, seconds): (f64, f64) = (minutes.trim().parse().ok()?, seconds.trim().replace(':', ".").parse().ok()?);
    Some(minutes * 60.0 + seconds)
}

pub fn parse(source: &str) -> (Vec<Line>, bool) {
    let mut lines = Vec::new();
    let mut plain = Vec::new();
    for raw in source.lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();
        while let Some((inside, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            match stamp(inside) {
                Some(at) => times.push(at),
                None if inside.contains(':') => {}
                None => break,
            }
            rest = after.trim_start();
        }
        let (mut text, mut words) = (String::new(), Vec::new());
        while let Some(open) = rest.find('<') {
            let Some((inside, after)) = rest[open + 1..].split_once('>') else { break };
            let Some(at) = stamp(inside) else { break };
            text.push_str(&rest[..open]);
            words.push((at, text.len()));
            rest = after;
        }
        text.push_str(rest);
        let lead = text.len() - text.trim_start().len();
        let text = text.trim().to_string();
        for (_, at) in &mut words {
            *at = at.saturating_sub(lead).min(text.len());
        }
        if times.is_empty() {
            if !raw.trim_start().starts_with('[') {
                plain.push(text);
            }
        } else {
            lines.extend(times.into_iter().map(|at| Line { at, text: text.clone(), words: words.clone() }));
        }
    }
    if lines.is_empty() {
        while plain.last().is_some_and(String::is_empty) {
            plain.pop();
        }
        return (plain.into_iter().map(|text| Line { at: 0.0, text, words: Vec::new() }).collect(), false);
    }
    lines.sort_by(|a, b| a.at.total_cmp(&b.at));
    (lines, true)
}

pub fn active(lines: &[Line], at: f64) -> Option<usize> {
    lines.partition_point(|l| l.at <= at).checked_sub(1)
}

pub fn reach(line: &Line, next: f64, at: f64) -> f32 {
    let (long, count) = (line.text.len() as f32, line.text.chars().count() as f64);
    if at < line.at {
        return 0.0;
    }
    let between = |(from, start): (f64, f32), (to, end): (f64, f32)| start + (end - start) * (((at - from) / (to - from).max(0.01)) as f32).clamp(0.0, 1.0);
    if line.words.is_empty() {
        let end = line.at + ((next - line.at) * 0.92).min(count * 0.13 + 0.6);
        return between((line.at, 0.0), (end, long));
    }
    let turn = line.words.partition_point(|(from, _)| *from <= at);
    if turn == 0 {
        return 0.0;
    }
    let (from, start) = line.words[turn - 1];
    let left = line.text.get(start..).map_or(0, |t| t.chars().count()) as f64;
    let (to, end) = line.words.get(turn).copied().unwrap_or((next.min(from + left * 0.13 + 0.25), line.text.len()));
    between((from, start as f32), (to, end as f32))
}

fn with_breaks(lines: Vec<Line>) -> Vec<Line> {
    let pause = |at: f64| Line { at, text: String::new(), words: Vec::new() };
    let mut out: Vec<Line> = Vec::with_capacity(lines.len() + 4);
    if lines.first().is_some_and(|l| l.at > 4.0) {
        out.push(pause(0.0));
    }
    for line in lines {
        if let Some(last) = out.last().filter(|l| !l.words.is_empty()) {
            let end = last.words.last().map_or(last.at, |w| w.0) + 1.0;
            if line.at - end > 6.0 && !line.text.is_empty() {
                out.push(pause(end));
            }
        }
        out.push(line);
    }
    out
}

fn tokens(text: &str) -> Vec<(usize, usize, bool)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        if c.is_whitespace() {
            if start < at {
                out.push((start, at, true));
            } else if let Some(last) = out.last_mut() {
                last.2 = true;
            }
            start = end;
        } else if c as u32 >= 0x2E80 {
            if start < at {
                out.push((start, at, false));
            }
            out.push((at, end, false));
            start = end;
        }
    }
    if start < text.len() {
        out.push((start, text.len(), false));
    }
    out
}

struct Word {
    text: SharedString,
    from: usize,
    to: usize,
    x: f32,
    row: usize,
    width: f32,
}

struct Placed {
    top: f32,
    height: f32,
    words: Vec<Word>,
    other: Vec<Word>,
    rows: usize,
}

#[derive(Default)]
struct Sheet {
    width: f32,
    font: SharedString,
    lines: Vec<Placed>,
}

fn wrap(text: &str, room: f32, space: f32, middle: bool, measure: impl Fn(SharedString) -> f32) -> (Vec<Word>, usize) {
    let (mut words, mut x, mut row) = (Vec::<Word>::new(), 0.0, 0);
    let mut ends = vec![0.0f32];
    for (from, to, gap) in tokens(text) {
        let part = SharedString::from(text[from..to].to_string());
        let width = measure(part.clone());
        if x > 0.0 && x + width > room {
            (x, row) = (0.0, row + 1);
            ends.push(0.0);
        }
        ends[row] = x + width;
        words.push(Word { text: part, from, to, x, row, width });
        x += width + if gap { space } else { 0.0 };
    }
    if middle {
        for word in &mut words {
            word.x += ((room - ends[word.row]) * 0.5).max(0.0);
        }
    }
    (words, row + 1)
}

enum State {
    Waiting,
    Missing,
    Ready { lines: Vec<Line>, timed: bool, provider: String },
}

pub struct Lyrics {
    core: Core,
    big: bool,
    song: Option<Song>,
    state: State,
    sheet: Sheet,
    line: Option<usize>,
    was: Option<usize>,
    turned: Instant,
    drawn: Instant,
    clock: f64,
    scroll: f32,
    area: Bounds<Pixels>,
    touched: Option<Instant>,
    offset: f64,
    other: Vec<String>,
    work: Option<Task<()>>,
    wake: Option<Task<()>>,
    _watch: Vec<Subscription>,
}

fn offset_of(store: &Store, song: &Song) -> f64 {
    let all = store.parsed("riff_lyrics_offsets");
    all[song.key().as_str()].as_f64().or(all[song.id.as_ref()].as_f64()).unwrap_or(0.0)
}

fn calm(lines: &[Line], line: Option<usize>, at: f64) -> f64 {
    let next = lines.get(line.map_or(0, |l| l + 1)).map_or(at + 1.0, |l| l.at);
    let busy = line.is_some_and(|l| {
        let text = &lines[l];
        let end = lines.get(l + 1).map_or(text.at + 8.0, |n| n.at);
        if text.text.is_empty() { at < end } else { reach(text, end, at) < text.text.len() as f32 }
    });
    if busy { 0.0 } else { (next - at).clamp(0.0, 1.0) }
}

impl Lyrics {
    pub fn new(big: bool, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let watch = vec![
            cx.subscribe(&core.player, |this, _, said: &Said, cx| match said {
                Said::Song => this.load(cx),
                _ => cx.notify(),
            }),
            cx.observe(&core.player, |_, _, cx| cx.notify()),
        ];
        let mut lyrics = Self {
            core,
            big,
            song: None,
            state: State::Missing,
            sheet: Sheet::default(),
            line: None,
            was: None,
            turned: Instant::now(),
            drawn: Instant::now(),
            clock: 0.0,
            scroll: 0.0,
            area: Bounds::default(),
            touched: None,
            offset: 0.0,
            other: Vec::new(),
            work: None,
            wake: None,
            _watch: watch,
        };
        lyrics.load(cx);
        lyrics
    }

    pub fn missing(&self) -> bool {
        matches!(self.state, State::Missing)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.song = self.core.player.read(cx).current.clone();
        (self.line, self.was, self.scroll, self.touched) = (None, None, 0.0, None);
        self.sheet = Sheet::default();
        self.state = State::Missing;
        self.other.clear();
        cx.notify();
        let Some(song) = self.song.clone() else { return };
        self.state = State::Waiting;
        let store = self.core.store.read(cx);
        self.offset = offset_of(store, &song);
        let e = net::enc;
        let mut target = format!("/api/lyrics?title={}&artist={}&album={}&id={}&duration={}", e(&song.title), e(&song.artist), e(&song.album), e(&song.id), song.duration.round());
        let source = store.text("riff_lyrics_source");
        if !source.is_empty() && source != "auto" {
            target.push_str(&format!("&source={}", e(source)));
        }
        let quick = (!target.contains("&source=")).then(|| format!("{target}&source=lrclib"));
        self.work = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let early = this.clone();
            let mut early_cx = cx.clone();
            let _early = quick.map(|quick| {
                cx.spawn(async move |_| {
                    let reply = net::get(quick).await;
                    let _ = early.update(&mut early_cx, |this, cx| this.show(&reply, true, cx));
                })
            });
            let reply = net::get(target).await;
            let _ = this.update(cx, |this, cx| this.show(&reply, false, cx));
        }));
    }

    fn show(&mut self, reply: &serde_json::Value, early: bool, cx: &mut Context<Self>) {
        let (lines, timed) = parse(reply["lyrics"].as_str().or(reply["plain"].as_str()).unwrap_or(""));
        let shown = matches!(self.state, State::Ready { .. });
        if lines.is_empty() {
            if !early && !shown {
                self.state = State::Missing;
            }
        } else if !early || (!shown && timed) {
            let lines = if timed { with_breaks(lines) } else { lines };
            self.state = State::Ready { lines, timed, provider: reply["provider"].as_str().unwrap_or("").to_string() };
            (self.line, self.was, self.sheet) = (None, None, Sheet::default());
            self.other.clear();
            if !early {
                self.translate(cx);
            }
        }
        cx.notify();
    }

    fn translate(&mut self, cx: &mut Context<Self>) {
        let store = self.core.store.read(cx);
        let State::Ready { lines, .. } = &self.state else { return };
        if !store.flag("riff_lyrics_translate", false) || !self.other.is_empty() {
            return;
        }
        let to = if store.text("riff_tr_lang").is_empty() { "en" } else { store.text("riff_tr_lang") }.to_string();
        let texts: Vec<String> = lines.iter().map(|l| l.text.clone()).collect();
        let song = self.song.clone();
        cx.spawn(async move |this, cx| {
            let count = texts.len();
            let reply = net::post("/api/translate", serde_json::json!({ "texts": &texts, "targetLang": to })).await;
            let _ = this.update(cx, |this, cx| {
                let found: Vec<String> = reply["translations"].as_array().into_iter().flatten().map(|t| t.as_str().unwrap_or("").to_string()).collect();
                let same = matches!(&this.state, State::Ready { lines, .. } if lines.len() == count);
                if found.len() != count || found == texts {
                    return crate::ui::toast("No translation: the translator refused, or the song is already in that language", cx);
                }
                if same && this.song == song {
                    this.other = found;
                    this.sheet = Sheet::default();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn shift(&mut self, by: f64, cx: &mut Context<Self>) {
        let Some(song) = self.song.clone() else { return };
        self.offset = ((self.offset + by) * 10.0).round() / 10.0;
        let offset = self.offset;
        self.core.store.update(cx, |s, cx| {
            let mut all = s.parsed("riff_lyrics_offsets").as_object().cloned().unwrap_or_default();
            all.insert(song.key(), offset.into());
            s.set("riff_lyrics_offsets", serde_json::Value::Object(all), cx);
        });
        cx.notify();
    }

    pub fn controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let State::Ready { timed, provider, .. } = &self.state else { return None };
        let t = theme(cx);
        let on = self.core.store.read(cx).flag("riff_lyrics_translate", false);
        let small = |id: &'static str, text: &'static str| {
            div().id(id).flex().items_center().justify_center().size(px(26.0)).rounded_full().aim().text_size(px(15.0)).hover(|s| s.bg(t.text.opacity(0.12))).child(text)
        };
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .h(px(34.0))
            .px(px(5.0))
            .rounded_full()
            .bg(t.text.opacity(0.08))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .when(*timed, |d| {
                d.child(small("later", "−").on_click(cx.listener(|this, _, _, cx| this.shift(-0.1, cx))))
                    .child(div().text_color(t.text.opacity(0.75)).child(if self.offset == 0.0 { "Timing".to_string() } else { format!("{:+.1} s", self.offset) }))
                    .child(small("earlier", "+").on_click(cx.listener(|this, _, _, cx| this.shift(0.1, cx))))
            })
            .child(
                div()
                    .id("translate")
                    .flex()
                    .items_center()
                    .h(px(26.0))
                    .px(px(11.0))
                    .rounded_full()
                    .aim()
                    .map(|d| if on { d.bg(t.text).text_color(t.window) } else { d.hover(|s| s.bg(t.text.opacity(0.12))) })
                    .child("Translate")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.core.store.update(cx, |s, cx| s.set_flag("riff_lyrics_translate", !on, cx));
                        this.other.clear();
                        this.sheet = Sheet::default();
                        this.translate(cx);
                        cx.notify();
                    })),
            )
            .when(!provider.is_empty(), |d| d.child(div().px(px(8.0)).text_color(t.text.opacity(0.5)).child(provider.clone())));
        Some(row)
    }

    fn size(&self) -> f32 {
        match self.big {
            true => (f32::from(self.area.size.width) * 0.045).clamp(26.0, 44.0),
            false => 21.0,
        }
    }

    fn arrange(&mut self, font: &Font, window: &Window) {
        let State::Ready { lines, .. } = &self.state else { return };
        let width = f32::from(self.area.size.width);
        if self.sheet.width == width && self.sheet.font == font.family && self.sheet.lines.len() == lines.len() {
            return;
        }
        let size = self.size();
        let measure = |size: f32, weight: FontWeight| {
            let font = Font { weight, ..font.clone() };
            move |text: SharedString| {
                let run = TextRun { len: text.len(), font: font.clone(), color: Default::default(), background_color: None, underline: None, strikethrough: None };
                f32::from(window.text_system().shape_line(text, px(size), &[run], None).width)
            }
        };
        let mut top = 0.0;
        let placed = lines.iter().enumerate().map(|(i, line)| {
            let (words, rows) = wrap(&line.text, width, size * 0.27, self.big, measure(size, FontWeight::BOLD));
            let other = self.other.get(i).filter(|o| !o.is_empty() && **o != line.text);
            let (other, more) = other.map_or((Vec::new(), 0), |o| wrap(o, width, size * 0.5 * 0.27, self.big, measure(size * 0.5, FontWeight::MEDIUM)));
            let height = rows as f32 * size * LEADING + more as f32 * size * 0.5 * 1.4;
            let placed = Placed { top, height, words, other, rows };
            top += height + size * if self.big { 0.62 } else { 0.5 };
            placed
        });
        self.sheet = Sheet { width, font: font.family.clone(), lines: placed.collect() };
    }

    fn tick(&mut self, cx: &Context<Self>) -> f32 {
        let whole = self.drawn.elapsed().as_secs_f64();
        let pass = whole.min(0.05) as f32;
        self.drawn = Instant::now();
        let player = self.core.player.read(cx);
        let real = player.position();
        let guess = self.clock + if player.playing { whole } else { 0.0 };
        self.clock = if (real - guess).abs() > 0.2 || !player.playing { real } else { guess + (real - guess) * 0.08 };
        pass
    }

    fn draw(&mut self, area: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.area = area;
        let mut font = window.text_style().font();
        font.weight = FontWeight::BOLD;
        self.arrange(&font, window);
        let pass = self.tick(cx);
        let playing = self.core.player.read(cx).playing;
        let color = theme(cx).text;
        let (size, height) = (self.size(), f32::from(area.size.height));
        let State::Ready { lines, timed, .. } = &self.state else { return };
        let timed = *timed;
        let at = self.clock + 0.12 + self.offset;
        let line = if timed { active(lines, at) } else { None };
        if line != self.line {
            (self.was, self.line, self.turned) = (self.line, line, Instant::now());
        }
        let turn = smooth(self.turned.elapsed().as_secs_f32() / TURN);
        let middle = height * if self.big { 0.46 } else { 0.4 };
        let goal = self.sheet.lines.get(line.unwrap_or(0)).map_or(0.0, |l| l.top + l.height * 0.5);
        let free = self.touched.is_some_and(|t| t.elapsed() < Duration::from_secs(4));
        let first = self.scroll == 0.0 && self.was.is_none();
        if timed && !free {
            let step = if first { 1.0 } else { 1.0 - (-pass * 7.0).exp() };
            self.scroll += (goal - self.scroll) * step;
        }
        let moving = timed && !free && (goal - self.scroll).abs() > if crate::widgets::PHONE { 1.0 } else { 0.4 };
        let mouse = window.mouse_position();
        let step = size * LEADING;
        let origin = area.origin;
        let paint = |word: &Word, size: f32, y: f32, alpha: f32, weight: FontWeight, window: &mut Window, cx: &mut App| {
            let run = TextRun { len: word.text.len(), font: Font { weight, ..font.clone() }, color: color.opacity(alpha), background_color: None, underline: None, strikethrough: None };
            let shaped = window.text_system().shape_line(word.text.clone(), px(size), &[run], None);
            let _ = shaped.paint(point(origin.x + px(word.x), origin.y + px(y)), px(size * LEADING), TextAlign::Left, None, window, cx);
        };
        for (i, (placed, text)) in self.sheet.lines.iter().zip(lines).enumerate() {
            let y = if timed { middle + placed.top - self.scroll } else { placed.top - self.scroll + size };
            if y + placed.height < 0.0 || y > height {
                continue;
            }
            let away = ((y + placed.height * 0.5 - middle) / (height - middle).max(1.0)).abs();
            let edge = if timed { 1.0 - away.clamp(0.0, 1.0).powf(1.6) } else { ((y.min(height - y - placed.height) + size) / (size * 2.0)).clamp(0.0, 1.0) };
            let bright = if self.line == Some(i) { turn } else if self.was == Some(i) { 1.0 - turn } else { 0.0 };
            let over = timed && area.contains(&mouse) && (y..y + placed.height).contains(&f32::from(mouse.y - origin.y));
            let rest = if timed { 0.42 * edge + if over { 0.22 } else { 0.0 } } else { 0.94 * edge };
            let (sung, unsung) = (rest + (1.0 - rest) * bright, rest + (0.4 - rest).max(0.0) * bright);
            let next = lines.get(i + 1).map_or(text.at + 8.0, |l| l.at);
            let reached = if bright > 0.0 { if self.line == Some(i) { reach(text, next, at) } else { f32::MAX } } else { 0.0 };
            if text.text.is_empty() && timed {
                let part = if self.line == Some(i) { ((at - text.at) / (next - text.at).max(0.1)) as f32 } else { 0.0 };
                let dot = size * 0.26;
                let left = if self.big { (f32::from(area.size.width) - dot * 5.0) * 0.5 } else { 0.0 };
                for n in 0..3 {
                    let full = (part * 3.0 - n as f32).clamp(0.0, 1.0) * bright;
                    let wide = dot * (0.8 + 0.3 * full);
                    let spot = point(origin.x + px(left + dot * 2.0 * n as f32 + (dot - wide) * 0.5), origin.y + px(y + (step - wide) * 0.5));
                    window.paint_quad(fill(Bounds::new(spot, gpui::size(px(wide), px(wide))), color.opacity(unsung * 0.6 + (1.0 - unsung * 0.6) * full)).corner_radii(px(wide * 0.5)));
                }
                continue;
            }
            for word in &placed.words {
                let part = ((reached - word.from as f32) / (word.to - word.from).max(1) as f32).clamp(0.0, 1.0);
                let lift = if bright > 0.0 && self.line == Some(i) { smooth(((reached - word.from as f32) / (word.to - word.from).max(5) as f32).clamp(0.0, 1.0)) } else { bright };
                let top = y + word.row as f32 * step - lift * bright * size * 0.05;
                if part >= 1.0 || bright == 0.0 {
                    paint(word, size, top, if bright > 0.0 { sung } else { rest }, FontWeight::BOLD, window, cx);
                    continue;
                }
                paint(word, size, top, unsung, FontWeight::BOLD, window, cx);
                if part > 0.0 {
                    let soft = size * 0.22;
                    for (n, alpha) in [0.34f32, 0.5, 1.0].into_iter().enumerate() {
                        let shown = (word.width * part + soft * (1.0 - n as f32 * 0.5)).clamp(0.0, word.width + 2.0);
                        let mask = Bounds::new(point(origin.x + px(word.x - 2.0), origin.y + px(top - size * 0.2)), gpui::size(px(shown + 2.0), px(step + size * 0.4)));
                        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| paint(word, size, top, sung * alpha, FontWeight::BOLD, window, cx));
                    }
                }
            }
            let under = y + placed.rows as f32 * step;
            for word in &placed.other {
                paint(word, size * 0.5, under + word.row as f32 * size * 0.7, (rest + (0.75 - rest).max(0.0) * bright) * 0.9, FontWeight::MEDIUM, window, cx);
            }
        }
        self.wake = None;
        if !timed || !(playing || moving || turn < 1.0 || free) {
            return;
        }
        let rest = if moving || turn < 1.0 { 0.0 } else { calm(lines, line, at) };
        let rest = if free { rest.min(0.25) } else { rest };
        if !playing && free {
            self.sleep(0.25, cx);
        } else if rest > 0.02 {
            self.sleep(rest, cx);
        } else if !moving && turn >= 1.0 {
            self.sleep(beat().as_secs_f64(), cx);
        } else if crate::widgets::PHONE {
            self.sleep(if crate::widgets::light() { 1.0 / 30.0 } else { 1.0 / 60.0 }, cx);
        } else {
            window.request_animation_frame();
        }
    }

    fn sleep(&mut self, seconds: f64, cx: &mut Context<Self>) {
        self.wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs_f64(seconds)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let by = match event.delta {
            ScrollDelta::Pixels(by) => f32::from(by.y),
            ScrollDelta::Lines(by) => by.y * 60.0,
        };
        let last = self.sheet.lines.last().map_or(0.0, |l| l.top + l.height);
        self.scroll = (self.scroll - by).clamp(0.0, last.max(0.0));
        self.touched = Some(Instant::now());
        cx.notify();
    }

    fn pick(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let State::Ready { lines, timed: true, .. } = &self.state else { return };
        let middle = f32::from(self.area.size.height) * if self.big { 0.46 } else { 0.4 };
        let y = f32::from(at.y - self.area.origin.y) - middle + self.scroll;
        let Some(found) = self.sheet.lines.iter().position(|l| (l.top..l.top + l.height).contains(&y)) else { return };
        let to = (lines[found].at - self.offset).max(0.0);
        self.touched = None;
        self.core.player.update(cx, |p, cx| p.seek(to, cx));
    }
}

impl Render for Lyrics {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let timed = match &self.state {
            State::Waiting => return div().size_full().flex().items_center().justify_center().child(spinner(26.0, t.muted)).into_any_element(),
            State::Missing => return div().size_full().flex().items_center().justify_center().child(note("lyrics", "No lyrics", "Riff found no lyrics for this song.", cx)).into_any_element(),
            State::Ready { timed, .. } => *timed,
        };
        let this = cx.entity();
        div()
            .id("lyrics")
            .size_full()
            .overflow_hidden()
            .when(timed, |d| d.cursor_pointer().on_click(cx.listener(|this, event: &ClickEvent, _, cx| this.pick(event.position(), cx))))
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
            .on_mouse_move(cx.listener(|_, _, _, cx| cx.notify()))
            .child(canvas(|_, _, _| (), move |area, _, window, cx| this.update(cx, |this, cx| this.draw(area, window, cx))).size_full())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_drawn_while_nothing_is_sung() {
        let (lines, _) = parse("[00:10.00]Hey you\n[00:40.00]\n[00:42.00]Again\n");
        assert_eq!(calm(&lines, None, 9.5), 0.5);
        assert_eq!(calm(&lines, Some(0), 10.1), 0.0);
        assert_eq!(calm(&lines, Some(0), 39.8), lines[1].at - 39.8);
        assert_eq!(calm(&lines, Some(1), 41.0), 0.0);
    }

    #[test]
    fn reads_words_lines_and_plain_text() {
        let (lines, timed) = parse("[ar:Someone]\n[00:30.26]<00:30.26>One<00:30.74> <00:30.74>more\n[00:10.00][01:00.50]Hey\n");
        assert!(timed);
        assert_eq!(lines.iter().map(|l| (l.at, l.text.as_str())).collect::<Vec<_>>(), [(10.0, "Hey"), (30.26, "One more"), (60.5, "Hey")]);
        assert_eq!(lines[1].words, [(30.26, 0), (30.74, 3), (30.74, 4)]);
        assert_eq!((active(&lines, 5.0), active(&lines, 30.3), active(&lines, 99.0)), (None, Some(1), Some(2)));
        let (plain, timed) = parse("First\n\nSecond\n\n");
        assert_eq!((plain.len(), timed), (3, false));
    }

    #[test]
    fn words_fill_as_they_are_sung() {
        let (lines, _) = parse("[00:10.00]<00:10.00>One <00:12.00>two\n[00:20.00]Three four\n[00:30.00]End");
        assert_eq!((reach(&lines[0], 20.0, 9.0), reach(&lines[0], 20.0, 11.0), reach(&lines[0], 20.0, 12.0)), (0.0, 2.0, 4.0));
        assert_eq!(reach(&lines[0], 20.0, 19.0), 7.0);
        let half = reach(&lines[1], 30.0, 20.9);
        assert!(half > 3.0 && half < 7.0);
        assert_eq!(reach(&lines[1], 30.0, 29.0), 10.0);
    }

    #[test]
    fn long_pauses_get_their_own_line() {
        let (lines, _) = parse("[00:10.00]<00:10.00>One <00:12.00>two\n[00:30.00]End");
        let at: Vec<f64> = with_breaks(lines).iter().map(|l| l.at).collect();
        assert_eq!(at, [0.0, 10.0, 13.0, 30.0]);
    }

    #[test]
    fn lines_wrap_between_words_and_sit_in_the_middle() {
        let wide = |t: SharedString| t.chars().count() as f32 * 10.0;
        let (words, rows) = wrap("aa bb cc", 60.0, 10.0, true, wide);
        assert_eq!(rows, 2);
        assert_eq!(words.iter().map(|w| (w.x, w.row, w.from)).collect::<Vec<_>>(), [(5.0, 0, 0), (35.0, 0, 3), (20.0, 1, 6)]);
        assert_eq!(tokens("君の x"), [(0, 3, false), (3, 6, true), (7, 8, false)]);
    }
}
