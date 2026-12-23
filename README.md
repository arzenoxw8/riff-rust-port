<div align="center">

<img src="assets/riff-rust-mark.svg" width="150" alt="Riff crab logo">

# Riff, the Rust version

**A desktop music player for YouTube Music, SoundCloud and your own files, rebuilt in Rust.**

[![Release](https://img.shields.io/github/v/release/arzenoxw8/riff-rust-port?style=flat-square&label=release&labelColor=0d0d10&color=fa6b1f)](https://github.com/arzenoxw8/riff-rust-port/releases/latest) ![Platforms](https://img.shields.io/badge/platforms-Linux%20·%20Windows-2ec4b6?style=flat-square&labelColor=0d0d10) [![License](https://img.shields.io/badge/license-AGPL--3.0-534dff?style=flat-square&labelColor=0d0d10)](LICENSE)

[Download](#download) • [Benchmarks](#benchmarks) • [Features](#features) • [How it works](#how-it-works) • [Build](#build) • [About](#about)

</div>

---

This is [Riff](https://github.com/rootscripts/riff) rebuilt from scratch in Rust. Version 1.0 has a new interface and a new sound engine:

- **No browser inside.** The interface is drawn on the graphics card with [GPUI](https://www.gpui.rs), the toolkit behind the Zed editor. Earlier versions used a WebView, and the original uses Chromium.
- **Its own sound engine.** Decoding, equalizer, effects, crossfade and gapless playback are all Rust.
- **One process.** No local web server and no Node.

Version 1.0 does not do everything that 0.9.1 did. See [what is different](#what-is-different-from-091) before you update.

## Download

Get the latest version from [Releases](https://github.com/arzenoxw8/riff-rust-port/releases/latest).

| System | File | Install |
|---|---|---|
| Debian, Ubuntu and similar | `riff-player_x.y.z_amd64.deb` | `sudo apt install ./riff-player_x.y.z_amd64.deb` |
| Windows 10 and 11 | Version 1.0 is coming in an update. Use [0.9.1](https://github.com/arzenoxw8/riff-rust-port/releases/tag/v0.9.1) for now | Run `Riff_0.9.1_x64-setup.exe` |

On Linux the package and command are called `riff-player`, because Ubuntu and Debian already have an unrelated package named `riff`.

On Windows, SmartScreen shows a warning because the installer has no Microsoft code-signing certificate.

### Signed updates

Riff checks this repository for new releases and offers to install them. You can also check in **Settings → About**. Every release file has a `.sig` signature. Riff verifies it before installing and refuses a file that was changed, was signed with another key, or belongs to a different version.

To check a download yourself with [minisign](https://jedisct1.github.io/minisign/):

```bash
base64 -d riff-player_1.0.0_amd64.deb.sig > riff.minisig
minisign -Vm riff-player_1.0.0_amd64.deb -x riff.minisig -P RWTTmbGKmvZ6KrEp8TxJiJFmEnAl4X4rr+GK3CSyTjIj1xb3w6igRIhS
```

## Benchmarks

Lower is better. All on the same computer, 23 and 24 December 2026.

| | Riff 1.0 (GPUI) | Riff 0.9.0 (WebView) | Riff 0.8.2 (Electron) |
|---|---|---|---|
| **Memory, idle** | **151–153 MB** | 437–446 MB | 588–596 MB |
| **Memory, playing** | **155 MB** | 500–502 MB | 650–661 MB |
| **CPU, idle** | 0.8% | 0.7–1.0% | 31% |
| **CPU, playing** | **10%** | 29% | 196–198% |

With an Intel graphics card, which is how Riff normally runs, version 1.0 used 82–88 MB idle, and 83–90 MB and 2.2–2.5% CPU while playing. The full-screen player with lyrics and visualizer used 93 MB and 8.5% CPU. The window opened in under 0.4 seconds. In daily use with a large background picture it used 110 MB.

In a 12-minute stress test that kept opening pages and scrolling, memory rose from 153 MB to 179 MB and then stayed there (software rendering).

<details>
<summary>How this was measured</summary>

- The table uses a 1400×900 virtual display with **software rendering** for all three. That hits Electron hardest, so expect a smaller CPU gap on a desktop with a working graphics card.
- Memory is the proportional share (PSS) of every process the app starts. Memory on the graphics card is not included. For CPU, 100% means one full core.
- Idle means after the charts have loaded. While loading, version 1.0 briefly uses about 60% of a core with software rendering.
- Three runs for 0.9.0, two each for 1.0 and Electron. Version 1.0 played to a silent output.
- While a song is still loading, the loading animation uses about 50% of a core with software rendering.
- The Intel figures are two runs on a virtual KDE screen, and one run for the full-screen player. The daily-use figure is one reading on a real desktop.

</details>

You can watch the numbers yourself: **Settings → Memory (RAM)** shows what Riff uses right now, updated every second.

<img src="github/readme/memory.png" width="760" alt="The Memory page in Riff, with a live graph">

## Features

- **Streaming and local files**: YouTube Music, YouTube and SoundCloud without ads, plus FLAC, WAV, MP3, OGG, Opus and M4A from your computer.
- **Synced lyrics**: word by word, with timing offset and translations.
- **Sound tools**: 10-band equalizer, speed and pitch, reverb, bass boost, same loudness for every song, crossfade and a sleep timer.
- **Library**: playlists, folders, pins, artists you follow, downloads and listening history.
- **Playlist import** from links: Spotify, Apple Music, Yandex Music, VK Music, YouTube Music and TikTok.
- **Full-screen player** with lyrics, a visualizer and colors taken from the cover.
- **Mini player at the top of the screen**: hover it for controls, or jump back to the app.
- **Wi-Fi sharing**, off by default: send a song or your library to Riff on another device.
- **Discord status and Last.fm scrobbling.**
- **Live Memory and Storage pages** with graphs, and **signed updates** from this repository.

### What is different from 0.9.1

Not in version 1.0:

- JavaScript plugins and the marketplace
- Theme layouts. CSS themes still work, but only their colors are used
- Translated interface (it is in English)
- Global keyboard shortcuts. Media keys work instead
- Profile and recap pages
- Connecting a Spotify account. Playlist links still work

Your playlists, liked songs and settings are kept. If you need something from this list, stay on [0.9.1](https://github.com/arzenoxw8/riff-rust-port/releases/tag/v0.9.1).

No account, no tracking, no telemetry.

## How it works

```
riff/
├── crates/riff-gpui/   # The app: interface, sound engine, window, tray, updater
├── crates/riff-core/   # Search, streaming, lyrics, imports, storage
└── packaging/          # Linux and Windows packages
```

The code of 0.9 is in the [v0.9.1 tag](https://github.com/arzenoxw8/riff-rust-port/tree/v0.9.1), and the original Electron code is in [rootless's repository](https://github.com/rootscripts/riff). [COMPARED.md](COMPARED.md) lists what was tested in 1.0.

## Build

You need [Rust](https://rustup.rs). On Debian and Ubuntu, also install:

```bash
sudo apt install build-essential pkg-config libasound2-dev libfontconfig-dev libfreetype-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev
```

Then:

```bash
git clone https://github.com/arzenoxw8/riff-rust-port.git
cd riff-rust-port
cargo build --release -p riff-gpui
packaging/deb.sh target/release/riff-gpui dist
```

The Windows installer is made from `packaging/riff.nsi` with NSIS.

## About

Riff was created by **rootless**. The design, the features and the idea are theirs, and this version would not exist without them. If you like Riff, please support the original creator:

- ☕ [Buy rootless a coffee](https://ko-fi.com/rootlesszen)
- 💬 [Riff on Telegram](https://t.me/riffplayer)
- ⭐ [Star the original Riff](https://github.com/rootscripts/riff)

The Rust version was built by **arZenox**. It is an independent port, so please report its problems [here](https://github.com/arzenoxw8/riff-rust-port/issues) and not to the original project.

## License

[AGPL 3.0](LICENSE), the same as the original.
