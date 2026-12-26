(() => {
'use strict';

// Шрифт 5x7: каждая буква — 7 строк, строка — число в base32
const FONT = {};
const addFont = (chars, data) => [...chars].forEach((ch, i) => { FONT[ch] = data.split(' ')[i]; });
addFont('ABCDEFGHIJKLM', 'ehhvhhh uhhuhhu ehggghe uhhhhhu vgguggv vgguggg ehgnhhf hhhvhhh e44444e 72222ic hikokih ggggggv hrllhhh');
addFont('NOPQRSTUVWXYZ', 'hhpljhh ehhhhhe uhhuggg ehhhlid uhhukih fgge11u v444444 hhhhhhe hhhhha4 hhhllla hha4ahh hhha444 v1248gv');
addFont('0123456789', 'ehjlphe 4c4444e eh1248v v2421he 26aiv22 vgu11he 68guhhe v124888 ehhehhe ehhf12c');
addFont('БГДЁЖЗИЙЛПУ', 'vgguhhu vgggggg 6aaaavh a0vgugv lllelll uh161hu hhjlphh a4hjlph 799999h vhhhhhh hhhf1he');
addFont('ФЦЧШЩЪЫЬЭЮЯ', '4ellle4 iiiiiv1 hhhf111 llllllv lllllv1 o88e99e hhhpllp ggguhhu eh171he illtlli fhhf59h');
addFont('.,!?-:+/()<>*#=%@_', '00000cc 0000c48 4444404 eh12404 000v000 0cc0cc0 044v440 01248g0 2488842 8422248 248g842 8421248 04lel40 aavavaa 00v0v00 op248j3 eh1dlle 000000v');
const LAT = 'АВЕКМНОРСТХ', EQ = 'ABEKMHOPCTX';
[...LAT].forEach((ch, i) => { FONT[ch] = FONT[EQ[i]]; });
FONT[' '] = '0000000';

const $ = (id) => document.getElementById(id);
const canvas = $('lcd');
const g = canvas.getContext('2d');
const INK = '#1f2b16', PAPER = '#a9c28a';

function px(x, y, on = true) {
  g.fillStyle = on ? INK : PAPER;
  if (on) g.fillRect(x * 8, y * 8, 7.5, 7.5);
  else g.fillRect(x * 8, y * 8, 8, 8);
}
function rect(x, y, w, h, on = true) {
  for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) px(x + i, y + j, on);
}
function text(str, x, y, on = true) {
  [...String(str)].forEach((ch, n) => {
    const glyph = FONT[ch.toUpperCase()] || FONT['?'];
    for (let r = 0; r < 7; r++) {
      const bits = parseInt(glyph[r], 32);
      for (let c = 0; c < 5; c++) if (bits & (16 >> c)) px(x + n * 6 + c, y + r, on);
    }
  });
}
const center = (s, y, on = true) => text(s, Math.floor((84 - (s.length * 6 - 1)) / 2), y, on);
const soft = (s) => center(s, 41);

function load(key, fallback) {
  try { const v = JSON.parse(localStorage.getItem('n3310-' + key)); return v === null ? fallback : v; }
  catch (e) { return fallback; }
}
function save(key, value) {
  try { localStorage.setItem('n3310-' + key, JSON.stringify(value)); } catch (e) { /* хранилище недоступно */ }
}

let mode = 'menu';
const say = (msg) => { $('status').textContent = msg; canvas.setAttribute('aria-label', 'Экран телефона. ' + msg); };

// ---------- звук ----------
let audio = null, analyser = null, master = null;
let keySound = load('sound', true);
let volume = load('volume', 3);
function initAudio() {
  const AC = window.AudioContext || window.webkitAudioContext;
  if (!AC) return false;
  if (!audio) {
    audio = new AC();
    analyser = audio.createAnalyser();
    analyser.fftSize = 256;
    analyser.smoothingTimeConstant = 0.5;
    master = audio.createGain();
    master.gain.value = volume * 0.04;
    analyser.connect(master);
    master.connect(audio.destination);
  }
  if (audio.state === 'suspended') audio.resume();
  return true;
}
function beep(freq, dur = 0.05) {
  if (!keySound || mode === 'tune' || !initAudio()) return;
  const o = audio.createOscillator(), a = audio.createGain();
  o.type = 'square';
  o.frequency.value = freq;
  a.gain.value = 0.04;
  o.connect(a);
  a.connect(audio.destination);
  o.start();
  o.stop(audio.currentTime + dur);
}

// ---------- меню и подтверждения ----------
const ITEMS = [['ЗМЕЙКА', openSnake], ['НАПИСАТЬ SMS', openSms], ['МЕЛОДИЯ', openTune], ['ОТПРАВЛЕННЫЕ', openSent]];
let menuIndex = 0;
function openMenu() {
  stopTune();
  commitTap();
  mode = 'menu';
  say('Главное меню: ' + ITEMS[menuIndex][0]);
}
let dialog = null;
function ask(lines, yes, no) {
  commitTap();
  dialog = { lines, yes, no };
  mode = 'confirm';
  say(lines.join(' ') + ' МЕНЮ — да, C — нет.');
}

// ---------- змейка ----------
const COLS = 20, ROWS = 9;
let snake, dir, turns, food, score, speed = load('speed', 3), best = load('best', 0), state, acc = 0;
function openSnake() {
  mode = 'snake';
  resetSnake();
  say('Змейка. Стрелки вверх и вниз — скорость, МЕНЮ — старт.');
}
function resetSnake() {
  snake = [{ x: 6, y: 4 }, { x: 5, y: 4 }, { x: 4, y: 4 }];
  dir = { x: 1, y: 0 };
  turns = [];
  score = 0;
  acc = 0;
  state = 'ready';
  placeFood();
}
function placeFood() {
  const free = [];
  for (let x = 0; x < COLS; x++) for (let y = 0; y < ROWS; y++) if (!snake.some((s) => s.x === x && s.y === y)) free.push({ x, y });
  food = free[Math.floor(Math.random() * free.length)] || null;
}
function run() { state = 'run'; say('Игра идёт. Счёт ' + score); }
function pause() { if (mode === 'snake' && state === 'run') { state = 'pause'; say('Пауза. Счёт ' + score); } }
function turn(x, y) {
  if (state === 'over') return;
  if (state !== 'run') run();
  const last = turns[turns.length - 1] || dir;
  if (turns.length < 3 && (x !== 0) !== (last.x !== 0)) turns.push({ x, y });
}
function step() {
  dir = turns.shift() || dir;
  const head = { x: snake[0].x + dir.x, y: snake[0].y + dir.y };
  const eats = food && head.x === food.x && head.y === food.y;
  const body = eats ? snake : snake.slice(0, -1);
  if (head.x < 0 || head.y < 0 || head.x >= COLS || head.y >= ROWS || body.some((s) => s.x === head.x && s.y === head.y)) return endGame(false);
  snake.unshift(head);
  if (!eats) { snake.pop(); return; }
  score += speed;
  beep(1200, 0.07);
  say('Счёт ' + score);
  placeFood();
  if (!food) endGame(true);
}
function endGame(win) {
  state = 'over';
  const record = score > best;
  if (record) { best = score; save('best', best); }
  beep(win ? 1500 : 140, 0.4);
  say((win ? 'Победа! ' : 'Игра окончена. ') + 'Счёт ' + score + (record ? '. Новый рекорд!' : '. Рекорд ' + best) + ' МЕНЮ — заново.');
}
function snakeKey(k) {
  if (k === 'c') {
    if (state === 'ready' || state === 'over') return openMenu();
    pause();
    return ask(['ВЫЙТИ ИЗ', 'ИГРЫ?'], openMenu, () => { mode = 'snake'; say('Пауза. МЕНЮ — продолжить.'); });
  }
  if (k === 'ok' || k === '5') {
    if (state === 'run') pause();
    else if (state === 'over') { resetSnake(); run(); }
    else run();
    return;
  }
  if (state === 'ready' && (k === 'up' || k === 'down')) {
    speed = Math.min(5, Math.max(1, speed + (k === 'up' ? 1 : -1)));
    save('speed', speed);
    return say('Скорость ' + speed);
  }
  if (k === 'up' || k === '2') turn(0, -1);
  if (k === 'down' || k === '8') turn(0, 1);
  if (k === 'left' || k === '4') turn(-1, 0);
  if (k === 'right' || k === '6') turn(1, 0);
}
function drawSnake() {
  text(String(score), 1, 0);
  const hi = 'HI ' + best;
  text(hi, 84 - hi.length * 6, 0);
  rect(0, 8, 84, 1); rect(0, 47, 84, 1); rect(0, 8, 1, 40); rect(83, 8, 1, 40);
  if (state === 'ready') {
    center('ЗМЕЙКА', 12);
    center('СКОРОСТЬ ' + speed, 24);
    center('МЕНЮ:СТАРТ', 36);
    return;
  }
  if (state === 'over') {
    center(food ? 'КОНЕЦ ИГРЫ' : 'ПОБЕДА!', 12);
    center('СЧЕТ ' + score, 24);
    center('МЕНЮ:ЕЩЕ', 36);
    return;
  }
  snake.forEach((s, i) => {
    const x = 2 + s.x * 4, y = 10 + s.y * 4;
    rect(x, y, 3, 3);
    const p = snake[i - 1];
    if (p) rect(x + (p.x - s.x), y + (p.y - s.y), 3, 3);
  });
  if (food) [[1, 0], [0, 1], [2, 1], [1, 2]].forEach(([i, j]) => px(2 + food.x * 4 + i, 10 + food.y * 4 + j));
  if (state === 'pause') { rect(22, 22, 40, 11, false); center('ПАУЗА', 24); }
}

// ---------- SMS ----------
const MAPS = {
  'РУ': { 1: '.,?!1-:()', 2: 'АБВГ2', 3: 'ДЕЁЖЗ3', 4: 'ИЙКЛ4', 5: 'МНОП5', 6: 'РСТУ6', 7: 'ФХЦЧ7', 8: 'ШЩЪЫ8', 9: 'ЬЭЮЯ9', 0: ' 0', '*': '*+=/%@_#' },
  'EN': { 1: '.,?!1-:()', 2: 'ABC2', 3: 'DEF3', 4: 'GHI4', 5: 'JKL5', 6: 'MNO6', 7: 'PQRS7', 8: 'TUV8', 9: 'WXYZ9', 0: ' 0', '*': '*+=/%@_#' }
};
const LANGS = ['РУ', 'EN', '123'];
let draft = String(load('draft', '')), lang = 'РУ', tap = null, scroll = 0, option = 0, number = '', sendTimer = 0;
const OPTIONS = ['ОТПРАВИТЬ', 'ОЧИСТИТЬ', 'ВЫЙТИ'];
function openSms() {
  mode = 'sms';
  scroll = 0;
  say('Редактор SMS, язык ' + lang + '. Набрано ' + draft.length + ' из 160.');
}
function commitTap() { tap = null; }
function setDraft(value) {
  draft = value.slice(0, 160);
  scroll = 0;
  save('draft', draft);
  say('Текст: ' + (draft || 'пусто') + '. ' + draft.length + ' из 160.');
}
function addChar(ch) {
  commitTap();
  if (draft.length >= 160) return say('Достигнут предел 160 символов.');
  setDraft(draft + ch);
}
function askClear() {
  if (!draft) return say('Текст уже пуст.');
  ask(['УДАЛИТЬ', 'ТЕКСТ?'], () => { setDraft(''); mode = 'sms'; }, () => { mode = 'sms'; say('Текст сохранён.'); });
}
function smsKey(k) {
  if (k === 'c') {
    commitTap();
    if (draft) setDraft(draft.slice(0, -1)); else openMenu();
  } else if (k === 'ok') {
    commitTap(); option = 0; mode = 'options'; say('Опции: ' + OPTIONS[0]);
  } else if (k === 'up') scroll = Math.min(Math.max(0, wrap(draft + '_').length - 3), scroll + 1);
  else if (k === 'down') scroll = Math.max(0, scroll - 1);
  else if (k === '#') {
    commitTap();
    lang = LANGS[(LANGS.indexOf(lang) + 1) % LANGS.length];
    say('Режим ввода ' + lang);
  } else if (lang === '123') addChar(k);
  else {
    const set = MAPS[lang][k];
    if (!set) return;
    const now = performance.now();
    if (tap && tap.key === k && now - tap.time < 1000) {
      tap.index = (tap.index + 1) % set.length;
      tap.time = now;
      setDraft(draft.slice(0, -1) + set[tap.index]);
    } else if (draft.length < 160) {
      addChar(set[0]);
      tap = { key: k, index: 0, time: now };
    } else say('Достигнут предел 160 символов.');
  }
}
function wrap(s) {
  const lines = [];
  let rest = s;
  while (rest.length > 14) {
    let cut = rest.lastIndexOf(' ', 13) + 1;
    if (cut <= 0) cut = 14;
    lines.push(rest.slice(0, cut));
    rest = rest.slice(cut);
  }
  lines.push(rest);
  return lines;
}
function drawSms() {
  text(lang, 0, 0);
  const count = String(160 - draft.length);
  text(count, 84 - count.length * 6, 0);
  rect(0, 8, 84, 1);
  const blink = Math.floor(performance.now() / 450) % 2;
  const lines = wrap(draft + '_');
  const end = lines.length - scroll;
  const shown = lines.slice(Math.max(0, end - 3), end);
  shown.forEach((line, i) => {
    const hide = !blink && scroll === 0 && i === shown.length - 1;
    text(hide ? line.slice(0, -1) : line, 0, 11 + i * 9);
  });
  if (tap && performance.now() - tap.time < 1000) rect(30, 6, 24, 1);
  soft('ОПЦИИ');
}
function optionsKey(k) {
  if (k === 'up' || k === 'down') {
    option = (option + (k === 'up' ? 2 : 1)) % 3;
    say('Опции: ' + OPTIONS[option]);
  } else if (k === 'c') openSms();
  else if (k === 'ok') {
    if (option === 0) {
      if (!draft.trim()) { openSms(); return say('Нельзя отправить пустое сообщение.'); }
      number = ''; mode = 'number'; say('Введите номер (минимум 3 цифры) и нажмите МЕНЮ.');
    } else if (option === 1) { mode = 'sms'; askClear(); }
    else openMenu();
  }
}
function numberKey(k) {
  if (/^[0-9*#]$/.test(k) && number.length < 13) number += k;
  else if (k === 'c') { if (!number) return openSms(); number = number.slice(0, -1); }
  else if (k === 'ok') {
    if (number.length < 3) return say('Номер слишком короткий.');
    mode = 'sending';
    say('Отправка сообщения…');
    sendTimer = setTimeout(() => {
      const list = load('sent', []);
      list.unshift({ to: number, body: draft });
      save('sent', list.slice(0, 20));
      setDraft('');
      mode = 'done';
      beep(1000, 0.15);
      say('Сообщение отправлено на номер ' + number + ' (имитация).');
    }, 1600);
    return;
  }
  say('Номер: ' + (number || 'пусто'));
}

// ---------- отправленные ----------
let sent = [], sentIndex = 0, page = 0;
function openSent() { sent = load('sent', []); sentIndex = 0; mode = 'sent'; announceSent(); }
function announceSent() {
  page = 0;
  const m = sent[sentIndex];
  say(m ? 'Сообщение ' + (sentIndex + 1) + ' из ' + sent.length + ' для ' + m.to + ': ' + m.body + '. МЕНЮ — удалить.' : 'Отправленных сообщений нет.');
}
function sentKey(k) {
  if (k === 'c') return openMenu();
  if (!sent.length) return;
  if (k === 'up' || k === 'down') {
    sentIndex = (sentIndex + (k === 'up' ? sent.length - 1 : 1)) % sent.length;
    announceSent();
  } else if (k === '#') page = (page + 1) % Math.ceil(wrap(sent[sentIndex].body).length / 2);
  else if (k === 'ok') ask(['УДАЛИТЬ', 'СООБЩЕНИЕ?'], () => {
    sent.splice(sentIndex, 1);
    save('sent', sent);
    sentIndex = 0;
    mode = 'sent';
    announceSent();
  }, () => { mode = 'sent'; announceSent(); });
}
function drawSent() {
  const m = sent[sentIndex];
  if (!m) { center('ПУСТО', 18); return soft('C:НАЗАД'); }
  const head = (sentIndex + 1) + '/' + sent.length;
  text(head, 0, 0);
  rect(0, 8, 84, 1);
  text(m.to.slice(0, 14), 0, 11);
  const lines = wrap(m.body);
  lines.slice(page * 2, page * 2 + 2).forEach((l, i) => text(l, 0, 21 + i * 9));
  if (lines.length > 2) text('#>', 72, 0);
  soft('УДАЛИТЬ');
}

// ---------- мелодия ----------
const NOTES = [['E5', 659.25, .5], ['D5', 587.33, .5], ['F#4', 369.99, 1], ['G#4', 415.3, 1], ['C#5', 554.37, .5], ['B4', 493.88, .5], ['D4', 293.66, 1], ['E4', 329.63, 1], ['B4', 493.88, .5], ['A4', 440, .5], ['C#4', 277.18, 1], ['E4', 329.63, 1], ['A4', 440, 3]];
const BEAT = 0.333;
const BEATS = NOTES.reduce((s, n) => s + n[2], 0);
const LENGTH = BEATS * BEAT;
let playing = false, position = 0, startAt = 0, loop = false, voices = [];
function openTune() { mode = 'tune'; position = 0; say('Мелодия Nokia Tune. МЕНЮ — играть.'); }
function silence() {
  voices.forEach((o) => { try { o.stop(); } catch (e) { /* уже остановлен */ } o.disconnect(); });
  voices = [];
}
function playTune() {
  if (!initAudio()) return say('Браузер не поддерживает звук.');
  silence();
  const now = audio.currentTime + 0.03;
  startAt = now - position;
  let t = 0;
  NOTES.forEach(([, freq, beats]) => {
    const dur = beats * BEAT, from = Math.max(t, position), to = t + dur * 0.92;
    t += dur;
    if (to <= from) return;
    const o = audio.createOscillator();
    o.type = 'square';
    o.frequency.value = freq;
    o.connect(analyser);
    o.start(startAt + from);
    o.stop(startAt + to);
    voices.push(o);
  });
  playing = true;
  say('Играет Nokia Tune.');
}
function pauseTune() {
  if (!playing) return;
  position = Math.max(0, audio.currentTime - startAt);
  playing = false;
  silence();
  say('Мелодия на паузе.');
}
function stopTune() {
  playing = false;
  position = 0;
  silence();
}
function tuneKey(k) {
  if (k === 'ok' || k === '5') { if (playing) pauseTune(); else playTune(); }
  else if (k === 'c') {
    if (playing || position > 0) { stopTune(); say('Мелодия остановлена. C ещё раз — в меню.'); }
    else openMenu();
  } else if (k === 'up' || k === 'down') {
    volume = Math.min(5, Math.max(0, volume + (k === 'up' ? 1 : -1)));
    save('volume', volume);
    if (master) master.gain.value = volume * 0.04;
    say('Громкость ' + volume + ' из 5.');
  } else if (k === '0') { loop = !loop; say('Повтор ' + (loop ? 'включён' : 'выключен')); }
}
function drawTune() {
  const at = playing ? Math.max(0, audio.currentTime - startAt) : position;
  let t = 0, current = '';
  NOTES.forEach(([name, freq, beats]) => {
    const x = 2 + Math.round(t / BEATS * 80), w = Math.max(2, Math.round(beats / BEATS * 80) - 1);
    const y = 24 - Math.round(Math.log2(freq / 277) * 11);
    const active = (playing || position > 0) && at >= t * BEAT && at < (t + beats) * BEAT;
    rect(x, y, w, active ? 3 : 1);
    if (active) current = name;
    t += beats;
  });
  text('TUNE' + (loop ? ' *' : ''), 0, 0);
  const label = current || 'V' + volume;
  text(label, 84 - label.length * 6, 0);
  const data = new Uint8Array(analyser ? analyser.frequencyBinCount : 128);
  if (analyser && playing) analyser.getByteFrequencyData(data);
  for (let i = 0; i < 21; i++) {
    const h = 1 + Math.round(data[1 + i * 2] / 255 * 9);
    rect(i * 4, 38 - h, 3, h);
  }
  rect(0, 39, Math.round(Math.min(1, at / LENGTH) * 84), 1);
  soft(playing ? 'ПАУЗА' : 'ИГРАТЬ');
}

// ---------- ввод ----------
function press(k) {
  beep(k === 'ok' ? 900 : 700, 0.035);
  if (mode === 'menu') {
    if (k === 'up' || k === 'down') {
      menuIndex = (menuIndex + (k === 'up' ? ITEMS.length - 1 : 1)) % ITEMS.length;
      say('Меню: ' + ITEMS[menuIndex][0]);
    } else if (k === 'ok') ITEMS[menuIndex][1]();
    else if (ITEMS[k - 1]) { menuIndex = k - 1; ITEMS[menuIndex][1](); }
  } else if (mode === 'confirm') {
    if (k === 'ok') dialog.yes(); else if (k === 'c') dialog.no();
  } else if (mode === 'snake') snakeKey(k);
  else if (mode === 'sms') smsKey(k);
  else if (mode === 'options') optionsKey(k);
  else if (mode === 'number') numberKey(k);
  else if (mode === 'done') { if (k === 'ok' || k === 'c') openMenu(); }
  else if (mode === 'sending') { if (k === 'c') { clearTimeout(sendTimer); openSms(); say('Отправка отменена.'); } }
  else if (mode === 'sent') sentKey(k);
  else if (mode === 'tune') tuneKey(k);
}

let holdTimer = 0, held = false;
document.querySelectorAll('[data-key]').forEach((b) => {
  b.addEventListener('mousedown', (e) => e.preventDefault());
  b.addEventListener('click', (e) => {
    if (held && e.detail !== 0) { held = false; return; }
    held = false;
    press(b.dataset.key);
  });
  if (b.dataset.key === 'c') {
    b.addEventListener('pointerdown', () => {
      held = false;
      holdTimer = setTimeout(() => { if (mode === 'sms' && draft) { held = true; askClear(); } }, 700);
    });
    ['pointerup', 'pointerleave', 'pointercancel'].forEach((ev) => b.addEventListener(ev, () => clearTimeout(holdTimer)));
  }
});

const KEYS = { Enter: 'ok', Backspace: 'c', ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right' };
function flash(k) {
  const b = document.querySelector('[data-key="' + k + '"]');
  if (!b) return;
  b.classList.add('pressed');
  setTimeout(() => b.classList.remove('pressed'), 120);
}
document.addEventListener('keydown', (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const onButton = e.target.tagName === 'BUTTON';
  if (onButton && (e.key === 'Enter' || e.key === ' ')) return;
  if (e.repeat && (e.key === 'Enter' || e.key === 'Escape')) return;
  let k = KEYS[e.key] || (/^[0-9*#]$/.test(e.key) ? e.key : null);
  if (e.key === 'Escape') {
    e.preventDefault();
    clearTimeout(sendTimer);
    if (mode === 'snake' && (state === 'run' || state === 'pause')) return press('c');
    return openMenu();
  }
  if (mode === 'sms') {
    if (e.key === 'Delete') { e.preventDefault(); return askClear(); }
    const ch = e.key.toUpperCase();
    if (!k && e.key.length === 1 && FONT[ch]) { e.preventDefault(); return addChar(ch); }
  }
  if (e.key === ' ' && mode === 'snake') k = '5';
  else if (e.key === ' ' && mode === 'tune') k = 'ok';
  if (!k) return;
  e.preventDefault();
  flash(k);
  press(k);
});

$('sound').addEventListener('click', () => { keySound = !keySound; save('sound', keySound); showSound(); });
function showSound() {
  $('sound').textContent = 'Звук клавиш: ' + (keySound ? 'вкл' : 'выкл');
  $('sound').setAttribute('aria-pressed', String(keySound));
}
document.addEventListener('visibilitychange', () => { if (document.hidden) { pause(); pauseTune(); } });
window.addEventListener('blur', pause);

// ---------- отрисовка ----------
function drawList(title, items, index) {
  center(title, 0);
  rect(0, 8, 84, 1);
  const first = Math.min(Math.max(0, index - 1), Math.max(0, items.length - 3));
  items.slice(first, first + 3).forEach((item, i) => {
    const y = 11 + i * 10, on = first + i === index;
    if (on) rect(0, y - 1, 84, 9);
    text(item, 1, y, !on);
  });
  soft('ВЫБРАТЬ');
}
let last = performance.now();
function frame(now) {
  const dt = Math.min(100, now - last);
  last = now;
  if (mode === 'snake' && state === 'run') {
    acc += dt;
    const interval = 330 - speed * 45;
    if (acc >= interval) { acc -= interval; step(); }
  }
  if (playing && audio.currentTime - startAt >= LENGTH) {
    stopTune();
    if (loop) playTune(); else say('Мелодия закончилась.');
  }
  g.fillStyle = PAPER;
  g.fillRect(0, 0, canvas.width, canvas.height);
  if (mode === 'menu') drawList('МЕНЮ ' + (menuIndex + 1), ITEMS.map((i) => i[0]), menuIndex);
  else if (mode === 'options') drawList('ОПЦИИ', OPTIONS, option);
  else if (mode === 'confirm') {
    dialog.lines.forEach((l, i) => center(l, 8 + i * 10));
    center('МЕНЮ:ДА', 32);
    center('C:НЕТ', 41);
  } else if (mode === 'snake') drawSnake();
  else if (mode === 'sms') drawSms();
  else if (mode === 'number') {
    center('НОМЕР:', 4);
    text(number + '_', 0, 18);
    soft('ОТПРАВИТЬ');
  } else if (mode === 'sending') {
    center('ОТПРАВКА', 12);
    const n = Math.floor(now / 200) % 4;
    for (let i = 0; i <= n; i++) rect(28 + i * 8, 28, 4, 4);
  } else if (mode === 'done') {
    center('СООБЩЕНИЕ', 12);
    center('ОТПРАВЛЕНО', 23);
    soft('OK');
  } else if (mode === 'sent') drawSent();
  else if (mode === 'tune') drawTune();
  requestAnimationFrame(frame);
}
showSound();
requestAnimationFrame(frame);
})();
