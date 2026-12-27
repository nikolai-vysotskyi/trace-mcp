'use strict';
const $ = s => document.querySelector(s);
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const pick = a => a[Math.floor(Math.random() * a.length)];

/* ================= память телефона ================= */
const DEFAULTS = {
  inbox: [{ who: 'Морошка', text: 'Добро пожаловать! Напишите мне SMS, я отвечу.', t: Date.now(), read: false }],
  sent: [], draft: '', best: 0, walls: false, tune: 0, vol: 2, clicks: true, light: 0
};
let db = structuredClone(DEFAULTS);
try { Object.assign(db, JSON.parse(memoryStore.getItem('moroshka') || '{}')); } catch {}
const save = () => { try { memoryStore.setItem('moroshka', JSON.stringify(db)); } catch {} };

const CONTACTS = [
  { name: 'Морошка', num: '100' }, { name: 'Аня', num: '201' },
  { name: 'Бабушка', num: '202' }, { name: 'Лёша', num: '203' }
];
const REPLIES = {
  'Морошка': ['Сигнал отличный: три ёлки из четырёх.', 'Принято! Рекорд в Ужике уже побили?', 'Ваше SMS дошло. Лось передал лично.'],
  'Аня': ['Ха! Бегу, буду через 10 минут.', 'Давай вечером? Батарейка садится.', 'Ок :) Поставь мне нормальный рингтон!'],
  'Бабушка': ['Внучек, шапку надень. Целую.', 'Пироги на столе. Приезжай!', 'Не вижу без очков, но рада.'],
  'Лёша': ['Я 40 очков набрал в Ужике, догоняй.', 'Угу.', 'Перезвоню, я в электричке.']
};
const OTHER_REPLIES = ['Кто это?', 'Вы ошиблись номером, но приятно.', 'Абонент читает по слогам.'];

/* ================= экран 96×64 ================= */
const W = 96, H = 64;
const buf = new Uint8Array(W * H), level = new Float32Array(W * H);
const canvas = $('#lcd'), g = canvas.getContext('2d', { alpha: false });
const LIGHTS = [
  { name: 'Мох', on: [184, 204, 92], ink: [27, 40, 18] },
  { name: 'Лёд', on: [150, 205, 222], ink: [14, 32, 56] },
  { name: 'Ягода', on: [246, 176, 78], ink: [58, 24, 6] }
];
let cell = 4, dirty = true, lamp = 1, lastInput = performance.now(), spoken = [];

const put = (x, y, on = 1) => { if (x >= 0 && y >= 0 && x < W && y < H) buf[(y | 0) * W + (x | 0)] = on; };
function rect(x, y, w, h, on = 1) { for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) put(x + i, y + j, on); }
function frame(x, y, w, h) { rect(x, y, w, 1); rect(x, y + h - 1, w, 1); rect(x, y, 1, h); rect(x + w - 1, y, 1, h); }
const glyph = c => FONT[c] || FONT['?'];
const textW = s => { let w = 0; for (const c of s) w += glyph(c).w + 1; return Math.max(0, w - 1); };
function text(s, x, y, on = 1, k = 1) {
  spoken.push(s);
  for (const c of s) {
    const { w, rows } = glyph(c);
    rows.forEach((r, j) => { for (let i = 0; i < w; i++) if (r & (16 >> i)) rect(x + i * k, y + j * k, k, k, on); });
    x += (w + 1) * k;
  }
}
const center = (s, y, on = 1, k = 1) => text(s, Math.round((W - textW(s) * k) / 2), y, on, k);
function fit(s, max) {
  if (textW(s) <= max) return s;
  while (s && textW(s + '..') > max) s = s.slice(0, -1);
  return s + '..';
}
function icon(name, x, y, k = 1, on = 1) {
  ICONS[name].forEach((row, j) => [...row].forEach((c, i) => { if (c === '#') rect(x + i * k, y + j * k, k, k, on); }));
}
function title(s, right = '') {
  text(fit(s, 92 - (right ? textW(right) + 4 : 0)), 1, 0);
  if (right) text(right, W - 1 - textW(right), 0);
  for (let x = 0; x < W; x += 2) put(x, 9);
}
function softkeys(l, r) {
  if (l) text(l, 1, 55);
  if (r) text(r, W - 1 - textW(r), 55);
}
/* перенос по словам; возвращает диапазоны символов */
function wrap(s, max) {
  const lines = []; let start = 0, w = 0, space = -1;
  for (let i = 0; i < s.length; i++) {
    const c = s[i], cw = glyph(c).w + 1;
    if (w + cw > max + 1 && c !== ' ') {
      const cut = space >= start ? space + 1 : i;
      lines.push([start, cut]); start = cut; space = -1;
      w = start < i ? textW(s.slice(start, i)) + 1 : 0;
    }
    w += cw; if (c === ' ') space = i;
  }
  lines.push([start, s.length]);
  return lines;
}
function resize() {
  cell = Math.max(2, Math.round(canvas.clientWidth * (window.devicePixelRatio || 1) / W));
  canvas.width = W * cell; canvas.height = H * cell; dirty = true;
}
function paint(dt) {
  const target = performance.now() - lastInput < 25000 || active().awake?.() ? 1 : 0;
  if (Math.abs(target - lamp) > .004) { lamp += (target - lamp) * Math.min(1, dt / 160); dirty = true; }
  const speed = Math.min(1, dt / 38); // жидкие кристаллы гаснут не мгновенно
  for (let i = 0; i < buf.length; i++) {
    const d = buf[i] - level[i];
    if (d) { level[i] = Math.abs(d) < .03 ? buf[i] : level[i] + d * speed; dirty = true; }
  }
  if (!dirty) return;
  dirty = false;
  const { on, ink } = LIGHTS[db.light] || LIGHTS[0];
  const bg = on.map((c, i) => c * lamp + [118, 130, 104][i] * (1 - lamp));
  const mix = a => `rgb(${bg.map((c, i) => Math.round(c + (ink[i] - c) * a))})`;
  canvas.style.setProperty('--lcd', mix(.045));
  const shades = Array.from({ length: 17 }, (_, i) => mix(.045 + .9 * i / 16));
  g.fillStyle = mix(0); g.fillRect(0, 0, canvas.width, canvas.height);
  const gap = cell >= 4 ? 1 : 0;
  for (let s = 0; s < 17; s++) {
    g.fillStyle = shades[s];
    for (let i = 0; i < level.length; i++) if (Math.round(level[i] * 16) === s)
      g.fillRect(i % W * cell, (i / W | 0) * cell, cell - gap, cell - gap);
  }
}

/* ================= звук ================= */
let ac, volume, analyser;
const VOL = [0, .025, .07, .16];
function audio() {
  if (!ac) {
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) return null;
    ac = new AC();
    volume = ac.createGain(); volume.gain.value = VOL[db.vol]; volume.connect(ac.destination);
    analyser = ac.createAnalyser(); analyser.fftSize = 2048; analyser.smoothingTimeConstant = .55;
    analyser.connect(volume); // анализатор до громкости: визуализация идёт и без звука
  }
  if (ac.state !== 'running') ac.resume().catch(() => {});
  return ac;
}
function beep(freq, dur = .06, delay = 0, type = 'square', gain = .7) {
  if (!audio()) return;
  const o = ac.createOscillator(), e = ac.createGain(), t = ac.currentTime + delay;
  o.type = type; o.frequency.value = freq;
  e.gain.setValueAtTime(gain, t); e.gain.setValueAtTime(gain, t + dur - .01); e.gain.linearRampToValueAtTime(0, t + dur);
  o.connect(e).connect(volume); o.start(t); o.stop(t + dur);
}

/* мелодии: «длительность нота октава», длительность — доля целой */
const TUNES = [
  { name: 'Морошка', bpm: 165, s: '8d6 8f#6 8a6 8p 8b6 8a6 8f#6 8p 8e6 8g6 8b6 8a6 4f#6 8d6 8p 8d6 8f#6 8a6 8p 8b6 8d7 8b6 8a6 8g6 8f#6 8e6 8a6 2d6' },
  { name: 'К Элизе', bpm: 150, s: '8e6 8d#6 8e6 8d#6 8e6 8b5 8d6 8c6 4a5 8p 8c5 8e5 8a5 4b5 8p 8e5 8g#5 8b5 4c6 8p 8e5 8e6 8d#6 8e6 8d#6 8e6 8b5 8d6 8c6 4a5 8p 8c5 8e5 8a5 4b5 8p 8e5 8c6 8b5 2a5' },
  { name: 'Турецкий марш', bpm: 125, s: '16b5 16a5 16g#5 16a5 8c6 8p 16d6 16c6 16b5 16c6 8e6 8p 16f6 16e6 16d#6 16e6 16b6 16a6 16g#6 16a6 16b6 16a6 16g#6 16a6 4c7 8a6 8c7 8b6 8a6 8g6 8a6 8b6 8a6 8g6 8a6 8b6 8a6 8g6 8f#6 4e6' },
  { name: 'Менуэт', bpm: 150, s: '4d6 8g5 8a5 8b5 8c6 4d6 4g5 4g5 4e6 8c6 8d6 8e6 8f#6 4g6 4g5 4g5 4c6 8d6 8c6 8b5 8a5 4b5 8c6 8b5 8a5 8g5 4a5 8b5 8a5 8g5 8f#5 2g5' }
];
const SEMI = { c: 0, 'c#': 1, d: 2, 'd#': 3, e: 4, f: 5, 'f#': 6, g: 7, 'g#': 8, a: 9, 'a#': 10, b: 11 };
for (const tune of TUNES) {
  let t = 0;
  tune.notes = [];
  for (const tok of tune.s.split(' ')) {
    const [, d, n, oct] = tok.match(/^(\d+)([a-gp]#?)(\d?)$/), len = 240 / tune.bpm / d;
    if (n !== 'p') tune.notes.push({ t, len, midi: 12 * (+oct + 1) + SEMI[n] });
    t += len;
  }
  tune.len = t;
  tune.lo = Math.min(...tune.notes.map(n => n.midi)); tune.hi = Math.max(...tune.notes.map(n => n.midi));
}
let playing = null;
function stopTune() {
  if (!playing) return;
  const p = playing; playing = null;
  p.osc.onended = null; p.osc.stop();
}
function playTune(i, limit = Infinity) {
  stopTune();
  if (!audio()) return;
  const tune = TUNES[i], o = ac.createOscillator(), e = ac.createGain(), t0 = ac.currentTime + .06;
  o.type = 'square'; e.gain.value = 0;
  for (const n of tune.notes) {
    if (n.t >= limit) break;
    const a = t0 + n.t, b = a + n.len * .9;
    o.frequency.setValueAtTime(440 * 2 ** ((n.midi - 69) / 12), a);
    e.gain.setValueAtTime(0, a); e.gain.linearRampToValueAtTime(.8, a + .006);
    e.gain.linearRampToValueAtTime(.45, Math.max(a + .007, b - .02)); e.gain.linearRampToValueAtTime(0, b);
  }
  o.connect(e).connect(analyser);
  o.start(); o.stop(t0 + Math.min(limit, tune.len) + .05);
  playing = { i, tune, osc: o, t0 };
  o.onended = () => { playing = null; };
}
const tunePos = () => playing ? Math.max(0, ac.currentTime - playing.t0) : 0;
const noteAt = (tune, t) => tune.notes.find(n => t >= n.t && t < n.t + n.len * .9);

/* ================= стек экранов ================= */
const stack = [];
const active = () => stack[stack.length - 1];
function push(s) { stack.push(s); }
function pop() { if (stack.length > 1) stack.pop().leave?.(); }
function home() { while (stack.length > 1) pop(); }

function listScreen(name, getItems, empty = 'Пусто') {
  let sel = 0, from = 0;
  return {
    draw() {
      const items = getItems();
      sel = clamp(sel, 0, Math.max(0, items.length - 1));
      from = clamp(from, sel - 3, sel);
      title(name);
      if (!items.length) center(empty, 28);
      items.slice(from, from + 4).forEach((it, r) => {
        const y = 11 + r * 11, on = from + r === sel, rw = it.right ? textW(it.right) + 4 : it.icon ? 11 : 0;
        if (on) rect(0, y - 1, 93, 11);
        text(fit(it.label, 88 - rw), 2, y, on ? 0 : 1);
        if (it.right) text(it.right, 91 - textW(it.right), y, on ? 0 : 1);
        if (it.icon) icon(it.icon, 82, y + 1, 1, on ? 0 : 1);
      });
      if (items.length > 4) {
        for (let y = 10; y < 54; y += 2) put(95, y);
        rect(94, 10 + Math.round(sel / (items.length - 1) * 36), 2, 8);
      }
      softkeys(items.length ? 'Выбрать' : '', 'Назад');
    },
    key(k) {
      const items = getItems(), n = items.length;
      if (k === 'R') return pop();
      if (!n) return;
      if (k === 'up') sel = (sel + n - 1) % n;
      else if (k === 'down') sel = (sel + 1) % n;
      else if (k === 'ok' || k === 'L' || k === 'right') items[sel].act();
      else if (k === 'left') pop();
      else if (+k >= 1 && +k <= n) { sel = k - 1; items[sel].act(); }
    }
  };
}
function notice(line1, line2 = '', then = pop, ms = 1500, pic = null) {
  const t0 = performance.now(); let done = false;
  const s = {
    draw(now) {
      if (pic) icon(pic, 40, 8);
      center(line1, line2 ? 24 : 28); if (line2) center(line2, 36);
      if (now - t0 > ms) s.finish();
    },
    finish() { if (!done) { done = true; then(); } },
    key() { s.finish(); }
  };
  push(s);
}

/* ================= загрузка и главный экран ================= */
const bootAt = performance.now();
const boot = {
  draw(now) {
    const t = now - bootAt, n = clamp(t / 700, 0, 1);
    ICONS.berry.forEach((row, j) => [...row].forEach((c, i) => {
      if (c === '#' && (i * 7 + j * 11) % 23 / 23 < n) rect(36 + i * 2, 8 + j * 2, 2, 2);
    }));
    if (t > 800) center('Морошка', 38);
    if (t > 1900) stack[0] = idle;
  },
  key() { stack[0] = idle; }
};
const unread = () => db.inbox.filter(m => !m.read).length;
const idle = {
  draw() {
    const d = new Date(), n = unread();
    for (let i = 0; i < 4; i++) rect(1 + i * 3, 7 - i * 2, 2, 1 + i * 2);
    frame(80, 1, 14, 7); rect(94, 3, 1, 3); rect(82, 3, 8, 3);
    const time = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
    if (n) {
      icon('smallMail', 43, 2);
      center(time, 14, 1, 2);
      center(n === 1 ? 'Новое SMS' : `Новых SMS: ${n}`, 38);
      softkeys('Читать', 'Меню');
    } else {
      center(time, 16, 1, 2);
      center(d.toLocaleDateString('ru', { weekday: 'short', day: 'numeric', month: 'short' }).replace(/\.$/, ''), 38);
      softkeys('Меню', 'Ужик');
    }
  },
  key(k) {
    if (unread() && k === 'L') {
      const m = db.inbox.find(m => !m.read);
      return push(readScreen(m, 'inbox'));
    }
    if (k === 'R') return push(unread() ? menu() : snake());
    if (/^[0-9*#]$/.test(k)) return push(dial(k));
    if (k === 'end') return;
    push(k === 'call' ? contactsScreen('Позвонить', c => push(calling(c.num))) : menu());
  }
};
function menu() {
  const items = [
    ['Сообщения', 'mail', messages], ['Ужик', 'snake', snakeMenu],
    ['Рингтоны', 'note', ringtones], ['Настройки', 'tune', settings]
  ];
  let i = 0;
  return {
    draw() {
      const [name, ic] = items[i], rows = ICONS[ic].length;
      center(name, 2);
      icon(ic, 32, 14 + (22 - rows * 2 >> 1) + 1, 2);
      for (let d = 0; d < 4; d++) d === i ? rect(37 + d * 6, 43, 4, 4) : rect(38 + d * 6, 44, 2, 2);
      softkeys('Выбрать', 'Назад');
    },
    key(k) {
      if (k === 'R') pop();
      else if (k === 'left' || k === 'up') i = (i + 3) % 4;
      else if (k === 'right' || k === 'down') i = (i + 1) % 4;
      else if (k === 'ok' || k === 'L') push(items[i][2]());
      else if (+k >= 1 && +k <= 4) { i = k - 1; push(items[i][2]()); }
    }
  };
}

/* ================= вызов ================= */
const nameOf = num => CONTACTS.find(c => c.num === num)?.name || num;
const contactsScreen = (name, act) => listScreen(name, () => CONTACTS.map(c => ({ label: c.name, right: c.num, act: () => act(c) })));
function numberScreen(name, action, num, act) {
  return {
    repeat: 'R',
    draw(now) {
      title(name);
      const big = num.length <= 7, k = big ? 2 : 1, w = textW(num) * k;
      text(num, 92 - w, big ? 22 : 28, 1, k);
      if (now % 900 < 500) rect(94, big ? 22 : 28, 1, 7 * k);
      softkeys(num ? action : '', num ? 'Стереть' : 'Назад');
    },
    key(k) {
      if (/^[0-9*#]$/.test(k)) { if (num.length < 14) num += k; }
      else if (k === 'R') { if (num) num = num.slice(0, -1); else pop(); }
      else if (num && ['L', 'ok', 'call'].includes(k)) act(num);
    },
    hold(k) { if (k === '0' && num.endsWith('0')) num = num.slice(0, -1) + '+'; },
    esc: pop
  };
}
const dial = first => numberScreen('Номер', 'Вызов', first, n => push(calling(n)));
function calling(num) {
  const t0 = performance.now();
  beep(425, .8, .3, 'sine'); beep(425, .8, 2.1, 'sine');
  return {
    awake: () => true,
    draw(now) {
      const t = now - t0;
      center('Вызов' + '.'.repeat(1 + (t / 400 | 0) % 3), 12); center(fit(nameOf(num), 92), 28);
      softkeys('', 'Отбой');
      if (t > 3600) { pop(); notice('Абонент ушёл', 'за ягодами', pop, 2200); }
    },
    key(k) { if (k === 'R') pop(); }
  };
}

/* ================= сообщения ================= */
function messages() {
  return listScreen('Сообщения', () => [
    { label: 'Написать', icon: db.draft ? 'smallMail' : null, act: () => push(compose()) },
    { label: 'Входящие', right: String(db.inbox.length), act: () => push(box('Входящие', 'inbox')) },
    { label: 'Отправленные', right: String(db.sent.length), act: () => push(box('Отправленные', 'sent')) }
  ]);
}
const box = (name, key) => listScreen(name, () => db[key].map(m => ({
  label: m.who, icon: key === 'inbox' && !m.read ? 'smallMail' : null, act: () => push(readScreen(m, key))
})), 'Нет сообщений');

function readScreen(m, key) {
  if (!m.read) { m.read = true; save(); }
  const lines = wrap(m.text, 91).map(([a, b]) => m.text.slice(a, b));
  let from = 0;
  return {
    draw() {
      const d = new Date(m.t);
      title(m.who, `${d.getHours()}:${String(d.getMinutes()).padStart(2, '0')}`);
      lines.slice(from, from + 4).forEach((l, i) => text(l, 1, 12 + i * 10));
      if (lines.length > 4) rect(95, 11 + Math.round(from / (lines.length - 4) * 32), 1, 10);
      softkeys('Опции', 'Назад');
    },
    key(k) {
      if (k === 'R') pop();
      else if (k === 'up') from = Math.max(0, from - 1);
      else if (k === 'down') from = Math.min(Math.max(0, lines.length - 4), from + 1);
      else if (k === 'L' || k === 'ok') push(listScreen('Опции', () => [
        { label: key === 'inbox' ? 'Ответить' : 'Написать ещё', act: () => { pop(); push(compose(m.who)); } },
        { label: 'Удалить', act: () => { db[key] = db[key].filter(x => x !== m); save(); pop(); pop(); notice('Удалено'); } }
      ]));
    }
  };
}

const KEYS = {
  ru: { 2: 'абвг', 3: 'деёжз', 4: 'ийкл', 5: 'мноп', 6: 'рсту', 7: 'фхцч', 8: 'шщъы', 9: 'ьэюя' },
  en: { 2: 'abc', 3: 'def', 4: 'ghi', 5: 'jkl', 6: 'mno', 7: 'pqrs', 8: 'tuv', 9: 'wxyz' },
  any: { 0: ' ', 1: '.,?!-:;()\'"@/', '*': '*+=%_#' }
};
/* кириллица уходит в 16-битной кодировке: 70 символов на SMS вместо 160 */
function smsSize(s) {
  const [one, many] = /^[\x00-\x7f]*$/.test(s) ? [160, 153] : [70, 67];
  const parts = s.length <= one ? 1 : Math.ceil(s.length / many);
  return { parts, left: parts === 1 ? one - s.length : parts * many - s.length };
}
function compose(to = null) {
  let s = db.draft, cur = s.length, lang = 'ru', caps = 0, tap = null, from = 0;
  const store = () => { db.draft = s; save(); };
  const upper = () => caps === 2 || caps === 0 && /(^|[.!?]\s*)$/.test(s.slice(0, cur));
  function insert(c) {
    const next = s.slice(0, cur) + c + s.slice(cur);
    if (smsSize(next).parts > 3) { beep(180, .12); return false; }
    s = next; cur += c.length; return true;
  }
  const erase = () => { tap = null; if (cur) { s = s.slice(0, cur - 1) + s.slice(cur); cur--; } };
  function send(num) {
    const who = nameOf(num), body = s.trim();
    db.sent.unshift({ who, text: body, t: Date.now(), read: true }); db.sent.length = Math.min(db.sent.length, 30);
    s = ''; cur = 0; db.draft = ''; save();
    home(); push(sending(who));
  }
  return {
    repeat: 'R', awake: () => false,
    draw(now) {
      if (tap && now - tap.t > 900) tap = null;
      const z = smsSize(s), a = lang === 'ru' ? 'абв' : 'abc';
      title(caps === 2 ? a.toUpperCase() : caps ? a : a[0].toUpperCase() + a.slice(1), `${z.left}/${z.parts}`);
      const lines = wrap(s, 93);
      let row = lines.findLastIndex(l => cur >= l[0]);
      from = clamp(from, row - 3, row);
      lines.slice(from, from + 4).forEach(([b, e], i) => text(s.slice(b, e), 1, 12 + i * 10));
      const x = Math.min(94, 1 + (cur > lines[row][0] ? textW(s.slice(lines[row][0], cur)) + 1 : 0)), y = 12 + (row - from) * 10;
      if (tap) { const w = glyph(s[cur - 1]).w; rect(x - w - 1, y + 8, w, 1); }
      else if (now % 900 < 520) rect(x, y - 1, 1, 9);
      softkeys('Опции', s ? 'Стереть' : 'Назад');
    },
    key(k) {
      const set = KEYS[lang][k] || KEYS.any[k];
      if (set) {
        if (tap && tap.k === k && k !== '0') {
          tap.i = (tap.i + 1) % set.length; tap.t = performance.now();
          const c = tap.up ? set[tap.i].toUpperCase() : set[tap.i];
          s = s.slice(0, cur - 1) + c + s.slice(cur);
        } else {
          const up = upper();
          if (insert(up ? set[0].toUpperCase() : set[0])) tap = k === '0' ? null : { k, i: 0, t: performance.now(), up };
        }
      }
      else if (k === '#') { tap = null; caps = (caps + 1) % 3; }
      else if (k === 'R') { if (s) erase(); else { store(); pop(); } }
      else if (k === 'left' || k === 'right') { tap = null; cur = clamp(cur + (k === 'left' ? -1 : 1), 0, s.length); }
      else if (k === 'up' || k === 'down') {
        tap = null;
        const lines = wrap(s, 93), row = lines.findLastIndex(l => cur >= l[0]), next = lines[row + (k === 'up' ? -1 : 1)];
        if (next) cur = Math.min(next[0] + cur - lines[row][0], next === lines.at(-1) ? next[1] : next[1] - 1);
        else cur = k === 'up' ? 0 : s.length;
      }
      else if (k === 'L' || k === 'ok' || k === 'call') { tap = null; store(); push(options()); }
    },
    hold(k) {
      if (k === '#') { lang = lang === 'ru' ? 'en' : 'ru'; caps = (caps + 2) % 3; }
      else if (/^\d$/.test(k) && cur) { s = s.slice(0, cur - 1) + k + s.slice(cur); tap = null; }
    },
    type(c) { if (FONT[c]) { tap = null; insert(c); } },
    esc() { pop(); },
    leave: store
  };
  function options() {
    return listScreen('Опции', () => [
      { label: to ? `Отправить: ${to}` : 'Отправить', act: () => {
        if (!s.trim()) return notice('Сначала', 'напишите текст');
        if (to) return send(CONTACTS.find(c => c.name === to)?.num || to);
        push(listScreen('Кому', () => [
          ...CONTACTS.map(c => ({ label: c.name, right: c.num, act: () => send(c.num) })),
          { label: 'Ввести номер', act: () => push(numberScreen('Кому', 'Готово', '', send)) }
        ]));
      } },
      { label: lang === 'ru' ? 'Язык: русский' : 'Язык: English', act: () => { lang = lang === 'ru' ? 'en' : 'ru'; } },
      { label: 'Очистить', act: () => { s = ''; cur = 0; store(); pop(); } }
    ]);
  }
}
function sending(who) {
  const t0 = performance.now();
  return {
    awake: () => true,
    draw(now) {
      const p = (now - t0) / 1900, x = Math.round(8 + 62 * p * p);
      icon('mail', x, 14);
      for (let i = 0; i < 5; i++) if ((i + (now / 90 | 0)) % 3) rect(x - 5 - i * 5, 16 + i * 5 % 9, 3, 1);
      center('Отправляю', 38);
      if (p >= 1) {
        pop(); beep(1320, .07); beep(1760, .1, .09);
        notice('Отправлено', '', pop, 1300);
        setTimeout(() => receive(who), 4500);
      }
    },
    key() {}
  };
}
function receive(who) {
  db.inbox.unshift({ who, text: pick(REPLIES[who] || OTHER_REPLIES), t: Date.now(), read: false });
  db.inbox.length = Math.min(db.inbox.length, 30); save();
  lastInput = performance.now();
  $('#phone').classList.add('buzz');
  if (active().busy || playing) { beep(1568, .08); beep(1568, .08, .16); }
  else playTune(db.tune, 2.4);
}
$('#phone').addEventListener('animationend', e => { if (e.target.id === 'phone') e.target.classList.remove('buzz'); });

/* ================= игра «Ужик» ================= */
function snakeMenu() {
  return listScreen('Ужик', () => [
    { label: 'Играть', act: () => push(snake()) },
    { label: 'Забор', right: db.walls ? 'есть' : 'нет', act: () => { db.walls = !db.walls; save(); } },
    { label: 'Рекорд', right: String(db.best), act: () => {} }
  ]);
}
const DIRS = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0], 2: [0, -1], 8: [0, 1], 4: [-1, 0], 6: [1, 0] };
const BERRY = { ripe: 14, blink: 58, rot: 76 }; // возраст ягоды в шагах
function snake() {
  const C = 23, R = 13, X = 2, Y = 11;
  let body, dir, turns, grow, score, eaten, berry, pools, state, last, record, diedAt;
  const at = (list, x, y) => list.some(p => p[0] === x && p[1] === y);
  function spawn() {
    const free = [];
    for (let y = 0; y < R; y++) for (let x = 0; x < C; x++) if (!at(body, x, y) && !at(pools, x, y)) free.push([x, y]);
    const p = pick(free); berry = p ? { x: p[0], y: p[1], age: 0 } : null;
  }
  function reset() {
    body = [[7, 6], [6, 6], [5, 6], [4, 6]]; dir = [1, 0]; turns = []; grow = 0; score = 0; eaten = 0;
    pools = []; state = 'run'; last = performance.now() + 500; record = false; spawn();
  }
  function die() {
    state = 'dead'; diedAt = performance.now();
    record = score > db.best; if (record) { db.best = score; save(); }
    beep(330, .12); beep(247, .12, .14); beep(165, .28, .28);
  }
  function step() {
    if (turns.length) dir = turns.shift();
    let x = body[0][0] + dir[0], y = body[0][1] + dir[1];
    if (db.walls) { if (x < 0 || y < 0 || x >= C || y >= R) return die(); }
    else { x = (x + C) % C; y = (y + R) % R; }
    if (!grow) body.pop(); else grow--;
    if (at(body, x, y) || at(pools, x, y)) { body.unshift(body[0]); return die(); }
    body.unshift([x, y]);
    if (berry && berry.x === x && berry.y === y) {
      const ripe = berry.age >= BERRY.ripe;
      score += ripe ? 3 : 1; grow += 1; eaten++;
      beep(ripe ? 1175 : 784, .05); if (ripe) beep(1568, .06, .06);
      spawn();
    } else if (berry && ++berry.age >= BERRY.rot) {
      if (pools.length < 18) pools.push([berry.x, berry.y]);
      beep(196, .08); spawn();
    }
  }
  reset();
  return {
    busy: true, awake: () => state === 'run',
    draw(now) {
      if (state === 'run') {
        const gap = Math.max(78, 175 - eaten * 4);
        if (now - last > gap * 3) last = now - gap;
        while (state === 'run' && now - last >= gap) { last += gap; step(); }
      }
      if (state === 'dead' && now - diedAt > 1100) {
        center(record ? 'Новый рекорд!' : 'Ужик устал', 4);
        center(String(score), 17, 1, 3); if (!record) center(`Рекорд ${db.best}`, 42);
        return softkeys('Ещё', 'Назад');
      }
      text(String(score), 1, 0);
      if (unread()) icon('smallMail', 43, 1);
      const best = `max ${Math.max(score, db.best)}`; text(best, 95 - textW(best), 0);
      for (let x = 0; x < W; x++) if (db.walls || x % 4 < 2) { put(x, 9); put(x, 63); }
      for (let y = 9; y < H; y++) if (db.walls || y % 4 < 2) { put(0, y); put(95, y); }
      for (const [x, y] of pools) for (let j = 0; j < 4; j++) for (let i = 0; i < 4; i++) if ((i + j) % 2) put(X + x * 4 + i, Y + y * 4 + j);
      if (berry && !(berry.age > BERRY.blink && now % 260 < 110)) {
        const pic = berry.age < BERRY.ripe ? ['.##.', '#..#', '#..#', '.##.'] : ['.##.', '####', '####', '.##.'];
        pic.forEach((r, j) => [...r].forEach((c, i) => { if (c === '#') put(X + berry.x * 4 + i, Y + berry.y * 4 + j); }));
      }
      if (state !== 'dead' || (now - diedAt) % 280 < 150) body.forEach(([x, y], i) => {
        const px = X + x * 4, py = Y + y * 4;
        if (i === 0) {
          rect(px, py, 4, 4);
          return dir[0] ? put(px + (dir[0] > 0 ? 2 : 1), py + 1, 0) : put(px + 1, py + (dir[1] > 0 ? 2 : 1), 0);
        }
        rect(px, py, 3, 3); if (i % 2 && i < body.length - 1) put(px + 1, py + 1, 0);
        for (const n of [body[i - 1], body[i + 1]]) if (n) {
          if (n[0] === x + 1 && n[1] === y) rect(px + 3, py, 1, 3);
          if (n[1] === y + 1 && n[0] === x) rect(px, py + 3, 3, 1);
        }
      });
      if (state === 'pause') { rect(24, 27, 48, 17, 0); frame(25, 28, 46, 15); center('Пауза', 32); }
    },
    key(k) {
      if (k === 'R') return pop();
      if (state === 'dead') { if ((k === 'L' || k === 'ok') && performance.now() - diedAt > 1100) reset(); return; }
      if (DIRS[k]) {
        const d = DIRS[k], prev = turns.at(-1) || dir;
        if (state === 'pause') { state = 'run'; last = performance.now(); }
        if (turns.length < 3 && d[0] !== -prev[0] && d[1] !== -prev[1]) turns.push(d);
      } else if (k === 'L' || k === 'ok' || k === '5') {
        state = state === 'run' ? 'pause' : 'run'; last = performance.now();
      }
    },
    pause() { if (state === 'run') state = 'pause'; }
  };
}

/* ================= рингтоны и визуализатор ================= */
function ringtones() {
  return listScreen('Рингтоны', () => TUNES.map((t, i) => ({ label: t.name, icon: db.tune === i ? 'check' : null, act: () => push(player(i)) })));
}
const VIEWS = ['ноты', 'спектр', 'волна'];
function player(i) {
  let view = 0, flash = 0, viewAt = performance.now();
  const peaks = new Float32Array(16), freq = new Uint8Array(1024), wave = new Uint8Array(2048);
  playTune(i);
  const draws = [
    function notes(tune, t, now) {
      const X0 = 26, S = 34, y = m => Math.round(46 - (m - tune.lo) / (tune.hi - tune.lo) * 32);
      for (let yy = 12; yy < 51; yy += 3) put(X0, yy);
      for (const n of tune.notes) {
        const a = Math.round(X0 + (n.t - t) * S), w = Math.max(2, Math.round(n.len * .9 * S)), yy = y(n.midi);
        if (a > W || a + w < 0) continue;
        if (playing && t >= n.t && t < n.t + n.len * .9) {
          rect(a, yy - 1, w, 5);
          const r = 4 + (t - n.t) * 26; // круги от звучащей ноты
          for (let q = 0; q < 20; q++) put(Math.round(X0 + Math.cos(q * .314) * r), clamp(Math.round(yy + 1 + Math.sin(q * .314) * r), 11, 51));
        } else if (n.t + n.len < t) { rect(a, yy + 1, w, 1); }
        else rect(a, yy, w, 3);
      }
    },
    function spectrum() {
      if (playing) analyser.getByteFrequencyData(freq); else freq.fill(0);
      const hz = ac ? ac.sampleRate / 2048 : 23;
      for (let b = 0; b < 16; b++) {
        const lo = Math.floor(220 * 2 ** (b * .38) / hz), hi = Math.max(lo + 1, Math.floor(220 * 2 ** ((b + 1) * .38) / hz));
        let v = 0; for (let q = lo; q < hi && q < 1024; q++) v = Math.max(v, freq[q]);
        const h = Math.round(Math.max(0, v - 70) / 185 * 38);
        peaks[b] = Math.max(h, peaks[b] - .55);
        for (let yy = 0; yy < h; yy++) if (yy % 3 < 2) rect(b * 6, 50 - yy, 5, 1);
        rect(b * 6, 50 - Math.round(peaks[b]), 5, 1);
      }
    },
    function scope() {
      if (playing) analyser.getByteTimeDomainData(wave); else wave.fill(128);
      let s = 0; while (s < 900 && !(wave[s] < 128 && wave[s + 1] >= 128)) s++;
      if (s >= 900) s = 0;
      let prev = null;
      for (let x = 0; x < W; x++) {
        const y = clamp(Math.round(31 - (wave[s + x * 4] - 128) / 128 * 20), 11, 51);
        const a = prev === null ? y : Math.min(prev, y), b = prev === null ? y : Math.max(prev, y);
        rect(x, a, 1, b - a + 1); prev = y;
      }
    }
  ];
  return {
    awake: () => !!playing,
    draw(now) {
      const tune = TUNES[i], t = tunePos();
      draws[view](tune, t, now);
      rect(0, 0, W, 10, 0);
      title(now - viewAt < 1100 ? `Вид: ${VIEWS[view]}` : tune.name, `${view + 1}/3`);
      rect(0, 53, Math.round(W * clamp(t / tune.len, 0, 1)), 1);
      if (now - flash < 1000) { rect(10, 23, 76, 17, 0); frame(11, 24, 74, 15); center('Установлен', 28); }
      softkeys('Выбрать', 'Назад');
      icon(playing ? 'stop' : 'play', 51, 57);
    },
    key(k) {
      if (k === 'R') pop();
      else if (k === 'left' || k === 'right') { view = (view + (k === 'left' ? 2 : 1)) % 3; viewAt = performance.now(); peaks.fill(0); }
      else if (k === 'up' || k === 'down') { i = (i + (k === 'up' ? TUNES.length - 1 : 1)) % TUNES.length; viewAt = 0; playTune(i); }
      else if (k === 'ok' || k === 'call') playing ? stopTune() : playTune(i);
      else if (k === 'L') { db.tune = i; save(); flash = performance.now(); }
    },
    leave: stopTune, quiet: true
  };
}

/* ================= настройки ================= */
function settings() {
  return listScreen('Настройки', () => [
    { label: 'Громкость', right: String(db.vol), act: () => { db.vol = (db.vol + 1) % 4; if (volume) volume.gain.value = VOL[db.vol]; save(); beep(1046, .1); } },
    { label: 'Клавиши', right: db.clicks ? 'звук' : 'тихо', act: () => { db.clicks = !db.clicks; save(); } },
    { label: 'Экран', right: LIGHTS[db.light].name, act: () => { db.light = (db.light + 1) % LIGHTS.length; dirty = true; save(); } },
    { label: 'Сброс', act: () => push(listScreen('Стереть всё?', () => [
      { label: 'Нет', act: pop },
      { label: 'Да, стереть', act: () => { db = structuredClone(DEFAULTS); save(); if (volume) volume.gain.value = VOL[db.vol]; dirty = true; home(); notice('Как новый!'); } }
    ])) }
  ]);
}

/* ================= ввод ================= */
const NAV = ['up', 'down', 'left', 'right'];
const held = {};
function press(k) {
  if (held[k]) return;
  lastInput = performance.now(); audio();
  document.querySelector(`[data-k="${k}"]`)?.classList.add('down');
  const s = active();
  if (playing && !s.quiet) stopTune(); // любая клавиша глушит звонок
  if (db.clicks && !s.busy && !s.quiet) beep(/^\d$/.test(k) ? 700 + k * 45 : 1000, .025, 0, 'square', .4);
  if (k === 'end') home(); else s.key(k);
  const again = NAV.includes(k) && !s.busy && !s.quiet || s.repeat === k;
  held[k] = { timer: setTimeout(function tick() {
    if (active() !== s) return;
    if (again) { s.key(k); if (held[k]) held[k].timer = setTimeout(tick, 90); }
    else s.hold?.(k);
  }, 500) };
}
function release(k) {
  if (!held[k]) return;
  clearTimeout(held[k].timer); delete held[k];
  document.querySelector(`[data-k="${k}"]`)?.classList.remove('down');
}
const releaseAll = () => Object.keys(held).forEach(release);

const LEGEND = { 1: ['.,?!', ''], 0: ['пробел', ''], '*': ['+=%', ''], '#': ['Аа', ''] };
$('#pad').innerHTML = [...'123456789*0#'].map(k => {
  const [a, b] = LEGEND[k] || [KEYS.ru[k], KEYS.en[k]];
  return `<button data-k="${k}" aria-label="${k} ${a} ${b}"><b>${k === '*' ? '∗' : k}</b><span>${a}${b ? '<br>' + b : ''}</span></button>`;
}).join('');

document.querySelectorAll('[data-k]').forEach(b => {
  const k = b.dataset.k;
  b.addEventListener('pointerdown', e => { if (e.button) return; e.preventDefault(); b.setPointerCapture(e.pointerId); press(k); });
  for (const ev of ['pointerup', 'pointercancel', 'lostpointercapture']) b.addEventListener(ev, () => release(k));
  b.addEventListener('mousedown', e => e.preventDefault()); // фокус не перехватывает Enter
  b.addEventListener('contextmenu', e => e.preventDefault());
  b.addEventListener('click', e => { if (e.detail === 0) { press(k); release(k); } }); // клавиатура и скринридеры
});

const KEYMAP = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'ok', Backspace: 'R' };
const physical = {};
addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if ((e.key === 'Enter' || e.key === ' ') && e.target.closest?.('button')) return;
  const s = active();
  let k = KEYMAP[e.key];
  if (/^[0-9*#]$/.test(e.key)) k = e.key;
  if (e.key === ' ' && !s.type) k = 'ok';
  if (k) { e.preventDefault(); if (!e.repeat) { physical[e.code] = k; press(k); } return; }
  if (e.key === 'Escape') {
    if (e.repeat) return;
    if (s.esc) { lastInput = performance.now(); s.esc(); } else { press('R'); release('R'); }
  } else if (s.type && e.key.length === 1) { e.preventDefault(); lastInput = performance.now(); s.type(e.key); }
});
addEventListener('keyup', e => { if (physical[e.code]) { release(physical[e.code]); delete physical[e.code]; } });
addEventListener('blur', () => { releaseAll(); active().pause?.(); });
document.addEventListener('visibilitychange', () => { if (document.hidden) active().pause?.(); });

/* ================= главный цикл ================= */
let prevT = performance.now(), label = '';
function loop(now) {
  const dt = Math.min(100, now - prevT); prevT = now;
  buf.fill(0); spoken = [];
  active().draw(now);
  paint(dt);
  const t = tunePos(), n = playing && noteAt(playing.tune, t);
  $('#phone').style.setProperty('--glow', n ? (1 - (t - n.t) / n.len * .6).toFixed(2) : 0);
  const said = spoken.join('. ');
  if (!active().busy && said !== label) canvas.setAttribute('aria-label', label = said);
  requestAnimationFrame(loop);
}
stack.push(boot);
new ResizeObserver(resize).observe(canvas);
resize();
requestAnimationFrame(loop);
