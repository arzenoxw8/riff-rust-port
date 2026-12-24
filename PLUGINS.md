# Riff plugins (.rrpl)

A plugin is one `.rrpl` file. Add it in **Settings → Plugins**, or drop it on that page.

## Converting an old .js plugin

Open **Settings → Plugin Converter** and drop the `.js` file there. Riff lists what it converted and what it could not.

| Old plugin | Result |
|---|---|
| Crossfade built on the browser's audio | Becomes settings for Riff's own sound engine |
| Bass, treble and tone filters with fixed values | Become native filters |
| Fonts for the whole app | The font is downloaded once, when you click **Download font**, and kept in the `.rrpl` file. You can also drop the font file on the page |
| Scripts that use the `Riff` object | Keep their script |
| Listening Stats | Gets a version rebuilt for this Riff. It reads the original's saved stats and backup files |
| Anything that changes the page, opens connections or uses browser features | Cannot be converted |

## The file

It is JSON. Only `rrpl` and `name` are required.

```json
{
  "rrpl": 1,
  "name": "My plugin",
  "author": "You",
  "version": "1.0",
  "description": "What it does",
  "settings": [
    { "key": "seconds", "label": "Length", "min": 0, "max": 20, "step": 1, "default": 8, "unit": "s" }
  ],
  "crossfade": { "seconds": 8, "setting": "seconds", "bassHz": 190, "bassDb": 10, "matchDb": 3.5, "quietSeconds": 2.2 },
  "filters": [
    { "type": "lowshelf", "hz": 120, "db": 3 }
  ],
  "font": { "data": "<the font file as base64>", "size": 86 },
  "script": "Riff.on('trackchange', (t) => Riff.toast(t.title));"
}
```

- `settings` appear as sliders on the plugin's card.
- `crossfade`: `setting` names the slider that sets the length. `bassDb` lowers the bass of one song while the other plays, `matchDb` limits loudness matching, and `quietSeconds` lets the fade start early when a song ends quietly. Only one crossfade plugin is on at a time.
- `font`: a TTF, OTF, WOFF or WOFF2 file up to 4 MB. `size` is in percent, from 40 to 200. Only one font plugin is on at a time.
- `filters`: `type` is `lowshelf`, `peaking` or `highshelf`. `q` applies to `peaking`.

## Scripts

Scripts are JavaScript and run in a small engine of their own. They cannot connect to the internet, and only see a file when you pick it yourself. Each script can use 24 MB of memory. Riff stops one that works for more than half a second without a break, or two seconds at the start.

| Call | What it does |
|---|---|
| `Riff.on(event, run)` | `ready`, `trackchange`, `play`, `pause` or `setting`. Returns a function that stops listening |
| `Riff.toast(text)` | Shows a message |
| `Riff.getTrack()`, `Riff.isPlaying()`, `Riff.sameTrack(a, b)` | The current song |
| `Riff.trackKey(track)` | The name Riff saves a song's stats under |
| `Riff.audio()` | `currentTime`, `duration`, `volume`, `paused`, `play`, `pause`, and `addEventListener` for `timeupdate`, `play`, `playing`, `pause`, `seeking`, `seeked` and `loadstart` |
| `Riff.shuffle` | `isOn()`, and `setProvider(run)` to pick the next song while shuffle is on. `run` gets `{ queue, queueIndex, context, current }` and returns a song from the queue |
| `Riff.addStyle(css)` | Uses the `--md-sys-color-…` colors in the text. Other styles are ignored. Returns a function that removes them |
| `Riff.panel(options)` | A button in the top bar with a window. See below |
| `Riff.files` | `open()` gives `{ name, text }` of a file you pick, `save(name, text)` asks where to save |
| `Riff.player` | `play`, `pause`, `next`, `previous`, `seek(seconds)`, `setVolume(0 to 1)` |
| `Riff.queue` | `get`, `getIndex`, `getContext`, `append(tracks)` |
| `Riff.library` | `favorites`, `history`, `stats` (time per song), `log` (plays saved by the old Riff) |
| `Riff.storage` | `get(key, default)`, `set(key, value)`. Settings are read with their key |
| `Riff.api` | `search(text, { limit, platform })` and `vibe(body)`. Both return a promise with songs |

`setTimeout`, `setInterval` and `console.log` work too. To clean up, end the script with `return { stop() { … } }`.

## Windows

Riff draws the window itself, so a script describes what is in it:

```js
const panel = Riff.panel({
  icon: 'chart', label: '12', title: 'My window', actions: [{ id: 'reset', label: 'Reset' }],
  view: [{ type: 'text', size: 'big', text: '12 songs' }],
  onOpen() {}, onClose() {}, onClick(id, index) {},
});
panel.set({ label: '13' });
```

| Type | Fields |
|---|---|
| `text` | `text`, `size` (`big`, `title`, `small`), `tone` (`muted`, `accent`), `wrap` |
| `row`, `column`, `card` | `items`, a list of more parts |
| `button` | `id`, `label`, `look: 'accent'`, `off` |
| `tabs` | `id`, `items` (names), `active` (number) |
| `numbers` | `items` of `{ value, label }` |
| `bars` | `items` of `{ value, label }`, `ticks` (names under the chart) |
| `list` | `id`, `items` of `{ title, subtitle, value, part }`. `part` is a bar from 0 to 1 |
| `line` | A thin line |

A complete example is [examples/My-Listening-Stats.js](examples/My-Listening-Stats.js).

## What the old Riff had that this one does not

`Riff.query`, `document` and `window` belong to a web page, and this Riff has none. The plugin marketplace is not included either.
