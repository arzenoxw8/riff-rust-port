# Feature parity of 0.9.1

For version 1.0, see [GPUI.md](GPUI.md).

Status against the Electron app 0.8.2. "Verified" means exercised in the running Rust app; "compared" means the same step was run in both apps. "Ported" means implemented and compiled, not exercised end to end.

| Area | Status | Evidence |
| --- | --- | --- |
| Interface, layout, icons, animations | Compared | Original renderer files, changed only for the logo, repeat modes and About page listed under Added behaviour. Element geometry within about 1 px on the pages measured, a few text widths up to 2 px |
| Local files: mp3, flac, ogg, m4a, wav | Compared | Tags, covers and recorded audio output |
| Play, pause, seek, volume, mute | Compared | Recorded output level matches |
| SoundCloud search and streaming | Verified | Search, stream, seek with recorded audio |
| YouTube streaming through yt-dlp | Compared | Same track plays in both |
| YouTube Music search and charts | Compared | Worked earlier; the service later answered 403 to both apps |
| yt-dlp installation from the app | Verified | Downloaded and used |
| Lyrics and word timing | Verified | Lookup returns word-timed lyrics; parser output compared |
| Equalizer, reverb, echo, distortion, gain | Compared | Recorded output level per setting |
| Speed, pitch, nightcore | Compared | Recorded frequency per setting. Pitch uses an audio worklet |
| Audio output selection | Compared | Sound moves between two virtual outputs |
| Visualizers, karaoke view | Compared | Screenshots of karaoke view; analyser runs |
| Themes, plugins, marketplace calls | Compared | Install and list results equal; the test driver is itself a plugin |
| Settings and storage | Verified | localStorage and IndexedDB survive a restart |
| Discord Rich Presence | Compared | Same activity payload, against a stand-in socket |
| Media keys (MPRIS) | Compared | Metadata and pause |
| Mini player, drag, maximise, close to tray | Compared | Real mouse input |
| Keyboard shortcuts | Compared | Ctrl+K, Escape, zoom |
| Second launch, `riff lyrics` | Verified | Hands over and exits; CLI connects |
| LAN sync | Compared | Rust and Electron apps synced with each other over a virtual network, both directions |
| Google sign-in, Last.fm, Spotify and other imports | Ported | Needs real accounts |
| App updater | Changed on request | Reads releases of `arzenoxw8/riff-rust-port`; signature and signed version checked before install. Verified on Linux against a local release server (good, tampered, other key, replayed old signature, older version, offline, cancelled); the Windows install step is ported, not exercised |
| Live RAM page | Added on request | Linux figures compared with `/proc` from outside the app |
| Welcome tour | Changed | Shown on first install only, not after every version change |
| Tray menu, global shortcuts | Ported | Tray is created; menu clicks not exercised |
| Windows | Built, partly tested | Cross-built from Linux. Under Wine: install, uninstall, local playback, next song, chart and mini player resize work. The display could not be checked, because WebView2 itself fails there, and it has never run on real Windows |
| macOS | Ported in part | Never built or run |

## Added behaviour

- YouTube search backs off for 3 to 10 minutes after stalls or a 403/429, instead of repeating requests.
- Chart, trending and hot songs that YouTube cannot supply are looked up on SoundCloud, with strict title, artist and length checks.
- On Linux, NVIDIA cards are hidden from Riff when another card drives the display (`src-tauri/src/gpu.rs`, `src-tauri/gpu/hide.rs`).
- Mini player on Linux is a native popup at the top of the screen that expands on hover (`src-tauri/src/notch.rs`). It uses layer-shell on Wayland; desktops without it, such as GNOME on Wayland, keep the original compact window.
- Riff and Rust crab logo (`assets/riff-rust*.svg`) across the app, and a regrouped Settings, About page that credits arZenox and rootless.
- Repeat has three modes: off, playlist, song. It starts off; the original defaulted to repeating one song. Existing profiles are switched to off and to the new logo once.

## Not migrated

- Windows taskbar thumbnail buttons.
- Chromium command-line switches (`RIFF_FLAGS`, `RIFF_SKIP_GPU_BUFFER_FLAGS`): there is no Chromium.
- `google-oauth.js`, `youtube-data.js` and `searchSoundcloud`: nothing in the original calls them.
- Saved Electron browser storage and `safeStorage` secrets. `storage.json` is imported; other data moves through the `.rfacc` account export, and connected accounts must be connected again.

## Intentional differences

- Without a usable GPU, blurred panels are drawn solid.
- The MusicBrainz request no longer carries a personal contact address.
