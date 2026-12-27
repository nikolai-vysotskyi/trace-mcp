(() => {
'use strict';

/* ======================= LCD (2 цвета, порог) ======================= */
const cv = document.getElementById('lcd');
const ctx = cv.getContext('2d', { willReadFrequently: true });
const W = cv.width, H = cv.height;
const DARK = '#1c2a14', LIGHT = '#b9d17e';
const DARK_RGB = [28, 42, 20], LIGHT_RGB = [185, 209, 126];

function px(x, y, w, h, c) { ctx.fillStyle = c; ctx.fillRect(x, y, w, h); }
function clear() { px(0, 0, W, H, LIGHT); }
function text(s, x, y, size, align, color) {
  size = size || 12; align = align || 'left'; color = color || DARK;
  ctx.fillStyle = color;
  ctx.font = 'bold ' + size + 'px Arial, Helvetica, sans-serif';
  ctx.textBaseline = 'top'; ctx.textAlign = align;
  ctx.fillText(s, x, y);
  ctx.textAlign = 'left';
}
function threshold() {
  const img = ctx.getImageData(0, 0, W, H), p = img.data;
  for (let i = 0; i < p.length; i += 4) {
    const l = p[i] * 0.299 + p[i + 1] * 0.587 + p[i + 2] * 0.114;
    const c = l < 128 ? DARK_RGB : LIGHT_RGB;
    p[i] = c[0]; p[i + 1] = c[1]; p[i + 2] = c[2]; p[i + 3] = 255;
  }
  ctx.putImageData(img, 0, 0);
}
function strip(labelL, labelR) {
  px(0, H - 13, W, 13, DARK);
  if (labelL) text(labelL, 4, H - 11, 11, 'left', LIGHT);
  if (labelR) text(labelR, W - 4, H - 11, 11, 'right', LIGHT);
}
function overlay(lines, size) {
  size = size || 12;
  ctx.font = 'bold ' + size + 'px Arial, Helvetica, sans-serif';
  let w = 0;
  for (const l of lines) w = Math.max(w, ctx.measureText(l).width);
  const pad = 7, lh = size + 5, bh = lines.length * lh + pad * 2 - 5;
  const x = Math.round((W - w) / 2 - pad), y = Math.round((H - bh) / 2);
  px(x, y, Math.round(w) + pad * 2, bh, LIGHT);
  ctx.strokeStyle = DARK; ctx.lineWidth = 2;
  ctx.strokeRect(x + 1, y + 1, Math.round(w) + pad * 2 - 2, bh - 2);
  lines.forEach((l, i) => text(l, W / 2, y + pad + i * lh, size, 'center'));
}

/* ======================= состояние ======================= */
let ui = 'home';
let menuIdx = 0;
const MENU = [
  { t: 'Змейка', icon: 'snake' },
  { t: 'Сообщения', icon: 'sms' },
  { t: 'Рингтон', icon: 'ring' }
];
const UI_LABEL = { home: 'Домашний экран', menu: 'Меню', snake: 'Игра Змейка', sms: 'Составление SMS', ring: 'Визуализатор рингтона' };
let lastUi = '';

function drawIcon(kind, x, y, c) {
  ctx.fillStyle = c; ctx.strokeStyle = c; ctx.lineWidth = 2;
  if (kind === 'snake') {
    ctx.fillRect(x, y + 7, 4, 4); ctx.fillRect(x + 5, y + 7, 4, 4);
    ctx.fillRect(x + 10, y + 3, 4, 4); ctx.fillRect(x + 15, y + 3, 4, 4);
  } else if (kind === 'sms') {
    ctx.strokeRect(x + 1, y + 2, 14, 10);
    ctx.beginPath(); ctx.moveTo(x + 1, y + 2); ctx.lineTo(x + 8, y + 8); ctx.lineTo(x + 15, y + 2); ctx.stroke();
  } else {
    ctx.beginPath(); ctx.arc(x + 4, y + 10, 3, 0, Math.PI * 2); ctx.fill();
    ctx.fillRect(x + 6, y, 2, 10);
    ctx.fillRect(x + 8, y, 5, 2);
  }
}

/* ======================= домашний экран ======================= */
function homeDraw() {
  for (let i = 0; i < 4; i++) px(4 + i * 4, 12 - i * 2, 3, 3 + i * 2, DARK);
  px(W - 26, 3, 20, 10, DARK); px(W - 24, 5, 14, 6, LIGHT);
  px(W - 24, 5, 10, 6, DARK); px(W - 6, 6, 2, 4, DARK);
  const d = new Date();
  const t = String(d.getHours()).padStart(2, '0') + ':' + String(d.getMinutes()).padStart(2, '0');
  text(t, W / 2, 26, 26, 'center');
  text(d.toLocaleDateString('ru-RU', { weekday: 'short', day: 'numeric', month: 'short' }), W / 2, 62, 12, 'center');
  strip('Меню \u25B2', '');
}

/* ======================= меню ======================= */
function menuDraw() {
  px(0, 0, W, 14, DARK);
  text('Меню', W / 2, 2, 11, 'center', LIGHT);
  MENU.forEach((m, i) => {
    const y = 18 + i * 18;
    const sel = i === menuIdx;
    if (sel) px(0, y - 2, W, 17, DARK);
    const c = sel ? LIGHT : DARK;
    drawIcon(m.icon, 8, y + 1, c);
    text(m.t, 32, y, 12, 'left', c);
  });
  strip('Выбор', 'Назад');
}

/* ======================= змейка ======================= */
const snake = { state: 'ready', dir: { x: 1, y: 0 }, queue: [], body: [], food: null, score: 0, best: 0, acc: 0, step: 130, paused: false };
function snakeReset() {
  snake.body = [{ x: 9, y: 8 }, { x: 8, y: 8 }, { x: 7, y: 8 }];
  snake.dir = { x: 1, y: 0 }; snake.queue = []; snake.score = 0;
  snake.step = 130; snake.acc = 0; snake.state = 'run'; snake.paused = false;
  snakeFood();
}
function snakeFood() {
  let f;
  do { f = { x: (Math.random() * 28) | 0, y: (Math.random() * 16) | 0 }; }
  while (snake.body.some(b => b.x === f.x && b.y === f.y));
  snake.food = f;
}
function snakeSetDir(x, y) {
  if (snake.state !== 'run' || snake.paused) return;
  const last = snake.queue.length ? snake.queue[snake.queue.length - 1] : snake.dir;
  if (x === -last.x && y === -last.y) return;
  if (x === last.x && y === last.y) return;
  if (snake.queue.length < 3) snake.queue.push({ x, y });
}
function snakeTick() {
  if (snake.queue.length) snake.dir = snake.queue.shift();
  const h = { x: snake.body[0].x + snake.dir.x, y: snake.body[0].y + snake.dir.y };
  if (h.x < 0 || h.y < 0 || h.x >= 28 || h.y >= 16 || snake.body.some(b => b.x === h.x && b.y === h.y)) {
    snake.state = 'over';
    snake.best = Math.max(snake.best, snake.score);
    return;
  }
  snake.body.unshift(h);
  if (h.x === snake.food.x && h.y === snake.food.y) {
    snake.score++;
    snake.step = Math.max(70, snake.step - 3);
    snakeFood();
  } else snake.body.pop();
}
function snakeToggle() {
  if (snake.state === 'ready' || snake.state === 'over') snakeReset();
  else snake.paused = !snake.paused;
}
function snakeDraw() {
  for (const s of snake.body) px(s.x * 6, s.y * 6, 5, 5, DARK);
  if (snake.food && Math.floor(performance.now() / 300) % 2 === 0)
    px(snake.food.x * 6, snake.food.y * 6, 5, 5, DARK);
  text('Счёт:' + snake.score, 3, 2, 11);
  if (snake.state === 'ready') overlay(['Змейка', 'Меню или 5 \u2014 старт'], 12);
  else if (snake.paused) overlay(['Пауза', '5 \u2014 продолжить'], 12);
  else if (snake.state === 'over') overlay(['Игра окончена', 'Счёт: ' + snake.score + '   Рекорд: ' + snake.best, 'Меню \u2014 ещё раз'], 11);
}

/* ======================= SMS (мульти-тап T9) ======================= */
const T9 = { '2': 'abc', '3': 'def', '4': 'ghi', '5': 'jkl', '6': 'mno', '7': 'pqrs', '8': 'tuv', '9': 'wxyz' };
const sms = { text: '', pending: null, lastKey: '', lastAt: 0, confirm: false, sentUntil: 0 };
function smsCommit() {
  if (sms.pending) {
    if (sms.text.length < 160) sms.text += sms.pending.chars[sms.pending.i];
    sms.pending = null;
  }
}
function smsType(ch) {
  smsCommit();
  if (sms.text.length < 160) sms.text += ch;
}
function smsTap(key) {
  const chars = T9[key];
  if (!chars) return;
  const now = Date.now();
  if (sms.pending && sms.lastKey === key && now - sms.lastAt < 900) {
    sms.pending.i = (sms.pending.i + 1) % chars.length;
  } else {
    smsCommit();
    sms.pending = { chars, i: 0 };
  }
  sms.lastKey = key; sms.lastAt = now;
}
function smsBackspace() {
  if (sms.pending) sms.pending = null;
  else if (sms.text.length) sms.text = sms.text.slice(0, -1);
}
function wrap(s) {
  ctx.font = 'bold 12px Arial, Helvetica, sans-serif';
  const out = []; let line = '';
  for (const ch of s) {
    const t = line + ch;
    if (ctx.measureText(t).width > 150 && line) { out.push(line); line = (ch === ' ') ? '' : ch; }
    else line = t;
  }
  out.push(line);
  return out;
}
function smsDraw() {
  px(0, 0, W, 14, DARK);
  text('Сообщение', 4, 2, 11, 'left', LIGHT);
  text(sms.text.length + '/160', W - 4, 2, 11, 'right', LIGHT);
  const lines = wrap(sms.text);
  const show = lines.slice(-3);
  show.forEach((l, i) => text(l, 4, 18 + i * 16, 12));
  if (Math.floor(performance.now() / 500) % 2 === 0) {
    const lastLine = show[show.length - 1] || '';
    const cx = 4 + ctx.measureText(lastLine).width;
    px(Math.round(cx) + 1, 18 + (show.length - 1) * 16, 6, 12, DARK);
  }
  strip('Отпр.', 'Удал.');
  if (sms.confirm) overlay(['Удалить всё?', 'Меню: да   Отмена: нет'], 11);
  else if (Date.now() < sms.sentUntil) overlay(['Отправлено!', 'Сообщение отправлено'], 11);
}

/* ======================= рингтон Nokia Tune ======================= */
const TUNE = [
  { f: 659.25, n: 'Ми' }, { f: 587.33, n: 'Ре' }, { f: 369.99, n: 'Фа#' }, { f: 392.00, n: 'Соль' },
  { f: 523.25, n: 'До' }, { f: 493.88, n: 'Си' }, { f: 440.00, n: 'Ля' }
];
const TUNE_D = [0.16, 0.16, 0.16, 0.16, 0.16, 0.16, 0.5];
const ring = { playing: false, noteIdx: -1, ac: null, analyser: null, freq: null, timers: [], nodes: [] };

function ensureAudio() {
  if (!ring.ac) {
    const AC = window.AudioContext || window.webkitAudioContext;
    ring.ac = new AC();
    ring.analyser = ring.ac.createAnalyser();
    ring.analyser.fftSize = 64;
    ring.freq = new Uint8Array(ring.analyser.frequencyBinCount);
    ring.analyser.connect(ring.ac.destination);
  }
  if (ring.ac.state === 'suspended') ring.ac.resume();
}
function ringNote(f, t, d) {
  const o = ring.ac.createOscillator(), g = ring.ac.createGain();
  o.type = 'square'; o.frequency.value = f;
  g.gain.setValueAtTime(0.0001, t);
  g.gain.exponentialRampToValueAtTime(0.22, t + 0.015);
  g.gain.exponentialRampToValueAtTime(0.0001, t + d);
  o.connect(g); g.connect(ring.analyser);
  o.start(t); o.stop(t + d + 0.05);
  ring.nodes.push(o);
}
function scheduleRing() {
  let t = ring.ac.currentTime + 0.06;
  TUNE.forEach((nt, i) => {
    ringNote(nt.f, t, TUNE_D[i]);
    ring.timers.push(setTimeout(() => { if (ring.playing) ring.noteIdx = i; }, (t - ring.ac.currentTime) * 1000));
    t += TUNE_D[i] + 0.02;
  });
  ring.timers.push(setTimeout(() => { if (ring.playing) scheduleRing(); }, (t - ring.ac.currentTime + 0.7) * 1000));
}
function ringPlay() {
  if (ring.playing) return;
  ensureAudio();
  ring.playing = true; ring.noteIdx = -1;
  scheduleRing();
}
function ringStop() {
  ring.playing = false; ring.noteIdx = -1;
  ring.timers.forEach(clearTimeout); ring.timers = [];
  ring.nodes.forEach(n => { try { n.stop(); } catch (e) { /* уже остановлен */ } });
  ring.nodes = [];
}
function toggleRing() { ring.playing ? ringStop() : ringPlay(); }
function ringDraw() {
  px(0, 0, W, 14, DARK);
  text('Nokia рингтон', 4, 2, 11, 'left', LIGHT);
  if (ring.playing && ring.analyser) {
    ring.analyser.getByteFrequencyData(ring.freq);
    for (let i = 0; i < 13; i++) {
      const v = ring.freq[i * 2 + 1] / 255;
      const h = Math.max(2, Math.round(v * 44));
      px(6 + i * 12, 80 - h, 8, h, DARK);
    }
    if (ring.noteIdx >= 0) text('\u266A ' + TUNE[ring.noteIdx].n, W / 2, 18, 14, 'center');
  } else {
    for (let i = 0; i < 13; i++) px(6 + i * 12, 76, 8, 4, DARK);
    text('Nokia Tune', W / 2, 28, 14, 'center');
    text('Gran Vals', W / 2, 48, 11, 'center');
  }
  strip(ring.playing ? 'Стоп' : 'Пуск', 'Назад');
}

/* ======================= навигация и ввод ======================= */
function openMenu(i) {
  const icon = MENU[i].icon;
  if (icon === 'snake') { ui = 'snake'; if (snake.state !== 'run') { snake.state = 'ready'; snake.paused = false; } }
  else if (icon === 'sms') { ui = 'sms'; }
  else { ui = 'ring'; }
}
function navi(d) {
  if (ui === 'home') { ui = 'menu'; menuIdx = 0; }
  else if (ui === 'menu') { menuIdx = (menuIdx + d + MENU.length) % MENU.length; }
  else if (ui === 'snake') { d < 0 ? snakeSetDir(0, -1) : snakeSetDir(0, 1); }
}
function menuKey() {
  if (ui === 'home') { ui = 'menu'; menuIdx = 0; }
  else if (ui === 'menu') { openMenu(menuIdx); }
  else if (ui === 'snake') { snakeToggle(); }
  else if (ui === 'sms') {
    if (sms.confirm) { sms.text = ''; sms.pending = null; sms.confirm = false; }
    else if (Date.now() < sms.sentUntil) { /* уже отправлено */ }
    else { smsCommit(); if (sms.text) { sms.text = ''; sms.sentUntil = Date.now() + 1500; } }
  }
  else if (ui === 'ring') { toggleRing(); }
}
function endKey() {
  if (ui === 'menu') ui = 'home';
  else if (ui === 'snake') { ui = 'menu'; menuIdx = 0; }
  else if (ui === 'sms') {
    if (sms.confirm) sms.confirm = false;
    else if (sms.text || sms.pending) sms.confirm = true;
    else { ui = 'menu'; menuIdx = 1; }
  }
  else if (ui === 'ring') { ringStop(); ui = 'menu'; menuIdx = 2; }
}
function digitKey(ch) {
  if (ui === 'sms') {
    if (ch === '*') smsBackspace();
    else if (ch === '0') smsType(' ');
    else smsTap(ch);
    return;
  }
  if (ui === 'snake') {
    if (ch === '2') snakeSetDir(0, -1);
    else if (ch === '8') snakeSetDir(0, 1);
    else if (ch === '4') snakeSetDir(-1, 0);
    else if (ch === '6') snakeSetDir(1, 0);
    else if (ch === '5') snakeToggle();
    return;
  }
  if (ui === 'ring' && ch === '5') toggleRing();
}

/* кнопки телефона */
const $ = id => document.getElementById(id);
$('btn-up').addEventListener('click', () => navi(-1));
$('btn-down').addEventListener('click', () => navi(1));
$('btn-menu').addEventListener('click', menuKey);
$('btn-end').addEventListener('click', endKey);
$('btn-call').addEventListener('click', () => {
  if (ui === 'snake') snakeToggle();
  else if (ui === 'sms') menuKey();
  else if (ui === 'ring') ringPlay();
  else if (ui === 'menu') menuKey();
});
$('btn-hangup').addEventListener('click', endKey);
document.querySelectorAll('.pad').forEach(b =>
  b.addEventListener('click', () => digitKey(b.dataset.key)));

/* клавиатура компьютера */
window.addEventListener('keydown', e => {
  const k = e.key;
  if (k === 'ArrowUp' || k === 'ArrowDown' || k === 'ArrowLeft' || k === 'ArrowRight' || k === ' ') e.preventDefault();
  const onBtn = e.target && e.target.tagName === 'BUTTON';
  if (onBtn && (k === 'Enter' || k === ' ')) return;
  if (ui === 'sms' && k.length === 1 && !/[0-9*#]/.test(k) && k !== 'Escape' && k !== 'Enter') {
    if (/^[a-zA-Zа-яА-ЯёЁ.,!?:;()\-_@'"/ ]$/.test(k)) { smsType(k); return; }
  }
  switch (k) {
    case 'ArrowUp': case 'w': case 'W': case 'ц': case 'Ц': navi(-1); break;
    case 'ArrowDown': case 's': case 'S': case 'ы': case 'Ы': navi(1); break;
    case 'ArrowLeft': case 'a': case 'A': case 'ф': case 'Ф': snakeSetDir(-1, 0); break;
    case 'ArrowRight': case 'd': case 'D': case 'в': case 'В': snakeSetDir(1, 0); break;
    case 'Enter': menuKey(); break;
    case 'Escape': endKey(); break;
    case 'Backspace': digitKey('*'); break;
    default:
      if (/^[0-9]$/.test(k)) digitKey(k);
      else if (k === '*') digitKey('*');
  }
});

/* ======================= главный цикл ======================= */
let last = performance.now();
function frame(t) {
  const dt = Math.min(100, t - last); last = t;
  if (ui === 'snake' && snake.state === 'run' && !snake.paused) {
    snake.acc += dt;
    while (snake.acc >= snake.step) { snake.acc -= snake.step; snakeTick(); }
  }
  if (sms.pending && Date.now() - sms.lastAt > 900) smsCommit();
  clear();
  if (ui === 'home') homeDraw();
  else if (ui === 'menu') menuDraw();
  else if (ui === 'snake') snakeDraw();
  else if (ui === 'sms') smsDraw();
  else ringDraw();
  threshold();
  if (ui !== lastUi) { cv.setAttribute('aria-label', UI_LABEL[ui]); lastUi = ui; }
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);
})();
