(() => {
'use strict';
const $ = id => document.getElementById(id);
const phone = $('phone'), cv = $('lcd'), g = cv.getContext('2d', { willReadFrequently: true });
const INK = [35, 45, 25], BG = [167, 196, 106], W = 168, H = 96;
const load = (k, d) => { try { return JSON.parse(localStorage.getItem(k)) ?? d; } catch { return d; } };
const save = (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch {} };

/* ---------- keypad ---------- */
const keys = $('keys');
function button(id, label, html, key, cls) {
  const b = document.createElement('button');
  b.type = 'button'; b.id = id; b.className = cls || ''; b.innerHTML = html;
  b.setAttribute('aria-label', label);
  b.addEventListener('mousedown', e => e.preventDefault());
  b.addEventListener('click', () => press(key));
  keys.appendChild(b);
  return b;
}
button('power', 'Включить или выключить телефон', '⏻', 'power');
button('navi', 'Средняя клавиша: выбрать', '<i></i>', 'ok');
button('clr', 'C: назад или стереть', 'C', 'c');
button('up', 'Вверх', '▲', 'up');
button('down', 'Вниз', '▼', 'down');
[['1', '∞', '. , ?'], ['2', 'abc', 'абвг'], ['3', 'def', 'дежз'], ['4', 'ghi', 'ийкл'], ['5', 'jkl', 'мноп'], ['6', 'mno', 'рсту'], ['7', 'pqrs', 'фхцч'], ['8', 'tuv', 'шщъы'], ['9', 'wxyz', 'ьэюя'], ['*', '+', 'знаки'], ['0', '␣', 'пробел'], ['#', '⇧', 'режим']].forEach(([d, en, ru], i) => {
  const col = i % 3, row = Math.floor(i / 3);
  const b = button('k' + i, `Клавиша ${d}, ${ru}`, `<b>${d}<small>${en}</small></b><span>${ru}</span>`, d, 'num ' + ['left', '', 'right'][col]);
  b.dataset.key = d;
  b.style.left = [44, 116, 188][col] + 'px';
  b.style.top = (392 + row * 58 + (col === 1 ? 9 : 0) - (row === 3 && col !== 1 ? 4 : 0)) + 'px';
  b.style.setProperty('--r', [11, 0, -11][col] + 'deg');
});

/* ---------- sound ---------- */
let ac, voices = [];
function audio() {
  const C = window.AudioContext || window.webkitAudioContext;
  if (!ac && C) ac = new C();
  if (ac && ac.state === 'suspended') ac.resume();
  return ac;
}
function beep(f, dur = .05, at = 0, vol = .05) {
  if (!audio()) return;
  const o = ac.createOscillator(), a = ac.createGain(), t = ac.currentTime + at;
  o.type = 'square'; o.frequency.value = f;
  a.gain.setValueAtTime(vol, t); a.gain.setValueAtTime(vol, t + dur * .85); a.gain.linearRampToValueAtTime(0, t + dur);
  o.connect(a).connect(ac.destination); o.start(t); o.stop(t + dur);
  voices.push(o);
  o.onended = () => { voices = voices.filter(v => v !== o); };
}
function hush() { voices.forEach(v => { try { v.stop(); } catch {} }); voices = []; }

/* ---------- state ---------- */
let screen = 'idle', sel = 0, t0 = 0;
const MENU = ['Змейка', 'Сообщения', 'Отправленные', 'Мелодия'];
function go(s) {
  screen = s; t0 = performance.now(); sel = 0;
  const names = { off: 'Телефон выключен', idle: 'Главный экран', menu: 'Меню: ' + MENU[menuI], snake: 'Змейка. Нажмите среднюю клавишу для старта', sms: 'Редактор SMS', opts: 'Опции сообщения', confirm: 'Подтверждение', number: 'Введите номер', sending: 'Отправка сообщения', sent: 'Сообщение отправлено', outbox: 'Отправленные сообщения', tune: 'Мелодия Nokia Tune', saved: 'Черновик сохранён' };
  say(names[s]);
}
const say = t => { $('live').textContent = t; cv.setAttribute('aria-label', 'Экран телефона. ' + t); };
let menuI = 0;

/* ---------- snake ---------- */
const COLS = 27, ROWS = 13, DIRS = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };
let sn, level = load('n3310level', 4), best = load('n3310best', 0);
function newSnake() {
  sn = { body: [[8, 6], [7, 6], [6, 6], [5, 6]], dir: [1, 0], queue: [], score: 0, state: 'ready', acc: 0 };
  placeFood();
}
function placeFood() {
  const free = [];
  for (let x = 0; x < COLS; x++) for (let y = 0; y < ROWS; y++) if (!sn.body.some(p => p[0] === x && p[1] === y)) free.push([x, y]);
  sn.food = free[Math.floor(Math.random() * free.length)];
}
function turn(name) {
  const d = DIRS[name], last = sn.queue[sn.queue.length - 1] || sn.dir;
  if (sn.state === 'play' && sn.queue.length < 3 && d[0] * last[0] + d[1] * last[1] === 0) sn.queue.push(d);
}
function step() {
  sn.dir = sn.queue.shift() || sn.dir;
  const h = [sn.body[0][0] + sn.dir[0], sn.body[0][1] + sn.dir[1]];
  const eat = sn.food && h[0] === sn.food[0] && h[1] === sn.food[1];
  const hit = h[0] < 0 || h[1] < 0 || h[0] >= COLS || h[1] >= ROWS || sn.body.slice(0, eat ? undefined : -1).some(p => p[0] === h[0] && p[1] === h[1]);
  if (hit) return end('Игра окончена');
  sn.body.unshift(h);
  if (eat) {
    sn.score += level; beep(1400, .06);
    if (sn.score > best) { best = sn.score; save('n3310best', best); }
    placeFood();
    if (!sn.food) end('Победа');
  } else sn.body.pop();
}
function end(msg) { sn.state = 'over'; sn.msg = msg; beep(300, .15); beep(180, .35, .17); say(`${msg}. Счёт ${sn.score}, рекорд ${best}`); }
function snakeKey(k) {
  const map = { '2': 'up', '8': 'down', '4': 'left', '6': 'right', up: 'up', down: 'down', left: 'left', right: 'right' };
  if (k === 'c') {
    if (sn.state === 'play') { sn.state = 'pause'; say('Пауза'); } else go('menu');
  } else if (k === 'ok' || k === '5') {
    if (sn.state === 'play') { sn.state = 'pause'; say('Пауза'); }
    else { if (sn.state === 'over') newSnake(); sn.state = 'play'; sn.acc = 0; say('Игра идёт'); }
  } else if (sn.state === 'ready' && (k === 'up' || k === 'down')) {
    level = Math.max(1, Math.min(9, level + (k === 'up' ? 1 : -1))); save('n3310level', level); say('Уровень ' + level);
  } else if (map[k]) turn(map[k]);
}

/* ---------- SMS ---------- */
const RU = { 1: '.,?!1-()@:', 2: 'абвг2', 3: 'дежзё3', 4: 'ийкл4', 5: 'мноп5', 6: 'рсту6', 7: 'фхцч7', 8: 'шщъы8', 9: 'ьэюя9', 0: ' 0', '*': '.,!?+-*/=:;"#' };
const EN = { ...RU, 2: 'abc2', 3: 'def3', 4: 'ghi4', 5: 'jkl5', 6: 'mno6', 7: 'pqrs7', 8: 'tuv8', 9: 'wxyz9' };
const MODES = ['Абв', 'абв', 'АБВ', 'Abc', 'abc', '123'];
let text = load('n3310draft', ''), mode = 0, tap = null, number = '', sent = load('n3310sent', []), outI = 0, ask = null;
const setText = t => { text = t.slice(0, 160); save('n3310draft', text); };
function cased(ch) {
  const m = MODES[mode];
  if (m === 'АБВ' || ((m === 'Абв' || m === 'Abc') && /(^|[.!?]\s*)$/.test(text))) return ch.toUpperCase();
  return ch;
}
function typeKey(k) {
  const now = performance.now();
  if (k === '#') { mode = (mode + 1) % MODES.length; tap = null; say('Режим ' + MODES[mode]); return; }
  if (MODES[mode] === '123' && k !== '*') { tap = null; setText(text + k); say(k); return; }
  const set = (mode < 3 ? RU : EN)[k];
  if (tap && tap.k === k && now < tap.until) {
    tap.i = (tap.i + 1) % set.length;
    const upper = tap.upper;
    setText(text.slice(0, -1) + (upper ? set[tap.i].toUpperCase() : set[tap.i]));
  } else {
    if (text.length >= 160) return beep(200, .1);
    const upper = cased('а') === 'А';
    tap = { k, i: 0, upper };
    setText(text + (upper ? set[0].toUpperCase() : set[0]));
  }
  tap.until = now + 1000;
  say(text.slice(-1) === ' ' ? 'пробел' : text.slice(-1));
}
const OPTS = ['Отправить', 'Сохранить', 'Очистить', 'Выйти'];
function confirmBox(q, yes, back) { ask = { q, yes, back }; go('confirm'); say(q + ' Средняя клавиша — да, C — нет'); }
function send() {
  if (number.replace('+', '').length < 3) { say('Номер слишком короткий'); return beep(200, .15); }
  go('sending');
}

/* ---------- ringtone ---------- */
const F = { 'C#4': 277.18, D4: 293.66, E4: 329.63, 'F#4': 369.99, 'G#4': 415.3, A4: 440, B4: 493.88, 'C#5': 554.37, D5: 587.33, E5: 659.25 };
const TUNE = [['E5', 1], ['D5', 1], ['F#4', 2], ['G#4', 2], ['C#5', 1], ['B4', 1], ['D4', 2], ['E4', 2], ['B4', 1], ['A4', 1], ['C#4', 2], ['E4', 2], ['A4', 4]];
const UNITS = TUNE.reduce((s, n) => s + n[1], 0);
let bpm = 180, play = null;
const clock = () => ac ? ac.currentTime : performance.now() / 1000;
function startTune() {
  hush(); audio();
  const unit = 30 / bpm;
  let at = .05;
  TUNE.forEach(([n, d]) => { beep(F[n], d * unit * .92, at, .06); at += d * unit; });
  play = { start: clock() + .05, unit };
  phone.classList.add('shake'); say('Мелодия играет');
}
function stopTune() { play = null; hush(); phone.classList.remove('shake'); }

/* ---------- input ---------- */
function press(k) {
  if (k === 'power') {
    stopTune();
    if (screen === 'off') { go('idle'); beep(880, .1); beep(1320, .15, .12); } else go('off');
    phone.classList.toggle('off', screen === 'off');
    return;
  }
  if (screen === 'off') return;
  if (k === 'menu') { stopTune(); go('menu'); return; }
  if (screen !== 'snake' && screen !== 'tune') beep(/\d/.test(k) ? 700 + Number(k) * 55 : 900, .035, 0, .025);
  const dir = k === 'up' || k === '2' ? -1 : k === 'down' || k === '8' ? 1 : 0;
  switch (screen) {
    case 'idle':
      if (k === 'ok' || k === 'up' || k === 'down') go('menu');
      else if (/^[0-9*#]$/.test(k)) { number = k; go('number'); }
      break;
    case 'menu':
      if (dir) { menuI = (menuI + dir + MENU.length) % MENU.length; say(MENU[menuI]); }
      else if (/^[1-4]$/.test(k)) { menuI = k - 1; say(MENU[menuI]); }
      else if (k === 'c') go('idle');
      else if (k === 'ok') {
        if (menuI === 0) { newSnake(); go('snake'); }
        else if (menuI === 1) { tap = null; go('sms'); }
        else if (menuI === 2) { outI = 0; go('outbox'); }
        else go('tune');
      }
      break;
    case 'snake': snakeKey(k); break;
    case 'sms':
      if (k === 'ok') { tap = null; go('opts'); }
      else if (k === 'c') { tap = null; if (text) setText(text.slice(0, -1)); else go('menu'); }
      else if (/^[0-9*#]$/.test(k)) typeKey(k);
      break;
    case 'opts':
      if (dir) { sel = (sel + dir + OPTS.length) % OPTS.length; say(OPTS[sel]); }
      else if (k === 'c') go('sms');
      else if (k === 'ok') {
        if (sel === 0) { if (!text.trim()) { go('sms'); say('Сообщение пустое'); beep(200, .15); } else { number = ''; go('number'); } }
        else if (sel === 1) go('saved');
        else if (sel === 2) confirmBox('Очистить текст?', () => { setText(''); go('sms'); }, 'sms');
        else go('menu');
      }
      break;
    case 'confirm':
      if (k === 'ok') ask.yes(); else if (k === 'c') go(ask.back);
      break;
    case 'number':
      if (k === 'ok') { if (text.trim()) send(); else { go('sms'); say('Сначала напишите сообщение'); } }
      else if (k === 'c') { if (number) number = number.slice(0, -1); else go(text ? 'sms' : 'idle'); }
      else if (/^[0-9*#+]$/.test(k) && number.length < 15) { number += k === '*' && !number ? '+' : k; say(number); }
      break;
    case 'outbox':
      if (k === 'c') go('menu');
      else if (sent.length && dir) { outI = (outI + dir + sent.length) % sent.length; say(sent[outI].text); }
      else if (sent.length && k === 'ok') confirmBox('Удалить SMS?', () => { sent.splice(outI, 1); save('n3310sent', sent); outI = 0; go('outbox'); }, 'outbox');
      break;
    case 'tune':
      if (k === 'ok' || k === '5') { if (play) { stopTune(); say('Стоп'); } else startTune(); }
      else if (k === 'c') { stopTune(); go('menu'); }
      else if (dir) { bpm = Math.max(90, Math.min(300, bpm - dir * 15)); if (play) startTune(); say('Темп ' + bpm); }
      break;
    case 'sent': case 'saved': go('menu'); break;
  }
}
addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const onButton = e.target.tagName === 'BUTTON';
  if (onButton && (e.key === 'Enter' || e.key === ' ')) return;
  if (screen === 'sms' && e.key.length === 1 && !/[0-9*#]/.test(e.key)) {
    e.preventDefault(); tap = null; setText(text + e.key); return;
  }
  const map = { Enter: 'ok', Backspace: 'c', Delete: 'c', Escape: 'menu', ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', ' ': 'ok', '+': '+' };
  const k = map[e.key] || (/^[0-9*#]$/.test(e.key) ? e.key : null);
  if (!k) return;
  e.preventDefault();
  if (e.repeat && k !== 'c') return;
  const id = { ok: 'navi', c: 'clr', up: 'up', down: 'down' }[k];
  const el = id ? $(id) : keys.querySelector(`[data-key="${k}"]`);
  if (el) { el.classList.add('down'); setTimeout(() => el.classList.remove('down'), 110); }
  press(k);
});
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) return;
  if (screen === 'snake' && sn.state === 'play') sn.state = 'pause';
  stopTune();
});

/* ---------- drawing ---------- */
const rect = (x, y, w, h) => g.fillRect(x, y, w, h);
const frame = (x, y, w, h) => { rect(x, y, w, 1); rect(x, y + h - 1, w, 1); rect(x, y, 1, h); rect(x + w - 1, y, 1, h); };
function txt(s, x, y, size = 13, align = 'left') {
  g.font = `bold ${size}px Arial, Helvetica, sans-serif`; g.textAlign = align; g.fillText(s, x, y);
}
const soft = s => txt(s, 84, 94, 13, 'center');
function wrap(s, width, size = 13) {
  g.font = `bold ${size}px Arial, Helvetica, sans-serif`;
  const lines = [''];
  for (const word of s.split(/( )/)) {
    let i = lines.length - 1;
    if (g.measureText(lines[i] + word).width <= width) { lines[i] += word; continue; }
    if (lines[i]) { lines.push(''); i++; }
    for (const ch of word) {
      if (g.measureText(lines[i] + ch).width > width) { lines.push(''); i++; }
      lines[i] += ch;
    }
  }
  return lines;
}
function icon(i) {
  if (i === 0) { [[52, 50, 36, 6], [82, 34, 6, 22], [82, 34, 30, 6], [106, 34, 6, 16]].forEach(r => rect(...r)); rect(118, 44, 6, 6); }
  else if (i === 3) { rect(70, 30, 4, 28); rect(96, 26, 4, 28); g.beginPath(); g.moveTo(70, 30); g.lineTo(100, 24); g.lineTo(100, 32); g.lineTo(70, 38); g.fill(); rect(62, 52, 12, 9); rect(88, 48, 12, 9); }
  else {
    frame(60, 30, 48, 30); frame(61, 31, 46, 28);
    for (let n = 0; n < 23; n++) { rect(61 + n, 31 + Math.round(n * .65), 2, 2); rect(105 - n, 31 + Math.round(n * .65), 2, 2); }
    if (i === 2) { rect(112, 44, 18, 4); for (let n = 0; n < 7; n++) rect(124 + n, 39 + n, 2, 14 - n * 2); }
  }
}
function list(items, i) {
  const first = Math.max(0, Math.min(i - 1, items.length - 4));
  items.slice(first, first + 4).forEach((s, n) => {
    const y = 2 + n * 19, on = first + n === i;
    if (on) rect(0, y, 168, 18);
    g.fillStyle = on ? '#fff' : '#000'; txt(s, 6, y + 14, 14); g.fillStyle = '#000';
  });
}
const DRAW = {
  idle() {
    for (let i = 0; i < 5; i++) { rect(2, 72 - i * 13, 3 + i, 10); rect(166 - 3 - i, 72 - i * 13, 3 + i, 10); }
    txt('NOKIA', 84, 30, 18, 'center');
    txt(new Date().toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' }), 84, 62, 27, 'center');
    soft('Меню');
  },
  menu() {
    txt(MENU[menuI], 80, 16, 15, 'center'); txt(String(menuI + 1), 166, 13, 12, 'right');
    icon(menuI);
    rect(164, 20, 1, 58); rect(162, 20 + menuI * 15, 5, 13);
    soft('Выбрать');
  },
  snake() {
    if (sn.state === 'play' || sn.state === 'pause') {
      txt('Счёт ' + sn.score, 2, 12, 12); txt(sn.state === 'pause' ? 'ПАУЗА' : 'Рек. ' + best, 166, 12, 12, 'right');
      frame(1, 14, 166, 82);
      sn.body.forEach(([x, y], i) => { rect(3 + x * 6, 16 + y * 6, 6, 6); if (i === 0) { g.fillStyle = '#fff'; rect(5 + x * 6, 18 + y * 6, 2, 2); g.fillStyle = '#000'; } });
      if (sn.food) { const [x, y] = sn.food; rect(5 + x * 6, 16 + y * 6, 2, 6); rect(3 + x * 6, 18 + y * 6, 6, 2); }
    } else if (sn.state === 'ready') {
      txt('Змейка', 84, 18, 17, 'center'); txt(`Уровень ${level}  ▲▼`, 84, 37, 13, 'center');
      txt('2 4 6 8 — ход', 84, 53, 13, 'center'); txt('Рекорд: ' + best, 84, 69, 13, 'center'); soft('Старт');
    } else {
      txt(sn.msg, 84, 22, 15, 'center'); txt('Счёт: ' + sn.score, 84, 45, 15, 'center'); txt('Рекорд: ' + best, 84, 63, 13, 'center'); soft('Заново');
    }
  },
  sms(now) {
    txt('✎ ' + MODES[mode], 2, 12, 12); txt(String(160 - text.length), 166, 12, 12, 'right'); rect(0, 15, 168, 1);
    const lines = wrap(text, 160).slice(-4);
    lines.forEach((l, i) => txt(l, 2, 29 + i * 14));
    const w = g.measureText(lines[lines.length - 1]).width, y = 18 + (lines.length - 1) * 14;
    if (tap && now < tap.until) rect(2, y + 13, Math.round(w), 1);
    else if (now % 1000 < 550) rect(Math.min(165, Math.round(w) + 3), y, 2, 13);
    soft('Опции');
  },
  opts() { list(OPTS, sel); soft('ОК'); },
  confirm() { wrap(ask.q, 156, 15).forEach((l, i) => txt(l, 84, 25 + i * 18, 15, 'center')); txt('C — нет', 84, 68, 13, 'center'); soft('Да'); },
  number() {
    txt('Номер:', 4, 16, 14); frame(2, 26, 164, 28);
    txt(number + (performance.now() % 1000 < 550 ? '_' : ''), 8, 46, 15);
    txt('* в начале = +', 84, 71, 12, 'center'); soft(text.trim() ? 'Отправить' : 'SMS');
  },
  sending(now) {
    const p = Math.min(1, (now - t0) / 1800);
    txt('Отправка…', 84, 18, 15, 'center');
    const x = 4 + Math.round(p * 130), y = 34;
    frame(x, y, 30, 20); for (let n = 0; n < 15; n++) { rect(x + n, y + Math.round(n * .7), 1, 2); rect(x + 29 - n, y + Math.round(n * .7), 1, 2); }
    frame(10, 68, 148, 10); rect(12, 70, Math.round(144 * p), 6);
    if (p === 1) {
      sent.unshift({ to: number, text }); sent = sent.slice(0, 10); save('n3310sent', sent); setText('');
      go('sent');
      [0, .12, .24, .48, .72, .96, 1.08, 1.2].forEach((t, i) => beep(1760, i === 3 || i === 4 ? .18 : .07, t));
    }
  },
  sent(now) { txt('Сообщение', 84, 34, 16, 'center'); txt('отправлено ✓', 84, 56, 16, 'center'); soft('ОК'); if (now - t0 > 3000) go('menu'); },
  saved(now) { txt('Черновик', 84, 34, 16, 'center'); txt('сохранён ✓', 84, 56, 16, 'center'); soft('ОК'); if (now - t0 > 1800) go('menu'); },
  outbox() {
    const m = sent[outI];
    if (!m) { txt('Нет сообщений', 84, 45, 15, 'center'); return soft('C — назад'); }
    txt(m.to, 2, 12, 12); txt(`${outI + 1}/${sent.length}`, 166, 12, 12, 'right'); rect(0, 15, 168, 1);
    const lines = wrap(m.text, 160), off = lines.length > 4 ? Math.floor((performance.now() - t0) / 1500) % (lines.length - 3) : 0;
    lines.slice(off, off + 4).forEach((l, i) => txt(l, 2, 29 + i * 14));
    soft('Удалить');
  },
  tune() {
    let pos = -1, cur = -1;
    if (play) {
      pos = Math.max(0, (clock() - play.start) / play.unit);
      if (pos >= UNITS) { stopTune(); pos = -1; say('Мелодия окончена'); }
    }
    let u = 0;
    TUNE.forEach(([n, d], i) => {
      const x = 4 + u * 7, w = d * 7 - 1, y = 58 - Math.round((F[n] - 277) / 382 * 40);
      if (pos >= u && pos < u + d) { cur = i; rect(x, y - 2, w, 9); rect(x + Math.floor(w / 2), y + 9, 1, 65 - y - 9); }
      else frame(x, y, w, 5);
      u += d;
    });
    txt(cur < 0 ? 'Nokia Tune' : '♪ ' + TUNE[cur][0], 2, 12, 13); txt(bpm + ' bpm', 166, 12, 12, 'right');
    for (let i = 0; i < 27; i++) {
      const h = cur < 0 ? 1 : 2 + Math.round(Math.abs(Math.sin(i * F[TUNE[cur][0]] / 900 + pos * 5)) * 11);
      rect(3 + i * 6, 80 - h, 4, h);
    }
    soft(play ? 'Стоп' : 'Играть');
  },
  off() {}
};
let last = performance.now();
function loop() {
  const now = performance.now(), dt = Math.min(100, now - last);
  last = now;
  if (screen === 'snake' && sn.state === 'play') {
    sn.acc += dt;
    const speed = 330 - level * 28;
    while (sn.acc >= speed && sn.state === 'play') { sn.acc -= speed; step(); }
  }
  g.fillStyle = '#fff'; rect(0, 0, W, H); g.fillStyle = '#000';
  DRAW[screen](now);
  const img = g.getImageData(0, 0, W, H), d = img.data;
  for (let i = 0; i < d.length; i += 4) {
    const c = d[i] < 140 ? INK : BG;
    d[i] = c[0]; d[i + 1] = c[1]; d[i + 2] = c[2]; d[i + 3] = 255;
  }
  g.putImageData(img, 0, 0);
  requestAnimationFrame(loop);
}

function fit() {
  const used = $('title').offsetHeight + $('hint').offsetHeight + 18;
  const s = Math.max(.3, Math.min((innerHeight - used) / 690, (innerWidth - 16) / 300));
  phone.style.transform = `scale(${s})`;
  $('fit').style.width = 300 * s + 'px';
  $('fit').style.height = 690 * s + 'px';
}
addEventListener('resize', fit);
fit();
loop();
})();
