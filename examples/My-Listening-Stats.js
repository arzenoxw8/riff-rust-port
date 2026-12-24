/**
 * @name My Listening Stats
 * @author arZenox
 * @version 1.0.0
 * @description Counts how long you listen, with your top songs and artists
 */
const pad = (n) => String(n).padStart(2, '0');
const dayOf = (d) => d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate());
const time = (s) => {
  const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60;
  return h ? h + 'h ' + pad(m) + 'm' : m ? m + 'm ' + pad(Math.floor(s % 60)) + 's' : Math.floor(s) + 's';
};

const data = Riff.storage.get('data', null) || { days: {}, songs: {} };
const audio = Riff.audio();
let before = null, unsaved = false, open = false, tab = 0;

function save() {
  if (unsaved) Riff.storage.set('data', data);
  unsaved = false;
}

function count() {
  const song = Riff.getTrack(), now = Date.now(), at = audio.currentTime;
  const id = song ? (song.platform || '') + ':' + (song.id || song.title) : '';
  const heard = before && before.id === id ? at - before.at : 0;
  if (heard > 0 && heard < (now - before.now) / 1000 * 2 + 1) {
    const today = dayOf(new Date()), entry = data.songs[id] || { title: song.title, artist: song.artist, seconds: 0 };
    entry.seconds += heard;
    data.songs[id] = entry;
    data.days[today] = (data.days[today] || 0) + heard;
    unsaved = true;
  }
  before = song && Riff.isPlaying() ? { id, at, now } : null;
}

const total = () => Object.values(data.songs).reduce((all, song) => all + song.seconds, 0);
const today = () => data.days[dayOf(new Date())] || 0;

function top() {
  const songs = Object.values(data.songs), artists = {};
  for (const song of songs) artists[song.artist || 'Unknown'] = (artists[song.artist || 'Unknown'] || 0) + song.seconds;
  const list = tab ? Object.entries(artists).map(([title, seconds]) => ({ title, seconds })) : songs.map((s) => ({ title: s.title, subtitle: s.artist, seconds: s.seconds }));
  return list.sort((a, b) => b.seconds - a.seconds).slice(0, 10);
}

function week() {
  const names = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'], now = new Date();
  return [6, 5, 4, 3, 2, 1, 0].map((back) => {
    const day = new Date(now.getFullYear(), now.getMonth(), now.getDate() - back, 12);
    return { name: names[day.getDay()], value: data.days[dayOf(day)] || 0 };
  });
}

function view() {
  const best = top(), days = week();
  return [
    { type: 'card', tone: 'accent', items: [
      { type: 'text', size: 'small', tone: 'muted', text: 'Today' },
      { type: 'text', size: 'big', text: time(today()) },
    ] },
    { type: 'numbers', items: [{ value: time(total()), label: 'All time' }, { value: String(Object.keys(data.songs).length), label: 'Songs' }] },
    { type: 'card', items: [
      { type: 'text', text: 'Last 7 days' },
      { type: 'bars', items: days.map((d) => ({ value: d.value, label: d.name + ' · ' + time(d.value) })), ticks: days.map((d) => d.name) },
    ] },
    { type: 'tabs', id: 'tab', items: ['Songs', 'Artists'], active: tab },
    best.length
      ? { type: 'list', items: best.map((b) => ({ title: b.title, subtitle: b.subtitle || '', value: time(b.seconds), part: b.seconds / best[0].seconds })) }
      : { type: 'text', tone: 'muted', text: 'Play a song to start counting' },
  ];
}

let panel = null, label = '';
function draw() {
  const now = time(today());
  if (!panel || (!open && now === label)) return;
  label = now;
  panel.set({ label, view: open ? view() : [] });
}

if (Riff.panel) {
  panel = Riff.panel({
    icon: 'clock',
    title: 'My listening stats',
    label: time(today()),
    onOpen() { open = true; draw(); },
    onClose() { open = false; draw(); },
    onClick(id, index) { if (id === 'tab') { tab = index; draw(); } },
  });
} else {
  Riff.toast('Listened today: ' + time(today()));
}

audio.addEventListener('seeked', () => { before = null; });
Riff.on('pause', () => { count(); save(); });
Riff.on('trackchange', () => { count(); save(); });
const timers = [setInterval(() => { count(); draw(); }, 1000), setInterval(save, 10000)];
return { stop() { timers.forEach((t) => clearInterval(t)); count(); save(); } };
