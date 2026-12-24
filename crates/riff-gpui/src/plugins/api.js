(host, plugin, code) => {
  const ask = (op, ...args) => JSON.parse(host(op, JSON.stringify(args)));
  const listeners = [], timers = new Map(), waiting = new Map();
  const heard = [], clicks = {};
  let last = 0, stop = null, provider = null, clock = 0;
  const later = (repeat) => (run, ms, ...args) => {
    const every = Math.max(20, Number(ms) || 0);
    timers.set(++last, { run: () => run(...args), every: repeat ? every : 0, at: Date.now() + every });
    return last;
  };
  const forget = (id) => { timers.delete(id); };
  const wait = (op, ...args) => new Promise((done, fail) => {
    waiting.set(++last, { done, fail });
    ask(op, last, ...args);
  });
  const guard = (run, ...args) => {
    try {
      const result = run(...args);
      if (result && typeof result.catch === 'function') result.catch((e) => { ask('error', String(e && e.message || e)); });
    } catch (e) { ask('error', String(e && e.message || e)); }
  };
  const sound = (type) => {
    for (const l of heard.slice()) if (l.type === type) guard(() => l.run.call(audio, { type, target: audio, currentTarget: audio }));
  };
  const emit = (name, data) => { for (const l of listeners.slice()) if (l.event === name) guard(l.run, data); };
  const text = (args) => args.map((a) => typeof a === 'string' ? a : a instanceof Error ? a.message : JSON.stringify(a)).join(' ');
  const audio = {
    get currentTime() { return ask('state').position; }, set currentTime(to) { ask('seek', Number(to)); },
    get volume() { return ask('state').volume; }, set volume(to) { ask('volume', Number(to)); },
    get duration() { return ask('state').duration; }, get paused() { return !ask('state').playing; },
    get playbackRate() { return ask('state').rate; }, get muted() { return ask('state').volume === 0; },
    get ended() { return false; }, get seeking() { return false; },
    addEventListener(type, run) {
      heard.push({ type, run });
      if (type === 'timeupdate' && !clock) clock = later(true)(() => { if (ask('state').playing) sound('timeupdate'); }, 250);
    },
    removeEventListener(type, run) {
      const at = heard.findIndex((l) => l.type === type && l.run === run);
      if (at >= 0) heard.splice(at, 1);
    },
    play() { ask('play'); return Promise.resolve(); }, pause() { ask('pause'); },
  };
  const Riff = {
    plugin,
    on(event, run) {
      const entry = { event, run };
      listeners.push(entry);
      return () => { const at = listeners.indexOf(entry); if (at >= 0) listeners.splice(at, 1); };
    },
    toast: (message) => { ask('toast', String(message)); },
    addStyle(css) {
      const id = ++last;
      ask('style', id, String(css));
      return () => { ask('style', id, null); };
    },
    storage: {
      get: (key, normal) => { const value = ask('load', String(key)); return value === null ? normal : value; },
      set: (key, value) => { ask('save', String(key), value === undefined ? null : value); },
    },
    getTrack: () => ask('track'),
    isPlaying: () => ask('state').playing,
    audio: () => audio,
    sameTrack: (a, b) => ask('same', a, b),
    trackKey: (track) => ask('key', track),
    shuffle: {
      isOn: () => ask('state').shuffle,
      setProvider(run) {
        const mine = provider = typeof run === 'function' ? run : null;
        ask('provider', !!provider);
        return () => { if (provider === mine) { provider = null; ask('provider', false); } };
      },
    },
    panel(options) {
      const now = { ...options }, own = {};
      for (const name of ['onOpen', 'onClose', 'onClick']) { own[name] = now[name]; delete now[name]; }
      Object.assign(clicks, { open: own.onOpen, close: own.onClose, click: own.onClick });
      ask('panel', now);
      return { set(changes) { ask('panel', Object.assign(now, changes)); }, remove() { ask('panel', null); } };
    },
    files: { save: (name, content) => wait('save-file', String(name), String(content)), open: () => wait('open-file') },
    queue: {
      get: () => ask('queue'), getIndex: () => ask('state').index, getContext: () => ask('state').context,
      append: (tracks) => ask('append', Array.isArray(tracks) ? tracks : []),
    },
    library: { favorites: () => ask('favorites'), history: () => ask('history'), stats: () => ask('stats'), log: () => ask('log-list') },
    player: {
      play: () => { ask('play'); }, pause: () => { ask('pause'); }, next: () => { ask('next'); }, previous: () => { ask('previous'); },
      seek: (to) => { ask('seek', Number(to)); }, setVolume: (to) => { ask('volume', Number(to)); },
    },
    api: { search: (query, options) => wait('search', String(query), options || {}), vibe: (body) => wait('vibe', body || {}) },
  };
  const log = (...args) => { ask('log', text(args)); };
  Object.assign(globalThis, {
    setTimeout: later(false), setInterval: later(true), clearTimeout: forget, clearInterval: forget,
    console: { log, info: log, debug: log, warn: log, error: log },
  });
  return {
    start() {
      const result = new Function('Riff', 'plugin', code)(Riff, plugin);
      stop = result && typeof result.stop === 'function' ? () => result.stop() : null;
      emit('ready');
    },
    stop() { if (stop) stop(); },
    event(name, raw) {
      const data = JSON.parse(raw);
      if (name === 'panel') { if (clicks[data.what]) guard(clicks[data.what], data.id, data.index); return; }
      if (name === 'pick') {
        if (provider) guard(async () => { ask('pick', data.key, await provider(data) || null); });
        return;
      }
      if (name === 'seeked') { sound('seeking'); sound('seeked'); return; }
      emit(name, data);
      if (name === 'trackchange') sound('loadstart');
      if (name === 'pause') sound('pause');
      if (name === 'play') { sound('play'); sound('playing'); }
    },
    answer(id, data) {
      const entry = waiting.get(id), reply = JSON.parse(data);
      waiting.delete(id);
      if (entry) reply.error ? entry.fail(new Error(reply.error)) : entry.done(reply.tracks || reply.value);
    },
    tick() {
      for (const [id, timer] of [...timers]) {
        if (timer.at > Date.now() || !timers.has(id)) continue;
        if (timer.every) timer.at = Date.now() + timer.every; else timers.delete(id);
        guard(timer.run);
      }
    },
    wait: () => timers.size ? Math.max(0, Math.min(...[...timers.values()].map((t) => t.at)) - Date.now()) : -1,
  };
}
