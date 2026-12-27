(() => {
'use strict';

const W = 168, H = 96;
const COLS = 42, ROWS = 16, CELL = 4, BOARD_Y = 14;
const INK = '#000000', PAPER = '#ffffff';
const LIGHT = [0xc4, 0xd0, 0xa8];
const DARK = [0x1c, 0x26, 0x12];
const FONT = 'bold 11px Arial, Helvetica, sans-serif';
const HI_KEY = 'nokia3310SnakeHi';
const BARS = 42;
const MENU = ['Змейка', 'SMS', 'Рингтон'];
const MODES = ['snake', 'sms', 'ring'];
const MODE_NAMES = { menu: 'Меню', snake: 'Змейка', sms: 'SMS', ring: 'Рингтон' };
const T9 = { '1': '.,?!1', '2': 'абвг2', '3': 'дежз3', '4': 'ийкл4', '5': 'мноп5', '6': 'рстуф6', '7': 'хцчш7', '8': 'щъыьэ8', '9': 'юя9', '0': ' 0' };
const SMS_MAX = 80;
const DIRS = { Up: [0, -1], '2': [0, -1], Down: [0, 1], '8': [0, 1], Left: [-1, 0], '4': [-1, 0], Right: [1, 0], '6': [1, 0] };
const NOTES = [
['E5', 659.25, 0.14], ['D5', 587.33, 0.14], ['F#4', 369.99, 0.14], ['G#4', 415.30, 0.14],
['C#5', 554.37, 0.14], ['B4', 493.88, 0.14], ['D4', 293.66, 0.14], ['E4', 329.63, 0.14],
['B4', 493.88, 0.14], ['A4', 440.00, 0.14], ['C#4', 277.18, 0.14], ['E4', 329.63, 0.14], ['A4', 440.00, 0.28]
];
const KEYMAP = { ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right', w: 'Up', s: 'Down', a: 'Left', d: 'Right', Enter: 'OK', Escape: 'End', Backspace: '#', q: 'SoftLeft', Q: 'SoftLeft', e: 'SoftRight', E: 'SoftRight', c: 'Call', C: 'Call' };

const lcd = document.getElementById('lcd');
const live = document.getElementById('live');
lcd.width = W; lcd.height = H;
const out = lcd.getContext('2d');
const buf = document.createElement('canvas');
buf.width = W; buf.height = H;
const g = buf.getContext('2d', { willReadFrequently: true });
g.textBaseline = 'top';

let mode = 'menu';
let menuSel = 0;
let hi = 0;
try { hi = parseInt(memoryStore.getItem(HI_KEY), 10) || 0; } catch (e) { hi = 0; }

const snake = { body: [], dir: { x: 1, y: 0 }, queue: [], food: { x: 0, y: 0 }, score: 0, state: 'ready' };
const sms = { text: '', last: '', t: 0, idx: 0, outbox: [], status: '', confirm: null };
const ring = { playing: false, idx: -1, timers: [], oscs: [] };
let audioCtx = null, analyser = null, freqData = null;

function rnd(n) { return Math.floor(Math.random() * n); }

function saveHi() { try { memoryStore.setItem(HI_KEY, String(hi)); } catch (e) { /* storage unavailable */ } }

function txt(s, x, y, color, align) {
g.font = FONT;
g.fillStyle = color || INK;
g.textAlign = align || 'left';
g.fillText(s, x, y);
}

function paperFill() {
g.fillStyle = PAPER;
g.fillRect(0, 0, W, H);
}

function header(title, right) {
g.fillStyle = INK;
g.fillRect(0, 0, W, 13);
txt(title, 3, 1, PAPER);
if (right) txt(right, W - 3, 1, PAPER, 'right');
}

function footer(left, right) {
g.fillStyle = INK;
g.fillRect(0, 80, W, 1);
if (left) txt(left, 2, 82);
if (right) txt(right, W - 2, 82, INK, 'right');
}

function box(line1, line2) {
g.fillStyle = INK;
g.fillRect(20, 34, 128, 28);
g.fillStyle = PAPER;
g.fillRect(21, 35, 126, 26);
txt(line1, 84, 38, INK, 'center');
if (line2) txt(line2, 84, 50, INK, 'center');
}

function wrap(s, maxW) {
g.font = FONT;
const res = [];
let line = '';
for (const ch of s) {
const test = line + ch;
if (line && g.measureText(test).width > maxW) { res.push(line); line = ch; }
else line = test;
}
res.push(line);
return res;
}

function present() {
const img = g.getImageData(0, 0, W, H);
const d = img.data;
for (let i = 0; i < d.length; i += 4) {
const lum = d[i] * 0.3 + d[i + 1] * 0.59 + d[i + 2] * 0.11;
const c = lum < 128 ? DARK : LIGHT;
d[i] = c[0]; d[i + 1] = c[1]; d[i + 2] = c[2]; d[i + 3] = 255;
}
out.putImageData(img, 0, 0);
}

/* ---------- Snake ---------- */

function placeFood() {
let f, guard = 0;
do {
f = { x: rnd(COLS), y: rnd(ROWS) };
guard++;
} while (snake.body.some(s => s.x === f.x && s.y === f.y) && guard < 2000);
snake.food = f;
}

function resetSnake() {
snake.body = [{ x: 10, y: 8 }, { x: 9, y: 8 }, { x: 8, y: 8 }];
snake.dir = { x: 1, y: 0 };
snake.queue = [];
snake.score = 0;
snake.state = 'ready';
placeFood();
}

function turn(dx, dy) {
if (snake.state === 'over') return;
const last = snake.queue.length ? snake.queue[snake.queue.length - 1] : snake.dir;
if (last.x === dx && last.y === dy) return;
if (last.x + dx === 0 && last.y + dy === 0) return;
if (snake.queue.length < 3) snake.queue.push({ x: dx, y: dy });
if (snake.state === 'ready') snake.state = 'run';
}

function stepSnake() {
if (snake.state !== 'run') return;
const d = snake.queue.length ? snake.queue.shift() : snake.dir;
snake.dir = d;
const nx = snake.body[0].x + d.x;
const ny = snake.body[0].y + d.y;
const hitWall = nx < 0 || ny < 0 || nx >= COLS || ny >= ROWS;
const hitSelf = snake.body.some(s => s.x === nx && s.y === ny);
if (hitWall || hitSelf) {
snake.state = 'over';
if (snake.score > hi) { hi = snake.score; saveHi(); }
return;
}
snake.body.unshift({ x: nx, y: ny });
if (nx === snake.food.x && ny === snake.food.y) {
snake.score += 10;
placeFood();
} else {
snake.body.pop();
}
}

function snakeLabel() {
if (snake.state === 'ready') return 'Старт';
if (snake.state === 'run') return 'Пауза';
if (snake.state === 'pause') return 'Далее';
return 'Заново';
}

function drawSnake() {
paperFill();
header('Змейка', 'Счёт ' + snake.score);
g.fillStyle = INK;
snake.body.forEach(s => g.fillRect(s.x * CELL, BOARD_Y + s.y * CELL, 3, 3));
const f = snake.food;
g.fillRect(f.x * CELL, BOARD_Y + f.y * CELL, 3, 3);
g.fillStyle = PAPER;
g.fillRect(f.x * CELL + 1, BOARD_Y + f.y * CELL + 1, 1, 1);
if (snake.state !== 'run') {
const msg = snake.state === 'ready' ? 'Нажмите ОК' : snake.state === 'pause' ? 'Пауза' : 'Конец игры';
box(msg, 'Рекорд ' + hi);
}
footer(snakeLabel(), 'Меню');
}

function snakeKey(k) {
if (DIRS[k]) { turn(DIRS[k][0], DIRS[k][1]); return; }
if (k === 'OK' || k === 'SoftLeft' || k === 'Call') {
if (snake.state === 'over') resetSnake();
else if (snake.state === 'ready') snake.state = 'run';
else if (snake.state === 'run') snake.state = 'pause';
else snake.state = 'run';
}
}

/* ---------- SMS ---------- */

function smsDigit(k) {
const chars = T9[k];
const now = performance.now();
if (sms.last === k && now - sms.t < 900) {
sms.idx = (sms.idx + 1) % chars.length;
sms.text = sms.text.slice(0, -1) + chars[sms.idx];
} else {
if (sms.text.length >= SMS_MAX) { sms.status = 'Лимит 80 знаков'; return; }
sms.idx = 0;
sms.text += chars[0];
}
sms.last = k;
sms.t = now;
sms.status = '';
}

function smsKey(k) {
if (sms.confirm) {
if (k === 'OK' || k === 'SoftLeft' || k === 'Call') {
if (sms.confirm === 'send') {
sms.outbox.push(sms.text.trim());
sms.status = 'Отправлено: ' + sms.outbox.length;
} else {
sms.status = 'Текст очищен';
}
sms.text = '';
sms.last = '';
sms.confirm = null;
}
return;
}
if (T9[k]) { smsDigit(k); return; }
if (k === '#') {
sms.text = sms.text.slice(0, -1);
sms.last = '';
sms.status = '';
} else if (k === '*') {
if (sms.text) sms.confirm = 'clear';
else sms.status = 'Текст пуст';
} else if (k === 'OK' || k === 'SoftLeft' || k === 'Call') {
if (sms.text.trim()) sms.confirm = 'send';
else sms.status = 'Сначала напишите текст';
}
}

function drawSms() {
paperFill();
header('SMS', sms.outbox.length ? 'Отпр.: ' + sms.outbox.length : 'Новое');
g.fillStyle = INK;
g.fillRect(2, 15, W - 4, 1);
g.fillRect(2, 62, W - 4, 1);
const cursor = Math.floor(Date.now() / 500) % 2 === 0 ? '|' : '';
const lines = wrap(sms.text + cursor, W - 8);
lines.slice(-4).forEach((ln, i) => txt(ln, 4, 17 + i * 11));
let msg;
if (sms.confirm === 'send') msg = 'Отправить? ОК / Нет';
else if (sms.confirm === 'clear') msg = 'Очистить? ОК / Нет';
else msg = sms.status || (sms.text.length + '/' + SMS_MAX);
txt(msg, 4, 66);
footer(sms.confirm ? 'Да' : 'Отпр.', sms.confirm ? 'Нет' : 'Меню');
}

/* ---------- Ringtone ---------- */

function ensureAudio() {
if (!audioCtx) {
const AC = window.AudioContext || window.webkitAudioContext;
if (!AC) return false;
try {
audioCtx = new AC();
analyser = audioCtx.createAnalyser();
analyser.fftSize = 2048;
freqData = new Uint8Array(analyser.frequencyBinCount);
analyser.connect(audioCtx.destination);
} catch (e) {
audioCtx = null;
analyser = null;
return false;
}
}
if (audioCtx.state === 'suspended') audioCtx.resume();
return true;
}

function stopRing() {
ring.timers.forEach(clearTimeout);
ring.timers = [];
ring.oscs.forEach(o => { try { o.stop(); } catch (e) { /* already stopped */ } });
ring.oscs = [];
ring.playing = false;
ring.idx = -1;
}

function startRing() {
stopRing();
const hasAudio = ensureAudio();
ring.playing = true;
const base = hasAudio ? audioCtx.currentTime + 0.05 : 0;
let acc = 0;
NOTES.forEach((n, i) => {
if (hasAudio) {
const o = audioCtx.createOscillator();
const gn = audioCtx.createGain();
const s = base + acc;
o.type = 'square';
o.frequency.value = n[1];
gn.gain.setValueAtTime(0.0001, s);
gn.gain.exponentialRampToValueAtTime(0.2, s + 0.01);
gn.gain.exponentialRampToValueAtTime(0.0001, s + n[2] * 0.9);
o.connect(gn);
gn.connect(analyser);
o.start(s);
o.stop(s + n[2]);
ring.oscs.push(o);
}
ring.timers.push(setTimeout(() => { ring.idx = i; }, acc * 1000));
acc += n[2];
});
ring.timers.push(setTimeout(stopRing, acc * 1000 + 200));
}

function levels() {
const t = performance.now() / 1000;
const hasData = ring.playing && analyser && freqData;
if (hasData) analyser.getByteFrequencyData(freqData);
const vals = [];
for (let i = 0; i < BARS; i++) {
let v;
if (!ring.playing) v = 0.04;
else if (hasData) v = freqData[1 + Math.floor(i * 1.2)] / 255;
else v = 0.2 + 0.8 * Math.abs(Math.sin(t * 7 + i * 0.6)) * Math.abs(Math.cos(t * 2.3 + i * 0.2));
vals.push(Math.min(1, v));
}
return vals;
}

function drawRing() {
paperFill();
header('Рингтон', ring.playing ? 'Играет' : 'Стоп');
const vals = levels();
const top = 16, base = 60;
g.fillStyle = INK;
vals.forEach((v, i) => {
const h = Math.max(1, Math.round(v * (base - top)));
g.fillRect(i * 4, base - h, 3, h);
});
g.fillRect(0, base, W, 1);
const idx = ring.idx;
txt('Нота ' + (idx >= 0 ? NOTES[idx][0] : '—') + '   ' + (idx >= 0 ? idx + 1 : 0) + '/' + NOTES.length, 3, 65);
footer(ring.playing ? 'Стоп' : 'Играть', 'Меню');
}

function ringKey(k) {
if (k === 'OK' || k === 'SoftLeft' || k === 'Call') {
if (ring.playing) stopRing();
else startRing();
}
}

/* ---------- Menu and dispatch ---------- */

function drawMenu() {
paperFill();
header('Меню', 'Nokia');
MENU.forEach((name, i) => {
const y = 18 + i * 20;
if (i === menuSel) { g.fillStyle = INK; g.fillRect(4, y, W - 8, 18); }
txt((i + 1) + '. ' + name, 10, y + 3, i === menuSel ? PAPER : INK);
});
footer('Выбрать', '');
}

function menuKey(k) {
if (k === 'Up') menuSel = (menuSel + MENU.length - 1) % MENU.length;
else if (k === 'Down') menuSel = (menuSel + 1) % MENU.length;
else if (k === '1' || k === '2' || k === '3') { menuSel = Number(k) - 1; openMode(MODES[menuSel]); }
else if (k === 'OK' || k === 'SoftLeft' || k === 'Call') openMode(MODES[menuSel]);
}

function openMode(m) {
mode = m;
if (m === 'snake' && snake.state === 'over') resetSnake();
if (m === 'sms') sms.confirm = null;
}

function goMenu() {
if (mode === 'ring') stopRing();
if (mode === 'snake' && snake.state === 'run') snake.state = 'pause';
if (mode === 'sms') sms.confirm = null;
mode = 'menu';
}

function press(k) {
const prev = mode;
if (k === 'SoftRight' || k === 'End') {
if (mode === 'sms' && sms.confirm) sms.confirm = null;
else goMenu();
} else if (mode === 'menu') menuKey(k);
else if (mode === 'snake') snakeKey(k);
else if (mode === 'sms') smsKey(k);
else ringKey(k);
if (mode !== prev) live.textContent = 'Экран: ' + MODE_NAMES[mode];
render();
}

function flash(key) {
const btn = Array.prototype.find.call(document.querySelectorAll('button[data-key]'), b => b.dataset.key === key);
if (!btn) return;
btn.classList.add('pressed');
setTimeout(() => btn.classList.remove('pressed'), 110);
}

function render() {
if (mode === 'menu') drawMenu();
else if (mode === 'snake') drawSnake();
else if (mode === 'sms') drawSms();
else drawRing();
present();
}

function loop() {
render();
requestAnimationFrame(loop);
}

document.querySelectorAll('button[data-key]').forEach(btn => {
btn.addEventListener('click', () => {
flash(btn.dataset.key);
press(btn.dataset.key);
});
});

window.addEventListener('keydown', e => {
if (e.ctrlKey || e.metaKey || e.altKey) return;
let k = KEYMAP[e.key];
if (!k && /^[0-9*#]$/.test(e.key)) k = e.key;
if (!k) return;
e.preventDefault();
if (e.repeat && !DIRS[k]) return;
flash(k);
press(k);
});

resetSnake();
setInterval(stepSnake, 120);
loop();
})();
