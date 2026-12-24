const HOUR = 3600000;
const pad = (n) => String(n).padStart(2, '0');
const num = (n) => String(n).replace(/\B(?=(\d{3})+$)/g, ',');
const plus = (n) => (Number.isFinite(+n) && +n > 0 ? +n : 0);
const clean = (text) => String(text || '').trim().replace(/\s+/g, ' ');
const sum = (list) => list.reduce((all, n) => all + n, 0);
const dayOf = (d) => d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate());
const code = () => Array.from({ length: 32 }, () => Math.floor(Math.random() * 16).toString(16)).join('');
const part = (origin) => ({ origin, tracks: {}, hours: Array(48).fill(0) });
const partsOf = (day) => day.layers || [{ origin: day.origin || 'legacy', tracks: day.tracks, hours: day.hours }];
const kindOf = (key, track) => (/^(local|file):/i.test(key) || (track && (track.platform === 'local' || track.isLocal)) ? 'local' : 'stream');
const monthKey = (month) => (db.bank ? 'm4.' + db.bank + '.' : 'm3.') + month;
const short = (ms) => {
  const s = Math.floor(ms / 1000), h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60;
  return h ? h + 'h ' + pad(m) + 'm' : m ? m + 'm ' + pad(s % 60) + 's' : s + 's';
};
const long = (ms) => num(Math.floor(ms / HOUR)) + 'h ' + pad(Math.floor(ms / 60000) % 60) + 'm ' + pad(Math.floor(ms / 1000) % 60) + 's';

let db = Riff.storage.get('index3', null) || { rows: [], months: [], until: 0 };
let ids, months, totals, grand;
let changed = !db.device;
const dirty = new Set();
db.device = db.device || code();
db.until = Math.max(plus(db.until), plus(Riff.storage.get('through3', 0)));

function load(read) {
  ids = new Map(db.rows.map(([key], i) => [key, i]));
  totals = db.rows.map((row) => plus(row[3]));
  months = new Map(db.months.map((month) => [month, read(month)]));
  for (const days of months.values()) {
    for (const day of Object.values(days)) {
      for (const [i, ms] of Object.entries(day.tracks)) if (db.rows[i]) totals[i] += plus(ms);
    }
  }
  grand = sum(totals);
}

function remember(key, track) {
  let i = ids.get(key);
  if (i === undefined) {
    i = db.rows.push([key, '', '', 0, kindOf(key, track)]) - 1;
    ids.set(key, i);
    totals.push(0);
    changed = true;
  }
  const row = db.rows[i], title = clean(track && track.title), artist = clean(track && track.artist);
  if (title && title !== row[1]) { row[1] = title; changed = true; }
  if (artist && artist !== row[2] && !/^unknown( artist)?$/i.test(artist)) { row[2] = artist; changed = true; }
  return i;
}

function add(i, ms, when, origin) {
  if (!(ms > 0)) return;
  totals[i] += ms;
  grand += ms;
  if (!when) { db.rows[i][3] += ms; changed = true; return; }
  const date = new Date(when), name = dayOf(date), month = name.slice(0, 7);
  if (!months.has(month)) { months.set(month, {}); db.months.push(month); changed = true; }
  const days = months.get(month), day = days[name] = days[name] || part(origin);
  const targets = [day];
  if (!day.layers && (day.origin || 'legacy') !== origin) day.layers = JSON.parse(JSON.stringify(partsOf(day)));
  if (day.layers) {
    let own = day.layers.find((p) => p.origin === origin);
    if (!own) day.layers.push(own = part(origin));
    targets.push(own);
  }
  const hour = date.getHours() + (db.rows[i][4] === 'local' ? 24 : 0);
  for (const p of targets) { p.tracks[i] = (p.tracks[i] || 0) + ms; p.hours[hour] += ms; }
  dirty.add(month);
}

function commit() {
  if (!changed && !dirty.size) return;
  db.until = Date.now();
  if (changed) Riff.storage.set('index3', db);
  for (const month of dirty) Riff.storage.set(monthKey(month), months.get(month));
  Riff.storage.set('through3', db.until);
  changed = false;
  dirty.clear();
}

function importOld() {
  const records = Riff.library.stats() || {}, plays = new Map();
  for (const play of Riff.library.log() || []) {
    if (!play || !play.id || !plus(play.sec) || !plus(play.ts) || play.ts > Date.now() + 60000) continue;
    const key = String(play.id);
    plays.set(key, (plays.get(key) || []).concat(play));
  }
  for (const key of new Set([...Object.keys(records), ...plays.keys()])) {
    const list = plays.get(key) || [], fresh = list.filter((p) => p.ts > db.until);
    if (db.restored && !fresh.length) continue;
    const i = remember(key, list[list.length - 1]);
    const heard = plus(records[key] && records[key].totalMs), last = plus(records[key] && records[key].lastPlayed);
    const logged = sum(fresh.map((p) => Math.round(p.sec * 1000)));
    let extra = heard ? Math.max(0, Math.round(heard) - totals[i]) : logged;
    if (db.until && totals[i] > 0 && ((last && last <= db.until) || (!heard && !fresh.length))) extra = 0;
    if (db.restored) extra = logged;
    for (const play of fresh) {
      const ms = Math.min(extra, Math.round(play.sec * 1000));
      add(i, ms, play.ts, 'legacy');
      extra -= ms;
    }
    add(i, extra, 0);
  }
}

function nameTracks() {
  for (const track of [...Riff.library.history(), ...Riff.library.favorites(), Riff.getTrack()]) {
    if (!track) continue;
    for (const key of [Riff.trackKey(track), String(track.id || '')]) if (ids.has(key)) remember(key, track);
  }
}

const media = Riff.audio();
let before = null;
function sample() {
  const track = Riff.getTrack(), key = track ? Riff.trackKey(track) : '';
  const now = Date.now(), at = media.currentTime, rate = media.playbackRate || 1, moving = !!key && !media.paused;
  if (before && before.key === key && now > before.now) {
    const passed = now - before.now, heard = (at - before.at) * 1000 / before.rate;
    if (heard > 0 && heard <= passed * 1.6 + 650) {
      const i = remember(key, track);
      for (let from = now - Math.min(passed, Math.round(heard)); from < now;) {
        const until = Math.min(now, new Date(from).setMinutes(60, 0, 0));
        add(i, until - from, from, db.device);
        from = until;
      }
    }
  }
  before = moving ? { key, now, at, rate } : null;
}

const RANGES = ['Today', '7 days', '30 days', 'All time'], SOURCES = ['All music', 'Local files', 'Streaming'];
const DAYS = [1, 7, 30, 0], WEEK = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
let range = 3, source = 0, rank = 0, artist = '', open = false, backups = false, pending = null, message = '', shown = [];

const accepts = (i) => !source || (db.rows[i][4] === 'local') === (source === 1);
function daySum(day, into) {
  let all = 0;
  for (const [i, ms] of Object.entries(day ? day.tracks : {})) {
    if (!db.rows[i] || !accepts(i)) continue;
    all += ms;
    if (into) into.set(+i, (into.get(+i) || 0) + ms);
  }
  return all;
}

function stats() {
  const now = new Date(), heard = new Map(), bars = [];
  let active = 0;
  if (range === 3) {
    totals.forEach((ms, i) => { if (ms > 0 && accepts(i)) heard.set(i, ms); });
    for (let back = 11; back >= 0; back--) {
      const d = new Date(now.getFullYear(), now.getMonth() - back, 1), name = MONTHS[d.getMonth()];
      const days = months.get(dayOf(d).slice(0, 7)) || {};
      bars.push([name + ' ' + d.getFullYear(), sum(Object.values(days).map((day) => daySum(day))), name]);
    }
  }
  for (let back = DAYS[range] - 1; back >= 0; back--) {
    const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() - back, 12), name = dayOf(d);
    const day = (months.get(name.slice(0, 7)) || {})[name], ms = daySum(day, heard);
    if (ms > 0) active++;
    if (range === 0) {
      for (let h = 0; h < 24; h++) bars.push([pad(h) + ':00', day ? (source === 1 ? 0 : day.hours[h]) + (source === 2 ? 0 : day.hours[h + 24]) : 0, pad(h) + ':00']);
    } else {
      const label = MONTHS[d.getMonth()] + ' ' + d.getDate();
      bars.push([label, ms, range === 1 ? WEEK[d.getDay()] : label]);
    }
  }
  const artists = new Map(), tracks = [];
  let local = 0;
  for (const [i, ms] of heard) {
    const [, title, name, , kind] = db.rows[i], key = name.toLowerCase();
    if (kind === 'local') local += ms;
    if (key) artists.set(key, { name, key, ms: (artists.has(key) ? artists.get(key).ms : 0) + ms });
    if (title) tracks.push({ name: title, sub: name, key, ms });
  }
  const order = (list) => list.sort((a, b) => b.ms - a.ms);
  return { ms: sum([...heard.values()]), local, active, bars, count: heard.size, artists: order([...artists.values()]), tracks: order(tracks.filter((t) => !artist || t.key === artist)) };
}

function statsView() {
  const data = stats(), best = data.artists[0], peak = Math.max(...data.bars.map((b) => b[1]));
  const share = (ms) => Math.round(ms / (data.ms || 1) * 100) + '%';
  const third = range === 1 || range === 2 ? { value: String(data.active), label: 'Active days' }
    : source ? { value: share(best ? best.ms : 0), label: 'Top artist share' } : { value: share(data.local), label: 'Local files' };
  const ticks = [[0, 6, 12, 18, 23], [0, 1, 2, 3, 4, 5, 6], [0, 7, 14, 21, 29], [0, 3, 6, 9, 11]][range];
  shown = (rank ? data.tracks : data.artists).slice(0, 20);
  const view = [
    { type: 'tabs', id: 'range', items: RANGES, active: range },
    { type: 'card', tone: 'accent', items: [
      { type: 'text', size: 'small', tone: 'muted', text: 'Listening time' },
      { type: 'text', size: 'big', text: long(data.ms) },
      { type: 'line' },
      { type: 'row', items: [
        { type: 'column', items: [{ type: 'text', size: 'small', tone: 'muted', text: 'Top artist' }, { type: 'text', size: 'title', text: best ? best.name : 'No artist yet' }] },
        { type: 'text', tone: 'accent', text: best ? short(best.ms) : '' },
      ] },
    ] },
    { type: 'numbers', items: [{ value: num(data.artists.length), label: 'Artists' }, { value: num(data.count), label: 'Tracks' }, third] },
    { type: 'card', items: [
      { type: 'row', items: [
        { type: 'text', text: ['By hour', 'Last 7 days', 'Last 30 days', 'Last 12 months'][range] },
        { type: 'text', size: 'small', tone: 'muted', text: peak ? 'Peak · ' + data.bars.find((b) => b[1] === peak)[0] : '' },
      ] },
      { type: 'bars', items: data.bars.map(([label, value]) => ({ label: label + ' · ' + short(value), value })), ticks: ticks.map((i) => data.bars[i][2]) },
    ] },
    { type: 'tabs', id: 'rank', items: ['Artists', 'Tracks'], active: rank },
  ];
  if (artist) view.push({ type: 'button', id: 'back', label: '‹ ' + ((data.artists.find((a) => a.key === artist) || {}).name || 'Artists') });
  if (shown.length) view.push({ type: 'list', id: rank ? '' : 'artist', items: shown.map((r) => ({ title: r.name, subtitle: r.sub || '', value: short(r.ms), part: r.ms / shown[0].ms })) });
  else view.push({ type: 'text', tone: 'muted', text: data.ms ? 'No names saved for this music' : 'No listening data' });
  return view;
}

function backupView() {
  const count = totals.filter((ms) => ms > 0).length;
  const view = [{ type: 'card', tone: 'accent', items: [
    { type: 'text', size: 'small', tone: 'muted', text: 'All music · All time' },
    { type: 'text', size: 'big', text: long(grand) },
    { type: 'text', size: 'small', tone: 'muted', text: num(count) + (count === 1 ? ' track' : ' tracks') + ' · ' + months.size + (months.size === 1 ? ' month' : ' months') },
  ] }];
  if (pending) {
    const line = (label, ms) => ({ type: 'row', items: [{ type: 'text', text: label }, { type: 'text', tone: 'accent', text: long(ms) }] });
    view.push({ type: 'card', items: [
      { type: 'text', size: 'small', tone: 'muted', text: pending.name },
      line('In file', pending.data.totalMs),
      line(pending.merging ? 'After merge' : 'After replacement', pending.total),
      { type: 'row', items: [{ type: 'button', id: 'cancel', label: 'Cancel' }, { type: 'button', id: 'apply', look: 'accent', label: pending.merging ? 'Merge stats' : 'Replace stats' }] },
    ] });
  } else {
    for (const [id, label, about] of [['export', 'Export', 'Save all stats to a file'], ['import', 'Import', 'Replace the stats with a file'], ['merge', 'Merge', 'Add a file from another computer']]) {
      view.push({ type: 'row', items: [{ type: 'text', text: about }, { type: 'button', id, label }] });
    }
  }
  if (message) view.push({ type: 'text', tone: 'accent', wrap: true, text: message });
  return view;
}

const need = (ok) => { if (!ok) throw new Error('This is not a valid Listening Stats backup'); };
const isMap = (x) => !!x && typeof x === 'object' && !Array.isArray(x);
const isTime = (n) => Number.isSafeInteger(n) && n >= 0;

function snapshot() {
  const days = {};
  for (const list of months.values()) for (const [name, day] of Object.entries(list)) days[name] = partsOf(day);
  return { format: 'Listening Stats', version: 1, exportedAt: new Date().toISOString(), totalMs: grand, tracks: db.rows, days };
}

function check(file) {
  need(isMap(file) && file.format === 'Listening Stats' && file.version === 1 && Array.isArray(file.tracks) && isMap(file.days));
  let total = 0;
  const seen = new Set();
  for (const row of file.tracks) {
    need(Array.isArray(row) && row.length === 5 && row.slice(0, 3).every((s) => typeof s === 'string') && row[0].trim() && !seen.has(row[0]));
    need(isTime(row[3]) && ['local', 'stream'].includes(row[4]));
    seen.add(row[0]);
    total += row[3];
  }
  for (const [name, parts] of Object.entries(file.days)) {
    need(/^\d{4}-\d{2}-\d{2}$/.test(name) && dayOf(new Date(+name.slice(0, 4), name.slice(5, 7) - 1, +name.slice(8), 12)) === name);
    need(Array.isArray(parts) && parts.length && new Set(parts.map((p) => p && p.origin)).size === parts.length);
    for (const p of parts) {
      need(isMap(p) && /^(legacy|[0-9a-f]{32})$/.test(p.origin) && isMap(p.tracks) && Array.isArray(p.hours) && p.hours.length === 48 && p.hours.every(isTime));
      for (const [i, ms] of Object.entries(p.tracks)) need(/^(0|[1-9]\d*)$/.test(i) && +i < file.tracks.length && isTime(ms));
      need(sum(Object.values(p.tracks)) === sum(p.hours));
      total += sum(p.hours);
    }
  }
  need(total === file.totalMs && isTime(total));
  return file;
}

function join(a, b, rows) {
  const out = { origin: a.origin, tracks: { ...a.tracks }, hours: a.hours.map((ms, h) => Math.max(ms, b.hours[h])) };
  for (const [i, ms] of Object.entries(b.tracks)) out.tracks[i] = Math.max(ms, out.tracks[i] || 0);
  for (const start of [0, 24]) {
    const wanted = sum(Object.entries(out.tracks).filter(([i]) => (rows[i][4] === 'local') === (start === 24)).map(([, ms]) => ms));
    const all = sum(out.hours.slice(start, start + 24));
    let used = 0, given = 0;
    for (let h = start; h < start + 24; h++) {
      used += out.hours[h];
      const target = all ? Math.round(wanted * (used / all)) : wanted;
      out.hours[h] = target - given;
      given = target;
    }
  }
  return out;
}

function combine(files) {
  const rows = [], places = new Map(), days = new Map(), calendar = new Map();
  for (const file of files) {
    const order = file.tracks.map(([key, title, name, base, kind]) => {
      if (!places.has(key)) places.set(key, rows.push([key, title, name, base, kind]) - 1);
      const row = rows[places.get(key)];
      row[1] = row[1] || title;
      row[2] = row[2] || name;
      row[3] = Math.max(row[3], base);
      if (kind === 'local') row[4] = kind;
      return places.get(key);
    });
    for (const [name, parts] of Object.entries(file.days)) {
      if (!days.has(name)) days.set(name, new Map());
      for (const p of parts) {
        const moved = { origin: p.origin, tracks: Object.fromEntries(Object.entries(p.tracks).map(([i, ms]) => [order[i], ms])), hours: p.hours.slice() };
        const old = days.get(name).get(p.origin);
        days.get(name).set(p.origin, old ? join(old, moved, rows) : moved);
      }
    }
  }
  let total = sum(rows.map((row) => row[3]));
  for (const [name, parts] of days) {
    const list = [...parts.values()], month = name.slice(0, 7);
    const day = list.length === 1 ? list[0] : { ...part('legacy'), layers: list };
    if (day.layers) {
      delete day.origin;
      for (const p of list) {
        for (const [i, ms] of Object.entries(p.tracks)) day.tracks[i] = (day.tracks[i] || 0) + ms;
        p.hours.forEach((ms, h) => { day.hours[h] += ms; });
      }
    }
    total += sum(day.hours);
    if (!calendar.has(month)) calendar.set(month, {});
    calendar.get(month)[name] = day;
  }
  return { rows, calendar, total };
}

async function save() {
  sample();
  commit();
  const file = check(snapshot());
  if (await Riff.files.save('Listening-Stats-' + file.exportedAt.replace(/[:.]/g, '-') + '.json', JSON.stringify(file))) message = 'Stats exported';
}

async function choose(merging) {
  const file = await Riff.files.open();
  if (!file) return;
  let data;
  try { data = JSON.parse(file.text.replace(/^\uFEFF/, '')); } catch (e) { need(false); }
  check(data);
  pending = { name: file.name, data, merging, total: combine(merging ? [snapshot(), data] : [data]).total };
}

function apply() {
  const { data, merging } = pending;
  sample();
  const made = combine(merging ? [snapshot(), data] : [data]);
  for (const month of db.months) if (!made.calendar.has(month)) Riff.storage.set(monthKey(month), null);
  db = { bank: db.bank || code(), device: merging ? db.device : code(), restored: true, months: [...made.calendar.keys()].sort(), rows: made.rows, until: Date.now() };
  load((month) => made.calendar.get(month));
  db.months.forEach((month) => dirty.add(month));
  changed = true;
  commit();
  before = pending = null;
  artist = '';
  message = merging ? 'Stats merged' : 'Stats imported';
}

let last = '';
function draw() {
  const label = short(grand);
  if (!open && label === last) return;
  last = label;
  panel.set({
    label,
    title: backups ? 'Backups' : 'Listening stats',
    actions: backups ? [{ id: 'stats', label: 'Back' }] : [{ id: 'source', label: SOURCES[source] }, { id: 'backups', label: 'Backups' }],
    view: open ? (backups ? backupView() : statsView()) : [],
  });
}

const actions = {
  range: (i) => { range = i; artist = ''; },
  rank: (i) => { rank = i; artist = ''; },
  source: () => { source = (source + 1) % 3; artist = ''; },
  artist: (i) => { if (shown[i]) { artist = shown[i].key; rank = 1; } },
  back: () => { artist = ''; rank = 0; },
  backups: () => { backups = true; message = ''; },
  stats: () => { backups = false; pending = null; },
  cancel: () => { pending = null; },
  export: save,
  import: () => choose(false),
  merge: () => choose(true),
  apply,
};

async function click(id, index) {
  message = '';
  try { await actions[id](index); } catch (e) { message = String(e.message || e); }
  draw();
}

load((month) => Riff.storage.get(monthKey(month), {}));
importOld();
nameTracks();
commit();
const panel = Riff.panel({
  icon: 'chart',
  title: 'Listening stats',
  label: short(grand),
  onOpen: () => { open = true; nameTracks(); sample(); draw(); },
  onClose: () => { open = backups = false; pending = null; draw(); },
  onClick: click,
});
Riff.on('pause', () => { sample(); commit(); });
Riff.on('trackchange', () => { sample(); commit(); });
media.addEventListener('seeked', () => { before = null; });
const timers = [setInterval(() => { sample(); draw(); }, 1000), setInterval(commit, 10000)];
return { stop() { timers.forEach(clearInterval); sample(); commit(); } };
