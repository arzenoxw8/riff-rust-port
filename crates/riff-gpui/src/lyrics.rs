use crate::net;
use crate::player::Said;
use crate::store::Store;
use crate::theme::theme;
use crate::track::Song;
use crate::ui::{Core, core};
use crate::widgets::{chip, note, spinner};
use gpui::{
    Context, FontWeight, HighlightStyle, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle, StatefulInteractiveElement, Styled,
    StyledText, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use std::time::Duration;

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
    line: Option<usize>,
    sung: usize,
    scroll: ScrollHandle,
    touched: std::time::Instant,
    offset: f64,
    other: Vec<String>,
    work: Option<Task<()>>,
    _watch: Subscription,
}

fn offset_of(store: &Store, song: &Song) -> f64 {
    let all = store.parsed("riff_lyrics_offsets");
    all[song.key().as_str()].as_f64().or(all[song.id.as_ref()].as_f64()).unwrap_or(0.0)
}

impl Lyrics {
    pub fn new(big: bool, cx: &mut Context<Self>) -> Self {
        let core = core(cx);
        let watch = cx.subscribe(&core.player, |this, _, said: &Said, cx| match said {
            Said::Song => this.load(cx),
            _ => this.follow(cx),
        });
        cx.spawn(async move |this, cx| {
            loop {
                let wait = this.update(cx, |this, cx| {
                    this.follow(cx);
                    let words = matches!(&this.state, State::Ready { lines, timed: true, .. } if lines.iter().any(|l| !l.words.is_empty()));
                    let playing = this.core.player.read(cx).playing;
                    if playing && words { 50 } else { 150 }
                });
                let Ok(wait) = wait else { break };
                cx.background_executor().timer(Duration::from_millis(wait)).await;
            }
        })
        .detach();
        let long_ago = std::time::Instant::now().checked_sub(Duration::from_secs(60)).unwrap_or_else(std::time::Instant::now);
        let mut lyrics = Self {
            core,
            big,
            song: None,
            state: State::Missing,
            line: None,
            sung: 0,
            scroll: ScrollHandle::new(),
            touched: long_ago,
            offset: 0.0,
            other: Vec::new(),
            work: None,
            _watch: watch,
        };
        lyrics.load(cx);
        lyrics
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.song = self.core.player.read(cx).current.clone();
        (self.line, self.sung) = (None, 0);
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
            self.state = State::Ready { lines, timed, provider: reply["provider"].as_str().unwrap_or("").to_string() };
            self.line = None;
            self.other.clear();
            if !early {
                self.translate(cx);
            }
            if !shown {
                self.scroll = ScrollHandle::new();
            }
        }
        self.follow(cx);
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
        self.line = None;
        self.follow(cx);
        cx.notify();
    }

    fn controls(&self, timed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let on = self.core.store.read(cx).flag("riff_lyrics_translate", false);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .px(px(14.0))
            .py(px(8.0))
            .opacity(0.0)
            .group_hover("words", |s| s.opacity(1.0))
            .when(timed, |d| {
                d.child(chip("later", "−", false, cx).on_click(cx.listener(|this, _, _, cx| this.shift(-0.1, cx))))
                    .child(div().text_size(px(12.0)).text_color(t.muted).child(format!("Timing {:+.1} s", self.offset)))
                    .child(chip("earlier", "+", false, cx).on_click(cx.listener(|this, _, _, cx| this.shift(0.1, cx))))
            })
            .child(div().flex_1())
            .child(chip("translate", "Translate", on, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.core.store.update(cx, |s, cx| s.set_flag("riff_lyrics_translate", !on, cx));
                this.other.clear();
                this.translate(cx);
                cx.notify();
            })))
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let State::Ready { lines, timed: true, .. } = &self.state else { return };
        let at = self.core.player.read(cx).position() + 0.15 + self.offset;
        let line = active(lines, at);
        let sung = line.map_or(0, |i| lines[i].words.iter().take_while(|(from, _)| *from <= at).count());
        if line != self.line {
            self.line = line;
            self.sung = sung;
            if let Some(line) = line.filter(|_| self.touched.elapsed() > Duration::from_secs(4)) {
                self.scroll.scroll_to_item(line.saturating_sub(3));
                self.scroll.scroll_to_item((line + 4).min(lines.len()));
            }
            cx.notify();
        } else if sung != self.sung {
            self.sung = sung;
            cx.notify();
        }
    }
}

impl Render for Lyrics {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let size = if self.big { 29.0 } else { 21.0 };
        let State::Ready { lines, timed, provider } = &self.state else {
            let waiting = matches!(self.state, State::Waiting);
            return div()
                .size_full()
                .map(|d| if waiting { d.flex().justify_center().pt(px(90.0)).child(spinner(24.0, t.muted)) } else { d.child(note("lyrics", "No lyrics", "Lyrics for the playing song show up here.", cx)) })
                .into_any_element();
        };
        let rows: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let (now, past) = (self.line == Some(i), self.line.is_some_and(|l| i < l));
                let at = line.at - self.offset;
                let color = if !timed || now { t.text } else if past { t.text.opacity(0.5) } else { t.text.opacity(0.38) };
                let text = if line.text.is_empty() { "♪".to_string() } else { line.text.clone() };
                let sung = if now && !line.words.is_empty() { line.words.get(self.sung).map_or(text.len(), |(_, to)| *to) } else { 0 };
                let words = StyledText::new(text).with_highlights((sung > 0).then_some((0..sung, HighlightStyle { color: Some(t.accent), ..Default::default() })));
                div()
                    .id(i)
                    .py(px(size * 0.3))
                    .px(px(6.0))
                    .rounded(px(8.0))
                    .text_size(px(size))
                    .line_height(px(size * 1.3))
                    .font_weight(if self.big { FontWeight::SEMIBOLD } else { FontWeight::BOLD })
                    .text_color(color)
                    .when(*timed, |d| {
                        d.cursor_pointer().hover(|s| s.bg(t.hover)).on_click(cx.listener(move |this, _, _, cx| {
                            this.touched = std::time::Instant::now().checked_sub(Duration::from_secs(60)).unwrap_or(this.touched);
                            this.core.player.update(cx, |p, cx| p.seek(at.max(0.0), cx));
                        }))
                    })
                    .child(words)
                    .when_some(self.other.get(i).filter(|o| !o.is_empty() && **o != line.text), |d, other| {
                        d.child(div().text_size(px(size * 0.62)).line_height(px(size * 0.9)).font_weight(FontWeight::MEDIUM).text_color(t.muted).child(other.clone()))
                    })
            })
            .collect();
        let controls = self.controls(*timed, cx);
        let list = div()
            .id("lyrics")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _, _, _| this.touched = std::time::Instant::now()))
            .px(px(14.0))
            .py(px(10.0))
            .children(rows)
            .child(div().py(px(24.0)).text_size(px(12.0)).text_color(t.faint).child(if provider.is_empty() { String::new() } else { format!("Lyrics from {provider}") }));
        div().group("words").size_full().flex().flex_col().child(list).child(controls).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
