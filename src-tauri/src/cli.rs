use cfonts::{render, Align, BgColors, Colors, Env, Fonts, Options};
use riff_core::js::{self, Js};
use riff_core::paths::DATA_DIR;
use riff_core::{jre, server};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

const CLEAR: &str = "\x1b[2J\x1b[H";

pub fn run() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    std::thread::spawn(|| loop {
        print(&format!("\x1b[?25l{CLEAR}\x1b[90m[Riff CLI] Awaiting real-time lyrics stream...\x1b[0m\n"));
        let _ = follow();
        std::thread::sleep(Duration::from_millis(1500));
    });
    runtime.block_on(stopped());
    print(&format!("\x1b[?25h{CLEAR}"));
}

#[cfg(unix)]
async fn stopped() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).expect("signals");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

#[cfg(not(unix))]
async fn stopped() {
    let _ = tokio::signal::ctrl_c().await;
}

fn print(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

fn follow() -> std::io::Result<()> {
    let saved = std::fs::read_to_string(DATA_DIR.join("server-port")).ok();
    let port = saved.and_then(|p| js::parse_int(&p)).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
    let port = port.unwrap_or(server::PORT);
    let mut socket = TcpStream::connect(("127.0.0.1", port))?;
    write!(socket, "GET /api/lyrics-stream HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n")?;
    let mut last = String::new();
    for line in BufReader::new(socket).lines() {
        let line = line?;
        let Some(state) = line.strip_prefix("data: ").and_then(|d| serde_json::from_str::<Value>(d).ok()) else { continue };
        let word = js::trim(state.first(&["word", "currentWord"]).text()).to_string();
        if !state.at("isPlaying").truthy() || word.is_empty() {
            continue;
        }
        let key = format!("{}-{}-{word}", state.at("lineIndex"), state.at("wordIndex"));
        if key != last {
            last = key;
            show(&word);
        }
    }
    Ok(())
}

fn terminal_size() -> (usize, usize) {
    #[cfg(unix)]
    {
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) } == 0 && size.ws_col > 0 {
            return (size.ws_col.into(), size.ws_row.into());
        }
    }
    (80, 24)
}

fn show(raw: &str) {
    let word = jre!(r#"[,.!?:;"'()\[\]«»—–\-、。「」]"#, "g").replace_all(raw, "");
    let word = js::trim(&word);
    if word.is_empty() {
        return;
    }
    let (cols, rows) = terminal_size();
    if !word.is_ascii() {
        let word = word.to_lowercase();
        let left = cols.saturating_sub(js::len(&word)) / 2;
        let top = (rows / 2).saturating_sub(1);
        print(&format!("{CLEAR}{}{}\x1b[1;97m{word}\x1b[0m\n", "\n".repeat(top), " ".repeat(left)));
        return;
    }
    let word = word.to_uppercase();
    let font = match word.len() {
        n if n * 5 > cols => Fonts::FontConsole,
        n if n * 8 > cols => Fonts::FontSimpleBlock,
        n if n * 9 > cols => Fonts::Font3d,
        _ => Fonts::FontBlock,
    };
    let art = render(Options {
        text: word,
        font,
        align: Align::Center,
        colors: vec![Colors::Cyan, Colors::Blue],
        background: BgColors::Transparent,
        letter_spacing: 1,
        line_height: 1,
        spaceless: true,
        max_length: cols as u16,
        env: Env::Cli,
        ..Options::default()
    });
    let lines: Vec<&str> = art.text.split('\n').filter(|l| !js::trim(l).is_empty()).collect();
    print(&format!("{CLEAR}{}{}\n", "\n".repeat(rows.saturating_sub(lines.len()) / 2), lines.join("\n")));
}
