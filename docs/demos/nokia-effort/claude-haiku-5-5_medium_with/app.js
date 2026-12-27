(() => {
'use strict';
const W = 168;
const H = 120;
const INK = [28, 38, 20];
const PAPER = [170, 192, 128];
const MAX_SMS = 160;
const FONT = 'bold 11px Arial, Helvetica, sans-serif';
const BARS = 24;
const BEST_KEY = 'nokia3310-snake-best';
const FX = 4;
const FY = 17;
const CELL = 5;
const COLS = 32;
const ROWS = 16;
const TUNE = [['E5',0.15],['D5',0.15],['F#4',0.3],['G#4',0.3],['C#5',0.15],['B4',0.15],['D4',0.3],['E4',0.3],['B4',0.15],['A4',0.15],['C#4',0.3],['E4',0.3],['A4',0.6]];
const NOTE_HZ = {'C#4':277.18,'D4':293.66,'E4':329.63,'F#4':369.99,'G#4':415.3,'A4':440,'B4':493.88,'C#5':554.37,'D5':587.33,'E5':659.25};
const MT = {
'1': ['.', ',', '?', '!', '1'],
'2': 'абвг2'.split(''),
'3': 'дежз3'.split(''),
'4': 'ийкл4'.split(''),
'5': 'мноп5'.split(''),
'6': 'рстуф6'.split(''),
'7': 'хцчш7'.split(''),
'8': 'щъыь8'.split(''),
'9': 'эюя9'.split(''),
'0': [' ', '0'],
'#': ['#']
};
const DIRS = {
up: {x:0,y:-1}, down: {x:0,y:1}, left: {x:-1,y:0}, right: {x:1,y:0},
'8': {x:0,y:-1}, '2': {x:0,y:1}, '4': {x:-1,y:0}, '6': {x:1,y:0}
};
const KEYMAP = {ArrowUp:'up', ArrowDown:'down', ArrowLeft:'left', ArrowRight:'right', Enter:'ok', Escape:'end', Backspace:'clear', Delete:'clear', F1:'soft-l', F2:'soft-r', F3:'call'};
const HINTS = {
menu: '↑↓ выбор · OK открыть · 1–3 быстрый выбор',
snake: 'Стрелки или 2468 — поворот · OK — пауза · Esc — выход',
sms: 'Цифры — набор как на кнопках · * — регистр · Backspace — стереть',
ring: 'OK — играть или стоп · Esc — назад'
};
const MENU = [{name:'Змейка', open:'snake'}, {name:'Сообщения', open:'sms'}, {name:'Мелодия', open:'ring'}];
const SNAKE_LEFT = {ready:'Старт', play:'Пауза', paused:'Продолжить', over:'Заново'};

const rnd = n => Math.floor(Math.random() * n);
const canvas = document.getElementById('screen');
const out = canvas.getContext('2d');
const buf = document.createElement('canvas');
buf.width = W;
buf.height = H;
const g = buf.getContext('2d', {willReadFrequently: true});
const hintEl = document.getElementById('hint');
const keyEls = new Map();

let screen = 'menu';
let menuSel = 0;
let confirmDlg = null;
let flash = null;
let best = 0;
let lastFrame = 0;
let ac = null;
let analyser = null;

const snake = {body: [], dir: {x:1,y:0}, queue: [], food: {x:0,y:0}, score: 0, state: 'ready', acc: 0};
const sms = {text: '', caps: false, mt: null, sent: 0};
const rt = {playing: false, ended: false, t0: 0, total: 0, nodes: [], freq: new Uint8Array(64)};

try { best = Number(memoryStore.getItem(BEST_KEY)) || 0; } catch (e) { best = 0; }

function saveBest() {
  try { memoryStore.setItem(BEST_KEY, String(best)); } catch (e) { /* хранилище недоступно */ }
}

function clock() {
  const d = new Date();
  return String(d.getHours()).padStart(2, '0') + ':' + String(d.getMinutes()).padStart(2, '0');
}

function setScreen(name) {
  screen = name;
  hintEl.textContent = HINTS[name];
}

function showFlash(msg, ms) {
  flash = {msg: msg, until: performance.now() + ms};
}

function fit(s, maxW) {
  if (g.measureText(s).width <= maxW) return s;
  let t = s;
  while (t.length > 1 && g.measureText(t + '…').width > maxW) t = t.slice(0, -1);
  return t + '…';
}

function wrap(s, maxW) {
  const lines = [];
  let line = '';
  for (const ch of s) {
    const t = line + ch;
    if (line && g.measureText(t).width > maxW) { lines.push(line); line = ch; }
    else line = t;
  }
  lines.push(line);
  return lines;
}

function header(left, right) {
  const r = right === undefined ? clock() : right;
  g.font = FONT;
  g.fillStyle = '#000';
  g.fillRect(0, 0, W, 14);
  g.fillStyle = '#fff';
  const rw = g.measureText(r).width;
  g.textAlign = 'right';
  g.fillText(r, W - 3, 1);
  g.textAlign = 'left';
  g.fillText(fit(left, W - rw - 12), 3, 1);
  g.fillStyle = '#000';
}

function softkeys(l, r) {
  g.font = FONT;
  g.fillStyle = '#000';
  g.fillRect(0, H - 15, W, 1);
  if (l) g.fillText(fit(l, 72), 3, H - 13);
  if (r) {
    g.textAlign = 'right';
    g.fillText(fit(r, 72), W - 3, H - 13);
    g.textAlign = 'left';
  }
}

function box(lines) {
  const pad = 6;
  const lh = 13;
  g.font = FONT;
  const widest = Math.max(...lines.map(l => g.measureText(l).width));
  const w = Math.min(W - 12, widest + pad * 2);
  const h = lines.length * lh + pad * 2 - 2;
  const x = Math.round((W - w) / 2);
  const y = Math.round((H - h) / 2);
  g.fillStyle = '#fff';
  g.fillRect(x, y, w, h);
  g.strokeStyle = '#000';
  g.strokeRect(x + 0.5, y + 0.5, w - 1, h - 1);
  g.fillStyle = '#000';
  g.textAlign = 'center';
  lines.forEach((l, i) => g.fillText(l, W / 2, y + pad + i * lh));
  g.textAlign = 'left';
}

/* ---------- Змейка ---------- */

function spawnFood() {
  let f;
  do {
    f = {x: rnd(COLS), y: rnd(ROWS)};
  } while (snake.body.some(s => s.x === f.x && s.y === f.y));
  snake.food = f;
}

function resetSnake() {
  snake.body = [{x:8,y:8}, {x:7,y:8}, {x:6,y:8}];
  snake.dir = {x:1,y:0};
  snake.queue = [];
  snake.score = 0;
  snake.acc = 0;
  snake.state = 'ready';
  spawnFood();
}

function turn(d) {
  if (snake.state === 'over') return;
  if (snake.state === 'ready') snake.state = 'play';
  const last = snake.queue.length ? snake.queue[snake.queue.length - 1] : snake.dir;
  if ((d.x === last.x && d.y === last.y) || (d.x === -last.x && d.y === -last.y)) return;
  if (snake.queue.length < 2) snake.queue.push(d);
}

function step() {
  if (snake.queue.length) snake.dir = snake.queue.shift();
  const h = snake.body[0];
  const nx = h.x + snake.dir.x;
  const ny = h.y + snake.dir.y;
  const hitWall = nx < 0 || ny < 0 || nx >= COLS || ny >= ROWS;
  const hitSelf = snake.body.slice(0, -1).some(s => s.x === nx && s.y === ny);
  if (hitWall || hitSelf) {
    snake.state = 'over';
    if (snake.score > best) { best = snake.score; saveBest(); }
    return;
  }
  snake.body.unshift({x: nx, y: ny});
  if (nx === snake.food.x && ny === snake.food.y) {
    snake.score++;
    if (snake.score > best) best = snake.score;
    spawnFood();
  } else {
    snake.body.pop();
  }
}

function updateSnake(dt) {
  if (snake.state !== 'play') return;
  snake.acc += dt;
  const interval = Math.max(70, 160 - snake.score * 4);
  while (snake.acc >= interval && snake.state === 'play') {
    snake.acc -= interval;
    step();
  }
}

function snakeOk() {
  switch (snake.state) {
    case 'ready': snake.state = 'play'; break;
    case 'play': snake.state = 'paused'; break;
    case 'paused': snake.state = 'play'; break;
    case 'over': resetSnake(); snake.state = 'play'; break;
  }
}

function snakeKey(k) {
  if (DIRS[k]) { turn(DIRS[k]); return; }
  if (k === 'ok' || k === 'soft-l') { snakeOk(); return; }
  if (k === 'soft-r' || k === 'end') {
    if (snake.state === 'play' || snake.state === 'paused') {
      snake.state = 'paused';
      confirmDlg = {msg: 'Выйти из игры?', yes: () => setScreen('menu')};
    } else {
      setScreen('menu');
    }
  }
}

function drawSnake() {
  header('Змейка', 'Счёт ' + snake.score);
  g.strokeRect(3.5, 16.5, 161, 81);
  g.fillRect(FX + snake.food.x * CELL + 1, FY + snake.food.y * CELL + 1, 3, 3);
  snake.body.forEach((s, i) => {
    const sz = i === 0 ? CELL : CELL - 1;
    g.fillRect(FX + s.x * CELL, FY + s.y * CELL, sz, sz);
  });
  if (snake.state === 'ready') box(['Нажмите OK', 'чтобы начать']);
  else if (snake.state === 'paused' && !confirmDlg) box(['Пауза', 'OK — продолжить']);
  else if (snake.state === 'over') box(['Игра окончена', 'Рекорд: ' + best, 'OK — заново']);
  softkeys(SNAKE_LEFT[snake.state], 'Выход');
}

/* ---------- SMS ---------- */

function addChar(ch) {
  if (sms.text.length >= MAX_SMS) { showFlash('Лимит 160 знаков', 1000); return; }
  sms.text += ch;
}

function multiTap(d) {
  const seq = MT[d];
  const now = performance.now();
  let i = 0;
  if (sms.mt && sms.mt.key === d && now - sms.mt.t < 900) {
    i = (sms.mt.i + 1) % seq.length;
    sms.text = sms.text.slice(0, -1);
  } else if (sms.text.length >= MAX_SMS) {
    showFlash('Лимит 160 знаков', 1000);
    return;
  }
  let ch = seq[i];
  if (sms.caps) ch = ch.toUpperCase();
  sms.text += ch;
  sms.mt = {key: d, i: i, t: now};
}

function sendSms() {
  sms.mt = null;
  if (!sms.text.trim()) { showFlash('Текст пуст', 1000); return; }
  sms.sent++;
  sms.text = '';
  showFlash('Отправлено!', 1400);
}

function smsKey(k) {
  if (/^[0-9]$/.test(k) || k === '#') { multiTap(k); return; }
  if (k === '*') {
    sms.caps = !sms.caps;
    sms.mt = null;
    showFlash(sms.caps ? 'Заглавные буквы' : 'Строчные буквы', 900);
    return;
  }
  if (k === 'clear') { sms.mt = null; sms.text = sms.text.slice(0, -1); return; }
  if (k === 'ok' || k === 'soft-l') { sendSms(); return; }
  if (k === 'soft-r') {
    if (sms.text) {
      confirmDlg = {msg: 'Удалить текст?', yes: () => { sms.text = ''; sms.mt = null; }};
    } else {
      setScreen('menu');
    }
    return;
  }
  if (k === 'end') { setScreen('menu'); return; }
  if (k.length === 1) { sms.mt = null; addChar(sms.caps ? k.toUpperCase() : k); }
}

function drawSms(t) {
  header('Сообщение', sms.text.length + '/' + MAX_SMS);
  if (!sms.text) {
    g.fillText('Введите текст...', 5, 18);
  } else {
    const show = wrap(sms.text, W - 10).slice(-5);
    show.forEach((l, i) => g.fillText(l, 5, 18 + i * 13));
    if (Math.floor(t / 500) % 2 === 0) {
      const last = show[show.length - 1];
      g.fillText('_', 5 + g.measureText(last).width, 18 + (show.length - 1) * 13);
    }
  }
  g.fillText('Отправлено: ' + sms.sent, 5, 86);
  g.textAlign = 'right';
  g.fillText(sms.caps ? 'АБВ' : 'абв', W - 5, 86);
  g.textAlign = 'left';
  softkeys('Отправить', sms.text ? 'Очистить' : 'Назад');
}

/* ---------- Меню ---------- */

function openScreen(i) {
  const target = MENU[i].open;
  if (target === 'snake') resetSnake();
  setScreen(target);
}

function menuKey(k) {
  if (k === 'up') menuSel = (menuSel + MENU.length - 1) % MENU.length;
  else if (k === 'down') menuSel = (menuSel + 1) % MENU.length;
  else if (k === 'ok' || k === 'soft-l') openScreen(menuSel);
  else if (/^[1-3]$/.test(k)) openScreen(Number(k) - 1);
}

function drawMenu() {
  header('Меню');
  MENU.forEach((m, i) => {
    const y = 20 + i * 20;
    if (i === menuSel) {
      g.fillStyle = '#000';
      g.fillRect(4, y - 2, W - 8, 16);
      g.fillStyle = '#fff';
    } else {
      g.fillStyle = '#000';
    }
    g.fillText((i + 1) + '. ' + m.name, 9, y);
  });
  g.fillStyle = '#000';
  g.textAlign = 'center';
  g.fillText(clock(), W / 2, 84);
  g.textAlign = 'left';
  softkeys('Выбрать', null);
}

/* ---------- Мелодия ---------- */

function ensureAudio() {
  try {
    if (!ac) {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return false;
      ac = new AC();
      analyser = ac.createAnalyser();
      analyser.fftSize = 128;
      analyser.smoothingTimeConstant = 0.55;
      analyser.connect(ac.destination);
    }
    if (ac.state === 'suspended') ac.resume();
    return true;
  } catch (e) {
    return false;
  }
}

function stopTune() {
  rt.nodes.forEach(n => { try { n.stop(); } catch (e) { /* уже остановлен */ } });
  rt.nodes = [];
  rt.playing = false;
  rt.freq.fill(0);
}

function playTune() {
  if (!ensureAudio()) { showFlash('Звук недоступен', 1200); return; }
  stopTune();
  const t0 = ac.currentTime + 0.05;
  let t = t0;
  TUNE.forEach(([name, d]) => {
    const osc = ac.createOscillator();
    const amp = ac.createGain();
    osc.type = 'square';
    osc.frequency.value = NOTE_HZ[name];
    amp.gain.setValueAtTime(0.0001, t);
    amp.gain.exponentialRampToValueAtTime(0.18, t + 0.02);
    amp.gain.setValueAtTime(0.18, t + d * 0.8);
    amp.gain.exponentialRampToValueAtTime(0.0001, t + d * 0.95);
    osc.connect(amp);
    amp.connect(analyser);
    osc.start(t);
    osc.stop(t + d);
    rt.nodes.push(osc);
    t += d;
  });
  rt.t0 = t0;
  rt.total = t - t0;
  rt.playing = true;
  rt.ended = false;
}

function updateRing() {
  if (!rt.playing || !ac) { rt.freq.fill(0); return; }
  analyser.getByteFrequencyData(rt.freq);
  if (ac.currentTime >= rt.t0 + rt.total) {
    rt.playing = false;
    rt.ended = true;
    rt.nodes = [];
    rt.freq.fill(0);
  }
}

function currentNote() {
  if (!rt.playing || !ac) return -1;
  const el = ac.currentTime - rt.t0;
  let acc = 0;
  for (let i = 0; i < TUNE.length; i++) {
    acc += TUNE[i][1];
    if (el < acc) return i;
  }
  return -1;
}

function progress() {
  if (rt.ended) return 1;
  if (!rt.playing || !ac) return 0;
  return Math.min(1, Math.max(0, (ac.currentTime - rt.t0) / rt.total));
}

function ringKey(k) {
  if (k === 'ok' || k === 'soft-l') {
    if (rt.playing) stopTune(); else playTune();
  } else if (k === 'soft-r' || k === 'end') {
    stopTune();
    setScreen('menu');
  }
}

function drawRing() {
  header('Мелодия', rt.playing ? 'Играет' : (rt.ended ? 'Конец' : 'Стоп'));
  const idx = currentNote();
  g.fillText('Нота: ' + (idx >= 0 ? TUNE[idx][0] : '—'), 5, 18);
  g.strokeRect(4.5, 30.5, 159, 6);
  g.fillRect(6, 32, Math.round(155 * progress()), 3);
  for (let i = 0; i < BARS; i++) {
    const v = rt.playing ? rt.freq[1 + i * 2] / 255 : 0;
    const h = Math.max(1, Math.round(v * 54));
    g.fillRect(13 + i * 6, 96 - h, 4, h);
  }
  softkeys(rt.playing ? 'Стоп' : 'Играть', 'Назад');
}

/* ---------- Ввод и цикл ---------- */

function flashKey(k) {
  const el = keyEls.get(k);
  if (!el) return;
  el.classList.add('pressed');
  setTimeout(() => el.classList.remove('pressed'), 120);
}

function press(k) {
  flashKey(k);
  if (k === 'call') k = 'ok';
  if (confirmDlg) {
    if (k === 'ok' || k === 'soft-l') {
      const yes = confirmDlg.yes;
      confirmDlg = null;
      yes();
    } else if (k === 'soft-r' || k === 'end' || k === 'clear') {
      confirmDlg = null;
    }
    return;
  }
  if (screen === 'menu') menuKey(k);
  else if (screen === 'snake') snakeKey(k);
  else if (screen === 'sms') smsKey(k);
  else ringKey(k);
}

function present() {
  const src = g.getImageData(0, 0, W, H).data;
  const dst = out.createImageData(W, H);
  const d = dst.data;
  for (let i = 0; i < src.length; i += 4) {
    const lum = src[i] * 0.299 + src[i + 1] * 0.587 + src[i + 2] * 0.114;
    const c = lum < 128 ? INK : PAPER;
    d[i] = c[0];
    d[i + 1] = c[1];
    d[i + 2] = c[2];
    d[i + 3] = 255;
  }
  out.putImageData(dst, 0, 0);
}

function render(t) {
  g.fillStyle = '#fff';
  g.fillRect(0, 0, W, H);
  g.fillStyle = '#000';
  g.strokeStyle = '#000';
  g.font = FONT;
  g.textBaseline = 'top';
  g.textAlign = 'left';
  if (screen === 'menu') drawMenu();
  else if (screen === 'snake') drawSnake();
  else if (screen === 'sms') drawSms(t);
  else drawRing();
  if (flash && performance.now() < flash.until) box([flash.msg]);
  if (confirmDlg) {
    g.fillStyle = '#fff';
    g.fillRect(0, H - 15, W, 15);
    box([confirmDlg.msg]);
    softkeys('Да', 'Нет');
  }
  present();
}

function frame(t) {
  const dt = Math.min(100, Math.max(0, t - lastFrame));
  lastFrame = t;
  updateSnake(dt);
  updateRing();
  render(t);
  requestAnimationFrame(frame);
}

document.querySelectorAll('[data-key]').forEach(el => {
  keyEls.set(el.dataset.key, el);
  el.addEventListener('click', ev => {
    press(el.dataset.key);
    if (ev.detail > 0) el.blur();
  });
});

document.addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const onButton = e.target instanceof HTMLButtonElement;
  if (onButton && (e.key === 'Enter' || e.key === ' ')) return;
  let k = KEYMAP[e.key];
  if (!k && e.key.length === 1) k = e.key;
  if (!k) return;
  e.preventDefault();
  press(k);
});

setScreen('menu');
lastFrame = performance.now();
requestAnimationFrame(frame);
})();
