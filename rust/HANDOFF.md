# Handoff

Build and test:

    cargo test --workspace
    cargo tauri build --bundles deb

WebKitGTK behaviour the bridge works around, all found by recording output or measuring, not from player state:

- Audio sent through a `MediaElementAudioSourceNode` ignores the element's `volume`, `muted` and `preservesPitch`. The bridge applies them inside the graph.
- `volumechange` fires before the new volume is stored.
- Each font family that is not installed costs about a second of style work with many fonts installed, so those names are removed or given empty faces.
- Compositing without a GPU is far slower than plain painting, so it is turned off then.
- Invisible infinite animations still cost CPU.

The `rust-anything` obligations gate is open: 1345 blockers. The port was verified as a whole application, not by recording each of the original's functions. Nothing was waived or attested.

## Benchmark

Three alternating runs each on 2026-12-23, release build against Electron 41.7.1, 1400x900 virtual display, software rendering, same steps. Memory is proportional set size of the whole process tree; 100% CPU is one core.

First measurement, 0.8.2 build:

| | Rust | Electron |
| --- | --- | --- |
| Memory, idle | 367-393 MB | 571-580 MB |
| Memory, playing | 412-450 MB | 584-638 MB |
| CPU, idle | 0.5-1.3% | 31-47% |
| CPU, playing | 27-29% | 191-197% |
| Start until plugins run | 5.3-5.7 s | 3.5-7.1 s |

Electron could not use a GPU on the virtual display, so its CPU use is likely lower on a normal desktop. The Rust app on an Intel GPU, in one run: 444 MB and 4% idle, 489 MB and 37% playing.

## Windows installer

Cross-built from Linux with the `x86_64-pc-windows-gnu` Rust target, `gcc-mingw-w64-x86-64-win32`, `g++-mingw-w64-x86-64-win32` and `nsis`. From `src-tauri/`:

```
tauri build --target x86_64-pc-windows-gnu --bundles nsis
```

Settings are in `src-tauri/tauri.windows.conf.json`. `src-tauri/installer.nsh` installs to `%LOCALAPPDATA%\Programs\Riff`, because `%LOCALAPPDATA%\Riff` holds user data. The installer is not code-signed.

## Benchmark of 0.9.0

Same method, later the same day; three runs for Rust and two for Electron.

| | Rust version | Electron version |
|---|---|---|
| Memory, idle | 437–446 MB | 588–596 MB |
| Memory, playing | 500–502 MB | 650–661 MB |
| CPU, idle | 0.7–1.0% | 31% |
| CPU, playing | 29% | 196–198% |
| Start until plugins run | 6.0–6.2 s | 7.3–7.9 s |

Both 0.9.0 and the last 0.8.2 build use about 50 MB more than the first measurement of the Rust version. The cause is not known; the new logo was ruled out.

## Releasing

The Linux package and program are named `riff-player` (`src-tauri/tauri.linux.conf.json`). Ubuntu ships an unrelated `riff` package with a higher version, so apt replaced ours with it on every upgrade.

1. Raise `version` in the root `Cargo.toml`.
2. Set `TAURI_SIGNING_PRIVATE_KEY` to the contents of the private key and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` to an empty string, then run `tauri build`. It writes a `.sig` beside each package.
3. Write `latest.json` with `version`, `notes`, `pub_date` and `platforms`, where `linux-x86_64` and `windows-x86_64` each have the package `url` and the contents of its `.sig` as `signature`.
4. Create a release tagged `v<version>` with the packages, the `.sig` files and `latest.json`. The app reads `releases/latest/download/latest.json`, so it must not be a pre-release.

The private key is not in this repository. Without it, installed copies cannot be updated, because they accept only files signed with it.
