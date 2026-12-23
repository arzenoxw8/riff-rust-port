# Map

| Original | Rust |
| --- | --- |
| `src/main/main.js` | `src-tauri/src/{main,window,ipc,menu,shortcuts,signin,instance}.rs`, `riff-core` `paths`, `storage`, `cache`, `local_media`, `google` |
| `src/main/preload.js` | `src-tauri/src/bridge.js` |
| `src/main/cli.js` | `src-tauri/src/cli.rs` |
| `src/main/discord.js` | `riff-core/src/discord.rs` |
| `src/main/lan-sync.js` | `riff-core/src/lan.rs` |
| `src/main/launcher.js` | `riff-core/src/launcher.rs` |
| `src/main/plugins.js`, `themes.js` | `riff-core/src/plugins.rs`, `themes.rs` |
| `src/main/updater.js` | `src-tauri/src/updater.rs` |
| `src/server/server.js` | `riff-core/src/server/*.rs` |
| `src/server/tools.js` | `riff-core/src/server/tools.rs` |
| `src/shared/audio-output.js` | `riff-core/src/audio_output.rs`, `outputs.rs` |
| `src/shared/platform.js`, `logger.js` | `riff-core/src/paths.rs`, `logger.rs` |
| `src/renderer/**` | Used directly, with the changes listed in PARITY.md |
