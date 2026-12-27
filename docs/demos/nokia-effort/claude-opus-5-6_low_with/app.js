'use strict';
(() => {
const $ = s => document.querySelector(s);
const phone = $('#phone'), cv = $('#screen'), live = $('#live');
const g = cv.getContext('2d', { willReadFrequently: true });
const W = 168, H = 128, BG = [168, 189, 124], FG = [31, 42, 24];

/* ---------- хранилище ---------- */
const load = (k, d) => { try { const v = JSON.parse(memoryStore.getItem('n3310.' + k)); return v === null ? d : v; } catch (e) { return d; } };
const save = (k, v) => { try { memoryStore.setItem('n3310.' + k, JSON.stringify(v)); } catch (e) { /* хранилище недоступно */ } };
const int = (v, a, b, d) => Number.isInteger(v) && v >= a && v <= b ? v : d;
let best = int(load('best', 0), 0, 1e6, 0), level = int(load('level', 4), 1, 9, 4);
let walls = load('walls', true) !== false, keySound = load('sound', true) !== false;
let outbox = load('outbox', []);
outbox = Array.isArray(outbox) ? outbox.filter(m => m && typeof m.text === 'string' && typeof m.to === 'string') : [];
let text = load('draft', ''); if (typeof text !== 'string') text = '';

/* ---------- клавиатура телефона ---------- */
const LABELS = { 2: 'ABC АБВГ', 3: 'DEF ДЕЖЗ', 4: 'GHI ИЙКЛ', 5: 'JKL МНОП', 6: 'MNO РСТУ', 7: 'PQRS ФХЦЧ', 8: 'TUV ШЩЪЫ', 9: 'WXYZ ЬЭЮЯ' };
'123456789*0#'.split('').forEach((k, i) => {
  const col = i % 3, row = Math.floor(i / 3), b = document.createElement('button');
  b.className = 'key'; b.dataset.k = k;
  b.style.setProperty('--x', [110, 240, 370][col]);
  b.style.setProperty('--y', 694 + row * 90 - (col === 1 ? 0 : 9));
  b.style.setProperty('--r', [8, 0, -8][col] + 'deg');
  b.style.setProperty('--br', ['56% 44% 48% 52%/58% 46% 54% 50%', '48% 48% 50% 50%/46% 46% 58% 58%', '44% 56% 52% 48%/46% 58% 50% 54%'][col]);
  const l = LABELS[k];
  b.innerHTML = '<b>' + k + '</b>' + (l ? '<small>' + l.replace(' ', '<br>') + '</small>' : k === '0' ? '<small>⎵</small>' : '');
  b.setAttribute('aria-label', k === '*' ? 'Звёздочка' : k === '#' ? 'Решётка' : l ? k + ', ' + l : k);
  $('#keys').append(b);
});

/* ---------- рисование: всё сводится к двум цветам ---------- */
const ink = c => { g.fillStyle = c ? '#000' : '#fff'; };
const R = (x, y, w, h, c = 1) => { ink(c); g.fillRect(Math.round(x), Math.round(y), Math.round(w), Math.round(h)); };
const font = s => { g.font = 'bold ' + s + 'px Tahoma, Arial, sans-serif'; };
const tw = (t, s = 12) => { font(s); return g.measureText(t).width; };
const T = (t, x, y, a = 'left', s = 12, c = 1) => { font(s); ink(c); g.textAlign = a; g.fillText(t, x, y); };
const fit = (t, w) => { if (tw(t) <= w) return t; while (t && tw(t + '…') > w) t = t.slice(0, -1); return t + '…'; };
const soft = t => T(t, 84, 124, 'center');
const head = (t, r) => { T(fit(t, r ? 118 : 160), 3, 12); if (r) T(r, 165, 12, 'right'); R(0, 16, W, 1); };
function flush() {
  const im = g.getImageData(0, 0, W, H), d = im.data;
  for (let i = 0; i < d.length; i += 4) {
    const c = d[i] < 140 ? FG : BG;
    d[i] = c[0]; d[i + 1] = c[1]; d[i + 2] = c[2]; d[i + 3] = 255;
  }
  g.putImageData(im, 0, 0);
}
function wrap(t, w) {
  const out = [];
  let s = 0;
  for (;;) {
    let e = s, sp = -1;
    while (e < t.length && tw(t.slice(s, e + 1)) <= w) { if (t[e] === ' ') sp = e; e++; }
    if (e >= t.length) { out.push({ s, t: t.slice(s) }); return out; }
    if (t[e] === ' ') e++; else if (sp >= s) e = sp + 1;
    out.push({ s, t: t.slice(s, e) });
    s = e;
  }
}
function envelope(x, y, w, h) {
  R(x, y, w, h); R(x + 2, y + 2, w - 4, h - 4, 0);
  for (let i = 0; i < w / 2; i++) {
    const yy = y + Math.floor(i * h * 1.2 / w);
    R(x + i, yy, 1, 2); R(x + w - 1 - i, yy, 1, 2);
  }
}

/* ---------- звук ---------- */
let ac = null, an = null, master = null, spec = null;
function audio() {
  if (!ac) {
    const A = window.AudioContext || window.webkitAudioContext;
    if (!A) return null;
    ac = new A(); an = ac.createAnalyser(); an.fftSize = 512; an.smoothingTimeConstant = 0.6;
    master = ac.createGain(); an.connect(master); master.connect(ac.destination);
    spec = new Uint8Array(an.frequencyBinCount); setVol();
  }
  if (ac.state === 'suspended') ac.resume().catch(() => {});
  return ac;
}
function tone(f, at, len, dest, vol) {
  const o = ac.createOscillator(), v = ac.createGain();
  o.type = 'square'; o.frequency.value = f;
  v.gain.setValueAtTime(0, at); v.gain.linearRampToValueAtTime(vol, at + 0.004);
  v.gain.setValueAtTime(vol, at + len * 0.8); v.gain.linearRampToValueAtTime(0, at + len);
  o.connect(v); v.connect(dest); o.start(at); o.stop(at + len + 0.01);
  return o;
}
const beep = (f, len = 0.05) => { if (keySound && audio()) tone(f, ac.currentTime, len, ac.destination, 0.04); };

/* ---------- экраны ---------- */
let cur = null, on = true;
function say(t) { cv.setAttribute('aria-label', 'Экран: ' + t); live.textContent = t; }
function go(s) { cur = s; if (s.enter) s.enter(); }

function list(title, items, back) {
  let i = 0;
  const announce = () => { const a = items(); say(title + '. ' + a[i].t); };
  return {
    enter() { i = Math.min(i, items().length - 1); announce(); },
    reset() { i = 0; return this; },
    draw() {
      const a = items(); i = Math.min(i, a.length - 1);
      head(title, (i + 1) + '/' + a.length);
      const top = Math.max(0, Math.min(i - 2, a.length - 5));
      a.slice(top, top + 5).forEach((it, n) => {
        const y = 19 + n * 18, sel = top + n === i;
        if (sel) R(0, y, 160, 17);
        T(fit(it.t, 150), 5, y + 13, 'left', 12, !sel);
      });
      R(164, 19, 1, 89); R(162, 19 + (a.length > 1 ? i / (a.length - 1) : 0) * 77, 5, 12);
      soft('Выбрать');
    },
    key(k) {
      const n = items().length;
      if (k === 'up') { i = (i + n - 1) % n; announce(); }
      else if (k === 'down') { i = (i + 1) % n; announce(); }
      else if (k === 'navi') { const it = items()[i]; it.f(); if (cur === this) announce(); }
      else if (k === 'c') go(back());
      else if (k >= '1' && k <= '9' && +k <= n) { i = +k - 1; items()[i].f(); if (cur === this) announce(); }
    }
  };
}
const confirmBox = (q, yes, no) => ({
  enter() { say(q + ' Выбор — да, C — нет'); },
  draw() {
    R(4, 8, 160, 94); R(6, 10, 156, 90, 0);
    wrap(q, 142).forEach((l, i) => T(l.t.trim(), 84, 40 + i * 17, 'center'));
    T('Да', 84, 124, 'center'); T('C: нет', 4, 124);
  },
  key(k) { if (k === 'navi') yes(); else if (k === 'c') no(); }
});
const info = (t, next) => {
  let t0 = 0;
  return {
    enter() { t0 = performance.now(); say(t); },
    draw(now) {
      wrap(t, 150).forEach((l, i) => T(l.t.trim(), 84, 42 + i * 17, 'center'));
      soft('OK');
      if (now - t0 > 2600) next();
    },
    key(k) { if (k === 'navi' || k === 'c') next(); }
  };
};

const home = {
  enter() { say('Режим ожидания. Нажмите клавишу выбора, чтобы открыть меню'); },
  draw() {
    const d = new Date();
    for (let i = 0; i < 5; i++) {
      R(3, 90 - i * 15, 4 + i * 2, 11);
      R(161 - i * 2, 90 - i * 15, 4 + i * 2, 11);
    }
    T('РЕТРО GSM', 84, 28, 'center', 13);
    T(d.toLocaleTimeString('ru', { hour: '2-digit', minute: '2-digit' }), 84, 68, 'center', 34);
    T(d.toLocaleDateString('ru', { weekday: 'short', day: 'numeric', month: 'short' }), 84, 92, 'center');
    soft('Меню');
  },
  key(k) {
    if (k === 'navi' || k === 'up' || k === 'down') go(menu);
    else if (k >= '1' && k <= '4') { menu.i = +k - 1; menu.open(); }
  }
};

const menu = {
  i: 0,
  items: [
    ['Сообщения', () => go(messages.reset())],
    ['Змейка', () => go(gameMenu.reset())],
    ['Мелодии', () => go(tunes.reset())],
    ['Звук клавиш', () => { keySound = !keySound; save('sound', keySound); say('Звук клавиш ' + (keySound ? 'включён' : 'выключен')); }]
  ],
  open() { this.items[this.i][1](); if (this.i === 3 && cur !== menu) cur = menu; },
  enter() { say('Меню: ' + this.items[this.i][0]); },
  draw(now) {
    const i = this.i, f = Math.floor(now / 400) % 2;
    T(this.items[i][0], 80, 20, 'center', 15);
    T((i + 1) + '/4', 3, 124);
    if (i === 0) { envelope(48, 40 - f * 2, 64, 42); R(52, 90, 56, 2); }
    if (i === 1) {
      R(38, 80, 52, 8); R(82, 60, 8, 28); R(82, 60, 32, 8); R(106, 44, 8, 24); R(106, 42, 20, 10);
      R(119, 44, 2, 2, 0); if (f) R(126, 46, 6, 2);
      R(136, 43, 6, 6);
    }
    if (i === 2) {
      const y = f * 3;
      R(62, 38 + y, 4, 42); R(94, 34 + y, 4, 42); R(62, 34 + y, 36, 8);
      R(50, 74 + y, 16, 11); R(48, 77 + y, 18, 6); R(82, 70 + y, 16, 11); R(80, 73 + y, 18, 6);
    }
    if (i === 3) {
      R(46, 50, 12, 20);
      for (let n = 0; n < 16; n++) R(58 + n, 50 - n, 1, 20 + n * 2);
      if (keySound) { R(82, 50, 4, 20); R(92, 42, 4, 36); R(102, 34, 4, 52); }
      else for (let n = 0; n < 24; n++) { R(84 + n, 48 + n, 4, 2); R(84 + n, 71 - n, 4, 2); }
      T(keySound ? 'Включён' : 'Выключен', 80, 104, 'center');
    }
    R(164, 4, 1, 104); R(162, 4 + i * 30, 5, 14);
    soft(i === 3 ? 'Сменить' : 'Выбрать');
  },
  key(k) {
    if (k === 'up' || k === 'left') { this.i = (this.i + 3) % 4; this.enter(); }
    else if (k === 'down' || k === 'right') { this.i = (this.i + 1) % 4; this.enter(); }
    else if (k === 'navi') this.open();
    else if (k === 'c') go(home);
    else if (k >= '1' && k <= '4') { this.i = +k - 1; this.open(); }
  }
};

/* ---------- SMS ---------- */
const CYR = { 1: '.,?!-:1', 2: 'абвг2', 3: 'деёжз3', 4: 'ийкл4', 5: 'мноп5', 6: 'рсту6', 7: 'фхцч7', 8: 'шщъы8', 9: 'ьэюя9', 0: ' 0' };
const LAT = { 1: '.,?!-:1', 2: 'abc2', 3: 'def3', 4: 'ghi4', 5: 'jkl5', 6: 'mno6', 7: 'pqrs7', 8: 'tuv8', 9: 'wxyz9', 0: ' 0' };
const MODES = ['абв', 'АБВ', 'abc', 'ABC', '123'];
const limit = t => /[^ -~]/.test(t) ? 70 : 160;
let mode = 0, pos = text.length, tap = null, number = '';
const setText = (t, p) => { text = t; pos = p; save('draft', t); };
function insert(ch) {
  const t = text.slice(0, pos) + ch + text.slice(pos);
  if (t.length > limit(t)) { beep(200, 0.15); say('Достигнут предел длины сообщения'); return false; }
  setText(t, pos + ch.length);
  return true;
}
const compose = {
  enter() { tap = null; pos = Math.min(pos, text.length); say('Новое сообщение. ' + (text || 'Введите текст. Решётка меняет режим ввода')); },
  draw(now) {
    head('SMS  ' + MODES[mode], String(limit(text) - text.length));
    const ls = wrap(text, 160);
    let c = 0; ls.forEach((l, i) => { if (l.s <= pos) c = i; });
    const top = Math.max(0, c - 5);
    ls.slice(top, top + 6).forEach((l, i) => T(l.t, 3, 30 + i * 15));
    if (Math.floor(now / 450) % 2 === 0 || tap) R(3 + tw(text.slice(ls[c].s, pos)), 19 + (c - top) * 15, 1, 14);
    if (!text) T('# — режим ввода', 84, 70, 'center');
    if (tap && now - tap.t > 900) tap = null;
    soft('Опции');
  },
  key(k, ch) {
    const now = performance.now();
    if (k === 'char') { tap = null; insert(ch); }
    else if (k >= '0' && k <= '9') {
      const set = mode === 4 ? k : (mode < 2 ? CYR : LAT)[k];
      if (tap && tap.k === k && now - tap.t < 900 && set.length > 1) {
        tap.i = (tap.i + 1) % set.length; tap.t = now;
        const c = tap.up ? set[tap.i].toUpperCase() : set[tap.i];
        setText(text.slice(0, pos - 1) + c + text.slice(pos), pos);
      } else {
        const before = text.slice(0, pos).trimEnd();
        const up = mode === 1 || mode === 3 || !before || '.!?'.includes(before.slice(-1));
        tap = insert(up ? set[0].toUpperCase() : set[0]) && set.length > 1 ? { k, i: 0, t: now, up } : null;
      }
    }
    else if (k === '#') { tap = null; mode = (mode + 1) % 5; say('Режим ввода ' + ['русские строчные', 'русские заглавные', 'латинские строчные', 'латинские заглавные', 'цифры'][mode]); }
    else if (k === '*') { tap = null; insert('*'); }
    else if (k === 'up' || k === 'left') { tap = null; pos = Math.max(0, pos - 1); }
    else if (k === 'down' || k === 'right') { tap = null; pos = Math.min(text.length, pos + 1); }
    else if (k === 'c') { tap = null; if (!text) go(messages); else if (pos) setText(text.slice(0, pos - 1) + text.slice(pos), pos - 1); }
    else if (k === 'esc') go(messages);
    else if (k === 'hold') { if (text) askClear(); }
    else if (k === 'navi') { if (text.trim()) go(options.reset()); else go(info('Сначала введите текст', () => go(compose))); }
  }
};
const askClear = () => go(confirmBox('Очистить весь текст?', () => { setText('', 0); go(compose); }, () => go(compose)));
const options = list('Опции', () => [
  { t: 'Отправить', f: () => go(dial) },
  { t: 'Очистить текст', f: askClear },
  { t: 'Выйти в меню', f: () => go(messages) }
], () => compose);
const dial = {
  enter() { say('Введите номер получателя. ' + number); },
  draw(now) {
    head('Номер');
    T('Кому:', 5, 36);
    R(4, 44, 160, 24); R(5, 45, 158, 22, 0);
    T(number, 9, 62, 'left', 15);
    if (Math.floor(now / 450) % 2 === 0) R(10 + tw(number, 15), 48, 1, 16);
    T('* — знак «+»', 5, 90);
    soft('Отправить');
  },
  key(k) {
    if (k >= '0' && k <= '9' && number.length < 14) number += k;
    else if (k === '*' && !number) number = '+';
    else if (k === 'hold') number = '';
    else if (k === 'c') { if (number) number = number.slice(0, -1); else go(compose); }
    else if (k === 'navi') { if (number.replace('+', '').length < 3) go(info('Введите не меньше трёх цифр', () => go(dial))); else go(sending); }
  }
};
const sending = {
  t0: 0,
  enter() { this.t0 = performance.now(); say('Отправка сообщения'); },
  draw(now) {
    const p = Math.min(1, (now - this.t0) / 1900);
    T('Отправка…', 84, 22, 'center', 14);
    envelope(10 + p * 100, 40, 46, 30);
    R(14, 86, 140, 12); R(16, 88, 136, 8, 0); R(18, 90, 132 * p, 4);
    T('C: отмена', 84, 124, 'center');
    if (p === 1) {
      outbox.unshift({ to: number, text, time: Date.now() }); outbox = outbox.slice(0, 30); save('outbox', outbox);
      setText('', 0); number = ''; beep(1319, 0.12);
      go(info('Готово! Демо: SMS сохранено в «Исходящих»', () => go(messages)));
    }
  },
  key(k) { if (k === 'c') go(compose); }
};
const messages = list('Сообщения', () => [
  { t: text ? 'Черновик' : 'Написать SMS', f: () => { pos = text.length; go(compose); } },
  { t: 'Исходящие (' + outbox.length + ')', f: () => go(outbox.length ? sent.reset() : info('Исходящих нет', () => go(messages))) }
], () => menu);
const sent = list('Исходящие', () => outbox.map(m => ({ t: m.to + ' ' + m.text, f: () => go(view(m)) })).concat({
  t: 'Удалить все', f: () => go(confirmBox('Удалить все сообщения?', () => { outbox = []; save('outbox', outbox); go(messages); }, () => go(sent)))
}), () => messages);
const view = m => {
  let top = 0;
  const me = {
    enter() { say('Кому: ' + m.to + '. ' + m.text); },
    draw() {
      head(m.to);
      const ls = wrap(m.text, 158); top = Math.max(0, Math.min(top, ls.length - 6));
      ls.slice(top, top + 6).forEach((l, i) => T(l.t, 3, 30 + i * 15));
      soft('Удалить');
    },
    key(k) {
      if (k === 'up') top--; else if (k === 'down') top++;
      else if (k === 'c') go(sent);
      else if (k === 'navi') go(confirmBox('Удалить сообщение?', () => {
        outbox = outbox.filter(x => x !== m); save('outbox', outbox); go(outbox.length ? sent : messages);
      }, () => go(me)));
    }
  };
  return me;
};

/* ---------- Змейка ---------- */
const CW = 27, CH = 15, CS = 6, OX = 3, OY = 18;
const DIR = { up: [0, -1], 2: [0, -1], down: [0, 1], 8: [0, 1], left: [-1, 0], 4: [-1, 0], right: [1, 0], 6: [1, 0] };
let snake, dir, queue, food, score, last, record, won;
function placeFood() {
  const free = [];
  for (let y = 0; y < CH; y++) for (let x = 0; x < CW; x++) if (!snake.some(s => s[0] === x && s[1] === y)) free.push([x, y]);
  food = free.length ? free[Math.floor(Math.random() * free.length)] : null;
}
function newGame() {
  snake = [[8, 7], [7, 7], [6, 7], [5, 7]]; dir = [1, 0]; queue = []; score = 0; record = false; won = false;
  placeFood(); go(game);
}
function step() {
  if (queue.length) dir = queue.shift();
  let x = snake[0][0] + dir[0], y = snake[0][1] + dir[1];
  if (walls && (x < 0 || y < 0 || x >= CW || y >= CH)) return end();
  x = (x + CW) % CW; y = (y + CH) % CH;
  const eat = food[0] === x && food[1] === y;
  if (!eat) snake.pop();
  if (snake.some(s => s[0] === x && s[1] === y)) return end();
  snake.unshift([x, y]);
  if (eat) { score += level; beep(1200, 0.06); placeFood(); if (!food) { won = true; end(); } }
}
function end() {
  if (score > best) { best = score; record = true; save('best', best); }
  beep(180, 0.3); go(over);
}
function field() {
  T('Счёт ' + score, 3, 12); T('Макс ' + Math.max(best, score), 165, 12, 'right');
  R(OX - 2, OY - 2, CW * CS + 3, CH * CS + 3); R(OX - 1, OY - 1, CW * CS + 1, CH * CS + 1, 0);
  snake.forEach((s, i) => {
    const x = OX + s[0] * CS, y = OY + s[1] * CS;
    R(x, y, 5, 5);
    const p = snake[i - 1];
    if (p) {
      const dx = p[0] - s[0], dy = p[1] - s[1];
      if (dx === 1) R(x + 5, y, 1, 5); if (dx === -1) R(x - 1, y, 1, 5);
      if (dy === 1) R(x, y + 5, 5, 1); if (dy === -1) R(x, y - 1, 5, 1);
    } else R(x + 2, y + 2, 1, 1, 0);
  });
  if (food) { const x = OX + food[0] * CS, y = OY + food[1] * CS; R(x + 1, y, 3, 5); R(x, y + 1, 5, 3); R(x + 2, y + 2, 1, 1, 0); }
}
const game = {
  enter() { last = performance.now() + 500; say('Игра идёт. Счёт ' + score); },
  draw(now) {
    if (now - last >= 255 - level * 21) { last = now; step(); if (cur !== this) return; }
    field(); soft('Пауза');
  },
  key(k) {
    if (DIR[k]) {
      const d = DIR[k], p = queue.length ? queue[queue.length - 1] : dir;
      if (d[0] * p[0] + d[1] * p[1] === 0 && queue.length < 3) queue.push(d);
    } else if (k === 'navi' || k === 'c' || k === '5') go(pause.reset());
  }
};
const pause = list('Пауза', () => [
  { t: 'Продолжить', f: () => go(game) },
  { t: 'Начать заново', f: newGame },
  { t: 'Закончить игру', f: () => go(gameMenu) }
], () => game);
const over = {
  enter() { say((won ? 'Победа! ' : 'Игра окончена. ') + 'Счёт ' + score + (record ? '. Новый рекорд!' : '. Рекорд ' + best)); },
  draw() {
    T(won ? 'Победа!' : 'Игра окончена', 84, 24, 'center', 15);
    T(String(score), 84, 66, 'center', 34);
    T(record ? 'Новый рекорд!' : 'Рекорд: ' + best, 84, 92, 'center');
    T('Заново', 84, 124, 'center'); T('C: меню', 3, 124);
  },
  key(k) { if (k === 'navi') newGame(); else if (k === 'c') go(gameMenu); }
};
const gameMenu = list('Змейка', () => [
  { t: 'Новая игра', f: newGame },
  { t: 'Скорость: ' + level, f: () => { level = level % 9 + 1; save('level', level); } },
  { t: 'Стены: ' + (walls ? 'есть' : 'нет'), f: () => { walls = !walls; save('walls', walls); } },
  { t: 'Рекорд: ' + best, f: () => go(info('Ваш рекорд: ' + best, () => go(gameMenu))) },
  { t: 'Сбросить рекорд', f: () => go(confirmBox('Сбросить рекорд?', () => { best = 0; save('best', 0); go(gameMenu); }, () => go(gameMenu))) }
], () => menu);

/* ---------- мелодии: нота, октава, длительность в четвертях ---------- */
const SONGS = [
  { t: 'Классика: Гран-вальс', by: 'Ф. Таррега, 1902', bpm: 200, n: 'E6:.5 D6:.5 F#5:1 G#5:1 C#6:.5 B5:.5 D5:1 E5:1 B5:.5 A5:.5 C#5:1 E5:1 A5:3' },
  { t: 'Ода к радости', by: 'Л. Бетховен, 1824', bpm: 160, n: 'E5:1 E5:1 F5:1 G5:1 G5:1 F5:1 E5:1 D5:1 C5:1 C5:1 D5:1 E5:1 E5:1.5 D5:.5 D5:2' },
  { t: 'Пиксели', by: 'Своя мелодия', bpm: 170, n: 'A5:.5 C6:.5 E6:.5 C6:.5 G5:.5 B5:.5 D6:.5 B5:.5 F5:.5 A5:.5 C6:.5 A5:.5 E5:.5 G#5:.5 B5:1 A5:2' }
];
const NAMES = ['C', 'C#', 'D', 'D#', 'E', 'F', 'F#', 'G', 'G#', 'A', 'A#', 'B'];
SONGS.forEach(s => {
  let at = 0;
  s.notes = s.n.split(' ').map(q => {
    const [name, d] = q.split(':'), m = NAMES.indexOf(name.slice(0, -1)) + 12 * (+name.slice(-1) + 1);
    const len = d * 60 / s.bpm, o = { name, m, f: 440 * Math.pow(2, (m - 69) / 12), at, len };
    at += len; return o;
  });
  s.dur = at;
  s.lo = Math.min(...s.notes.map(n => n.m)); s.hi = Math.max(...s.notes.map(n => n.m));
});
let song = SONGS[0], playing = false, loop = false, offset = 0, t0 = 0, nodes = [], vol = 3;
function setVol() { if (master) master.gain.value = vol * 0.045; }
const elapsed = () => playing ? Math.max(0, (performance.now() - t0) / 1000) : offset;
function silence() { nodes.forEach(o => { try { o.stop(); } catch (e) { /* уже остановлен */ } o.disconnect(); }); nodes = []; }
function play() {
  silence(); playing = true; t0 = performance.now() - offset * 1000;
  if (audio()) song.notes.forEach(n => {
    const left = n.at + n.len - offset;
    if (left > 0.03) nodes.push(tone(n.f, ac.currentTime + Math.max(0, n.at - offset), Math.min(n.len, left) * 0.94, an, 0.6));
  });
}
function hush(reset) { offset = reset ? 0 : elapsed(); playing = false; silence(); phone.style.setProperty('--p', 0); }
const levels = new Array(27).fill(0);
const player = {
  enter() { say(song.t + ', ' + song.by + '. Выбор — играть или пауза, звёздочка — стоп, решётка — повтор, вверх и вниз — громкость'); },
  draw() {
    let e = elapsed();
    if (playing && e >= song.dur) { hush(true); e = 0; if (loop) play(); else say('Мелодия закончилась'); }
    const now = song.notes.find(n => e >= n.at && e < n.at + n.len);
    head(song.t);
    const X = 44, sc = 56;
    song.notes.forEach(n => {
      const a = Math.max(0, X + (n.at - e) * sc), b = Math.min(W, X + (n.at + n.len - e) * sc - 2);
      if (b <= a) return;
      const y = 53 - (n.m - song.lo) / (song.hi - song.lo) * 32, act = n === now && playing;
      R(a, y - (act ? 1 : 0), b - a, act ? 7 : 5);
      if (!act && b - a > 4) R(a + 1, y + 1, b - a - 2, 3, 0);
    });
    for (let y = 19; y < 62; y += 4) R(X, y, 1, 2);
    R(0, 63, W, 1);
    if (playing && an) an.getByteFrequencyData(spec);
    for (let i = 0; i < 27; i++) {
      const v = playing && an ? Math.max(spec[i * 2 + 4], spec[i * 2 + 5]) / 255 : 0;
      levels[i] = Math.max(v, levels[i] - 0.06);
      const h = Math.round(levels[i] * 7);
      for (let j = 0; j < Math.max(1, h); j++) R(3 + i * 4, 105 - j * 5, 3, 4);
    }
    T(now ? now.name : '—', 140, 82, 'center', 15);
    for (let i = 0; i < 5; i++) { const h = 4 + i * 3; R(121 + i * 8, 107 - h, 6, h); if (i >= vol) R(122 + i * 8, 108 - h, 4, h - 2, 0); }
    R(0, 110, W * Math.min(1, e / song.dur), 2);
    T('*Стоп', 2, 125, 'left', 11);
    T(playing ? 'Пауза' : 'Играть', 78, 125, 'center', 11);
    if (loop) R(112, 114, 56, 14);
    T('#Повтор', 165, 125, 'right', 11, !loop);
    phone.style.setProperty('--p', playing && now ? (0.95 - 0.6 * (e - now.at) / now.len).toFixed(2) : 0);
  },
  key(k) {
    if (k === 'navi' || k === '5') { if (playing) { hush(false); say('Пауза'); } else { play(); say('Играет ' + song.t); } }
    else if (k === '*') { hush(true); say('Стоп'); }
    else if (k === '#') { loop = !loop; say('Повтор ' + (loop ? 'включён' : 'выключен')); }
    else if (k === 'up' || k === 'right') { vol = Math.min(5, vol + 1); setVol(); say('Громкость ' + vol); }
    else if (k === 'down' || k === 'left') { vol = Math.max(0, vol - 1); setVol(); say('Громкость ' + vol); }
    else if (k === 'c') { hush(true); go(tunes); }
  }
};
const tunes = list('Мелодии', () => SONGS.map(s => ({ t: s.t, f: () => { song = s; offset = 0; go(player); play(); } })), () => menu);

/* ---------- ввод ---------- */
function key(k, ch) {
  if (k === 'power') {
    on = !on; hush(true); phone.classList.toggle('off', !on);
    if (on) { beep(880, 0.12); go(home); } else say('Телефон выключен');
    return;
  }
  if (!on) return;
  if (k === 'esc' && cur !== compose) k = 'c';
  if (cur !== player && cur !== game && k !== 'hold') beep(k === 'c' || k === 'esc' ? 620 : 900, 0.035);
  cur.key(k, ch);
}
let held = 0;
const release = () => { clearTimeout(held); document.querySelectorAll('.on').forEach(b => b.classList.remove('on')); };
phone.querySelectorAll('button').forEach(b => {
  const k = b.dataset.k;
  b.addEventListener('pointerdown', e => {
    if (e.button) return;
    b.classList.add('on'); key(k);
    clearTimeout(held);
    if (k === 'c' && (cur === compose || cur === dial)) held = setTimeout(() => key('hold'), 650);
  });
  b.addEventListener('mousedown', e => { e.preventDefault(); if (document.activeElement !== document.body) document.activeElement.blur(); });
  b.addEventListener('contextmenu', e => e.preventDefault());
  b.addEventListener('click', e => { if (e.detail === 0) key(k); });
});
['pointerup', 'pointercancel', 'blur'].forEach(n => window.addEventListener(n, release));

const KEYS = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'navi', Escape: 'esc', Backspace: 'c', Delete: 'c' };
const WASD = { KeyW: 'up', KeyS: 'down', KeyA: 'left', KeyD: 'right' };
window.addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const btn = e.target.closest && e.target.closest('button');
  if (btn && (e.key === 'Enter' || e.key === ' ')) return;
  let k = KEYS[e.key], ch;
  if (!k && e.key.length === 1) {
    if ('0123456789*#'.includes(e.key)) k = e.key;
    else if (cur === compose) { k = 'char'; ch = e.key; }
    else if (e.key === ' ') k = 'navi';
    else k = WASD[e.code];
  }
  if (!k) return;
  e.preventDefault();
  if (e.repeat && !['up', 'down', 'left', 'right', 'c', 'char'].includes(k)) return;
  const b = [...phone.querySelectorAll('button')].find(x => x.dataset.k === (k === 'esc' ? 'c' : k));
  if (b) b.classList.add('on');
  key(k, ch);
});
window.addEventListener('keyup', release);
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) return;
  if (cur === game) go(pause.reset());
  if (playing) hush(false);
});

/* ---------- масштаб экрана: по возможности целые пиксели ---------- */
function size() {
  const box = $('.lcd'), dpr = window.devicePixelRatio || 1;
  const max = Math.min(box.clientWidth / W, box.clientHeight / H);
  const whole = Math.floor(max * dpr) / dpr;
  const s = whole >= max * 0.9 ? whole : max;
  cv.style.width = W * s + 'px'; cv.style.height = H * s + 'px';
}
window.addEventListener('resize', size);
size();

function frame() {
  R(0, 0, W, H, 0);
  if (on) {
    const s = cur;
    s.draw(performance.now());
    if (cur !== s) { R(0, 0, W, H, 0); cur.draw(performance.now()); }
  }
  flush();
  requestAnimationFrame(frame);
}
go(home);
frame();
})();
