(() => {
'use strict';
const $ = id => document.getElementById(id);
const cv = $('lcd'), g = cv.getContext('2d', { willReadFrequently: true });
const BG = [169, 194, 63], FG = [31, 42, 18];

const load = (k, d) => { try { const v = JSON.parse(memoryStore.getItem('n3310-' + k)); return v ?? d; } catch { return d; } };
const save = (k, v) => { try { memoryStore.setItem('n3310-' + k, JSON.stringify(v)); } catch {} };

let screen = 'idle', menuI = 0, listI = 0, keySound = load('sound', true);
let messages = load('msgs', []), record = load('record', 0);
let dialog = null, note = null;

/* ---------- клавиатура телефона ---------- */
const KEYS = [
  ['1','.,!?',''],['2','abc','абвг'],['3','def','дежз'],
  ['4','ghi','ийкл'],['5','jkl','мноп'],['6','mno','рсту'],
  ['7','pqrs','фхцч'],['8','tuv','шщъы'],['9','wxyz','ьэюя'],
  ['*','+',''],['0','␣',''],['#','⇧','']
];
const NAMES = { '*': 'звёздочка: знаки', '#': 'решётка: регистр и язык', '0': '0, пробел' };
KEYS.forEach(([k, lat, ru], i) => {
  const col = i % 3, row = Math.floor(i / 3);
  const b = document.createElement('button');
  b.className = 'key';
  b.dataset.k = k;
  b.setAttribute('aria-label', NAMES[k] || `${k} ${ru} ${lat}`);
  b.innerHTML = `<b>${k}</b><span>${lat}${ru ? `<em>${ru}</em>` : ''}</span>`;
  b.style.left = [47, 117, 187][col] + 'px';
  b.style.top = 390 + row * 60 + (col === 1 ? 10 : 0) - (row === 3 && col !== 1 ? 5 : 0) + 'px';
  b.style.setProperty('--r', [12, 0, -12][col] + 'deg');
  $('keys').append(b);
});

/* ---------- звук ---------- */
let ac, master, analyser;
function audio() {
  if (!ac) {
    const C = window.AudioContext || window.webkitAudioContext;
    if (!C) return null;
    ac = new C();
    master = ac.createGain();
    master.gain.value = 0.09;
    analyser = ac.createAnalyser();
    analyser.fftSize = 512;
    analyser.smoothingTimeConstant = 0.6;
    master.connect(analyser);
    analyser.connect(ac.destination);
  }
  if (ac.state === 'suspended') ac.resume();
  return ac;
}
function tone(freq, at, dur) {
  const o = ac.createOscillator(), v = ac.createGain();
  o.type = 'square';
  o.frequency.value = freq;
  v.gain.setValueAtTime(0, at);
  v.gain.linearRampToValueAtTime(1, at + 0.005);
  v.gain.setValueAtTime(1, at + dur * 0.85);
  v.gain.linearRampToValueAtTime(0, at + dur);
  o.connect(v); v.connect(master);
  o.start(at); o.stop(at + dur + 0.02);
  return o;
}
const beep = (f = 880, d = 0.05) => { if (keySound && audio()) tone(f, ac.currentTime, d); };

/* ---------- рингтон Nokia Tune (Gran Vals, Ф. Таррега) ---------- */
const E = 60 / 180 / 2, Q = E * 2;
const TUNE = [['E5',659.3,E],['D5',587.3,E],['F#4',370,Q],['G#4',415.3,Q],['C#5',554.4,E],['B4',493.9,E],['D4',293.7,Q],['E4',329.6,Q],['B4',493.9,E],['A4',440,E],['C#4',277.2,Q],['E4',329.6,Q],['A4',440,Q * 2]];
let t = 0;
const STARTS = TUNE.map(n => { const s = t; t += n[2]; return s; });
const TOTAL = t + 0.5;
const ring = { playing: false, pos: 0, t0: 0, nodes: [], loop: false, mode: 0 };
const MODES = ['Спектр', 'Волна', 'Ноты'];
function ringPlay() {
  if (!audio()) { toast('Звук недоступен'); return; }
  ring.t0 = ac.currentTime + 0.05 - ring.pos;
  TUNE.forEach((n, i) => {
    const end = STARTS[i] + n[2];
    if (end <= ring.pos + 0.02) return;
    const from = Math.max(STARTS[i], ring.pos);
    ring.nodes.push(tone(n[1], ring.t0 + from, end - from));
  });
  ring.playing = true;
  requestAnimationFrame(ringFrame);
}
function ringHalt(reset) {
  if (ring.playing) ring.pos = Math.max(0, ac.currentTime - ring.t0);
  ring.nodes.forEach(o => { try { o.stop(); } catch {} });
  ring.nodes = [];
  ring.playing = false;
  if (reset) ring.pos = 0;
}
function ringFrame() {
  if (!ring.playing) return;
  ring.pos = Math.max(0, ac.currentTime - ring.t0);
  if (ring.pos >= TOTAL) {
    ringHalt(true);
    if (ring.loop) { ringPlay(); return; }
  }
  render();
  if (ring.playing) requestAnimationFrame(ringFrame);
}

/* ---------- змейка ---------- */
const W = 27, H = 12;
let sn = null, level = load('level', 3), timer = null;
function newSnake() {
  clearTimeout(timer);
  sn = { body: [[8,6],[7,6],[6,6],[5,6]], dir: [1,0], queue: [], score: 0, state: 'run', food: null };
  placeFood();
  screen = 'snake';
  step();
  say('Игра началась');
}
function placeFood() {
  const free = [];
  for (let x = 0; x < W; x++) for (let y = 0; y < H; y++) if (!sn.body.some(p => p[0] === x && p[1] === y)) free.push([x, y]);
  sn.food = free[Math.floor(Math.random() * free.length)] || null;
}
function step() {
  clearTimeout(timer);
  timer = setTimeout(() => {
    if (screen !== 'snake' || sn.state !== 'run') return;
    if (sn.queue.length) sn.dir = sn.queue.shift();
    const h = [sn.body[0][0] + sn.dir[0], sn.body[0][1] + sn.dir[1]];
    const eat = sn.food && h[0] === sn.food[0] && h[1] === sn.food[1];
    const rest = eat ? sn.body : sn.body.slice(0, -1);
    if (h[0] < 0 || h[1] < 0 || h[0] >= W || h[1] >= H || rest.some(p => p[0] === h[0] && p[1] === h[1])) return endGame('Игра окончена');
    sn.body = [h, ...rest];
    if (eat) {
      sn.score += level;
      beep(1320, 0.07);
      placeFood();
      if (!sn.food) return endGame('Победа!');
    }
    render();
    step();
  }, 330 - level * 32);
}
function endGame(title) {
  sn.state = 'over';
  sn.title = title;
  sn.isRecord = sn.score > record;
  if (sn.isRecord) { record = sn.score; save('record', record); }
  beep(180, 0.35);
  say(`${title}. Счёт ${sn.score}`);
  render();
}
function pause() { if (screen === 'snake' && sn.state === 'run') { sn.state = 'pause'; clearTimeout(timer); say('Пауза'); render(); } }
function turn(x, y) {
  if (sn.state !== 'run') return;
  const last = sn.queue[sn.queue.length - 1] || sn.dir;
  if (sn.queue.length < 2 && last[0] !== -x && last[1] !== -y) sn.queue.push([x, y]);
}

/* ---------- SMS ---------- */
const INPUT = ['Абв', 'абв', 'АБВ', 'Abc', 'abc', '123'];
const RU = { 1: '.,?!-:1', 2: 'абвг2', 3: 'дежзё3', 4: 'ийкл4', 5: 'мноп5', 6: 'рсту6', 7: 'фхцч7', 8: 'шщъы8', 9: 'ьэюя9', 0: ' 0', '*': '.,?!@+-()/:;"*' };
const EN = { ...RU, 2: 'abc2', 3: 'def3', 4: 'ghi4', 5: 'jkl5', 6: 'mno6', 7: 'pqrs7', 8: 'tuv8', 9: 'wxyz9' };
const sms = { text: load('draft', ''), cur: 0, input: 0, tap: null, tapTimer: null, number: '' };
sms.cur = sms.text.length;
const limit = s => /[^\x00-\x7f]/.test(s) ? 70 : 160;
function commit() { clearTimeout(sms.tapTimer); sms.tap = null; }
function caseOf(ch) {
  const m = INPUT[sms.input];
  if (m === 'АБВ') return ch.toUpperCase();
  if (m === 'абв' || m === 'abc') return ch;
  const before = sms.text.slice(0, sms.cur);
  return !before || /[.!?]\s*$/.test(before) ? ch.toUpperCase() : ch;
}
function insert(ch) {
  if (sms.text.length >= 459) { toast('Сообщение заполнено'); return false; }
  sms.text = sms.text.slice(0, sms.cur) + ch + sms.text.slice(sms.cur);
  sms.cur += ch.length;
  save('draft', sms.text);
  return true;
}
function erase() {
  commit();
  if (!sms.cur) return;
  sms.text = sms.text.slice(0, sms.cur - 1) + sms.text.slice(sms.cur);
  sms.cur--;
  save('draft', sms.text);
}
function multitap(k) {
  if (INPUT[sms.input] === '123' && k !== '*') { commit(); insert(k); return; }
  const set = (sms.input >= 3 ? EN : RU)[k];
  if (sms.tap && sms.tap.key === k) {
    clearTimeout(sms.tapTimer);
    sms.tap.i = (sms.tap.i + 1) % set.length;
    const upper = sms.tap.upper;
    const ch = upper ? set[sms.tap.i].toUpperCase() : set[sms.tap.i];
    sms.text = sms.text.slice(0, sms.cur - 1) + ch + sms.text.slice(sms.cur);
    save('draft', sms.text);
  } else {
    commit();
    const ch = caseOf(set[0]);
    if (!insert(ch)) return;
    sms.tap = { key: k, i: 0, upper: ch !== set[0] };
  }
  sms.tapTimer = setTimeout(() => { commit(); render(); }, 900);
}
function store(kind, number) {
  messages.unshift({ kind, number, text: sms.text, time: new Date().toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' }) });
  messages = messages.slice(0, 20);
  save('msgs', messages);
}
function clearDraft() { commit(); sms.text = ''; sms.cur = 0; save('draft', ''); }
function send() {
  screen = 'sending';
  sms.sentAt = performance.now();
  say('Отправка сообщения');
  const anim = setInterval(() => {
    if (screen !== 'sending') { clearInterval(anim); return; }
    if (performance.now() - sms.sentAt > 1800) {
      clearInterval(anim);
      store('out', sms.number);
      clearDraft();
      sms.number = '';
      screen = 'menu';
      toast('Сообщение отправлено');
      beep(1500, 0.12);
    }
    render();
  }, 100);
}

/* ---------- меню и окна ---------- */
const MENU = ['Змейка', 'Сообщения', 'Рингтон', 'Звук клавиш'];
const SMSMENU = ['Написать SMS', 'Сохранённые'];
const OPTIONS = ['Отправить', 'Сохранить', 'Очистить всё', 'В меню'];
function say(s) { $('live').textContent = s; }
function toast(text) {
  note = { text, until: Date.now() + 1600 };
  say(text);
  setTimeout(render, 1700);
}
function ask(text, yes) { dialog = { text, yes, back: screen }; screen = 'confirm'; say(text + ' Синяя клавиша — да, C — нет.'); }
function go(s) { screen = s; listI = 0; }
function home() {
  commit();
  if (ring.playing || ring.pos) ringHalt(true);
  pause();
  go('idle');
}

function press(k) {
  if (k === 'power') {
    if (screen === 'off') { screen = 'boot'; beep(660, 0.15); setTimeout(() => { if (screen === 'boot') { screen = 'idle'; render(); say('Телефон включён'); } }, 1100); }
    else { home(); screen = 'off'; note = null; say('Телефон выключен'); }
    return render();
  }
  if (screen === 'off' || screen === 'boot' || screen === 'sending') return;
  note = null;
  beep(k === 'navi' ? 1047 : 880, 0.03);
  const ud = k === 'up' ? -1 : k === 'down' ? 1 : 0;
  const wrap = (i, n) => (i + ud + n) % n;

  switch (screen) {
    case 'idle':
      if (k === 'navi' || ud) go('menu');
      break;
    case 'menu':
      if (ud) menuI = wrap(menuI, MENU.length);
      else if (/^[1-4]$/.test(k)) menuI = k - 1;
      else if (k === 'c') go('idle');
      else if (k === 'navi') {
        if (menuI === 0) go('level');
        else if (menuI === 1) go('smsmenu');
        else if (menuI === 2) { go('ring'); ringPlay(); }
        else { keySound = !keySound; save('sound', keySound); toast(keySound ? 'Звук клавиш включён' : 'Звук клавиш выключен'); }
      }
      break;
    case 'level':
      if (ud) { level = Math.min(8, Math.max(1, level - ud)); save('level', level); }
      else if (/^[1-8]$/.test(k)) { level = +k; save('level', level); }
      else if (k === 'navi') newSnake();
      else if (k === 'c') go('menu');
      else if (k === '*') ask('Сбросить рекорд?', () => { record = 0; save('record', 0); screen = 'level'; toast('Рекорд сброшен'); });
      break;
    case 'snake':
      if (k === '2' || k === 'up') turn(0, -1);
      else if (k === '8' || k === 'down') turn(0, 1);
      else if (k === '4' || k === 'left') turn(-1, 0);
      else if (k === '6' || k === 'right') turn(1, 0);
      else if (k === 'navi' || k === '5') {
        if (sn.state === 'over') newSnake();
        else if (sn.state === 'pause') { sn.state = 'run'; say('Продолжаем'); step(); }
        else pause();
      } else if (k === 'c') {
        if (sn.state === 'over') go('level');
        else { pause(); ask('Выйти из игры?', () => go('level')); }
      }
      break;
    case 'smsmenu':
      if (ud) listI = wrap(listI, 2);
      else if (k === 'c') go('menu');
      else if (k === 'navi') {
        if (listI === 0) { sms.cur = sms.text.length; go('write'); }
        else go('saved');
      }
      break;
    case 'write':
      if (/^[0-9*]$/.test(k)) multitap(k);
      else if (k === '#') { commit(); sms.input = (sms.input + 1) % INPUT.length; }
      else if (k === 'c') { if (sms.text) erase(); else go('smsmenu'); }
      else if (ud || k === 'left' || k === 'right') { commit(); sms.cur = Math.max(0, Math.min(sms.text.length, sms.cur + (ud || (k === 'left' ? -1 : 1)))); }
      else if (k === 'navi') { commit(); go('options'); }
      break;
    case 'options':
      if (ud) listI = wrap(listI, OPTIONS.length);
      else if (k === 'c') screen = 'write';
      else if (k === 'navi') {
        if (listI === 0) { if (sms.text.trim()) screen = 'number'; else { screen = 'write'; toast('Сообщение пустое'); } }
        else if (listI === 1) { if (sms.text.trim()) { store('draft', ''); go('smsmenu'); toast('Сохранено'); } else { screen = 'write'; toast('Сообщение пустое'); } }
        else if (listI === 2) { screen = 'write'; ask('Очистить текст?', () => { clearDraft(); screen = 'write'; }); }
        else go('menu');
      }
      break;
    case 'number':
      if (/^[0-9*#]$/.test(k)) { if (sms.number.length < 16) sms.number += k === '*' ? '+' : k; }
      else if (k === 'c') { if (sms.number) sms.number = sms.number.slice(0, -1); else screen = 'write'; }
      else if (k === 'navi') { if (/\d{2,}/.test(sms.number)) send(); else toast('Введите номер'); }
      break;
    case 'saved':
      if (ud && messages.length) listI = wrap(listI, messages.length);
      else if (k === 'c') go('smsmenu');
      else if (k === 'navi' && messages.length) { screen = 'read'; dialog = { scroll: 0 }; }
      break;
    case 'read':
      if (ud) dialog.scroll = Math.max(0, Math.min(dialog.max || 0, dialog.scroll + ud));
      else if (k === 'c') screen = 'saved';
      else if (k === 'navi') {
        const i = listI;
        ask('Удалить SMS?', () => { messages.splice(i, 1); save('msgs', messages); go('saved'); toast('Удалено'); });
      }
      break;
    case 'ring':
      if (k === 'navi' || k === '5') { if (ring.playing) { ringHalt(false); say('Пауза'); } else { ringPlay(); say('Играет Nokia Tune'); } }
      else if (k === 'c') { if (ring.playing || ring.pos) { ringHalt(true); say('Стоп'); } else go('menu'); }
      else if (ud) ring.mode = wrap(ring.mode, MODES.length);
      else if (k === '#') { ring.loop = !ring.loop; say(ring.loop ? 'Повтор включён' : 'Повтор выключен'); }
      break;
    case 'confirm':
      if (k === 'navi') dialog.yes();
      else if (k === 'c') screen = dialog.back;
      break;
  }
  render();
  announce();
}
function announce() {
  if (note) return;
  if (screen === 'menu') say('Меню: ' + MENU[menuI]);
  else if (screen === 'smsmenu') say(SMSMENU[listI]);
  else if (screen === 'options') say(OPTIONS[listI]);
  else if (screen === 'level') say('Уровень ' + level);
  else if (screen === 'write') say('Текст: ' + (sms.text || 'пусто'));
  else if (screen === 'number') say('Номер: ' + sms.number);
  else if (screen === 'saved') say(messages[listI] ? messages[listI].text : 'Нет сообщений');
}

/* ---------- рисование ---------- */
const font = s => { g.font = `bold ${s}px Arial, Helvetica, sans-serif`; };
function text(s, x, y, align = 'left', size = 12) { font(size); g.textAlign = align; g.fillText(s, x, y); }
const rect = (x, y, w, h) => g.fillRect(x, y, w, h);
function inverted(fn) { g.globalCompositeOperation = 'destination-out'; fn(); g.globalCompositeOperation = 'source-over'; }
function header(title, right = '') { text(title, 2, 12); if (right) text(right, 166, 12, 'right'); rect(0, 15, 168, 1); }
const soft = s => text(s, 84, 93, 'center', 13);
function list(items, sel) {
  const top = Math.max(0, Math.min(sel - 3, items.length - 4));
  items.slice(top, top + 4).forEach((s, i) => {
    const y = 17 + i * 15, on = top + i === sel;
    if (on) rect(0, y, 168, 15);
    font(12);
    while (g.measureText(s).width > 160) s = s.slice(0, -2) + '…';
    if (on) inverted(() => text(s, 4, y + 12)); else text(s, 4, y + 12);
  });
}
function wrapText(s) {
  font(12);
  const lines = [];
  let a = 0;
  for (let i = 0; i < s.length; i++) {
    if (s[i] === '\n') { lines.push([a, i]); a = i + 1; }
    else if (g.measureText(s.slice(a, i + 1)).width > 160) {
      const sp = s.lastIndexOf(' ', i);
      const cut = sp >= a ? sp + 1 : i;
      lines.push([a, cut]); a = cut;
    }
  }
  lines.push([a, s.length]);
  return lines;
}
function icon(i) {
  const cx = 84;
  g.lineWidth = 3;
  if (i === 0) {
    [[-30,44],[-22,44],[-14,44],[-14,36],[-14,28],[-6,28],[2,28],[2,36],[2,44],[10,44]].forEach(([x, y]) => rect(cx + x, y, 7, 7));
    rect(cx + 24, 44, 5, 5);
  } else if (i === 1) {
    g.strokeRect(cx - 25, 25, 50, 29);
    g.beginPath(); g.moveTo(cx - 24, 26); g.lineTo(cx, 43); g.lineTo(cx + 24, 26); g.stroke();
  } else if (i === 2) {
    rect(cx - 10, 26, 3, 24); rect(cx + 14, 22, 3, 24); g.beginPath(); g.moveTo(cx - 10, 26); g.lineTo(cx + 17, 21); g.lineTo(cx + 17, 27); g.lineTo(cx - 10, 32); g.fill();
    g.beginPath(); g.ellipse(cx - 14, 50, 8, 5, -0.3, 0, 7); g.ellipse(cx + 10, 46, 8, 5, -0.3, 0, 7); g.fill();
  } else {
    rect(cx - 22, 32, 10, 14); g.beginPath(); g.moveTo(cx - 13, 32); g.lineTo(cx + 1, 22); g.lineTo(cx + 1, 56); g.lineTo(cx - 13, 46); g.fill();
    if (keySound) [9, 18].forEach(r => { g.beginPath(); g.arc(cx + 2, 39, r, -0.9, 0.9); g.stroke(); });
    else { g.beginPath(); g.moveTo(cx + 8, 31); g.lineTo(cx + 24, 47); g.moveTo(cx + 24, 31); g.lineTo(cx + 8, 47); g.stroke(); }
  }
}
function drawRing() {
  header('Nokia Tune', (ring.loop ? '↻ ' : '') + MODES[ring.mode]);
  const idx = ring.pos ? STARTS.reduce((a, s, i) => s <= ring.pos ? i : a, 0) : -1;
  if (ring.mode === 2) {
    TUNE.forEach((n, i) => {
      const x = 4 + STARTS[i] / TOTAL * 168, w = Math.max(3, Math.floor(n[2] / TOTAL * 168) - 2);
      const y = 68 - Math.round(Math.log2(n[1] / 277) * 36);
      if (i === idx) rect(Math.round(x), y - 3, w, 8); else rect(Math.round(x), y, w, 3);
    });
    if (ring.pos) rect(Math.round(4 + ring.pos / TOTAL * 168), 18, 1, 56);
  } else {
    const data = new Uint8Array(256);
    if (ring.playing) ring.mode ? analyser.getByteTimeDomainData(data) : analyser.getByteFrequencyData(data);
    else if (ring.mode) data.fill(128);
    if (ring.mode === 0) {
      for (let i = 0; i < 20; i++) {
        const a = 1 + i * 3;
        const v = Math.max(data[a], data[a + 1], data[a + 2]) / 255;
        const h = Math.max(1, Math.round(v * v * 54 / 3) * 3);
        for (let y = 0; y < h; y += 3) rect(5 + i * 8, 72 - y, 6, 2);
      }
    } else {
      let prev = 46;
      for (let x = 0; x < 168; x++) {
        const y = Math.max(18, Math.min(74, Math.round(46 + (data[x] - 128) * 2.2)));
        rect(x, Math.min(prev, y), 1, Math.abs(prev - y) + 2);
        prev = y;
      }
    }
  }
  text(idx < 0 ? '♪' : TUNE[idx][0], 2, 92);
  text(ring.playing ? 'Пауза' : 'Играть', 84, 93, 'center', 13);
  g.strokeStyle = '#000';
  rect(128, 85, 38, 1); rect(128, 90, 38, 1); rect(128, 85, 1, 6); rect(165, 85, 1, 6);
  rect(128, 85, Math.round(Math.min(1, ring.pos / TOTAL) * 38), 6);
}
function draw() {
  if (screen === 'off') return;
  if (screen === 'boot') { text('NOKIA', 84, 48, 'center', 28); text('Connecting People', 84, 68, 'center'); return; }
  if (note && Date.now() < note.until) {
    g.lineWidth = 2; g.strokeRect(3, 20, 162, 56);
    const words = note.text.split(' '), mid = Math.ceil(words.length / 2);
    font(13);
    const lines = g.measureText(note.text).width > 150 ? [words.slice(0, mid).join(' '), words.slice(mid).join(' ')] : [note.text];
    lines.forEach((l, i) => text(l, 84, (lines.length > 1 ? 44 : 52) + i * 17, 'center', 13));
    return;
  }
  note = null;
  switch (screen) {
    case 'idle': {
      [4, 7, 10, 13].forEach((h, i) => rect(2 + i * 4, 15 - h, 3, h));
      g.lineWidth = 1; g.strokeRect(146.5, 3.5, 18, 10); rect(165, 6, 2, 5);
      [0, 1, 2].forEach(i => rect(148 + i * 5, 5, 4, 7));
      text(new Date().toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' }), 84, 52, 'center', 30);
      text(sms.text ? 'Есть черновик' : 'BeeLine', 84, 72, 'center');
      soft('Меню');
      break;
    }
    case 'menu':
      header('Меню', `${menuI + 1}/${MENU.length}`);
      icon(menuI);
      text(MENU[menuI] + (menuI === 3 ? (keySound ? ': вкл' : ': выкл') : ''), 82, 74, 'center', 13);
      rect(166, 18, 1, 60); rect(164, 18 + menuI * 15, 4, 15);
      soft('Выбрать');
      break;
    case 'level':
      header('Змейка', 'Рек: ' + record);
      text('Уровень ' + level, 84, 36, 'center', 15);
      for (let i = 0; i < 8; i++) { const h = 5 + i * 3; if (i < level) rect(46 + i * 10, 70 - h, 7, h); else rect(46 + i * 10, 69, 7, 1); }
      soft('Старт');
      break;
    case 'snake': {
      header('Счёт: ' + sn.score, 'Рек: ' + record);
      rect(1, 17, 166, 1); rect(1, 92, 166, 1); rect(1, 17, 1, 76); rect(166, 17, 1, 76);
      sn.body.forEach(([x, y], i) => {
        rect(3 + x * 6, 19 + y * 6, 5, 5);
        if (i === 0) inverted(() => rect(5 + x * 6, 21 + y * 6, 1, 1));
      });
      if (sn.food) { const x = 3 + sn.food[0] * 6, y = 19 + sn.food[1] * 6; rect(x + 2, y, 2, 2); rect(x, y + 2, 2, 2); rect(x + 4, y + 2, 2, 2); rect(x + 2, y + 4, 2, 2); }
      if (sn.state !== 'run') {
        inverted(() => rect(14, 29, 140, 52));
        g.lineWidth = 2; g.strokeRect(16, 31, 136, 48);
        text(sn.state === 'pause' ? 'Пауза' : sn.title, 84, 47, 'center', 13);
        if (sn.state === 'over') text((sn.isRecord ? 'Рекорд: ' : 'Счёт: ') + sn.score, 84, 61, 'center');
        text(sn.state === 'pause' ? 'синяя: дальше' : 'синяя: заново', 84, 75, 'center', 11);
      }
      break;
    }
    case 'smsmenu': header('Сообщения'); list(SMSMENU, listI); soft('Выбрать'); break;
    case 'options': header('Опции'); list(OPTIONS, listI); soft('Выбрать'); break;
    case 'write': {
      const lim = limit(sms.text), parts = Math.max(1, Math.ceil(sms.text.length / lim));
      header(INPUT[sms.input], `${parts * lim - sms.text.length}/${parts}`);
      const lines = wrapText(sms.text);
      let cl = lines.findIndex(([a, b], i) => sms.cur >= a && (sms.cur < b || i === lines.length - 1));
      if (cl < 0) cl = lines.length - 1;
      const top = Math.max(0, cl - 3);
      lines.slice(top, top + 4).forEach(([a, b], i) => {
        text(sms.text.slice(a, b), 3, 29 + i * 14);
        if (top + i === cl) {
          const x = 3 + Math.round(g.measureText(sms.text.slice(a, sms.cur)).width);
          if (sms.tap) rect(x - 7, 31 + i * 14, 7, 2);
          else if (Date.now() % 1000 < 600) rect(x, 18 + i * 14, 2, 13);
        }
      });
      soft('Опции');
      break;
    }
    case 'number':
      header('Номер', '* = +');
      text(sms.number + (Date.now() % 1000 < 600 ? '_' : ''), 84, 50, 'center', 15);
      soft('Отправить');
      break;
    case 'sending': {
      text('Отправка…', 84, 30, 'center', 14);
      const p = Math.min(1, (performance.now() - sms.sentAt) / 1800), x = 14 + Math.round(p * 112);
      g.lineWidth = 2; g.strokeRect(x, 44, 30, 20);
      g.beginPath(); g.moveTo(x, 44); g.lineTo(x + 15, 55); g.lineTo(x + 30, 44); g.stroke();
      rect(14, 76, Math.round(p * 140), 6);
      break;
    }
    case 'saved':
      header('Сохранённые', messages.length ? `${listI + 1}/${messages.length}` : '');
      if (messages.length) { list(messages.map(m => (m.kind === 'out' ? '→ ' : '✎ ') + m.text), listI); soft('Читать'); }
      else { text('Пока пусто', 84, 48, 'center', 13); text('C — назад', 84, 66, 'center'); }
      break;
    case 'read': {
      const m = messages[listI];
      header(m.kind === 'out' ? 'Кому ' + m.number.slice(-8) : 'Черновик', m.time);
      const lines = wrapText(m.text);
      dialog.max = Math.max(0, lines.length - 4);
      lines.slice(dialog.scroll, dialog.scroll + 4).forEach(([a, b], i) => text(m.text.slice(a, b), 3, 29 + i * 14));
      soft('Удалить');
      break;
    }
    case 'ring': drawRing(); break;
    case 'confirm':
      text(dialog.text, 84, 36, 'center', 13);
      text('C — нет', 84, 60, 'center');
      soft('Да');
      break;
  }
}
function render() {
  g.clearRect(0, 0, 168, 96);
  g.fillStyle = g.strokeStyle = '#000';
  draw();
  const img = g.getImageData(0, 0, 168, 96), d = img.data;
  for (let i = 0; i < d.length; i += 4) {
    const c = d[i + 3] > 105 ? FG : BG;
    d[i] = c[0]; d[i + 1] = c[1]; d[i + 2] = c[2]; d[i + 3] = 255;
  }
  g.putImageData(img, 0, 0);
  cv.classList.toggle('off', screen === 'off');
}

/* ---------- ввод ---------- */
let hold = null, held = false;
function longPress(k) {
  if (screen === 'write' && /^[0-9]$/.test(k)) {
    if (sms.tap) erase();
    insert(k);
  } else if (screen === 'write' && k === 'c' && sms.text) ask('Очистить текст?', () => { clearDraft(); screen = 'write'; });
  else if (k === 'c') home();
  else return false;
  render();
  return true;
}
document.querySelectorAll('button[data-k]').forEach(b => {
  const k = b.dataset.k;
  let pressedByPointer = false;
  b.addEventListener('pointerdown', e => {
    e.preventDefault();
    if (document.activeElement && document.activeElement !== document.body) document.activeElement.blur();
    if (e.button) return;
    held = false;
    pressedByPointer = true;
    b.classList.add('on');
    const before = { screen, text: sms.text, cur: sms.cur };
    // змейке нужна мгновенная реакция
    if (screen === 'snake') { press(k); pressedByPointer = false; held = true; return; }
    clearTimeout(hold);
    hold = setTimeout(() => { if (before.screen === screen) held = longPress(k); }, 600);
  });
  ['pointerup', 'pointerleave', 'pointercancel'].forEach(n => b.addEventListener(n, () => { clearTimeout(hold); b.classList.remove('on'); }));
  b.addEventListener('click', e => {
    const skip = held && (pressedByPointer || e.detail > 0);
    held = false;
    pressedByPointer = false;
    if (!skip) press(k);
  });
  b.addEventListener('contextmenu', e => e.preventDefault());
});
function flash(k) {
  const b = document.querySelector(`button[data-k="${k}"]`);
  if (!b) return;
  b.classList.add('on');
  setTimeout(() => b.classList.remove('on'), 120);
}
document.addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const key = e.key;
  if ((key === 'Enter' || key === ' ') && e.target.tagName === 'BUTTON') { if (e.repeat) e.preventDefault(); return; }
  let k = { Enter: 'navi', Backspace: 'c', ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right' }[key];
  if (key === 'Escape') {
    e.preventDefault();
    if (screen === 'off' || screen === 'boot' || screen === 'sending') return;
    commit();
    if (screen === 'write') go('smsmenu');
    else if (screen === 'number') screen = 'write';
    else if (screen === 'idle') return;
    else if (screen === 'menu') go('idle');
    else if (screen === 'confirm') screen = dialog.back;
    else { pause(); ringHalt(true); go('menu'); }
    note = null;
    render(); announce();
    return;
  }
  if (screen === 'write' && key.length === 1 && !/[0-9*#]/.test(key)) {
    e.preventDefault();
    commit(); note = null; insert(key); beep(880, 0.02); render(); announce();
    return;
  }
  if (screen === 'number' && key === '+') k = '*';
  if (!k && /^[0-9*#]$/.test(key)) k = key;
  if (!k && key === ' ') k = 'navi';
  if (!k && /^[cCсС]$/.test(key)) k = 'c';
  if (!k) return;
  e.preventDefault();
  if (e.repeat && (k === 'navi' || screen === 'snake')) return;
  flash(k === 'left' ? '4' : k === 'right' ? '6' : k);
  press(k);
});
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) return;
  pause();
  if (ring.playing) { ringHalt(false); render(); }
});

function fit() {
  const wide = innerWidth >= 800;
  const head = document.querySelector('.intro').offsetHeight;
  const s = Math.max(0.5, wide ? innerHeight * 0.94 / 692 : Math.min((innerWidth - 16) / 300, (innerHeight - head - 16) / 692));
  $('phone').style.transform = `scale(${s})`;
  $('stage').style.width = 300 * s + 'px';
  $('stage').style.height = 692 * s + 'px';
}
addEventListener('resize', fit);
fit();
setInterval(() => { if (['idle', 'write', 'number'].includes(screen) || note) render(); }, 200);
render();
})();
