# Decisions

## 1. Tauri 2 shell, Rust core, original renderer

The renderer is about 32,000 lines of CSS and 53,000 lines of JavaScript. Exact visual parity rules out redrawing it in a native toolkit, so a webview stays. Electron ships its own Chromium and Node; Tauri uses the webview already on the system (WebKitGTK on Linux, WebView2 on Windows), so neither Electron nor Node is part of the runtime.

Checked before implementation with a throwaway Tauri app: the unmodified `src/renderer/index.html` loads over `file://` in WebKitGTK 2.52 and renders the home page, charts, player bar and icons.

Alternatives: egui, Iced, Slint and GTK would each need the whole interface rebuilt. CEF keeps a bundled Chromium and its memory cost.

## 2. The local HTTP server keeps its routes

The renderer talks to `http://127.0.0.1:38472`. The Rust server answers the same routes with the same JSON, so the renderer needs no changes and both servers can be compared request by request.

## 3. Two crates

`crates/riff-core` holds every service and has no GUI dependency. `src-tauri` holds windows, tray, dialogs and the `window.electronAPI` bridge.

## 4. JSON values, not structs, for tracks

Tracks come from many services with loose shapes and the renderer relies on JavaScript truthiness and key order. `serde_json::Value` with preserved order, plus `js.rs` for JavaScript string and number rules, keeps that behaviour.
