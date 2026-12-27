(() => {
'use strict';
const cv = document.getElementById('lcd');
const g = cv.getContext('2d', { willReadFrequently: true });
const statusEl = document.getElementById('status');
const W = 168, H = 120;
const say = t => { statusEl.textContent = t; };
const load = (k, d) => { try { return JSON.parse(memoryStore.getItem(k)) ?? d; } catch { return d; } };
const save = (k, v) => { try { memoryStore.setItem(k, JSON.stringify(v)); } catch {} };

let mode = 'home', sel = 0, confirmBox = null, toast = null;
const MENU = ['Змейка', 'Написать SMS', 'Отправленные', 'Мелодия'];
const OPTS = ['Отправить', 'Очистить', 'К тексту', 'В меню'];

/* ---------- звук ---------- */
let ac = null, volume = 3;
function audio() {
  if (!ac) { const A = window.AudioContext || window.webkitAudioContext; if (A) ac = new A(); }
  return ac;
}
function tone(freq, at, dur, vol) {
  const o = ac.createOscillator(), a = ac.createGain();
  o.type = 'square'; o.frequency.value = freq;
  a.gain.setValueAtTime(vol, at);
  a.gain.setValueAtTime(vol, at + dur * .85);
  a.gain.linearRampToValueAtTime(0, at + dur);
  o.connect(a).connect(tune.out && vol === 1 ? tune.out : ac.destination);
  o.start(at); o.stop(at + dur);
  return o;
}
function beep(f = 1200, d = .04) {
  if (!audio() || tune.state !== 'stop') return;
  ac.resume();
  tone(f, ac.currentTime, d, .025);
}

/* ---------- мелодия Nokia Tune ---------- */
const NOTES = [['E5',659.3,.5],['D5',587.3,.5],['F#4',370,1],['G#4',415.3,1],['C#5',554.4,.5],['B4',493.9,.5],['D4',293.7,1],['E4',329.6,1],['B4',493.9,.5],['A4',440,.5],['C#4',277.2,1],['E4',329.6,1],['A4',440,2]];
const BEAT = .333, BEATS = NOTES.reduce((s, n) => s + n[2], 0), LEN = BEATS * BEAT;
const tune = { state: 'stop', start: 0, loop: false, osc: [], out: null };
function stopTune() {
  tune.osc.forEach(o => { try { o.stop(); } catch {} });
  tune.osc = [];
  if (tune.out) { tune.out.disconnect(); tune.out = null; }
  tune.state = 'stop';
  if (ac) ac.resume();
}
function playTune() {
  stopTune();
  if (!audio()) { flash('Звук недоступен'); return; }
  tune.out = ac.createGain();
  tune.out.gain.value = volume * .018;
  tune.out.connect(ac.destination);
  tune.start = ac.currentTime + .05;
  let t = tune.start;
  for (const [, f, b] of NOTES) { tune.osc.push(tone(f, t, b * BEAT, 1)); t += b * BEAT; }
  tune.state = 'play';
  say('Мелодия играет');
}
function toggleTune() {
  if (tune.state === 'play') { tune.state = 'pause'; ac.suspend(); say('Пауза'); }
  else if (tune.state === 'pause') { tune.state = 'play'; ac.resume(); say('Мелодия играет'); }
  else playTune();
}

/* ---------- змейка ---------- */
const COLS = 27, ROWS = 17, CELL = 6;
let sn = null, best = Number(load('n3310best', 0)) || 0;
const DIRS = { U: [0, -1], D: [0, 1], L: [-1, 0], R: [1, 0] };
function food(body) {
  const free = [];
  for (let y = 0; y < ROWS; y++) for (let x = 0; x < COLS; x++) if (!body.some(p => p[0] === x && p[1] === y)) free.push([x, y]);
  return free[Math.random() * free.length | 0] || null;
}
function newSnake() {
  const body = [[8, 8], [7, 8], [6, 8], [5, 8]];
  sn = { body, dir: 'R', queue: [], food: food(body), score: 0, state: 'ready', last: 0 };
  mode = 'snake';
  say('Змейка. Нажмите направление, чтобы начать');
}
function turn(d) {
  if (sn.state === 'over' || sn.state === 'pause') return;
  const prev = sn.queue.length ? sn.queue[sn.queue.length - 1] : sn.dir;
  const a = DIRS[prev], b = DIRS[d];
  const reverse = a[0] + b[0] === 0 && a[1] + b[1] === 0;
  if (sn.state === 'ready') { if (reverse) return; sn.state = 'run'; sn.last = performance.now(); say('Игра началась'); }
  if (!reverse && d !== prev && sn.queue.length < 2) sn.queue.push(d);
}
function step() {
  if (sn.queue.length) sn.dir = sn.queue.shift();
  const [dx, dy] = DIRS[sn.dir], h = [sn.body[0][0] + dx, sn.body[0][1] + dy];
  const eat = sn.food && h[0] === sn.food[0] && h[1] === sn.food[1];
  const solid = eat ? sn.body : sn.body.slice(0, -1);
  if (h[0] < 0 || h[1] < 0 || h[0] >= COLS || h[1] >= ROWS || solid.some(p => p[0] === h[0] && p[1] === h[1])) return endGame();
  sn.body.unshift(h);
  if (!eat) { sn.body.pop(); return; }
  sn.score += 10;
  if (sn.score > best) { best = sn.score; save('n3310best', best); }
  beep(1800, .06);
  sn.food = food(sn.body);
  say('Очки: ' + sn.score);
  if (!sn.food) endGame();
}
function endGame() { sn.state = 'over'; beep(180, .35); say('Игра окончена. Очки: ' + sn.score); }
function pauseSnake() {
  if (sn.state === 'run') { sn.state = 'pause'; say('Пауза'); }
  else if (sn.state === 'pause') { sn.state = 'run'; sn.last = performance.now(); say('Продолжаем'); }
  else if (sn.state === 'ready') turn(sn.dir);
  else newSnake();
}

/* ---------- SMS ---------- */
const LANGS = {
  'РУ': ['␣0', '.,?!1-', 'абвг2', 'деёжз3', 'ийкл4', 'мноп5', 'рсту6', 'фхцч7', 'шщъы8', 'ьэюя9'],
  EN: ['␣0', '.,?!1-', 'abc2', 'def3', 'ghi4', 'jkl5', 'mno6', 'pqrs7', 'tuv8', 'wxyz9'],
  '123': ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9']
};
const CASES = ['Abc', 'abc', 'ABC'];
let text = '', lang = 'РУ', caseMode = 0, tap = null, viewIdx = 0;
let sent = load('n3310sms', []);
if (!Array.isArray(sent)) sent = [];
function cased(ch, before) {
  if (caseMode === 2 || (caseMode === 0 && /(^|[.!?]\s*)$/.test(before))) return ch.toUpperCase();
  return ch;
}
function addChar(ch) {
  if (text.length >= 160) { flash('Лимит 160'); return false; }
  text += ch;
  return true;
}
function multiTap(k) {
  const set = LANGS[lang][+k], now = performance.now();
  if (tap && tap.k === k && now - tap.t < 1000 && set.length > 1) {
    tap.i = (tap.i + 1) % set.length;
    text = text.slice(0, -1);
  } else tap = { k, i: 0 };
  tap.t = now;
  const ch = set[tap.i] === '␣' ? ' ' : set[tap.i];
  if (!addChar(cased(ch, text))) tap = null;
  say('Текст: ' + text);
}

/* ---------- общие действия ---------- */
function flash(msg, ms = 1300) { toast = { msg, until: performance.now() + ms }; say(msg); }
function ask(msg, yes) { confirmBox = { msg, yes }; say(msg + ' Выбор — да, C — нет'); }
function go(m) {
  if (mode === 'tune' && m !== 'tune') stopTune();
  mode = m; tap = null; sel = 0;
  say({ home: 'Главный экран', menu: 'Меню: ' + MENU[0], sms: 'Новое сообщение', opts: 'Опции: ' + OPTS[0], sent: 'Отправленные: ' + sent.length, tune: 'Мелодия. Выбор — играть', off: 'Телефон выключен' }[m] || '');
}
function openItem(i) {
  if (i === 0) newSnake();
  else if (i === 1) go('sms');
  else if (i === 2) { go('sent'); viewIdx = 0; }
  else go('tune');
}
function list(k, items) {
  if (k === 'up' || k === '2') sel = (sel + items.length - 1) % items.length;
  else if (k === 'down' || k === '8') sel = (sel + 1) % items.length;
  else return false;
  say(items[sel]);
  return true;
}
function press(k) {
  if (k === 'power') {
    if (mode === 'off') go('home'); else { stopTune(); confirmBox = toast = null; go('off'); }
    beep(700, .1);
    return;
  }
  if (mode === 'off') return;
  beep(k === 'ok' ? 1500 : 1100);
  if (confirmBox) {
    if (k === 'ok') { const y = confirmBox.yes; confirmBox = null; y(); }
    else if (k === 'c') { confirmBox = null; say('Отменено'); }
    return;
  }
  toast = null;
  switch (mode) {
    case 'home': if (k === 'ok' || k === 'up' || k === 'down') go('menu'); break;
    case 'menu':
      if (list(k, MENU)) break;
      if (k === 'ok') openItem(sel);
      else if (k === 'c') go('home');
      else if (+k >= 1 && +k <= MENU.length) openItem(+k - 1);
      break;
    case 'snake':
      if (k === 'c') go('menu');
      else if (k === 'ok' || k === '5') pauseSnake();
      else if (k === '*') newSnake();
      else { const d = { 2: 'U', up: 'U', 8: 'D', down: 'D', 4: 'L', left: 'L', 6: 'R', right: 'R' }[k]; if (d) turn(d); }
      break;
    case 'sms':
      if (/^\d$/.test(k)) multiTap(k);
      else {
        tap = null;
        if (k === 'ok') go('opts');
        else if (k === 'c') { if (text) { text = text.slice(0, -1); say('Текст: ' + text); } else go('menu'); }
        else if (k === '#') { const keys = ['РУ', 'EN', '123']; lang = keys[(keys.indexOf(lang) + 1) % 3]; flash('Язык: ' + lang, 700); }
        else if (k === '*') { caseMode = (caseMode + 1) % 3; flash('Регистр: ' + CASES[caseMode], 700); }
      }
      break;
    case 'opts':
      if (list(k, OPTS)) break;
      if (k === 'c') go('sms');
      else if (k === 'ok') {
        if (sel === 0) {
          if (!text.trim()) { go('sms'); flash('Пустое SMS'); }
          else { sent.unshift(text); sent = sent.slice(0, 20); save('n3310sms', sent); text = ''; go('menu'); flash('Сообщение отправлено', 1800); }
        } else if (sel === 1) { go('sms'); if (text) ask('Стереть весь текст?', () => { text = ''; flash('Очищено'); }); }
        else go(sel === 2 ? 'sms' : 'menu');
      }
      break;
    case 'sent':
      if (k === 'ok') go('menu');
      else if (k === 'c') { if (sent.length) ask('Удалить это SMS?', () => { sent.splice(viewIdx, 1); viewIdx = Math.max(0, Math.min(viewIdx, sent.length - 1)); save('n3310sms', sent); flash('Удалено'); }); else go('menu'); }
      else if (sent.length && (k === 'up' || k === 'down')) { viewIdx = (viewIdx + (k === 'up' ? sent.length - 1 : 1)) % sent.length; say(sent[viewIdx]); }
      break;
    case 'tune':
      if (k === 'c') go('menu');
      else if (k === 'ok' || k === '5') toggleTune();
      else if (k === '#') { stopTune(); say('Стоп'); }
      else if (k === '*') { tune.loop = !tune.loop; flash(tune.loop ? 'Повтор: вкл' : 'Повтор: выкл', 900); }
      else if (k === 'up' || k === 'down') {
        volume = Math.max(0, Math.min(5, volume + (k === 'up' ? 1 : -1)));
        if (tune.out) tune.out.gain.value = volume * .018;
        say('Громкость ' + volume);
      }
      break;
  }
}

/* ---------- отрисовка: чёрным по белому, затем порог в 2 цвета ---------- */
function rect(x, y, w, h, c = '#000') { g.fillStyle = c; g.fillRect(x, y, w, h); }
function str(s, x, y, size = 13, align = 'left', c = '#000') {
  g.fillStyle = c; g.font = `bold ${size}px Arial, sans-serif`; g.textAlign = align; g.textBaseline = 'top';
  g.fillText(s, x, y);
}
function wrap(s, width) {
  g.font = 'bold 13px Arial, sans-serif';
  const lines = [''];
  for (const word of s.split(/(\s)/)) {
    let i = lines.length - 1;
    if (g.measureText(lines[i] + word).width <= width) { lines[i] += word; continue; }
    if (word === ' ') { lines.push(''); continue; }
    if (lines[i] && g.measureText(word).width <= width) { lines.push(word); continue; }
    for (const ch of word) {
      i = lines.length - 1;
      if (g.measureText(lines[i] + ch).width > width) lines.push(ch); else lines[i] += ch;
    }
  }
  return lines;
}
function soft(label) { str(label, W / 2, H - 15, 13, 'center'); }
function title(t) { str(t, W / 2, 1, 12, 'center'); rect(0, 16, W, 2); }
function menuList(name, items) {
  title(name);
  items.forEach((m, i) => {
    const y = 21 + i * 20;
    if (i === sel) rect(1, y, W - 2, 19);
    str(m, 8, y + 2, 14, 'left', i === sel ? '#fff' : '#000');
  });
  soft('Выбрать');
}
function drawHome(now) {
  for (let i = 0; i < 4; i++) { rect(2, 76 - i * 15, 4 + i * 2, 11); rect(W - 6 - i * 2, 76 - i * 15, 4 + i * 2, 11); }
  str('NOKIA', W / 2, 18, 22, 'center');
  const d = new Date();
  str(String(d.getHours()).padStart(2, '0') + (now % 1000 < 500 ? ':' : ' ') + String(d.getMinutes()).padStart(2, '0'), W / 2, 50, 30, 'center');
  soft('Меню');
}
function drawSnake(now) {
  str('Очки ' + sn.score, 3, 0, 11);
  str('Рекорд ' + best, W - 3, 0, 11, 'right');
  rect(1, 13, W - 2, 1); rect(1, 118, W - 2, 1); rect(1, 13, 1, 106); rect(W - 2, 13, 1, 106);
  const ox = 3, oy = 15;
  sn.body.forEach(([x, y], i) => { rect(ox + x * CELL, oy + y * CELL, 5, 5); if (!i) rect(ox + x * CELL + 2, oy + y * CELL + 2, 1, 1, '#fff'); });
  if (sn.food) { const x = ox + sn.food[0] * CELL, y = oy + sn.food[1] * CELL; rect(x + 2, y, 2, 6); rect(x, y + 2, 6, 2); }
  const box = (a, b) => { rect(14, 40, 140, 46); rect(16, 42, 136, 42, '#fff'); str(a, W / 2, 47, 14, 'center'); str(b, W / 2, 66, 11, 'center'); };
  if (sn.state === 'ready') { rect(8, 89, 152, 27, '#fff'); str('2 4 6 8 / стрелки', W / 2, 90, 11, 'center'); str('5 — пауза, C — меню', W / 2, 103, 11, 'center'); }
  if (sn.state === 'pause') box('Пауза', '5 — продолжить');
  if (sn.state === 'over') box('Конец! ' + sn.score, 'Выбор — заново');
}
function drawSms(now) {
  str(`${lang} ${lang === '123' ? '' : CASES[caseMode]}`, 2, 0, 11);
  str(String(160 - text.length), W - 2, 0, 11, 'right');
  rect(0, 14, W, 1);
  if (tap && now - tap.t >= 1000) tap = null;
  const lines = wrap(text, W - 12).slice(-5);
  lines.forEach((l, i) => str(l, 3, 18 + i * 16));
  const last = lines.length - 1, x = 3 + g.measureText(lines[last]).width;
  if (tap && text) { const w = Math.max(4, g.measureText(text.slice(-1)).width); rect(x - w, 32 + last * 16, w, 2); }
  else if (now % 900 < 500) rect(x + 1, 18 + last * 16, 2, 13);
  soft('Опции');
}
function drawSent() {
  title(sent.length ? `SMS ${viewIdx + 1} из ${sent.length}` : 'Отправленные');
  if (!sent.length) str('Пусто', W / 2, 52, 14, 'center');
  else {
    const lines = wrap(sent[viewIdx], W - 8);
    const off = lines.length > 5 ? Math.floor(performance.now() / 1200) % (lines.length - 4) : 0;
    lines.slice(off, off + 5).forEach((l, i) => str(l, 3, 20 + i * 16));
  }
  soft('Назад');
}
function drawTune(now) {
  let t = 0;
  if (tune.state !== 'stop') {
    t = Math.max(0, ac.currentTime - tune.start);
    if (t >= LEN) { if (tune.loop) playTune(); else { stopTune(); say('Мелодия окончена'); } t = 0; }
  }
  let beat = t / BEAT, acc = 0, cur = -1, x = 4;
  NOTES.forEach((n, i) => { if (tune.state !== 'stop' && beat >= acc && beat < acc + n[2]) cur = i; acc += n[2]; });
  str(cur < 0 ? 'Nokia tune' : '♪ ' + NOTES[cur][0], 3, 0, 12);
  str('Гр ' + volume + (tune.loop ? ' ↻' : ''), W - 3, 0, 12, 'right');
  const unit = 160 / BEATS;
  NOTES.forEach((n, i) => {
    const y = 62 - Math.round(Math.log2(n[1] / 277) * 34), w = Math.round(n[2] * unit) - 2;
    rect(Math.round(x), y, w, i === cur ? 7 : 3);
    x += n[2] * unit;
  });
  if (tune.state !== 'stop') rect(4 + Math.round(beat * unit), 16, 1, 54);
  for (let i = 0; i < 20; i++) {
    const f = cur < 0 ? 0 : NOTES[cur][1];
    const h = tune.state === 'stop' ? 2 : 3 + Math.round(Math.abs(Math.sin(i * f / 900 + t * 11)) * 22 * (volume ? 1 : .1));
    for (let y = 0; y < h; y += 3) rect(5 + i * 8, 100 - y, 6, 2);
  }
  soft(tune.state === 'play' ? 'Пауза' : tune.state === 'pause' ? 'Дальше' : 'Играть');
}
function frame(now) {
  if (mode === 'snake' && sn.state === 'run' && !confirmBox) {
    const speed = Math.max(80, 190 - sn.score / 2);
    if (now - sn.last >= speed) { sn.last = now; step(); }
  }
  rect(0, 0, W, H, '#fff');
  if (mode === 'home') drawHome(now);
  else if (mode === 'menu') menuList('Меню', MENU);
  else if (mode === 'opts') menuList('Опции', OPTS);
  else if (mode === 'snake') drawSnake(now);
  else if (mode === 'sms') drawSms(now);
  else if (mode === 'sent') drawSent();
  else if (mode === 'tune') drawTune(now);
  const msg = confirmBox ? confirmBox.msg : toast && now < toast.until ? toast.msg : '';
  if (msg) {
    rect(4, 26, 160, 68); rect(6, 28, 156, 64, '#fff');
    wrap(msg, 146).slice(0, 2).forEach((l, i) => str(l.trim(), W / 2, 34 + i * 16, 13, 'center'));
    if (confirmBox) str('Выбор: да · C: нет', W / 2, 74, 11, 'center');
  }
  const img = g.getImageData(0, 0, W, H), p = img.data;
  for (let i = 0; i < p.length; i += 4) {
    const dark = mode !== 'off' && p[i] < 145;
    p[i] = dark ? 31 : 167; p[i + 1] = dark ? 42 : 193; p[i + 2] = dark ? 16 : 60; p[i + 3] = 255;
  }
  g.putImageData(img, 0, 0);
  requestAnimationFrame(frame);
}

/* ---------- ввод ---------- */
const buttons = {};
let holdTimer = 0, held = false;
document.querySelectorAll('button[data-k]').forEach(b => {
  buttons[b.dataset.k] = b;
  b.type = 'button';
  b.addEventListener('click', e => {
    if (held) held = false; else press(b.dataset.k);
    if (e.detail) b.blur();
  });
});
const cBtn = buttons.c;
cBtn.addEventListener('pointerdown', () => {
  held = false;
  holdTimer = setTimeout(() => {
    if (mode === 'sms' && text && !confirmBox) { held = true; ask('Стереть весь текст?', () => { text = ''; flash('Очищено'); }); }
  }, 700);
});
['pointerup', 'pointerleave', 'pointercancel'].forEach(ev => cBtn.addEventListener(ev, () => clearTimeout(holdTimer)));

function light(k) {
  const b = buttons[k];
  if (!b) return;
  b.classList.add('on');
  setTimeout(() => b.classList.remove('on'), 120);
}
addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.target.tagName === 'BUTTON' && (e.key === 'Enter' || e.key === ' ')) return;
  const map = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'ok', Backspace: 'c', Delete: 'c' };
  let k = map[e.key];
  if (e.key === 'Escape') {
    e.preventDefault();
    if (confirmBox) press('c'); else if (mode !== 'off') go(mode === 'menu' ? 'home' : 'menu');
    return;
  }
  if (!k && mode === 'sms' && !confirmBox && e.key.length === 1 && /[\p{L} .,!?:;()\-+"']/u.test(e.key)) {
    e.preventDefault(); tap = null; addChar(e.key); say('Текст: ' + text); return;
  }
  if (!k && /^[0-9*#]$/.test(e.key)) k = e.key;
  if (!k && e.key === ' ') k = 'ok';
  if (!k) return;
  e.preventDefault();
  if (e.repeat && k === 'ok') return;
  light(k);
  press(k);
});
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) return;
  if (sn && sn.state === 'run') pauseSnake();
  if (tune.state === 'play') toggleTune();
});
requestAnimationFrame(frame);
})();
