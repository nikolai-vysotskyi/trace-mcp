'use strict';

/* ---------- Пиксельный экран 84×48 ---------- */
const W = 84, H = 48, CELL = 6;
const $ = (s) => document.querySelector(s);
const phone = $('#phone');
const statusEl = $('#status');
const ctx2d = $('#lcd').getContext('2d');
const buf = new Uint8Array(W * H);
const shown = new Uint8Array(W * H).fill(2);

// Глиф: ширина, затем 5 строк (цифры base32), необязательная 6-я — надстрочный знак.
const FONT = {
  A: '469f99', B: '4e9e9e', C: '478887', D: '4e999e', E: '374647', F: '374644', G: '478b97',
  H: '499f99', I: '372227', J: '411196', K: '49aca9', L: '344447', M: '5hrlhh', N: '49db99',
  O: '469996', P: '4e9e88', Q: '4699a5', R: '4e9ea9', S: '47861e', T: '372222', U: '499996',
  V: '5hhha4', W: '5hhlla', X: '355255', Y: '355222', Z: '4f168f',
  'Б': '4f8e9e', 'Г': '374444', 'Д': '56aavh', 'Ё': '3746475', 'Ж': '5le4el', 'З': '4e161e',
  'И': '499bd9', 'Й': '499bd96', 'Л': '475559', 'П': '4f9999', 'У': '499716', 'Ф': '5elle4',
  'Ц': '5iiiv1', 'Ч': '499711', 'Ш': '5llllv', 'Щ': '5lllv1', 'Ъ': '5o8e9e', 'Ы': '5hhplp',
  'Ь': '344656', 'Э': '4e171e', 'Ю': '5nltln', 'Я': '479759',
  0: '375557', 1: '326227', 2: '371747', 3: '371317', 4: '355711', 5: '374717', 6: '374757',
  7: '371222', 8: '375757', 9: '375717',
  '.': '100001', ',': '200012', '!': '111101', '?': '371202', ':': '101010', '-': '300700',
  '+': '302720', '/': '311244', '(': '212221', ')': '221112', '*': '305250', '#': '5avava',
  "'": '111000', '"': '355000', '@': '469b87', '=': '307070', '%': '351245', '>': '342124',
  '<': '312421', _: '300007', ' ': '200000', '…': '50000l', '♥': '5avve4'
};
const SAME = { 'А': 'A', 'В': 'B', 'Е': 'E', 'К': 'K', 'М': 'M', 'Н': 'H', 'О': 'O', 'Р': 'P', 'С': 'C', 'Т': 'T', 'Х': 'X' };
for (const c in SAME) FONT[c] = FONT[SAME[c]];

const glyph = (c) => FONT[c] || FONT['?'];
function px(x, y, v = 1) {
  x = Math.round(x); y = Math.round(y);
  if (x >= 0 && x < W && y >= 0 && y < H) buf[y * W + x] = v;
}
function rect(x, y, w, h, v = 1) {
  for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) px(x + i, y + j, v);
}
function frame(x, y, w, h) {
  rect(x, y, w, 1); rect(x, y + h - 1, w, 1); rect(x, y, 1, h); rect(x + w - 1, y, 1, h);
}
function textW(s, k = 1) {
  let n = 0;
  for (const c of String(s).toUpperCase()) n += Number(glyph(c)[0]) + 1;
  return Math.max(0, n - 1) * k;
}
function text(s, x, y, v = 1, k = 1) {
  for (const c of String(s).toUpperCase()) {
    const g = glyph(c), w = Number(g[0]);
    for (let r = 1; r < g.length; r++) {
      const bits = parseInt(g[r], 32), row = r === 6 ? -1 : r - 1;
      for (let i = 0; i < w; i++) if (bits >> (w - 1 - i) & 1) rect(x + i * k, y + row * k, k, k, v);
    }
    x += (w + 1) * k;
  }
}
const center = (s, y, v = 1, k = 1) => text(s, Math.round((W - textW(s, k)) / 2), y, v, k);
const right = (s, y, x = W - 1) => text(s, x - textW(s), y);
function fit(s, w) {
  if (textW(s) <= w) return s;
  while (s && textW(s + '…') > w) s = s.slice(0, -1);
  return s + '…';
}
function wrap(s, w) {
  const out = [];
  let line = '';
  for (const ch of s) {
    if (ch !== ' ' && textW(line + ch) > w) {
      const i = line.lastIndexOf(' ');
      if (i > 0) { out.push(line.slice(0, i + 1)); line = line.slice(i + 1) + ch; }
      else { out.push(line); line = ch; }
    } else line += ch;
  }
  out.push(line);
  return out;
}
const soft = (s) => center(s, 42);
function header(l, r = '') {
  text(fit(l, 78 - textW(r)), 1, 1);
  if (r) right(r, 1);
  rect(0, 7, W, 1);
}
function scrollbar(i, n) {
  if (n < 2) return;
  for (let y = 9; y < 40; y += 2) px(82, y);
  rect(81, 9 + Math.round(i / (n - 1) * 26), 3, 5);
}
function envelope(x, y, w, h) {
  frame(x, y, w, h);
  for (let i = 0; i < w / 2; i++) {
    const dy = Math.round(i * h * 0.6 / (w / 2));
    px(x + i, y + dy); px(x + w - 1 - i, y + dy);
  }
}
function paint() {
  let dirty = false;
  for (let i = 0; i < buf.length; i++) if (buf[i] !== shown[i]) { dirty = true; break; }
  if (!dirty) return;
  shown.set(buf);
  ctx2d.clearRect(0, 0, W * CELL, H * CELL);
  ctx2d.fillStyle = '#1d2913';
  for (let i = 0; i < buf.length; i++) {
    if (buf[i]) ctx2d.fillRect(i % W * CELL, Math.floor(i / W) * CELL, CELL - 0.7, CELL - 0.7);
  }
}
function say(s) { if (statusEl.textContent !== s) statusEl.textContent = s; }

/* ---------- Данные ---------- */
const STORE = 'phone3310';
const welcome = () => ({ who: '3310', text: 'Добро пожаловать! Напишите мне SMS, и я отвечу.', read: false });
const data = { inbox: [welcome()], sent: [], draft: '', best: 0, level: 4, walls: true, sound: true, light: true };
try {
  const saved = JSON.parse(localStorage.getItem(STORE));
  if (saved && Array.isArray(saved.inbox) && Array.isArray(saved.sent)) Object.assign(data, saved);
} catch (e) { /* хранилище недоступно — работаем без него */ }
function save() {
  try { localStorage.setItem(STORE, JSON.stringify(data)); } catch (e) { /* без сохранения */ }
}

/* ---------- Звук ---------- */
let audio = null, master = null, analyser = null;
function initAudio() {
  if (!audio) {
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) return false;
    audio = new AC();
    master = audio.createGain();
    master.gain.value = data.sound ? 0.06 : 0;
    master.connect(audio.destination);
    analyser = audio.createAnalyser();
    analyser.fftSize = 512;
    analyser.smoothingTimeConstant = 0.7;
    analyser.minDecibels = -55;
    analyser.maxDecibels = -5;
    analyser.connect(master);
  }
  if (audio.state === 'suspended') audio.resume();
  return true;
}
function beep(freq, dur = 0.05, delay = 0) {
  if (!data.sound || !audio) return;
  const o = audio.createOscillator(), g = audio.createGain(), t = audio.currentTime + delay;
  o.type = 'square';
  o.frequency.value = freq;
  g.gain.setValueAtTime(0.6, t);
  g.gain.linearRampToValueAtTime(0, t + dur);
  o.connect(g).connect(master);
  o.start(t);
  o.stop(t + dur);
}
function toggleSound() {
  data.sound = !data.sound;
  if (master) master.gain.value = data.sound ? 0.06 : 0;
  save();
  say(data.sound ? 'Звук включён' : 'Звук выключен');
}

/* ---------- Мелодии (общественное достояние) ---------- */
const SEMI = { c: 0, d: 2, e: 4, f: 5, g: 7, a: 9, b: 11 };
function tune(title, by, bpm, src) {
  let at = 0;
  const notes = src.split(' ').map((s) => {
    const [, den, dot, letter, sharp, oct] = s.match(/^(\d+)(\.?)([a-g])(#?)(\d)$/);
    const dur = 240 / bpm / den * (dot ? 1.5 : 1);
    const n = { start: at, dur, midi: 12 * (Number(oct) + 1) + SEMI[letter] + (sharp ? 1 : 0), name: letter + sharp + oct };
    at += dur;
    return n;
  });
  const pitches = notes.map((n) => n.midi);
  return { title, by, notes, total: at, lo: Math.min(...pitches), hi: Math.max(...pitches) };
}
const TUNES = [
  tune('Большой вальс', 'Ф. Таррега, 1902', 190, '8e6 8d6 4f#5 4g#5 8c#6 8b5 4d5 4e5 8b5 8a5 4c#5 4e5 2.a5'),
  tune('Менуэт соль', 'К. Петцольд', 140, '4d6 8g5 8a5 8b5 8c6 4d6 4g5 4g5 4e6 8c6 8d6 8e6 8f#6 4g6 4g5 4g5 4c6 8d6 8c6 8b5 8a5 4b5 8c6 8b5 8a5 8g5 4f#5 8g5 8a5 8b5 8g5 2.a5'),
  tune('Ода к радости', 'Л. ван Бетховен', 150, '4e5 4e5 4f5 4g5 4g5 4f5 4e5 4d5 4c5 4c5 4d5 4e5 4.e5 8d5 2d5 4e5 4e5 4f5 4g5 4g5 4f5 4e5 4d5 4c5 4c5 4d5 4e5 4.d5 8c5 2c5')
];
const VIEWS = ['ноты', 'спектр', 'волна'];
const pl = { i: 0, view: 0, playing: false, pos: 0, t0: 0, osc: null };
function playerPos() { return pl.playing ? (performance.now() - pl.t0) / 1000 : pl.pos; }
function playerPause() {
  pl.pos = playerPos();
  pl.playing = false;
  if (pl.osc) { pl.osc.stop(); pl.osc.disconnect(); pl.osc = null; }
  phone.classList.remove('ringing');
}
function playerStop() { playerPause(); pl.pos = 0; }
function playerPlay() {
  const tn = TUNES[pl.i], from = pl.pos;
  if (initAudio()) {
    const o = audio.createOscillator(), g = audio.createGain(), base = audio.currentTime + 0.02 - from;
    o.type = 'square';
    g.gain.value = 0;
    for (const n of tn.notes) {
      if (n.start + n.dur <= from + 0.03) continue;
      const a = base + Math.max(n.start, from), z = base + n.start + n.dur;
      o.frequency.setValueAtTime(440 * 2 ** ((n.midi - 69) / 12), a);
      g.gain.setValueAtTime(0.9, a);
      g.gain.setValueAtTime(0.9, z - 0.025);
      g.gain.linearRampToValueAtTime(0, z - 0.008);
    }
    o.connect(g).connect(analyser);
    o.start();
    o.stop(base + tn.total);
    pl.osc = o;
  }
  pl.t0 = performance.now() - from * 1000;
  pl.playing = true;
  phone.classList.add('ringing');
}
function sayPlayer() {
  const tn = TUNES[pl.i];
  say(`${tn.title} (${tn.by}): ${pl.playing ? 'играет' : 'пауза'}, вид «${VIEWS[pl.view]}»`);
}

/* ---------- Экраны ---------- */
const scr = {};
let cur = null, now = 0, entered = 0;
function go(name, arg) {
  if (cur && cur.leave) cur.leave();
  cur = scr[name];
  entered = now = performance.now();
  phone.classList.toggle('off', name === 'off');
  phone.classList.toggle('dim', !data.light);
  if (cur.enter) cur.enter(arg);
  if (cur.title) say(cur.title);
}

function list(name, title, items, choose, back, okLabel = 'Выбрать') {
  let sel = 0;
  const tell = () => {
    const it = items();
    say(it.length ? `${title}: ${it[sel]}` : `${title}: пусто`);
  };
  scr[name] = {
    enter(keep) { if (!keep) sel = 0; sel = Math.max(0, Math.min(sel, items().length - 1)); tell(); },
    draw() {
      const it = items();
      header(title);
      if (!it.length) { center('Пусто', 22); soft('C - назад'); return; }
      const top = Math.max(0, Math.min(sel - 1, it.length - 4));
      it.slice(top, top + 4).forEach((s, i) => {
        const on = top + i === sel, y = 9 + i * 8;
        if (on) rect(0, y, 80, 8);
        text(fit(s, 76), 2, y + 2, on ? 0 : 1);
      });
      scrollbar(sel, it.length);
      soft(okLabel);
    },
    key(k) {
      const n = items().length;
      if (k === 'c') back();
      else if (!n) return;
      else if (k === 'up') { sel = (sel + n - 1) % n; tell(); }
      else if (k === 'down') { sel = (sel + 1) % n; tell(); }
      else if (k === 'ok') choose(sel, tell);
      else if (k >= '1' && k <= String(Math.min(n, 9))) { sel = Number(k) - 1; choose(sel, tell); }
    }
  };
}

scr.off = { title: 'Телефон выключен', draw() {}, key() {} };

scr.boot = {
  title: 'Включение',
  draw() {
    const t = now - entered;
    center('3310', 12, 1, 3);
    frame(16, 35, 52, 5);
    rect(18, 37, Math.min(48, Math.round(t / 1100 * 48)), 1);
    if (t > 1200) go('home');
  },
  key() { go('home'); }
};

const unread = () => data.inbox.filter((m) => !m.read).length;
scr.home = {
  title: 'Главный экран. Нажмите «Меню»',
  draw() {
    const d = new Date(), pad = (n) => String(n).padStart(2, '0');
    for (let i = 0; i < 5; i++) {
      rect(1, 34 - i * 6, 1 + i, 4);
      rect(82 - i, 34 - i * 6, 1 + i, 4);
    }
    if (!data.sound) center('без звука', 2);
    center(`${pad(d.getHours())}:${pad(d.getMinutes())}`, 12, 1, 2);
    const n = unread();
    if (n) { envelope(26, 27, 13, 9); text(`${n} SMS`, 42, 29); }
    else center(`${pad(d.getDate())}.${pad(d.getMonth() + 1)}.${d.getFullYear()}`, 29);
    soft('Меню');
  },
  key(k) {
    if (k === 'ok') go('menu');
    else if (k === 'up' || k === 'down') go('messages');
    else if (k !== 'c') note('Нажмите синюю кнопку', 'home');
  }
};

const MENU = [
  { name: 'Змейка', to: 'snake', icon(x, y) {
    rect(x, y + 12, 14, 3); rect(x + 11, y + 6, 3, 6); rect(x + 11, y + 4, 12, 3);
    rect(x + 20, y + 4, 3, 9); rect(x + 20, y + 11, 6, 4); px(x + 24, y + 12, 0); rect(x + 28, y + 12, 2, 2);
  } },
  { name: 'Сообщения', to: 'messages', icon(x, y) { envelope(x + 3, y + 1, 24, 15); } },
  { name: 'Мелодии', to: 'player', icon(x, y) {
    rect(x + 9, y, 2, 13); rect(x + 20, y, 2, 11); rect(x + 9, y, 13, 3);
    rect(x + 5, y + 12, 6, 4); rect(x + 16, y + 10, 6, 4);
  } },
  { name: 'Настройки', to: 'settings', icon(x, y) {
    [6, 18, 11].forEach((p, i) => { rect(x + 3, y + 2 + i * 6, 24, 1); rect(x + 3 + p, y + i * 6, 3, 5); });
  } }
];
let menuSel = 0;
scr.menu = {
  enter() { say(`Меню: ${MENU[menuSel].name}`); },
  draw() {
    const m = MENU[menuSel];
    header('Меню', `${menuSel + 1}/${MENU.length}`);
    center(m.name, 11);
    m.icon(27, 20);
    scrollbar(menuSel, MENU.length);
    soft('Выбрать');
  },
  key(k) {
    const n = MENU.length;
    if (k === 'c') return go('home');
    if (k === 'ok') return go(MENU[menuSel].to);
    if (k === 'up') menuSel = (menuSel + n - 1) % n;
    if (k === 'down') menuSel = (menuSel + 1) % n;
    if (k >= '1' && k <= String(n)) { menuSel = Number(k) - 1; return go(MENU[menuSel].to); }
    this.enter();
  }
};

let noteArg = {};
function note(msg, next, arg) { go('note', { msg, next, arg }); }
scr.note = {
  enter(a) { noteArg = a; say(a.msg); },
  draw() {
    const l = wrap(noteArg.msg, 74);
    frame(1, 6, 82, 34);
    l.forEach((s, i) => center(s.trim(), 23 - l.length * 4 + i * 8 + 1));
    if (now - entered > 1500) go(noteArg.next, noteArg.arg);
  },
  key() { go(noteArg.next, noteArg.arg); }
};

let ask = {};
scr.confirm = {
  enter(a) { ask = a; say(`${a.q} Синяя кнопка или Enter: да, C: нет`); },
  draw() {
    wrap(ask.q, 76).forEach((s, i) => center(s.trim(), 9 + i * 8));
    rect(0, 39, W, 1);
    text('OK-да', 2, 42);
    right('C-нет', 42, 82);
  },
  key(k) { if (k === 'ok') ask.yes(); else if (k === 'c') ask.no(); }
};

list('settings', 'Настройки',
  () => [`Звук: ${data.sound ? 'вкл' : 'выкл'}`, `Свет: ${data.light ? 'вкл' : 'выкл'}`, 'Стереть всё'],
  (i, tell) => {
    if (i === 0) { toggleSound(); tell(); }
    if (i === 1) { data.light = !data.light; phone.classList.toggle('dim', !data.light); save(); tell(); }
    if (i === 2) go('confirm', {
      q: 'Стереть все SMS и рекорд?',
      yes() { data.inbox = []; data.sent = []; data.draft = ''; data.best = 0; save(); note('Всё стёрто', 'settings', true); },
      no() { go('settings', true); }
    });
  },
  () => go('menu'));

/* ---------- SMS ---------- */
const MAX = 160;
const SYM = '.,?!-:()/\'"@+=%♥1';
const TAPS = [
  { name: 'РУС', 2: 'АБВГ2', 3: 'ДЕЁЖЗ3', 4: 'ИЙКЛ4', 5: 'МНОП5', 6: 'РСТУ6', 7: 'ФХЦЧ7', 8: 'ШЩЪЫ8', 9: 'ЬЭЮЯ9' },
  { name: 'ЛАТ', 2: 'ABC2', 3: 'DEF3', 4: 'GHI4', 5: 'JKL5', 6: 'MNO6', 7: 'PQRS7', 8: 'TUV8', 9: 'WXYZ9' },
  { name: '123' }
];
let mode = 0, tap = { k: '', i: 0, t: 0 }, scroll = 0, number = '', sending = '';

list('messages', 'Сообщения',
  () => ['Написать', `Входящие ${data.inbox.length}`, `Отправлен. ${data.sent.length}`],
  (i) => go(['compose', 'inbox', 'sent'][i]),
  () => go('menu'));

function addChar(c) {
  if (data.draft.length >= MAX) { say('Достигнут предел: 160 знаков'); beep(200, 0.1); return; }
  data.draft += c;
  scroll = 0;
  sayDraft();
}
function sayDraft() { say(`SMS, осталось ${MAX - data.draft.length}: ${data.draft || 'пусто'}`); }
function eraseChar() { data.draft = data.draft.slice(0, -1); tap.k = ''; scroll = 0; sayDraft(); }

scr.compose = {
  ownBack: true,
  enter() { tap.k = ''; scroll = 0; sayDraft(); },
  leave() { save(); },
  draw() {
    header(`SMS ${MAX - data.draft.length}`, TAPS[mode].name);
    const l = wrap(data.draft, 78);
    scroll = Math.max(0, Math.min(scroll, l.length - 4));
    const top = Math.max(0, l.length - 4 - scroll);
    l.slice(top, top + 4).forEach((s, i) => text(s, 1, 10 + i * 8));
    const y = 10 + (l.length - 1 - top) * 8;
    if (y < 40 && Math.floor(now / 450) % 2 === 0) {
      const last = l[l.length - 1];
      rect(Math.min(80, last ? textW(last) + 2 : 1), y - 1, 1, 7);
    }
    if (l.length > 4) scrollbar(top, l.length - 3);
    soft('Опции');
  },
  key(k) {
    if (k === 'ok') return go('options');
    if (k === 'back') return go('messages', true);
    if (k === 'c') { if (data.draft) eraseChar(); else go('messages', true); return; }
    if (k === 'up') { scroll++; return; }
    if (k === 'down') { scroll = Math.max(0, scroll - 1); return; }
    if (k === '#') { mode = (mode + 1) % 3; tap.k = ''; say(`Режим ввода: ${TAPS[mode].name}`); return; }
    if (k === '*') { tap.k = ''; return addChar('+'); }
    if (mode === 2) return addChar(k);
    const set = k === '1' ? SYM : k === '0' ? ' 0' : TAPS[mode][k];
    if (!set) return;
    if (tap.k === k && now - tap.t < 950) {
      tap.i = (tap.i + 1) % set.length;
      data.draft = data.draft.slice(0, -1);
    } else tap = { k, i: 0, t: 0 };
    tap.t = now;
    if (data.draft.length >= MAX) tap.k = '';
    addChar(set[tap.i]);
  },
  char(c) {
    c = c.toUpperCase();
    tap.k = '';
    if (FONT[c]) addChar(c);
  }
};

list('options', 'Опции', () => ['Отправить', 'Шаблоны', 'Очистить', 'Выйти'], (i) => {
  if (i === 0) { if (data.draft.trim()) go('number'); else note('Сначала напишите текст', 'compose'); }
  if (i === 1) go('templates');
  if (i === 2) {
    if (!data.draft) return note('Текста нет', 'compose');
    go('confirm', {
      q: 'Удалить весь текст?',
      yes() { data.draft = ''; go('compose'); },
      no() { go('compose'); }
    });
  }
  if (i === 3) go('messages', true);
}, () => go('compose'));

const TEMPLATES = ['Буду через 10 минут', 'Перезвони мне', 'Я уже дома', 'Рекорд в змейке!'];
list('templates', 'Шаблоны', () => TEMPLATES, (i) => {
  const s = (data.draft && !data.draft.endsWith(' ') ? ' ' : '') + TEMPLATES[i].toUpperCase();
  data.draft = (data.draft + s).slice(0, MAX);
  go('compose');
}, () => go('options'), 'Вставить');

const sayNumber = () => say(`Номер получателя: ${number || 'введите цифры'}`);
scr.number = {
  ownBack: true,
  enter: sayNumber,
  draw() {
    header('Кому');
    text('Номер:', 1, 13);
    text(number, 1, 24);
    if (Math.floor(now / 450) % 2 === 0) rect(number ? textW(number) + 2 : 1, 23, 1, 7);
    rect(0, 32, W, 1);
    soft('Отправить');
  },
  key(k) {
    if (k === 'back' || (k === 'c' && !number)) return go('compose');
    if (k === 'ok') {
      if (number.replace('+', '').length < 3) return note('Нужно хотя бы 3 цифры', 'number');
      return go('sending');
    }
    if (k === 'c') number = number.slice(0, -1);
    else if (number.length < 13) {
      if (/^\d$/.test(k)) number += k;
      if (k === '*' && !number) number = '+';
    }
    sayNumber();
  }
};

scr.sending = {
  title: 'Отправка SMS',
  enter() { sending = data.draft; },
  draw() {
    const p = Math.min(1, (now - entered) / 1700);
    center('Отправка…', 4);
    envelope(Math.round(-4 + p * 72), 15, 20, 13);
    frame(10, 33, 64, 5);
    rect(12, 35, Math.round(p * 60), 1);
    soft('C - отмена');
    if (p === 1) {
      const to = number;
      data.sent.unshift({ who: to, text: sending, read: true });
      data.sent.length = Math.min(data.sent.length, 20);
      data.draft = '';
      save();
      beep(1200, 0.08); beep(1600, 0.1, 0.1);
      setTimeout(() => receive(to), 5000);
      note('SMS отправлено', 'messages');
    }
  },
  key(k) { if (k === 'c') note('Отправка отменена', 'compose'); }
};

const REPLIES = ['Привет! SMS дошло. Как рекорд в змейке?', 'Ок, понял. Перезвоню вечером.', 'Ха-ха, отлично! ♥', 'Батарея полная, могу болтать неделю.'];
function receive(who) {
  data.inbox.unshift({ who, text: REPLIES[Math.floor(Math.random() * REPLIES.length)], read: false });
  data.inbox.length = Math.min(data.inbox.length, 20);
  save();
  if (cur === scr.off) return;
  if (!pl.playing) [0, 0.12, 0.24].forEach((d) => beep(1400, 0.07, d));
  if (cur !== scr.compose && cur !== scr.game) say(`Новое SMS от ${who}`);
}

let open = { box: 'inbox', i: 0 };
for (const [box, title] of [['inbox', 'Входящие'], ['sent', 'Отправленные']]) {
  list(box, title,
    () => data[box].map((m) => `${m.read ? '' : '♥ '}${m.who}: ${m.text}`),
    (i) => go('read', { box, i }),
    () => go('messages', true), 'Читать');
}
scr.read = {
  enter(a) {
    open = a;
    scroll = 0;
    const m = data[a.box][a.i];
    m.read = true;
    save();
    say(`${m.who}: ${m.text}`);
  },
  draw() {
    const m = data[open.box][open.i], l = wrap(m.text, 78);
    header(m.who);
    scroll = Math.max(0, Math.min(scroll, l.length - 4));
    l.slice(scroll, scroll + 4).forEach((s, i) => text(s, 1, 10 + i * 8));
    if (l.length > 4) scrollbar(scroll, l.length - 3);
    soft('Удалить');
  },
  key(k) {
    const at = open;
    if (k === 'up') scroll--;
    if (k === 'down') scroll++;
    if (k === 'c') go(at.box, true);
    if (k === 'ok') {
      const m = data[at.box][at.i];
      go('confirm', {
        q: 'Удалить это SMS?',
        yes() { data[at.box] = data[at.box].filter((x) => x !== m); save(); note('Удалено', at.box, true); },
        no() { go('read', { box: at.box, i: data[at.box].indexOf(m) }); }
      });
    }
  }
};

/* ---------- Визуализатор рингтона ---------- */
scr.player = {
  enter() { pl.pos = 0; sayPlayer(); },
  leave() { playerStop(); },
  draw() {
    const tn = TUNES[pl.i];
    if (pl.playing && playerPos() >= tn.total) { playerStop(); sayPlayer(); }
    const pos = playerPos();
    const active = tn.notes.find((n) => pos >= n.start && pos < n.start + n.dur);
    header(tn.title, data.sound ? (pl.playing && active ? active.name : `${pl.i + 1}/${TUNES.length}`) : 'тихо');
    if (pl.view === 0) {
      for (let y = 9; y < 38; y += 2) px(20, y);
      for (const n of tn.notes) {
        const x = Math.round(20 + (n.start - pos) * 24), w = Math.max(2, Math.round(n.dur * 24) - 1);
        const y = 34 - Math.round((n.midi - tn.lo) / (tn.hi - tn.lo) * 22);
        const on = pl.playing && n === active;
        rect(x, on ? y - 1 : y, w, on ? 4 : 2);
      }
    } else if (!pl.playing || !analyser) {
      if (pl.view === 1) for (let i = 0; i < 16; i++) rect(2 + i * 5, 36, 4, 1);
      else rect(0, 23, W, 1);
    } else if (pl.view === 1) {
      const f = new Uint8Array(analyser.frequencyBinCount);
      analyser.getByteFrequencyData(f);
      for (let i = 0; i < 16; i++) {
        const v = Math.max(...f.subarray(3 + i * 4, 7 + i * 4)), h = 1 + Math.round(v / 255 * 26);
        for (let j = 0; j < h; j++) if (j % 3 !== 1) rect(2 + i * 5, 36 - j, 4, 1);
      }
    } else {
      const w = new Uint8Array(analyser.fftSize);
      analyser.getByteTimeDomainData(w);
      let prev = null;
      for (let x = 0; x < W; x++) {
        const y = 23 - Math.round((w[x * 3] - 128) / 128 * 10);
        const a = prev === null ? y : prev;
        rect(x, Math.min(a, y), 1, Math.abs(a - y) + 1);
        prev = y;
      }
    }
    rect(0, 39, Math.round(pos / tn.total * W), 1);
    soft(pl.playing ? 'Пауза' : 'Играть');
  },
  key(k) {
    if (k === 'c') return go('menu');
    if (k === 'ok' || k === '5') { if (pl.playing) playerPause(); else playerPlay(); }
    else if (k === '0') { playerStop(); playerPlay(); }
    else if (k === '#') pl.view = (pl.view + 1) % VIEWS.length;
    else if (k === '*') return toggleSound();
    else if (k === 'up' || k === 'down') {
      const was = pl.playing;
      playerStop();
      pl.i = (pl.i + (k === 'up' ? TUNES.length - 1 : 1)) % TUNES.length;
      if (was) playerPlay();
    }
    sayPlayer();
  }
};

/* ---------- Змейка ---------- */
const COLS = 27, ROWS = 13;
const DIRS = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0], 2: [0, -1], 8: [0, 1], 4: [-1, 0], 6: [1, 0] };
let g = null;

scr.snake = {
  enter() { say(`Змейка: уровень ${data.level}, стены ${data.walls ? 'есть' : 'нет'}, рекорд ${data.best}`); },
  draw() {
    header('Змейка');
    text(`Уровень: ${data.level}`, 1, 11);
    for (let i = 0; i < 9; i++) rect(52 + i * 3, 15 - Math.ceil((i + 1) / 2), 2, i < data.level ? 1 + Math.ceil((i + 1) / 2) : 0);
    text(`# стены: ${data.walls ? 'да' : 'нет'}`, 1, 21);
    text(`Рекорд: ${data.best}`, 1, 31);
    soft('Старт');
  },
  key(k) {
    if (k === 'c') return go('menu');
    if (k === 'ok') return go('game');
    if (k === 'up') data.level = Math.min(9, data.level + 1);
    if (k === 'down') data.level = Math.max(1, data.level - 1);
    if (k >= '1' && k <= '9') data.level = Number(k);
    if (k === '#') data.walls = !data.walls;
    save();
    this.enter();
  }
};

function freeCell() {
  const free = [];
  for (let y = 0; y < ROWS; y++) for (let x = 0; x < COLS; x++) {
    const taken = g.s.some((p) => p.x === x && p.y === y) || [g.food, g.bonus].some((p) => p && p.x === x && p.y === y);
    if (!taken) free.push({ x, y });
  }
  return free.length ? free[Math.floor(Math.random() * free.length)] : null;
}
function finish(win) {
  g.state = 'over';
  g.record = g.score > data.best;
  g.win = win;
  if (g.record) { data.best = g.score; save(); }
  beep(300, 0.12); beep(200, 0.25, 0.13);
  say(`${win ? 'Победа' : 'Игра окончена'}. Счёт ${g.score}${g.record ? ', новый рекорд!' : ''}. Enter: ещё раз`);
}
function step() {
  g.dir = g.q.shift() || g.dir;
  let x = g.s[0].x + g.dir[0], y = g.s[0].y + g.dir[1];
  if (data.walls) {
    if (x < 0 || y < 0 || x >= COLS || y >= ROWS) return finish(false);
  } else { x = (x + COLS) % COLS; y = (y + ROWS) % ROWS; }
  const eat = g.food.x === x && g.food.y === y;
  if (!eat) g.s.pop();
  if (g.s.some((p) => p.x === x && p.y === y)) { return finish(false); }
  g.s.unshift({ x, y });
  if (g.bonus) {
    if (g.bonus.x === x && g.bonus.y === y) {
      g.score += data.level * 5;
      g.bonus = null;
      beep(1500, 0.06); beep(2000, 0.08, 0.07);
      say(`Бонус! Счёт ${g.score}`);
    } else if (--g.bonus.left <= 0) g.bonus = null;
  }
  if (eat) {
    g.score += data.level;
    g.eaten++;
    beep(1100, 0.05);
    say(`Счёт ${g.score}`);
    g.food = freeCell();
    if (!g.food) return finish(true);
    if (g.eaten % 5 === 0 && !g.bonus) {
      const c = freeCell();
      if (c) g.bonus = { ...c, left: 40 };
    }
  }
}
function pauseGame(on) {
  g.state = on ? 'pause' : 'run';
  g.last = now;
  say(on ? `Пауза. Счёт ${g.score}` : `Игра идёт. Счёт ${g.score}`);
}
function box(lines) {
  rect(9, 11, 66, 34, 0);
  frame(10, 12, 64, 32);
  lines.forEach((s, i) => center(s, 16 + i * 9));
}
scr.game = {
  ownLR: true,
  enter() {
    g = { s: [], dir: DIRS.right, q: [], food: null, bonus: null, score: 0, eaten: 0, state: 'run', last: now };
    for (let i = 0; i < 5; i++) g.s.push({ x: 9 - i, y: 6 });
    g.food = freeCell();
    say('Игра началась. Счёт 0');
  },
  draw() {
    if (g.state === 'run' && now - g.last >= 262 - data.level * 22) { g.last = now; step(); }
    text(`Счёт ${g.score}`, 1, 1);
    right(g.bonus ? `♥${g.bonus.left}` : `Ур.${data.level}`, 1);
    if (data.walls) frame(0, 7, 83, 41);
    else for (let i = 0; i < 83; i += 3) { px(i, 7); px(i, 47); if (i < 41) { px(0, 7 + i); px(82, 7 + i); } }
    const X = (c) => 1 + c * 3, Y = (c) => 8 + c * 3;
    g.s.forEach((p, i) => {
      const x = X(p.x), y = Y(p.y), n = g.s[i + 1];
      if (i === 0) rect(x, y, 3, 3); else rect(x, y, 2, 2);
      if (!n) return;
      const dx = n.x - p.x, dy = n.y - p.y;
      if (Math.abs(dx) === 1) rect(dx > 0 ? x + 2 : x - 1, y, 1, 2);
      if (Math.abs(dy) === 1) rect(x, dy > 0 ? y + 2 : y - 1, 2, 1);
    });
    if (g.food) {
      const x = X(g.food.x), y = Y(g.food.y);
      px(x + 1, y); px(x, y + 1); px(x + 2, y + 1); px(x + 1, y + 2);
    }
    if (g.bonus && Math.floor(now / 180) % 3) {
      const x = X(g.bonus.x), y = Y(g.bonus.y);
      px(x, y); px(x + 2, y); px(x + 1, y + 1); px(x, y + 2); px(x + 2, y + 2);
    }
    if (g.state === 'pause') box(['Пауза', 'OK - дальше', 'C - выход']);
    if (g.state === 'over') box([g.win ? 'Победа!' : g.record ? 'Рекорд!' : 'Конец игры', `Счёт: ${g.score}`, 'OK - ещё']);
  },
  key(k) {
    if (g.state === 'over') {
      if (k === 'ok') go('game');
      if (k === 'c') go('snake');
      return;
    }
    if (k === 'c') { if (g.state === 'pause') go('snake'); else pauseGame(true); return; }
    if (k === 'ok' || k === '5') return pauseGame(g.state === 'run');
    const d = DIRS[k];
    if (!d) return;
    if (g.state === 'pause') pauseGame(false);
    const last = g.q[g.q.length - 1] || g.dir;
    if (g.q.length < 2 && d[0] * last[0] + d[1] * last[1] === 0) g.q.push(d);
  }
};
document.addEventListener('visibilitychange', () => {
  if (document.hidden && cur === scr.game && g.state === 'run') pauseGame(true);
});

/* ---------- Ввод ---------- */
function press(k) {
  now = performance.now();
  initAudio();
  flash(k);
  if (k === 'power') return go(cur === scr.off ? 'boot' : 'off');
  if (cur === scr.off) return say('Телефон выключен. Нажмите кнопку сверху');
  if (k === 'back' && !cur.ownBack) k = 'c';
  if (!cur.ownLR) k = { left: 'up', right: 'down' }[k] || k;
  if (cur !== scr.game && cur !== scr.player) beep(900, 0.03);
  cur.key(k);
}
function flash(k) {
  const name = { left: '4', right: '6', back: 'c' }[k] || k;
  const b = [...phone.querySelectorAll('[data-key]')].find((el) => el.dataset.key === name);
  if (!b) return;
  b.classList.add('down');
  setTimeout(() => b.classList.remove('down'), 110);
}
phone.querySelectorAll('[data-key]').forEach((b) => {
  b.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    if (document.activeElement && document.activeElement !== document.body) document.activeElement.blur();
    press(b.dataset.key);
  });
  b.addEventListener('mousedown', (e) => e.preventDefault());
  // Клики с клавиатуры и вспомогательных технологий имеют detail === 0.
  b.addEventListener('click', (e) => { if (e.detail === 0) press(b.dataset.key); });
});
document.querySelectorAll('[data-go]').forEach((b) => b.addEventListener('click', (e) => {
  initAudio();
  go(b.dataset.go);
  b.blur();
}));

const NAMED = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'ok', Escape: 'back', Backspace: 'c', Delete: 'c' };
const CODES = { KeyW: 'up', KeyA: 'left', KeyS: 'down', KeyD: 'right', KeyP: 'ok', Space: 'ok' };
document.addEventListener('keydown', (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const onButton = e.target.closest && e.target.closest('button');
  if (onButton && (e.key === 'Enter' || e.key === ' ')) return;
  let k = NAMED[e.key];
  if (!k && cur.char && e.key.length === 1) {
    e.preventDefault();
    now = performance.now();
    cur.char(e.key);
    return;
  }
  if (!k && e.code === 'KeyM') { if (!e.repeat) { initAudio(); toggleSound(); } return; }
  if (!k && /^[0-9*#]$/.test(e.key)) k = e.key;
  if (!k) k = CODES[e.code];
  if (!k) return;
  e.preventDefault();
  if (e.repeat && !['up', 'down', 'c'].includes(k)) return;
  press(k);
});

/* ---------- Главный цикл ---------- */
function loop() {
  now = performance.now();
  buf.fill(0);
  const before = cur;
  cur.draw();
  if (cur !== before) { buf.fill(0); cur.draw(); }
  paint();
  requestAnimationFrame(loop);
}
go('boot');
loop();
