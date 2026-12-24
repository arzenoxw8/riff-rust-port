# Riff 1.0 (GPUI) compared with 0.9.1

"Verified" means exercised in the running app, on virtual screens under Linux. "Ported" means implemented and compiled, not exercised end to end.

| Area | Status | Notes |
| --- | --- | --- |
| Home, search, library, playlists, folders, pins, artists, albums, history | Verified | |
| Local files and downloads | Verified | Download through yt-dlp from a local test server |
| Sound engine: decoding, equalizer, reverb, speed, pitch, crossfade, gapless | Verified | Unit tests on generated sound, and playback with a silent output |
| Sound output, choosing the output device | Verified | Recorded from virtual PipeWire devices: identical to the decoded file. Not tried on real speakers |
| YouTube streaming and search | Ported | YouTube sometimes refuses searches from the test connection |
| YouTube saver | New | Background searches go out one at a time, at most 15 in 10 minutes. Answers are kept on disk for 3 days. After a refusal Riff rests 10, 20, 40, then 60 minutes. Status in Settings, Advanced |
| Memory and Storage pages | New | Live graphs, updated every second and every 2 seconds while the page is open |
| Banners settings page | Ported | Pictures only, no video backgrounds. Banners set for a single track are not read |
| Lyrics: line and word timing, offset | Verified | |
| Lyrics translation | Ported | Google refused the test connection. Riff shows a message when that happens |
| Full-screen player, visualizer, mini player | Verified | X11 and Wayland layer shell |
| Media keys, tray, close to tray, saved window size, second launch | Verified | Linux. The Windows versions are ported |
| Sleep timer | Verified | Timed and at the end of the song |
| Wi-Fi sharing: state, merge, handoff | Verified | Off until it is turned on |
| Moving data from 0.9.x and from the Electron app | Verified | Read from copies of real WebKit and Chromium databases. WebView2 uses the Chromium format but was not tried itself |
| Themes | Changed | Colors of CSS themes only |
| Plugins and Plugin Converter | New | `.rrpl` files. Crossfade+ and script plugins were converted, added by drag and drop, adjusted and kept after a restart. A font plugin and the rebuilt Listening Stats were tested the same way, the font with another font file than the plugin's own. The crossfade was checked on test tones with a silent output, not compared with the original by ear |
| Discord status, Last.fm, playlist import from links, My Wave, borrowing the YouTube login from a browser | Ported | |
| Windows | Partly verified | On GitHub's Windows machine the tests pass, the installer works, the window opens, charts load and a second launch works. Playing music, media keys, the tray and updating were not tried there |
| Updater | Ported | Signature, version and address checks are unit tested; not run against a live 1.0 release |

## Look

Version 1.0 has its own design: home, settings, lyrics, dialogs, menus and the mini player were all redrawn. Other differences from 0.9.1:

- Settings has only the options that 1.0 supports; the original has about 130.
- Song lists have no "Recommended for you" section.
- When the credits of a song are unknown, only "Main Artist" is shown. The original also claims "Lyricist" and "Producer".
- The audio panel has an extra "Speed and pitch" control.
- The heading font, Unbounded, is downloaded from Google Fonts on the first start, as in the original. Without a connection, Inter Display is used.

## Not in 1.0

Plugins that change the layout of the app, the marketplace, theme layouts, interface translations, global keyboard shortcuts, profile and recap pages, the visualizer in the player bar, the welcome screen, Spotify account connection.

## Old data

On the first start, `crates/riff-core/src/legacy.rs` copies playlists, liked songs, history and settings out of the web engine's database into `storage.json`. The old database is only read, so 0.9.1 still finds its own data. Changes made in one version do not appear in the other.
