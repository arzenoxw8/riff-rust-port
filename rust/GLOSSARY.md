# Glossary

- **Renderer**: the original HTML, CSS and JavaScript interface in `src/renderer`.
- **Bridge**: `src-tauri/src/bridge.js`, injected before the renderer. Provides `window.electronAPI` and evens out WebKitGTK differences.
- **Local server**: the HTTP server on `127.0.0.1:38472` that the renderer calls.
- **Software mode**: accelerated compositing turned off because no usable GPU was found.
- **Track**: a JSON object with loose fields, kept as `serde_json::Value`.
