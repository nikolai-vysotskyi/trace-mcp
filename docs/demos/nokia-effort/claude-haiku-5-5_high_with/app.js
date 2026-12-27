(function () {
'use strict';
const W = 168, H = 96, TOP = 12, BOT = 84, SMS_MAX = 160, COLS = 28, ROWS = 12, CELL = 6;
const LIGHT = [201, 216, 168], INK = [31, 43, 22];
const BEST_KEY = 'nokia3310-snake-best', SMS_KEY = 'nokia3310-sms';
const MENU = [{ n: 'Змейка', s: 'snake' }, { n: 'Сообщения', s: 'sms' }, { n: 'Рингтон', s: 'ring' }];
const TITLES = { home: 'Главный экран', menu: 'Меню', snake: 'Змейка', sms: 'Сообщения', ring: 'Рингтон' };
const MULTI = { '1': '.,?!-1', '2': 'абвг2', '3': 'дежз3', '4': 'ийкл4', '5': 'мноп5', '6': 'рстуф6', '7': 'хцчш7', '8': 'щъыь8', '9': 'эюя9', '0': ' 0', '*': '*+-()' };
const KEYMAP = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'ok', Backspace: 'clr', Delete: 'clrlong', Escape: 'end', F1: 'sl', F2: 'sr', F3: 'call' };
const REP = ['up', 'down', 'left', 'right', 'clr'];
const NOTES = [['E5', 659.25, 0.5], ['D5', 587.33, 0.5], ['F#4', 369.99, 1], ['G#4', 415.3, 1], ['C#5', 554.37, 0.5], ['B4', 493.88, 0.5], ['D4', 293.66, 1], ['E4', 329.63, 1], ['B4', 493.88, 0.5], ['A4', 440, 0.5], ['C#4', 277.18, 1], ['E4', 329.63, 1], ['A4', 440, 2]];
const Q = 0.32, ST = [], EN = [];
let acc = 0;
NOTES.forEach(n => { ST.push(acc); acc += n[2] * Q; EN.push(acc); });
const TOTAL = acc;
const lcd = document.getElementById('lcd');
const ctx = lcd.getContext('2d', { willReadFrequently: true });
ctx.imageSmoothingEnabled = false;
const srEl = document.getElementById('sr');
const softL = document.querySelector('.soft-l');
const softR = document.querySelector('.soft-r');
function ld(k) { try { return Math.max(0, parseInt(memoryStore.getItem(k), 10) || 0); } catch (e) { return 0; } }
function sv(k, v) { try { memoryStore.setItem(k, v); } catch (e) { return; } }
function loadSent() { try { const a = JSON.parse(memoryStore.getItem(SMS_KEY) || '[]'); return Array.isArray(a) ? a.filter(x => x && typeof x.text === 'string').slice(0, 10).map(x => ({ text: x.text.slice(0, SMS_MAX), time: String(x.time || '') })) : []; } catch (e) { return []; } }
function saveSent() { sv(SMS_KEY, JSON.stringify(sms.sent)); }
function pad(n) { return String(n).padStart(2, '0'); }
function hhmm() { const d = new Date(); return pad(d.getHours()) + ':' + pad(d.getMinutes()); }
function announce(m) { srEl.textContent = m; }
const S = { on: true, screen: 'home', soft: ['Меню', 'Выкл'], menu: 0 };
let best = ld(BEST_KEY), softKey = '';
const snake = { body: [], dir: { x: 1, y: 0 }, next: { x: 1, y: 0 }, food: { x: 0, y: 0 }, score: 0, state: 'ready', last: 0, confirm: false, record: false };
const sms = { view: 'compose', text: '', sent: loadSent(), sel: 0, lastKey: null, lastTime: 0, cycle: 0, upper: false, status: '', until: 0, confirm: null };
const R = { ac: null, master: null, an: null, data: null, edges: [], oscs: [], base: 0, frozen: 0, mode: 'idle', bars: new Array(12).fill(1), err: false };
function txt(s, x, y, al, size, color) { ctx.font = 'bold ' + (size || 11) + 'px Arial, Helvetica, sans-serif'; ctx.textAlign = al || 'left'; ctx.textBaseline = 'alphabetic'; ctx.fillStyle = color || '#fff'; ctx.fillText(s, x, y); }
function measure(s) { ctx.font = 'bold 11px Arial, Helvetica, sans-serif'; return ctx.measureText(s).width; }
function wrap(t, max) {
  const out = []; let line = '';
  t.split(' ').forEach(w => {
    const test = line ? line + ' ' + w : w;
    if (measure(test) <= max) { line = test; return; }
    if (line) out.push(line);
    let rest = w;
    while (rest.length > 1 && measure(rest) > max) { let c = rest.length - 1; while (c > 1 && measure(rest.slice(0, c)) > max) c--; out.push(rest.slice(0, c)); rest = rest.slice(c); }
    line = rest;
  });
  out.push(line);
  return out;
}
function statusBar(c) {
  ctx.fillStyle = '#fff';
  for (let i = 0; i < 4; i++) ctx.fillRect(2 + i * 3, 9 - (3 + i * 2), 2, 3 + i * 2);
  ctx.fillRect(147, 2, 16, 1); ctx.fillRect(147, 8, 16, 1); ctx.fillRect(147, 2, 1, 7); ctx.fillRect(162, 2, 1, 7); ctx.fillRect(163, 4, 2, 3); ctx.fillRect(149, 4, 9, 3);
  if (c) txt(c, 84, 9, 'center');
  ctx.fillStyle = '#fff'; ctx.fillRect(0, 11, W, 1);
}
function softBar(l, r) { S.soft = [l, r]; ctx.fillStyle = '#fff'; ctx.fillRect(0, BOT, W, 1); txt(l, 3, 94, 'left'); txt(r, W - 3, 94, 'right'); }
function box(lines) { const h = 14 + lines.length * 12, y = Math.round(48 - h / 2); ctx.fillStyle = '#fff'; ctx.fillRect(20, y, 128, h); ctx.fillStyle = '#000'; ctx.fillRect(22, y + 2, 124, h - 4); lines.forEach((l, i) => txt(l, 84, y + 12 + i * 12, 'center')); }
function threshold() {
  const img = ctx.getImageData(0, 0, W, H), d = img.data;
  for (let i = 0; i < d.length; i += 4) { const c = d[i] + d[i + 1] + d[i + 2] > 382 ? INK : LIGHT; d[i] = c[0]; d[i + 1] = c[1]; d[i + 2] = c[2]; d[i + 3] = 255; }
  ctx.putImageData(img, 0, 0);
}
function syncSoft() {
  const k = S.soft.join('|');
  if (k === softKey) return;
  softKey = k;
  softL.setAttribute('aria-label', 'Левая софт-клавиша' + (S.soft[0] ? ': ' + S.soft[0] : ''));
  softR.setAttribute('aria-label', 'Правая софт-клавиша' + (S.soft[1] ? ': ' + S.soft[1] : ''));
}
function placeFood() {
  let x = 0, y = 0, n = 0;
  do { x = Math.floor(Math.random() * COLS); y = Math.floor(Math.random() * ROWS); n++; } while (n < 2000 && snake.body.some(p => p.x === x && p.y === y));
  snake.food = { x: x, y: y };
}
function snakeReset() { const s = snake; s.body = [{ x: 6, y: 6 }, { x: 5, y: 6 }, { x: 4, y: 6 }]; s.dir = { x: 1, y: 0 }; s.next = { x: 1, y: 0 }; s.score = 0; s.state = 'ready'; s.confirm = false; s.record = false; s.last = 0; placeFood(); }
function snakeToggle() { const s = snake; if (s.state === 'over') snakeReset(); if (s.state === 'run') s.state = 'paused'; else { s.state = 'run'; s.last = performance.now(); } }
function snakeTurn(x, y) { const s = snake; if (s.state === 'over' || (x === -s.dir.x && y === -s.dir.y)) return; s.next = { x: x, y: y }; }
function snakeOver() { const s = snake; s.state = 'over'; s.record = s.score > best; if (s.record) { best = s.score; sv(BEST_KEY, String(best)); } announce('Игра окончена, счёт ' + s.score); }
function snakeStep() {
  const s = snake; s.dir = s.next;
  const h = s.body[0], nx = h.x + s.dir.x, ny = h.y + s.dir.y;
  if (nx < 0 || ny < 0 || nx >= COLS || ny >= ROWS) { snakeOver(); return; }
  const eat = nx === s.food.x && ny === s.food.y;
  const solid = eat ? s.body : s.body.slice(0, -1);
  if (solid.some(p => p.x === nx && p.y === ny)) { snakeOver(); return; }
  s.body.unshift({ x: nx, y: ny });
  if (eat) { s.score++; placeFood(); } else s.body.pop();
}
function snakeKey(k) {
  const s = snake;
  if (s.confirm) { if (k === 'ok' || k === 'sl') { snakeReset(); s.state = 'run'; s.last = performance.now(); } else if (k === 'sr' || k === 'clr') s.confirm = false; return; }
  if (k === 'up') snakeTurn(0, -1);
  else if (k === 'down') snakeTurn(0, 1);
  else if (k === 'left') snakeTurn(-1, 0);
  else if (k === 'right') snakeTurn(1, 0);
  else if (k === 'ok' || k === 'sl' || k === 'call') snakeToggle();
  else if (k === 'clr' || k === 'clrlong') { if (s.state === 'run' || s.state === 'paused') s.confirm = true; else snakeReset(); }
  else if (k === 'sr') goTo('menu');
}
function drawSnake(now) {
  const s = snake;
  statusBar('Счёт ' + s.score);
  if (Math.floor(now / 260) % 2 === 0) { ctx.fillStyle = '#fff'; ctx.fillRect(s.food.x * CELL + 1, TOP + s.food.y * CELL + 1, 4, 4); }
  s.body.forEach((p, i) => {
    const x = p.x * CELL, y = TOP + p.y * CELL;
    ctx.fillStyle = '#fff';
    if (i === 0) { ctx.fillRect(x, y, CELL, CELL); ctx.fillStyle = '#000'; ctx.fillRect(x + 4, y + 1, 1, 1); }
    else ctx.fillRect(x + 1, y + 1, 4, 4);
  });
  if (s.confirm) { box(['Начать заново?', 'Счёт будет сброшен']); softBar('Да', 'Нет'); return; }
  if (s.state === 'ready') { box(['Змейка', 'OK — старт', 'Рекорд: ' + best]); softBar('Старт', 'Меню'); }
  else if (s.state === 'run') softBar('Пауза', 'Меню');
  else if (s.state === 'paused') { box(['Пауза', 'Вызов — продолжить']); softBar('Продолж.', 'Меню'); }
  else { box(['Игра окончена', 'Счёт: ' + s.score, s.record ? 'Новый рекорд!' : 'Рекорд: ' + best]); softBar('Заново', 'Меню'); }
}
function ringInit() {
  if (R.ac) return true;
  const AC = window.AudioContext || window.webkitAudioContext;
  if (!AC) { R.err = true; return false; }
  R.ac = new AC();
  R.master = R.ac.createGain(); R.master.gain.value = 0.2;
  R.an = R.ac.createAnalyser(); R.an.fftSize = 1024; R.an.smoothingTimeConstant = 0.55;
  R.master.connect(R.an); R.an.connect(R.ac.destination);
  R.data = new Uint8Array(R.an.frequencyBinCount);
  const bin = R.ac.sampleRate / 1024;
  R.edges = [];
  for (let i = 0; i <= 12; i++) R.edges.push(Math.min(R.an.frequencyBinCount - 1, Math.max(1, Math.round(200 * Math.pow(40, i / 12) / bin))));
  return true;
}
function ringPos() {
  if (R.mode === 'playing') return Math.max(0, R.ac.currentTime - R.base);
  if (R.mode === 'paused') return R.frozen;
  if (R.mode === 'done') return TOTAL;
  return 0;
}
function ringStopOscs() { R.oscs.forEach(p => { try { p.o.stop(); } catch (e) { return; } p.o.disconnect(); p.g.disconnect(); }); R.oscs = []; }
function ringStart(from) {
  if (!ringInit()) return;
  R.ac.resume().catch(() => {});
  ringStopOscs();
  R.base = R.ac.currentTime + 0.06 - from;
  NOTES.forEach((n, i) => {
    if (EN[i] <= from) return;
    const w = R.base + ST[i], d = EN[i] - ST[i];
    const o = R.ac.createOscillator(), g = R.ac.createGain();
    o.type = 'square'; o.frequency.value = n[1];
    g.gain.setValueAtTime(0, w);
    g.gain.linearRampToValueAtTime(0.9, w + 0.012);
    g.gain.setValueAtTime(0.9, w + d * 0.8);
    g.gain.linearRampToValueAtTime(0, w + d * 0.97);
    o.connect(g); g.connect(R.master);
    o.start(w); o.stop(w + d);
    R.oscs.push({ o: o, g: g });
  });
  R.mode = 'playing';
  announce('Рингтон играет');
}
function ringPause() { if (R.mode === 'playing' && R.ac) { R.frozen = ringPos(); R.ac.suspend().catch(() => {}); R.mode = 'paused'; } }
function ringToggle() {
  if (!ringInit()) return;
  if (R.mode === 'playing') ringPause();
  else if (R.mode === 'paused') { R.ac.resume().catch(() => {}); R.mode = 'playing'; }
  else ringStart(0);
}
function ringTick() {
  const live = R.mode === 'playing' && R.an;
  if (live) R.an.getByteFrequencyData(R.data);
  for (let i = 0; i < 12; i++) {
    let t = 1;
    if (live) {
      let s = 0, c = 0;
      for (let j = R.edges[i]; j < R.edges[i + 1]; j++) { s += R.data[j]; c++; }
      const v = c ? s / c / 255 : 0;
      t = Math.max(1, Math.round(Math.min(1, Math.pow(v, 0.8) * 1.6) * 44));
    }
    R.bars[i] = t > R.bars[i] ? t : Math.max(t, R.bars[i] - 3);
  }
}
function drawRing() {
  statusBar(R.err ? 'Рингтон' : R.mode === 'playing' ? 'Играет' : R.mode === 'paused' ? 'Пауза' : R.mode === 'done' ? 'Готово' : 'Рингтон');
  if (R.err) { txt('Звук недоступен', 84, 46, 'center'); softBar('', 'Меню'); return; }
  const pos = ringPos();
  let idx = -1;
  for (let i = 0; i < NOTES.length; i++) if (pos >= ST[i] && pos < EN[i]) { idx = i; break; }
  const on = R.mode === 'playing' || R.mode === 'paused';
  txt('Nokia Tune', 4, 22, 'left');
  if (on && idx >= 0) txt(NOTES[idx][0], 164, 22, 'right');
  ctx.fillStyle = '#fff';
  for (let i = 0; i < 12; i++) ctx.fillRect(8 + i * 13, 70 - R.bars[i], 8, R.bars[i]);
  ctx.fillRect(4, 70, 160, 1);
  ctx.fillRect(4, 74, 160, 1); ctx.fillRect(4, 78, 160, 1); ctx.fillRect(4, 74, 1, 5); ctx.fillRect(163, 74, 1, 5);
  ctx.fillRect(5, 75, Math.round(157 * Math.min(1, pos / TOTAL)), 3);
  if (R.mode === 'idle' || R.mode === 'done') box(['Nokia Tune', R.mode === 'done' ? 'OK — заново' : 'OK — играть']);
  softBar(R.mode === 'playing' ? 'Пауза' : R.mode === 'paused' ? 'Продолж.' : R.mode === 'done' ? 'Заново' : 'Играть', 'Меню');
}
function ringKey(k) {
  if (k === 'ok' || k === 'sl' || k === 'call') ringToggle();
  else if (k === 'clr' || k === 'clrlong') { if (ringInit()) ringStart(0); }
  else if (k === 'sr') goTo('menu');
}
function cased(c) { return sms.upper ? c.toUpperCase() : c; }
function setStatus(m) { sms.status = m; sms.until = performance.now() + 1500; }
function stat(now) { return now < sms.until ? sms.status : ''; }
function smsMulti(k) {
  const m = sms;
  if (k === '#') { m.upper = !m.upper; setStatus(m.upper ? 'Заглавные' : 'Строчные'); return; }
  const set = MULTI[k], now = performance.now();
  if (m.lastKey === k && now - m.lastTime < 900 && m.text.length) { m.cycle = (m.cycle + 1) % set.length; m.text = m.text.slice(0, -1) + cased(set.charAt(m.cycle)); }
  else { m.cycle = 0; if (m.text.length >= SMS_MAX) { setStatus('Лимит 160'); return; } m.text += cased(set.charAt(0)); }
  m.lastKey = k; m.lastTime = now;
}
function smsSend() {
  const m = sms, t = m.text.trim();
  if (!t) { setStatus('Пусто'); return; }
  m.sent.unshift({ text: t, time: hhmm() }); m.sent = m.sent.slice(0, 10);
  m.text = ''; m.lastKey = null; m.sel = 0;
  saveSent(); setStatus('Отправлено'); announce('SMS отправлено');
}
function smsEdit() {
  const m = sms, msg = m.sent[m.sel];
  const apply = () => { m.text = msg.text; m.lastKey = null; m.view = 'compose'; setStatus('Скопировано'); };
  if (m.text.trim()) m.confirm = { lines: ['Заменить черновик?'], yes: apply }; else apply();
}
function smsRemove() {
  const m = sms, i = m.sel;
  m.confirm = { lines: ['Удалить SMS?'], yes: () => { m.sent.splice(i, 1); m.sel = Math.max(0, Math.min(m.sel, m.sent.length - 1)); saveSent(); setStatus('Удалено'); } };
}
function smsOutbox(k) {
  const m = sms, n = m.sent.length;
  if (k === 'up' && n) m.sel = (m.sel + n - 1) % n;
  else if (k === 'down' && n) m.sel = (m.sel + 1) % n;
  else if ((k === 'sl' || k === 'ok') && n) smsEdit();
  else if (k === 'sr') m.view = 'compose';
  else if ((k === 'clr' || k === 'clrlong') && n) smsRemove();
}
function smsKey(k) {
  const m = sms;
  if (m.confirm) { if (k === 'ok' || k === 'sl') { const c = m.confirm; m.confirm = null; c.yes(); } else if (k === 'sr' || k === 'clr' || k === 'clrlong') m.confirm = null; return; }
  if (m.view === 'outbox') { smsOutbox(k); return; }
  if (k === 'ok' || k === 'sl' || k === 'call') smsSend();
  else if (k === 'sr') { m.view = 'outbox'; m.sel = Math.min(m.sel, Math.max(0, m.sent.length - 1)); }
  else if (k === 'clr') { m.text = m.text.slice(0, -1); m.lastKey = null; }
  else if (k === 'clrlong') { if (m.text) m.confirm = { lines: ['Очистить текст?'], yes: () => { m.text = ''; m.lastKey = null; } }; }
  else if (/^[0-9*#]$/.test(k)) smsMulti(k);
}
function drawSms(now) {
  const m = sms;
  if (m.view === 'outbox') {
    const n = m.sent.length;
    statusBar(stat(now) || (n ? (m.sel + 1) + '/' + n : 'Журнал'));
    if (n) {
      const msg = m.sent[m.sel];
      txt('Отправлено ' + msg.time, 4, 22, 'left');
      wrap(msg.text, 160).slice(0, 5).forEach((l, i) => txt(l, 4, 33 + i * 11, 'left'));
      softBar('Изменить', 'Черновик');
    } else { txt('Журнал пуст', 84, 46, 'center'); softBar('', 'Черновик'); }
  } else {
    const lines = m.text ? wrap(m.text, 160).slice(-6) : [];
    statusBar(stat(now) || (m.upper ? 'АБВ' : 'абв') + ' ' + m.text.length + '/' + SMS_MAX);
    if (!lines.length) txt('Напишите SMS', 84, 44, 'center');
    lines.forEach((l, i) => txt(l, 4, 22 + i * 11, 'left'));
    if (Math.floor(now / 500) % 2 === 0) {
      const last = lines.length ? lines[lines.length - 1] : '';
      ctx.fillStyle = '#fff';
      ctx.fillRect(4 + Math.round(last ? measure(last) : 0), 22 + Math.max(0, lines.length - 1) * 11 - 8, 1, 10);
    }
    softBar('Отпр.', 'Журнал');
  }
  if (m.confirm) { box(m.confirm.lines); softBar('Да', 'Нет'); }
}
function drawHome() {
  const d = new Date();
  statusBar('');
  txt('NOKIA', 84, 27, 'center');
  txt(pad(d.getHours()) + ':' + pad(d.getMinutes()), 84, 60, 'center', 24);
  txt(d.toLocaleDateString('ru-RU', { weekday: 'short', day: 'numeric', month: 'short' }), 84, 76, 'center');
  softBar('Меню', 'Выкл');
}
function drawMenu() {
  statusBar('Меню');
  MENU.forEach((it, i) => {
    const y = 16 + i * 20, sel = i === S.menu;
    if (sel) { ctx.fillStyle = '#fff'; ctx.fillRect(4, y, 160, 18); }
    txt((i + 1) + '. ' + it.n, 10, y + 13, 'left', 11, sel ? '#000' : '#fff');
  });
  softBar('Выбрать', 'Назад');
}
function draw(now) {
  ctx.fillStyle = '#fff';
  const s = S.screen;
  if (s === 'home') drawHome();
  else if (s === 'menu') drawMenu();
  else if (s === 'snake') drawSnake(now);
  else if (s === 'sms') drawSms(now);
  else if (s === 'ring') drawRing();
}
const HND = { home: k => { if (k === 'ok' || k === 'sl') goTo('menu'); else if (k === 'sr') powerOff(); }, menu: k => { const n = MENU.length; if (k === 'up') S.menu = (S.menu + n - 1) % n; else if (k === 'down') S.menu = (S.menu + 1) % n; else if (k === 'ok' || k === 'sl') goTo(MENU[S.menu].s); else if (k === 'sr') goTo('home'); else if (/^[1-9]$/.test(k) && +k <= n) { S.menu = +k - 1; goTo(MENU[S.menu].s); } }, snake: snakeKey, sms: smsKey, ring: ringKey };
function leave(n) { if (n === 'snake' && snake.state === 'run') snake.state = 'paused'; if (n === 'ring') ringPause(); if (n === 'sms') sms.confirm = null; }
function goTo(n) { leave(S.screen); S.screen = n; if (n === 'sms') sms.view = 'compose'; if (n === 'snake') snake.confirm = false; lcd.setAttribute('aria-label', 'Экран: ' + TITLES[n]); announce(TITLES[n]); }
function powerOff() { leave(S.screen); S.on = false; S.screen = 'home'; lcd.classList.add('off'); announce('Телефон выключен'); }
function powerOn() { S.on = true; S.screen = 'home'; lcd.classList.remove('off'); lcd.setAttribute('aria-label', 'Экран: ' + TITLES.home); announce('Телефон включён'); }
function press(k) {
  if (!S.on) { powerOn(); return; }
  if (k === 'end') {
    if (snake.confirm) snake.confirm = false;
    else if (sms.confirm) sms.confirm = null;
    else if (S.screen === 'home') powerOff();
    else goTo(S.screen === 'menu' ? 'home' : 'menu');
    return;
  }
  const h = HND[S.screen];
  if (h) h(k);
}
function tick(now) {
  const s = snake;
  if (S.screen === 'snake' && s.state === 'run' && !s.confirm && now - s.last >= Math.max(60, 150 - s.score * 4)) { s.last = now; snakeStep(); }
  if (R.mode === 'playing' && ringPos() >= TOTAL + 0.25) R.mode = 'done';
  ringTick();
}
function frame(now) {
  ctx.fillStyle = '#000';
  ctx.fillRect(0, 0, W, H);
  if (S.on) { tick(now); draw(now); }
  threshold();
  syncSoft();
  requestAnimationFrame(frame);
}
function flash(k) {
  const el = document.querySelector('button[data-key="' + k + '"]');
  if (!el) return;
  el.classList.add('pressed');
  clearTimeout(el._t);
  el._t = setTimeout(() => el.classList.remove('pressed'), 120);
}
window.addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const onBtn = e.target instanceof HTMLButtonElement;
  let k = KEYMAP[e.key] || null;
  if (!k && e.key === ' ') k = S.screen === 'sms' ? null : 'ok';
  if (!k && /^[0-9*#]$/.test(e.key)) k = e.key;
  if (!k) {
    if (e.key.length === 1 && !onBtn) {
      if (S.on && S.screen === 'sms') { e.preventDefault(); if (!sms.confirm && sms.view === 'compose') { if (sms.text.length >= SMS_MAX) setStatus('Лимит 160'); else { sms.text += e.key; sms.lastKey = null; } } }
      else if (!S.on) { e.preventDefault(); powerOn(); }
    }
    return;
  }
  if (onBtn && (e.key === 'Enter' || e.key === ' ')) return;
  e.preventDefault();
  if (e.repeat && REP.indexOf(k) < 0) return;
  flash(k);
  press(k);
});
document.querySelectorAll('button[data-key]').forEach(b => {
  const k = b.getAttribute('data-key');
  if (k === 'clr') {
    let t = 0, f = false;
    b.addEventListener('pointerdown', e => { if (e.button !== 0) return; f = false; clearTimeout(t); t = setTimeout(() => { f = true; press('clrlong'); }, 600); });
    b.addEventListener('pointerup', () => { clearTimeout(t); if (!f) press('clr'); f = false; });
    b.addEventListener('pointerleave', () => clearTimeout(t));
    b.addEventListener('click', e => { if (e.detail === 0) press('clr'); });
  } else {
    b.addEventListener('click', e => { press(k); if (e.detail > 0) b.blur(); });
  }
});
snakeReset();
requestAnimationFrame(frame);
})();
