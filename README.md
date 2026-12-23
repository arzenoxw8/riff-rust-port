<div align="center">

<img src="assets/riff-rust-mark.svg" width="150" alt="Riff crab logo">

# Riff, the Rust version

**A desktop music player for YouTube Music, SoundCloud and your own files, rebuilt in Rust.**

[![Release](https://img.shields.io/github/v/release/arzenoxw8/riff-rust-port?style=flat-square&label=release&labelColor=0d0d10&color=fa6b1f)](https://github.com/arzenoxw8/riff-rust-port/releases/latest) ![Platforms](https://img.shields.io/badge/platforms-Linux%20·%20Windows-2ec4b6?style=flat-square&labelColor=0d0d10) [![License](https://img.shields.io/badge/license-AGPL--3.0-534dff?style=flat-square&labelColor=0d0d10)](LICENSE)

[Download](#download) • [Benchmarks](#benchmarks) • [Features](#features) • [How it works](#how-it-works) • [Build](#build) • [About](#about)

</div>

---

This is [Riff](https://github.com/rootscripts/riff) with everything behind the interface rewritten in Rust. It looks and works the same, with two big changes underneath:

- **A native WebView instead of a bundled Chromium.** Riff uses the web engine your system already has: WebKitGTK on Linux, WebView2 on Windows.
- **A Rust HTTP API on localhost instead of a Node server.** Search, streaming, lyrics, imports and downloads are all handled by the app itself.

## Download

Get the latest version from [Releases](https://github.com/arzenoxw8/riff-rust-port/releases/latest).

| System | File | Install |
|---|---|---|
| Debian, Ubuntu and similar | `riff-player_x.y.z_amd64.deb` | `sudo apt install ./riff-player_x.y.z_amd64.deb` |
| Windows 10 and 11 | `Riff_x.y.z_x64-setup.exe` | Run it |

On Linux the package and command are called `riff-player`, because Ubuntu and Debian already have an unrelated package named `riff`.

On Windows, SmartScreen shows a warning because the installer has no Microsoft code-signing certificate. The Windows version has been tested under Wine only, not yet on a real Windows PC. Please report anything that looks wrong.

### Signed updates

Riff checks this repository for new releases and offers to install them. You can also check in **Settings → About**. Every release file has a `.sig` signature. Riff verifies it before installing and refuses a file that was changed, was signed with another key, or belongs to a different version.

To check a download yourself with [minisign](https://jedisct1.github.io/minisign/):

```bash
base64 -d riff-player_0.9.1_amd64.deb.sig > riff.minisig
minisign -Vm riff-player_0.9.1_amd64.deb -x riff.minisig -P RWTTmbGKmvZ6KrEp8TxJiJFmEnAl4X4rr+GK3CSyTjIj1xb3w6igRIhS
```

## Benchmarks

Both versions on the same computer. Lower is better.

| | Rust version | Electron version |
|---|---|---|
| **Memory, idle** | **437–446 MB** | 588–596 MB |
| **Memory, playing** | **500–502 MB** | 650–661 MB |
| **CPU, idle** | **0.7–1.0%** | 31% |
| **CPU, playing** | **29%** | 196–198% |
| Start until plugins run | 6.0–6.2 s | 7.3–7.9 s |

<details>
<summary>How this was measured</summary>

- Riff 0.9.0 in Rust (three runs) against Riff 0.8.2 on Electron 41.7.1 (two runs), on Linux, 23 December 2026.
- Memory is the proportional share (PSS) of every process the app starts. For CPU, 100% means one full core.
- Both ran at 1400×900 on a virtual display with **software rendering**. That hits Electron hardest, so expect a smaller CPU gap on a desktop with a working graphics card.
- With Intel graphics, one run of an earlier Rust build used 4% CPU idle and 37% playing. Electron was not measured that way.
- Startup varied between sessions. In an earlier session both took about the same time.

</details>

You can watch the numbers yourself: **Settings → Memory (RAM)** shows what Riff uses right now, updated every second.

<div align="center">
<img src="github/readme/memory.png" width="760" alt="The Memory page in Riff's settings, with a live RAM graph">
</div>

## Features

- **Streaming and local files**: YouTube Music, YouTube and SoundCloud without ads, plus FLAC, WAV, MP3, OGG and M4A from your computer.
- **Synced lyrics**: word by word, with `.lrc` files, timing offset and translations.
- **Sound tools**: 10-band equalizer, speed and pitch, reverb, bass boost, volume normalizer, presets and a sleep timer.
- **Playlist import**: Spotify, Apple Music, Deezer, VK Music, Yandex Music, YouTube Music, TikTok and YouTube.
- **Visualizers, themes and plugins**: colors taken from the cover art, a CSS editor and the marketplace.
- **Discord status and Last.fm scrobbling.**

New in the Rust version:

- **Live RAM page** with a graph, a breakdown by part of the app, and a button to clear the RAM cache.
- **Signed updates** from this repository.
- **Mini player at the top of the screen** on Linux: hover it for controls, or jump back to the app.
- **Three repeat modes**: off, playlist, song.

No account, no tracking, no telemetry.

## How it works

```
riff/
├── src-tauri/          # The app: window, tray, popup, shortcuts, updater
├── crates/riff-core/   # Everything else: local HTTP API, streaming, lyrics, imports, storage
├── src/renderer/       # The interface
├── src/main, server/   # The original Electron code, kept for reference
└── rust/               # Notes on the port
```

The interface talks to a small HTTP server inside the app, on `127.0.0.1:38472`. [rust/PARITY.md](rust/PARITY.md) lists what was compared with the original and what was not.

## Build

You need [Rust](https://rustup.rs) and the [Tauri requirements](https://v2.tauri.app/start/prerequisites/) for your system.

```bash
git clone https://github.com/arzenoxw8/riff-rust-port.git
cd riff-rust-port
cargo install tauri-cli --version "^2" --locked
cd src-tauri
cargo tauri build --no-sign --bundles deb
```

On Windows, use `--bundles nsis`.

## About

Riff was created by **rootless**. The design, the features and the idea are theirs, and this version would not exist without them. If you like Riff, please support the original creator:

- ☕ [Buy rootless a coffee](https://ko-fi.com/rootlesszen)
- 💬 [Riff on Telegram](https://t.me/riffplayer)
- ⭐ [Star the original Riff](https://github.com/rootscripts/riff)

The Rust version was built by **arZenox**. It is an independent port, so please report its problems [here](https://github.com/arzenoxw8/riff-rust-port/issues) and not to the original project.

## License

[AGPL 3.0](LICENSE), the same as the original.
