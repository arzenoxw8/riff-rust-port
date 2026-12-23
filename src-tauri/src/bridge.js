(() => {
  const { token, platform, drag, welcomeDrag, missingFonts, software, pitchWorklet } = __RIFF_BOOT__;
  if (location.protocol !== 'file:') return;

  const base = platform === 'win32' ? 'http://riff.localhost/' : 'riff://localhost/';
  const listeners = new Map();
  let zoom = 1;

  const invoke = async (channel, ...args) => {
    const reply = await fetch(base + encodeURIComponent(channel), { method: 'POST', body: JSON.stringify(args) });
    if (!reply.ok) throw new Error(await reply.text());
    return reply.json();
  };
  const send = (channel, ...args) => { invoke(channel, ...args).catch(() => {}); };
  const sendSync = (channel, ...args) => {
    const request = new XMLHttpRequest();
    request.open('POST', base + encodeURIComponent(channel), false);
    request.send(JSON.stringify(args));
    return JSON.parse(request.responseText);
  };
  const on = (channel) => (callback) => {
    if (!listeners.has(channel)) listeners.set(channel, []);
    listeners.get(channel).push(callback);
  };
  Object.defineProperty(window, '__riffEmit', {
    value: (channel, payload) => {
      for (const callback of listeners.get(channel) || []) {
        try { callback(payload); } catch (error) { console.error(error); }
      }
    }
  });

  let parsers = null;
  const parseLyrics = async (payload) => {
    const failed = { success: false, format: 'plain', lyrics: [], songwriters: [] };
    try {
      const raw = payload && typeof payload.raw === 'string' ? payload.raw : '';
      const durationMs = Number(payload && payload.durationMs) > 0 ? Number(payload.durationMs) : 0;
      if (!raw.trim()) return failed;
      parsers ||= import(new URL('../../vendor/braccato/parsers.js', location.href).href);
      const mod = await parsers;
      const format = mod.detectFormat(raw);
      const parser = mod.detectParser(raw);
      const gap = { instrumentalGapMs: 5000 };
      let lyrics = [];
      if (format === 'ttml') lyrics = mod.parseTTMLContent(raw, durationMs > 0 ? { songDurationMs: durationMs, ...gap } : gap)?.lyrics;
      else if (format === 'lrc') lyrics = mod.parseLRC(raw, durationMs, gap);
      else if (format === 'qrc') lyrics = mod.parseQRC(raw, durationMs, { title: payload.title || '', artist: payload.artist || '' });
      else if (parser && typeof parser.parse === 'function') lyrics = parser.parse(raw, durationMs);
      const meta = parser && typeof parser.metadata === 'function' ? parser.metadata(raw) : null;
      const plain = JSON.parse(JSON.stringify({ lyrics: Array.isArray(lyrics) ? lyrics : [], songwriters: meta?.songwriters || [] }));
      return { success: true, format, ...plain };
    } catch (error) {
      return { ...failed, error: error && error.message ? error.message : String(error) };
    }
  };

  const requests = {
    getServerPort: 'get-server-port', setAppProxy: 'set-app-proxy', getGpuCompositing: 'get-gpu-compositing',
    pickMedia: 'pick-media', importAudioFiles: 'import-audio-files', pickLocalFiles: 'pick-local-files',
    pickLocalFolder: 'pick-local-folder', rescanLocalMetadata: 'rescan-local-metadata',
    discordRpcGetEnabled: 'discord-rpc-get-enabled', discordRpcGetConnected: 'discord-rpc-get-connected',
    discordRpcReconnect: 'discord-rpc-reconnect', getCacheSize: 'get-cache-size', clearCache: 'clear-cache',
    getCacheLimit: 'get-cache-limit', setCacheLimit: 'set-cache-limit', getDataDir: 'get-data-dir',
    pickDataDir: 'pick-data-dir', getDownloadDir: 'get-download-dir', pickDownloadDir: 'pick-download-dir',
    getAppVersion: 'get-app-version', getMultiInstance: 'get-multi-instance',
    getGlobalShortcuts: 'get-global-shortcuts', getAutoMiniOnMinimize: 'get-auto-mini-on-minimize',
    toggleMiniWindow: 'toggle-mini-window', setMiniLyrics: 'set-mini-lyrics', getLauncherInfo: 'launcher-info',
    installLauncher: 'install-launcher', listThemes: 'themes-list', importThemes: 'themes-import',
    installThemeRaw: 'themes-install-raw', listPlugins: 'plugins-list', importPlugins: 'plugins-import',
    installPluginRaw: 'plugins-install-raw', mktFetch: 'mkt-fetch', getAppCss: 'read-app-css',
    getDiagnostics: 'get-diagnostics', getAudioOutputInfo: 'get-audio-output-info', googleLogin: 'google-login',
    googleLogout: 'google-logout', googleAuthStatus: 'google-auth-status', googleAccountInfo: 'google-account-info',
    googleImportLibrary: 'google-import-library', youtubePlaybackLogin: 'youtube-playback-login',
    youtubePlaybackLogout: 'youtube-playback-logout', youtubePlaybackStatus: 'youtube-playback-status',
    savePlaylistsJson: 'save-playlists-json', showPlaylistContextMenu: 'show-playlist-context-menu',
    accountExport: 'account-export', accountImport: 'account-import', readLegacyStorageJson: 'read-legacy-storage-json',
    readCacheFile: 'cache-read', checkForUpdates: 'update-check', getMemoryUsage: 'memory-usage'
  };
  const messages = {
    minimizeWindow: 'window-minimize', maximizeWindow: 'window-maximize', closeWindow: 'window-close',
    discordRpcUpdate: 'discord-rpc-update', discordRpcClear: 'discord-rpc-clear',
    discordRpcSetEnabled: 'discord-rpc-set-enabled', restartApp: 'restart-app',
    setTrayOnClose: 'set-tray-on-close', setMultiInstance: 'set-multi-instance',
    setGlobalShortcuts: 'set-global-shortcuts', setAutoMiniOnMinimize: 'set-auto-mini-on-minimize',
    setWindowButtonsVisible: 'set-window-buttons-visible', setMediaKeys: 'set-media-keys',
    mediaKeysActive: 'media-keys-active', welcomeFinish: 'welcome-finish', setThemeEnabled: 'themes-set-enabled',
    disableAllThemes: 'themes-disable-all', removeTheme: 'themes-remove', setPluginEnabled: 'plugins-set-enabled',
    disableAllPlugins: 'plugins-disable-all', openPluginsFolder: 'plugins-open-folder', removePlugin: 'plugins-remove',
    openExternal: 'open-external', openLogsFolder: 'open-logs-folder', storageSaveBatch: 'storage-save-batch',
    writeCacheFile: 'cache-write', clearWebFrameCache: 'clear-memory-cache',
    updateAction: 'update-action', installUpdateNow: 'install-update-now'
  };
  const events = {
    onWindowVisibility: 'window-visibility', onMiniWindowState: 'mini-window-state',
    onMediaCommand: 'media-command', onMediaControl: 'media-control', onWelcomeResult: 'welcome-result',
    onYoutubePlaybackAuth: 'youtube-playback-auth', onUpdateAvailable: 'update-available',
    onUpdateDownloaded: 'update-downloaded', onUpdateProgress: 'update-progress', onUpdateError: 'update-error'
  };
  const api = {
    serverToken: token,
    platform,
    isWindows: platform === 'win32',
    setDataDir: (dir, move) => invoke('set-data-dir', { dir, move }),
    setDownloadDir: (dir) => invoke('set-download-dir', { dir }),
    resetDownloadDir: () => invoke('set-download-dir', { reset: true }),
    logError: (level, message, stack) => send('log-error', { level, message, stack }),
    setZoomFactor: (factor) => { if (factor > 0) setZoom(factor); },
    getZoomFactor: () => zoom,
    storageInitSync: () => sendSync('storage-get-all-sync'),
    storageSaveSync: (data) => sendSync('storage-save-sync', data),
    parseBraccatoLyrics: parseLyrics,
    lanSync: {
      getInfo: () => invoke('lanSync:getInfo'),
      scanDevices: () => invoke('lanSync:scanDevices'),
      connectIp: (target) => invoke('lanSync:connectIp', target),
      handoffToDevice: (payload) => invoke('lanSync:handoffToDevice', payload),
      pullFromDevice: (payload) => invoke('lanSync:pullFromDevice', payload),
      mergeWithDevice: (payload) => invoke('lanSync:mergeWithDevice', payload),
      updatePlaybackState: (payload) => send('lanSync:updatePlaybackState', payload),
      replyState: (requestId, state) => send('lanSync:stateReply', { requestId, state }),
      replyMerge: (requestId, result) => send('lanSync:mergeReply', { requestId, result }),
      onRemoteHandoff: on('lanSync:remoteHandoff'),
      onMergeRequest: on('lanSync:mergeRequest'),
      onStateRequest: on('lanSync:stateRequest')
    }
  };
  for (const [name, channel] of Object.entries(requests)) api[name] = (...args) => invoke(channel, ...args);
  for (const [name, channel] of Object.entries(messages)) api[name] = (...args) => send(channel, ...args);
  for (const [name, channel] of Object.entries(events)) api[name] = on(channel);
  Object.defineProperty(window, 'electronAPI', { value: Object.freeze(api) });

  if (platform === 'linux') {
    const native = navigator.mediaDevices;
    const devices = native || new EventTarget();
    const listNative = native && native.enumerateDevices ? native.enumerateDevices.bind(native) : async () => [];
    devices.enumerateDevices = async () => (await invoke('audio-outputs').catch(() => null)) || listNative();
    if (!native) Object.defineProperty(navigator, 'mediaDevices', { value: devices });
    on('audio-devices-changed')(() => devices.dispatchEvent(new Event('devicechange')));

    let sink = '';
    let pending = 0;
    const route = () => {
      clearTimeout(pending);
      pending = setTimeout(() => send('select-audio-output', sink), 250);
    };
    const setSinkId = async function (id) {
      sink = String(id || '');
      Object.defineProperty(this, 'sinkId', { value: sink, configurable: true });
      await invoke('select-audio-output', sink);
    };
    HTMLMediaElement.prototype.setSinkId = setSinkId;
    if (window.AudioContext) AudioContext.prototype.setSinkId = setSinkId;
    document.addEventListener('playing', () => { if (sink) route(); }, true);
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = function () {
      if (sink) this.addEventListener('playing', route, { once: true });
      return play.call(this);
    };

    const clipboard = navigator.clipboard || {};
    clipboard.writeText = async (text) => { await invoke('clipboard-write', String(text)); };
    if (!navigator.clipboard) Object.defineProperty(navigator, 'clipboard', { value: clipboard });
  }

  const missing = new Set(missingFonts.map((name) => name.toLowerCase()));
  const setProperty = CSSStyleDeclaration.prototype.setProperty;
  CSSStyleDeclaration.prototype.setProperty = function (name, value, ...rest) {
    if (missing.size && /font-family$/.test(name) && typeof value === 'string') {
      const known = value.split(',').filter((font) => !missing.has(font.trim().replace(/^["']|["']$/g, '').toLowerCase()));
      value = known.join(',').trim() || value;
    }
    return setProperty.call(this, name, value, ...rest);
  };

  const solidPanels = `
    body:not(.mini) :is(.playbar,.rail-drawer,.sb-inline-presets-sheet,.sb-float-popover,.settings-view,.settings-card,.dialog-card,.modal-card,
    .audio-menu-card,.m3-dropdown-menu,.m3-dropdown-panel,.riff-ctx-menu,.np-queue-panel,.search-history-panel,
    .sp-chart-country-menu,.lyrics-action-sheet,.lyrics-panel-sheet,.lan-sync-popup,.riff-tg-tip,.track-unavail-tip,
    .tvk-dropdown-menu,.rp-dropdown-menu,.tvk-fx-menu,#riff#riff#riff#riff){background-image:linear-gradient(var(--md-sys-color-surface-container) 0 0),
    linear-gradient(var(--md-sys-color-background-solid,#0a0a0a) 0 0)!important}`;
  const baseStyle = document.createElement('style');
  const source = new URL('../../vendor/monaco/vs/base/browser/ui/codicons/codicon/codicon.ttf', location.href).href;
  baseStyle.textContent = missingFonts
    .map((name) => `@font-face{font-family:"${name}";src:url("${source}");unicode-range:U+10FFFF}`)
    .join('') + `
    :where(button,input,select,textarea){font-size:13.3333px;color:#000}
    :where(input){min-width:0}
    .btn-play-pause:not(.is-loading):not(.buffering) .play-loading-dots *{animation-play-state:paused!important}
${software ? solidPanels : ''}`;
  const place = () => {
    if (document.head && !baseStyle.isConnected) document.head.prepend(baseStyle);
    return baseStyle.isConnected;
  };
  if (!place()) {
    const watcher = new MutationObserver(() => { if (place()) watcher.disconnect(); });
    watcher.observe(document, { childList: true, subtree: true });
  }

  if (platform === 'linux') {
    const routes = new WeakMap();
    const modules = new WeakMap();
    const media = HTMLMediaElement.prototype;
    const loadPitch = (context) => {
      if (!modules.has(context)) {
        const url = URL.createObjectURL(new Blob([pitchWorklet], { type: 'text/javascript' }));
        modules.set(context, context.audioWorklet.addModule(url).finally(() => URL.revokeObjectURL(url)));
      }
      return modules.get(context);
    };
    const tune = async (element, route) => {
      const ratio = () => (route.preservesPitch ? 1 : element.playbackRate || 1);
      if (ratio() !== 1 && !route.shifter) {
        await loadPitch(route.source.context);
        if (ratio() !== 1 && !route.shifter) {
          route.shifter = new AudioWorkletNode(route.source.context, 'riff-pitch', { outputChannelCount: [2] });
          route.shifter.connect(route.output);
          route.source.disconnect();
          route.source.connect(route.shifter);
        }
      }
      if (!route.shifter) return;
      if (ratio() !== 1) {
        route.shifter.port.postMessage(ratio());
        return;
      }
      route.source.disconnect();
      route.source.connect(route.output);
      route.shifter.disconnect();
      route.shifter.port.postMessage(null);
      route.shifter = null;
    };
    const setters = {
      volume: (route, value) => { route.volume = Number(value); },
      muted: (route, value) => { route.muted = !!value; },
      preservesPitch: (route, value) => { route.preservesPitch = !!value; }
    };
    for (const [name, store] of Object.entries(setters)) {
      const { get, set, ...rest } = Object.getOwnPropertyDescriptor(media, name);
      Object.defineProperty(media, name, {
        ...rest,
        get() { return routes.has(this) ? routes.get(this)[name] : get.call(this); },
        set(value) {
          const route = routes.get(this);
          if (!route || name !== 'preservesPitch') set.call(this, value);
          if (!route) return;
          store(route, value);
          if (name === 'preservesPitch') tune(this, route);
          else route.output.gain.value = route.muted ? 0 : route.volume;
        }
      });
    }
    const createSource = AudioContext.prototype.createMediaElementSource;
    AudioContext.prototype.createMediaElementSource = function (element) {
      const { volume, muted, preservesPitch } = element;
      const route = { volume, muted, preservesPitch, source: createSource.call(this, element), output: this.createGain() };
      element.preservesPitch = true;
      route.source.connect(route.output);
      route.output.gain.value = muted ? 0 : volume;
      routes.set(element, route);
      element.addEventListener('ratechange', () => tune(element, route));
      tune(element, route);
      return route.output;
    };
  }

  const draggable = (event) => {
    const target = event.target instanceof Element ? event.target : null;
    return target && getComputedStyle(target).getPropertyValue('--riff-drag').trim() === 'drag';
  };
  if (platform !== 'darwin') {
    let grab = null;
    let pressed = { at: -Infinity };
    window.addEventListener('mousedown', (event) => {
      if (event.button !== 0 || !draggable(event)) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      const press = { x: event.screenX, y: event.screenY, at: event.timeStamp };
      const near = Math.abs(press.x - pressed.x) < 5 && Math.abs(press.y - pressed.y) < 5;
      const again = near && press.at - pressed.at < 500;
      pressed = again ? { at: -Infinity } : press;
      grab = again ? null : press;
      if (again) send('window-maximize');
    }, true);
    window.addEventListener('mousemove', (event) => {
      if (!grab) return;
      const moved = Math.abs(event.screenX - grab.x) + Math.abs(event.screenY - grab.y) > 3;
      if (event.buttons & 1 && !moved) return;
      grab = null;
      if (event.buttons & 1) send('window-drag');
    }, true);
    window.addEventListener('mouseup', () => { grab = null; }, true);
    for (const type of ['mouseup', 'click', 'dblclick']) {
      window.addEventListener(type, (event) => {
        if (event.button === 0 && draggable(event)) event.stopImmediatePropagation();
      }, true);
    }
  }

  const setZoom = (factor) => {
    zoom = Math.min(5, Math.max(0.25, factor));
    send('set-zoom', zoom);
  };
  const accelerators = {
    'ctrl+KeyR': () => location.reload(),
    'ctrl+shift+KeyR': () => location.reload(),
    'ctrl+shift+KeyI': () => send('toggle-devtools'),
    'ctrl+Digit0': () => setZoom(1),
    'ctrl+Equal': () => setZoom(zoom * 1.2 ** 0.5),
    'ctrl+shift+Equal': () => setZoom(zoom * 1.2 ** 0.5),
    'ctrl+Minus': () => setZoom(zoom / 1.2 ** 0.5),
    'ctrl+KeyM': () => send('window-minimize'),
    'ctrl+KeyW': () => send('window-close'),
    'ctrl+KeyQ': () => send('app-quit'),
    F11: () => send('window-fullscreen')
  };

  const track = () => {
    const song = typeof state === 'object' && state ? state.currentTrack : null;
    const audio = document.getElementById('native-audio');
    const cover = song && typeof getTrackThumbUrl === 'function' ? getTrackThumbUrl(song) : '';
    const length = audio && Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : Number(song && song.duration) || 0;
    return {
      title: song ? String(song.title || '') : '',
      artist: song ? String(song.artist || '') : '',
      art: cover ? new URL(cover, location.href).href : '',
      playing: Boolean(audio && !audio.paused && !audio.ended && audio.readyState > 2),
      favorite: Boolean(document.querySelector('#btn-toggle-fav:is(.active,.is-fav,.favorited)')),
      position: audio ? audio.currentTime : 0,
      duration: length
    };
  };
  let popup = false;
  let sent = '';
  const report = (force) => {
    if (!popup) return;
    const now = track();
    const key = JSON.stringify([now.title, now.artist, now.art, now.playing, now.favorite, Math.round(now.duration), Math.floor(now.position / 10)]);
    if (!force && key === sent) return;
    sent = key;
    send('notch-track', now);
  };
  on('notch')((message) => {
    const audio = document.getElementById('native-audio');
    if ('active' in message) popup = message.active;
    if (message.favorite) document.getElementById('btn-toggle-fav')?.click();
    if ('seek' in message && audio) audio.currentTime = message.seek;
    report(true);
    if (message.favorite) setTimeout(() => report(true), 120);
  });
  for (const name of ['play', 'playing', 'pause', 'waiting', 'ended', 'emptied', 'seeked', 'durationchange', 'timeupdate']) {
    document.addEventListener(name, () => report(name === 'seeked'), true);
  }

  document.addEventListener('DOMContentLoaded', () => {
    window.addEventListener('keydown', (event) => {
      if (event.defaultPrevented || event.altKey) return;
      const key = `${event.ctrlKey || event.metaKey ? 'ctrl+' : ''}${event.shiftKey ? 'shift+' : ''}${event.code}`;
      if (!Object.hasOwn(accelerators, key)) return;
      event.preventDefault();
      accelerators[key]();
    });
    const style = document.createElement('style');
    style.textContent = location.pathname.endsWith('welcome.html') ? welcomeDrag : drag;
    document.head.appendChild(style);
    setTimeout(() => send('page-ready'), 30);
  });
  window.addEventListener('load', () => send('page-loaded'));
})();
