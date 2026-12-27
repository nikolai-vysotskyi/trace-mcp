'use strict';

/* ---------- Экран: 192 x 136, ровно два цвета ---------- */
const W = 192, H = 136;
const LIGHT = [168, 190, 92], DARK = [26, 36, 18];
const $ = id => document.getElementById(id);
const phone = $('phone'), lcd = $('lcd'), hintEl = $('hint'), live = $('live');
const ctx = lcd.getContext('2d', { willReadFrequently: true });
const FACE = `Tahoma, Verdana, 'DejaVu Sans', Arial, sans-serif`;
const coarse = window.matchMedia('(pointer: coarse)');

function box(x, y, w, h, dark = true) {
  ctx.fillStyle = dark ? '#000' : '#fff';
  ctx.fillRect(Math.round(x), Math.round(y), Math.round(w), Math.round(h));
}
function setFont(size) { ctx.font = `bold ${size}px ${FACE}`; }
function text(str, x, y, opt = {}) {
  const { size = 13, align = 'left', inv = false, max = 0 } = opt;
  let s = String(str);
  setFont(size);
  if (max) while (s.length > 2 && ctx.measureText(s).width > max) s = s.slice(0, -2) + '…';
  const w = ctx.measureText(s).width;
  if (align === 'center') x -= w / 2;
  if (align === 'right') x -= w;
  ctx.fillStyle = inv ? '#fff' : '#000';
  ctx.fillText(s, Math.round(x), y);
}
function sprite(rows, x, y, scale = 1, dark = true) {
  rows.forEach((row, j) => {
    for (let i = 0; i < row.length; i++) {
      if (row[i] === '#') box(x + i * scale, y + j * scale, scale, scale, dark);
    }
  });
}
function soft(label) { text(label, W / 2, 131, { align: 'center' }); }
function commit() {
  const img = ctx.getImageData(0, 0, W, H), d = img.data;
  for (let i = 0; i < d.length; i += 4) {
    const c = d[i] + d[i + 1] + d[i + 2] < 410 ? DARK : LIGHT;
    d[i] = c[0]; d[i + 1] = c[1]; d[i + 2] = c[2]; d[i + 3] = 255;
  }
  ctx.putImageData(img, 0, 0);
}
/* Перенос по словам; каждая строка помнит позицию начала в тексте */
function wrap(s, max, size = 13) {
  const lines = [];
  let start = 0;
  setFont(size);
  for (;;) {
    let end = start, brk = -1;
    while (end < s.length) {
      const w = ctx.measureText(s.slice(start, end + 1)).width;
      if (end > start && w > max && (s[end] !== ' ' || w > max + 8)) break;
      if (s[end] === ' ') brk = end + 1;
      end++;
    }
    if (end >= s.length) { lines.push({ start, s: s.slice(start) }); return lines; }
    if (brk > start) end = brk;
    lines.push({ start, s: s.slice(start, end) });
    start = end;
  }
}

const ICON = {
  mail: [
    '##################',
    '##..............##',
    '#.##..........##.#',
    '#...##......##...#',
    '#.....##..##.....#',
    '#.......##.......#',
    '#................#',
    '#................#',
    '#................#',
    '#................#',
    '##################'],
  snake: [
    '.............####.',
    '.............##.##',
    '.............#####',
    '.............##...',
    '#######..######...',
    '#######..######...',
    '##...##..##.......',
    '##...##..##.......',
    '##...##..##.......',
    '##...######.......',
    '##...######.......'],
  note: [
    '.....###########..',
    '.....###########..',
    '.....##.......##..',
    '.....##.......##..',
    '.....##.......##..',
    '.....##.......##..',
    '.....##.......##..',
    '..#####....#####..',
    '.######...######..',
    '.######...######..',
    '..####.....####...'],
  sound: [
    '......##....#.....',
    '.....###.....#....',
    '....####..#...#...',
    '########...#..#...',
    '########...#...#..',
    '########...#...#..',
    '########...#...#..',
    '########...#..#...',
    '....####..#...#...',
    '.....###.....#....',
    '......##....#.....'],
  cross: ['#...#', '.#.#.', '..#..', '.#.#.', '#...#'],
  berry: ['...#..', '..#...', '.####.', '######', '######', '.####.'],
  gem: ['..##..', '.####.', '##..##', '##..##', '.####.', '..##..']
};

/* ---------- Память телефона ---------- */
const cfg = { sound: true, best: 0, speed: 4, field: 0, draft: '', sent: [] };
try {
  const saved = JSON.parse(memoryStore.getItem('phone3310') || '{}');
  if (typeof saved.sound === 'boolean') cfg.sound = saved.sound;
  if (Number.isFinite(saved.best)) cfg.best = saved.best;
  if (saved.speed >= 1 && saved.speed <= 9) cfg.speed = Math.round(saved.speed);
  if ([0, 1, 2].includes(saved.field)) cfg.field = saved.field;
  if (typeof saved.draft === 'string') cfg.draft = saved.draft.slice(0, 160);
  if (Array.isArray(saved.sent)) {
    cfg.sent = saved.sent.filter(m => m && typeof m.text === 'string' && typeof m.to === 'string').slice(0, 20);
  }
} catch (err) { /* хранилище недоступно: работаем без него */ }
function save() {
  try { memoryStore.setItem('phone3310', JSON.stringify(cfg)); } catch (err) { /* не критично */ }
}

/* ---------- Звук ---------- */
let ac = null;
function tone(freq, dur, vol = 0.03) {
  if (!cfg.sound || vol <= 0) return null;
  try {
    ac = ac || new (window.AudioContext || window.webkitAudioContext)();
    if (ac.state === 'suspended') ac.resume();
    const o = ac.createOscillator(), g = ac.createGain(), t = ac.currentTime;
    o.type = 'square';
    o.frequency.value = freq;
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(vol, t + 0.006);
    g.gain.setValueAtTime(vol, t + Math.max(0.01, dur - 0.025));
    g.gain.linearRampToValueAtTime(0, t + dur);
    o.connect(g);
    g.connect(ac.destination);
    o.start(t);
    o.stop(t + dur + 0.02);
    return () => { try { o.stop(); } catch (err) { /* уже остановлен */ } };
  } catch (err) { return null; }
}

/* ---------- Навигация ---------- */
const S = {};
let cur = null, on = true;
function go(name, arg) {
  if (cur && cur.leave) cur.leave();
  cur = S[name];
  if (cur.enter) cur.enter(arg);
  refresh();
}
function refresh() {
  const h = on ? cur.hint : ['Телефон выключен: нажмите кнопку питания сверху', 'Телефон выключен: нажмите кнопку питания сверху'];
  const line = h[coarse.matches ? 1 : 0];
  if (hintEl.textContent !== line) hintEl.textContent = line;
  const say = on ? cur.say() : 'Телефон выключен';
  if (live.textContent !== say) {
    live.textContent = say;
    lcd.setAttribute('aria-label', 'Экран: ' + say);
  }
}
const LIST_HINT = ['↑ ↓ — выбор, Enter — открыть, Backspace — назад', '▲ ▼ — выбор, длинная клавиша — открыть, C — назад'];

/* Общий список с прокруткой */
function listScreen(title, getItems, back) {
  return {
    sel: 0,
    hint: LIST_HINT,
    enter() { this.sel = 0; },
    items() {
      const it = getItems();
      this.sel = Math.min(this.sel, it.length - 1);
      return it;
    },
    draw() {
      const it = this.items(), rows = 5;
      const top = Math.max(0, Math.min(this.sel - 2, it.length - rows));
      text(title, 3, 12);
      text(`${this.sel + 1}/${it.length}`, W - 3, 12, { size: 12, align: 'right' });
      box(0, 16, W, 1);
      it.slice(top, top + rows).forEach((item, i) => {
        const y = 20 + i * 18, active = top + i === this.sel;
        if (active) box(0, y, 184, 18);
        text(item.t, 5, y + 14, { inv: active, max: 174 });
      });
      box(188, 20, 1, 90);
      const th = Math.max(12, 90 / it.length);
      box(186, 20 + (90 - th) * (it.length > 1 ? this.sel / (it.length - 1) : 0), 5, th);
      soft('Выбрать');
    },
    key(k) {
      const it = this.items(), n = it.length;
      if (k === 'up') this.sel = (this.sel + n - 1) % n;
      else if (k === 'down') this.sel = (this.sel + 1) % n;
      else if (k === 'navi') it[this.sel].run();
      else if (k === 'left' && it[this.sel].step) it[this.sel].step(-1);
      else if (k === 'right' && it[this.sel].step) it[this.sel].step(1);
      else if (k === 'c' || k === 'back') go(back);
      else if (+k >= 1 && +k <= n) { this.sel = +k - 1; it[this.sel].run(); }
    },
    say() { return `${title}: ${this.items()[this.sel].t}`; }
  };
}

/* ---------- Заставка, ожидание, меню ---------- */
S.boot = {
  hint: ['Телефон включается…', 'Телефон включается…'],
  enter() { this.t = 0; },
  tick(dt) { this.t += dt; if (this.t > 1300) go('home'); },
  draw() {
    text('Привет!', W / 2, 66, { size: 28, align: 'center' });
    const n = Math.floor(this.t / 1300 * 12);
    for (let i = 0; i < 12; i++) {
      box(37 + i * 10, 88, 8, 8);
      if (i >= n) box(38 + i * 10, 89, 6, 6, false);
    }
  },
  key() {},
  say() { return 'Телефон включается'; }
};

S.home = {
  hint: ['Enter — меню, цифры 1–4 — быстрый запуск', 'Длинная клавиша — меню, цифры 1–4 — быстрый запуск'],
  draw(now) {
    const d = new Date();
    for (let i = 0; i < 5; i++) {
      const w = 4 + i * 2, y = 92 - i * 15;
      box(3, y, w, 11);
      box(W - 3 - w, y, w, 11);
    }
    text('PIXEL GSM', W / 2, 26, { align: 'center' });
    const hh = String(d.getHours()).padStart(2, '0'), mm = String(d.getMinutes()).padStart(2, '0');
    text(hh, 90, 76, { size: 40, align: 'right' });
    text(mm, 102, 76, { size: 40 });
    if (now % 1000 < 600) { box(94, 54, 4, 5); box(94, 68, 4, 5); }
    text(d.toLocaleDateString('ru-RU', { weekday: 'short', day: 'numeric', month: 'short' }), W / 2, 100, { align: 'center' });
    soft('Меню');
  },
  key(k) {
    if (k === 'navi' || k === 'up' || k === 'down') go('menu');
    else if (+k >= 1 && +k <= 4) { go('menu'); S.menu.key(k); }
  },
  say() { return 'Режим ожидания. Меню'; }
};

S.menu = {
  sel: 0,
  hint: LIST_HINT,
  items: [
    { t: () => 'Сообщения', icon: 'mail', run: () => go('messages') },
    { t: () => 'Змейка', icon: 'snake', run: () => go('snakeMenu') },
    { t: () => 'Рингтон', icon: 'note', run: () => go('tune') },
    { t: () => 'Звук: ' + (cfg.sound ? 'вкл' : 'выкл'), icon: 'sound', run: () => {
      cfg.sound = !cfg.sound; save(); tone(988, 0.08);
    } }
  ],
  draw() {
    const it = this.items[this.sel];
    text(`${this.sel + 1}`, 182, 13, { size: 12, align: 'right' });
    text(it.t(), 93, 32, { size: 18, align: 'center' });
    if (it.icon === 'sound' && !cfg.sound) {
      sprite(ICON.sound.map(r => r.slice(0, 8)), 57, 50, 4);
      sprite(ICON.cross, 101, 62, 4);
    } else sprite(ICON[it.icon], 57, 50, 4);
    box(188, 4, 1, 108);
    box(186, 4 + this.sel * 27, 5, 27);
    soft(it.icon === 'sound' ? 'Сменить' : 'Выбрать');
  },
  key(k) {
    const n = this.items.length;
    if (k === 'up' || k === 'left') this.sel = (this.sel + n - 1) % n;
    else if (k === 'down' || k === 'right') this.sel = (this.sel + 1) % n;
    else if (k === 'navi') this.items[this.sel].run();
    else if (k === 'c' || k === 'back') go('home');
    else if (+k >= 1 && +k <= n) { this.sel = +k - 1; this.items[this.sel].run(); }
  },
  say() { return 'Меню: ' + this.items[this.sel].t(); }
};

/* ---------- Подтверждение и уведомление ---------- */
S.confirm = {
  hint: ['Enter — да, Backspace — нет', 'Длинная клавиша — да, C — нет'],
  enter(a) { this.a = a; },
  draw() {
    box(6, 14, 180, 88);
    box(8, 16, 176, 84, false);
    const lines = wrap(this.a.q, 160, 15);
    lines.forEach((l, i) => text(l.s.trim(), W / 2, 63 - (lines.length - 1) * 10 + i * 20, { size: 15, align: 'center' }));
    soft('Да');
    text('C — нет', W - 3, 131, { size: 12, align: 'right' });
  },
  key(k) {
    if (k === 'navi') this.a.yes();
    else if (k === 'c' || k === 'back') this.a.no();
  },
  say() { return this.a.q + ' Да или нет'; }
};
S.toast = {
  hint: ['Enter — продолжить', 'Длинная клавиша — продолжить'],
  enter(a) { this.a = a; this.t = 0; },
  tick(dt) { this.t += dt; if (this.t > 1700) go(this.a.next); },
  draw() {
    text(this.a.title, W / 2, 58, { size: 17, align: 'center', max: 186 });
    text(this.a.note || '', W / 2, 82, { size: 12, align: 'center', max: 188 });
    soft('ОК');
  },
  key(k) { if (k === 'navi' || k === 'c' || k === 'back') go(this.a.next); },
  say() { return `${this.a.title}. ${this.a.note || ''}`; }
};

/* ---------- SMS ---------- */
const SETS = {
  ru: { 1: '.,?!:;-()@1', 2: 'абвг2', 3: 'деёжз3', 4: 'ийкл4', 5: 'мноп5', 6: 'рсту6', 7: 'фхцч7', 8: 'шщъы8', 9: 'ьэюя9', 0: ' 0' },
  en: { 1: '.,?!:;-()@1', 2: 'abc2', 3: 'def3', 4: 'ghi4', 5: 'jkl5', 6: 'mno6', 7: 'pqrs7', 8: 'tuv8', 9: 'wxyz9', 0: ' 0' }
};
const MODES = { ru: ['Абв', 'абв', 'АБВ', '123'], en: ['Abc', 'abc', 'ABC', '123'] };
const sms = { text: cfg.draft, cur: cfg.draft.length, mode: 0, lang: 'ru', tap: null };
function setSms(value, pos) {
  sms.text = value;
  sms.cur = Math.max(0, Math.min(value.length, pos));
  cfg.draft = value;
  save();
}
function insert(ch) {
  if (sms.text.length >= 160) { tone(196, 0.12); return false; }
  setSms(sms.text.slice(0, sms.cur) + ch + sms.text.slice(sms.cur), sms.cur + 1);
  return true;
}
function replacePrev(ch) {
  setSms(sms.text.slice(0, sms.cur - 1) + ch + sms.text.slice(sms.cur), sms.cur);
}
function tapKey(k) {
  if (sms.mode === 3) { sms.tap = null; insert(k); return; }
  const set = SETS[sms.lang][k], now = performance.now(), tap = sms.tap;
  if (tap && tap.k === k && now - tap.at < 1000) {
    tap.i = (tap.i + 1) % set.length;
    tap.at = now;
    replacePrev(tap.upper ? set[tap.i].toUpperCase() : set[tap.i]);
    return;
  }
  const before = sms.text.slice(0, sms.cur).trimEnd();
  const upper = sms.mode === 2 || (sms.mode === 0 && (before === '' || '.!?'.includes(before.slice(-1))));
  sms.tap = insert(upper ? set[0].toUpperCase() : set[0]) ? { k, i: 0, at: now, upper } : null;
}
function askClear() {
  if (!sms.text) return;
  go('confirm', {
    q: 'Очистить весь текст?',
    yes: () => { setSms('', 0); go('sms'); },
    no: () => go('sms')
  });
}

S.messages = listScreen('Сообщения', () => [
  { t: sms.text ? 'Продолжить черновик' : 'Написать SMS', run: () => go('sms') },
  { t: `Отправленные (${cfg.sent.length})`, run: () => {
    if (cfg.sent.length) go('sent');
    else go('toast', { title: 'Пусто', note: 'Отправленных пока нет', next: 'messages' });
  } }
], 'menu');

S.sms = {
  hint: ['Печатайте на клавиатуре. Enter — опции, Esc — выйти с черновиком', '* — РУС/ENG, # — регистр, удержание C — очистить'],
  enter() { sms.tap = null; },
  leave() { sms.tap = null; },
  tick() { if (sms.tap && performance.now() - sms.tap.at >= 1000) sms.tap = null; },
  draw(now) {
    text(MODES[sms.lang][sms.mode], 3, 12);
    text(sms.lang === 'ru' ? 'РУС' : 'ENG', W / 2, 12, { size: 12, align: 'center' });
    text(`${sms.text.length}/160`, W - 3, 12, { size: 12, align: 'right' });
    box(0, 16, W, 1);
    const lines = wrap(sms.text, 180);
    let row = 0;
    lines.forEach((l, i) => { if (l.start <= sms.cur) row = i; });
    const top = Math.max(0, row - 5);
    lines.slice(top, top + 6).forEach((l, i) => text(l.s, 4, 30 + i * 16));
    setFont(13);
    const l = lines[row], y = 18 + (row - top) * 16;
    const x = 4 + Math.round(ctx.measureText(l.s.slice(0, sms.cur - l.start)).width);
    if (sms.tap && sms.cur > l.start) {
      const x0 = 4 + Math.round(ctx.measureText(l.s.slice(0, sms.cur - l.start - 1)).width);
      box(x0, y + 14, Math.max(4, x - x0), 2);
    } else if (now % 900 < 520) box(Math.min(x, W - 2), y + 1, 2, 14);
    soft('Опции');
  },
  key(k) {
    if (k.length === 1 && k >= '0' && k <= '9') { tapKey(k); return; }
    sms.tap = null;
    if (k === 'navi') go('smsMenu');
    else if (k === 'c') {
      if (!sms.text) go('messages');
      else if (sms.cur > 0) setSms(sms.text.slice(0, sms.cur - 1) + sms.text.slice(sms.cur), sms.cur - 1);
    } else if (k === 'up' || k === 'left') sms.cur = Math.max(0, sms.cur - 1);
    else if (k === 'down' || k === 'right') sms.cur = Math.min(sms.text.length, sms.cur + 1);
    else if (k === '#') sms.mode = (sms.mode + 1) % 4;
    else if (k === '*') sms.lang = sms.lang === 'ru' ? 'en' : 'ru';
    else if (k === 'back') go('messages');
  },
  type(ch) { sms.tap = null; insert(ch); },
  hold(k) {
    if (k === 'c') askClear();
    else if (k >= '0' && k <= '9' && sms.tap) { replacePrev(k); sms.tap = null; }
  },
  say() { return `Новое SMS, режим ${MODES[sms.lang][sms.mode]}. ${sms.text || 'Текст пуст'}`; }
};

S.smsMenu = listScreen('Опции', () => [
  { t: 'Отправить', run: () => {
    if (sms.text.trim()) go('number');
    else go('toast', { title: 'Нет текста', note: 'Сначала напишите SMS', next: 'sms' });
  } },
  { t: 'Очистить текст', run: () => {
    if (sms.text) askClear();
    else go('toast', { title: 'Уже пусто', next: 'sms' });
  } },
  { t: 'Сохранить и выйти', run: () => go('messages') }
], 'sms');

S.number = {
  to: '',
  hint: ['Наберите номер цифрами, Enter — отправить (демо, без сети)', 'Наберите номер (* — плюс), длинная клавиша — отправить (демо)'],
  draw(now) {
    text('Номер получателя', 3, 12);
    box(0, 16, W, 1);
    box(6, 44, 180, 32);
    box(8, 46, 176, 28, false);
    text(this.to, 14, 66, { size: 16 });
    setFont(16);
    if (now % 900 < 520) box(15 + ctx.measureText(this.to).width, 51, 2, 18);
    if (this.to.length < 3) text('Минимум 3 цифры', W / 2, 98, { size: 12, align: 'center' });
    soft('Отправить');
  },
  key(k) {
    if (k === 'navi') {
      if (this.to.replace('+', '').length >= 3) go('sending', this.to);
      else tone(196, 0.12);
    } else if (k === 'c') {
      if (this.to) this.to = this.to.slice(0, -1);
      else go('sms');
    } else if (k === 'back') go('sms');
    else if (k === '*') { if (!this.to) this.to = '+'; }
    else if (k.length === 1 && k >= '0' && k <= '9' && this.to.length < 15) this.to += k;
  },
  say() { return 'Номер получателя: ' + (this.to || 'пусто'); }
};

S.sending = {
  hint: ['Отправка… Backspace — отменить', 'Отправка… C — отменить'],
  enter(to) { this.to = to; this.t = 0; },
  tick(dt) {
    this.t += dt;
    if (this.t < 1800) return;
    cfg.sent.unshift({ to: this.to, text: sms.text });
    cfg.sent = cfg.sent.slice(0, 20);
    setSms('', 0);
    S.number.to = '';
    tone(1319, 0.12);
    go('toast', { title: 'Отправлено!', note: 'Демо: SMS хранится здесь', next: 'messages' });
  },
  draw() {
    const p = this.t / 1800, x = 8 + Math.round(p * 122);
    text('Отправка…', W / 2, 26, { size: 15, align: 'center' });
    for (let d = 6; d < x - 4; d += 8) box(d, 66, 4, 2);
    sprite(ICON.mail, x, 50, 3);
    text(this.to, W / 2, 104, { align: 'center' });
    soft('C — отмена');
  },
  key(k) { if (k === 'c' || k === 'back') go('sms'); },
  say() { return 'Отправка сообщения на ' + this.to; }
};

S.sent = listScreen('Отправленные', () => cfg.sent.map((m, i) => ({
  t: `${m.to}: ${m.text}`, run: () => go('view', i)
})).concat([{
  t: 'Удалить все', run: () => go('confirm', {
    q: 'Удалить все сообщения?',
    yes: () => { cfg.sent = []; save(); go('toast', { title: 'Удалено', next: 'messages' }); },
    no: () => go('sent')
  })
}]), 'messages');

S.view = {
  hint: ['↑ ↓ — прокрутка, Enter — удалить, Backspace — назад', '▲ ▼ — прокрутка, длинная клавиша — удалить, C — назад'],
  enter(i) { this.i = i; this.top = 0; },
  draw() {
    const m = cfg.sent[this.i];
    text('Кому: ' + m.to, 3, 12, { max: 186 });
    box(0, 16, W, 1);
    const lines = wrap(m.text, 180);
    this.max = Math.max(0, lines.length - 6);
    lines.slice(this.top, this.top + 6).forEach((l, i) => text(l.s, 4, 30 + i * 16));
    soft('Удалить');
  },
  key(k) {
    if (k === 'up') this.top = Math.max(0, this.top - 1);
    else if (k === 'down') this.top = Math.min(this.max || 0, this.top + 1);
    else if (k === 'c' || k === 'back') go('sent');
    else if (k === 'navi') {
      const i = this.i;
      go('confirm', {
        q: 'Удалить это сообщение?',
        yes: () => {
          cfg.sent.splice(i, 1);
          save();
          go('toast', { title: 'Удалено', next: cfg.sent.length ? 'sent' : 'messages' });
        },
        no: () => go('view', i)
      });
    }
  },
  say() { const m = cfg.sent[this.i]; return `Сообщение для ${m.to}: ${m.text}`; }
};

/* ---------- Змейка ---------- */
const COLS = 31, ROWS = 19, CELL = 6, FX = 3, FY = 19;
const FIELDS = ['открытое', 'рамка', 'сад'];
let game = null;
const cellId = (x, y) => y * COLS + x;
function gardenWalls() {
  const w = new Set();
  for (let i = 0; i < 6; i++) {
    w.add(cellId(6 + i, 4)); w.add(cellId(19 + i, 4));
    w.add(cellId(6 + i, 14)); w.add(cellId(19 + i, 14));
  }
  for (let i = 0; i < 3; i++) {
    w.add(cellId(15, 1 + i)); w.add(cellId(15, 15 + i));
  }
  return w;
}
function freeCell(g) {
  const busy = new Set(g.walls);
  g.snake.forEach(p => busy.add(cellId(p[0], p[1])));
  if (g.food) busy.add(cellId(g.food[0], g.food[1]));
  if (g.bonus) busy.add(cellId(g.bonus.x, g.bonus.y));
  const free = [];
  for (let i = 0; i < COLS * ROWS; i++) if (!busy.has(i)) free.push(i);
  if (!free.length) return null;
  const c = free[Math.floor(Math.random() * free.length)];
  return [c % COLS, Math.floor(c / COLS)];
}
function newGame() {
  game = {
    snake: [[6, 9], [5, 9], [4, 9], [3, 9]], dir: [1, 0], queue: [], acc: 0,
    score: 0, eaten: 0, food: null, bonus: null, paused: false, dying: 0, over: false,
    record: false, field: cfg.field, walls: cfg.field === 2 ? gardenWalls() : new Set()
  };
  game.food = freeCell(game);
}
function die(g) {
  g.dying = 1;
  tone(140, 0.35, 0.05);
  if (g.score > cfg.best) { cfg.best = g.score; g.record = true; save(); }
}
function stepGame(g) {
  if (g.queue.length) g.dir = g.queue.shift();
  let x = g.snake[0][0] + g.dir[0], y = g.snake[0][1] + g.dir[1];
  if (g.field === 1) {
    if (x < 0 || y < 0 || x >= COLS || y >= ROWS) { die(g); return; }
  } else { x = (x + COLS) % COLS; y = (y + ROWS) % ROWS; }
  const grow = !!g.food && x === g.food[0] && y === g.food[1];
  const body = grow ? g.snake : g.snake.slice(0, -1);
  if (g.walls.has(cellId(x, y)) || body.some(p => p[0] === x && p[1] === y)) { die(g); return; }
  g.snake.unshift([x, y]);
  if (grow) {
    g.score += cfg.speed;
    g.eaten++;
    tone(784, 0.06);
    g.food = null;
    g.food = freeCell(g);
    if (!g.food) { die(g); return; }
    if (g.eaten % 5 === 0 && !g.bonus) {
      const c = freeCell(g);
      if (c) g.bonus = { x: c[0], y: c[1], left: 45 };
    }
    refresh();
  } else g.snake.pop();
  if (g.bonus) {
    if (g.bonus.x === x && g.bonus.y === y) {
      g.score += cfg.speed * 5;
      g.bonus = null;
      tone(1175, 0.12);
      refresh();
    } else if (--g.bonus.left <= 0) g.bonus = null;
  }
}

function changeSpeed(d) { cfg.speed = (cfg.speed - 1 + d + 9) % 9 + 1; save(); }
function changeField(d) { cfg.field = (cfg.field + d + 3) % 3; save(); }
S.snakeMenu = listScreen('Змейка', () => {
  const it = [
    { t: 'Новая игра', run: () => go('snake', 'new') },
    { t: 'Скорость: ' + cfg.speed, run: () => changeSpeed(1), step: changeSpeed },
    { t: 'Поле: ' + FIELDS[cfg.field], run: () => changeField(1), step: changeField },
    { t: 'Рекорд: ' + cfg.best, run: () => {
      if (cfg.best) go('confirm', {
        q: 'Сбросить рекорд?',
        yes: () => { cfg.best = 0; save(); go('snakeMenu'); },
        no: () => go('snakeMenu')
      });
    } }
  ];
  if (game && !game.over && !game.dying) it.unshift({ t: 'Продолжить', run: () => go('snake') });
  return it;
}, 'menu');

const TURN = { up: [0, -1], 2: [0, -1], down: [0, 1], 8: [0, 1], left: [-1, 0], 4: [-1, 0], right: [1, 0], 6: [1, 0] };
S.snake = {
  hint: ['Стрелки или WASD — поворот, Enter — пауза, Backspace — меню', '2 4 6 8 — поворот, длинная клавиша — пауза, C — меню'],
  enter(arg) {
    if (arg === 'new' || !game || game.over) newGame();
    game.paused = false;
  },
  leave() { if (game) game.paused = true; },
  tick(dt) {
    const g = game;
    if (g.dying) {
      g.dying += dt;
      if (g.dying > 1000) { g.over = true; go('over'); }
      return;
    }
    if (g.paused) return;
    g.acc += dt;
    const every = 250 - cfg.speed * 21;
    while (g.acc >= every && !g.dying) { g.acc -= every; stepGame(g); }
  },
  draw(now) {
    const g = game;
    text('Счёт ' + g.score, 2, 12, { size: 12 });
    if (g.bonus) {
      sprite(ICON.gem, 84, 4);
      box(93, 5, Math.ceil(g.bonus.left / 45 * 26), 4);
    }
    text('Рек. ' + Math.max(cfg.best, g.score), W - 2, 12, { size: 12, align: 'right' });
    if (g.field === 1) {
      box(1, 17, 190, 118);
      box(3, 19, 186, 114, false);
    } else {
      for (let x = 1; x < 191; x += 6) { box(x, 17, 3, 1); box(x, 134, 3, 1); }
      for (let y = 17; y < 135; y += 6) { box(1, y, 1, 3); box(190, y, 1, 3); }
    }
    g.walls.forEach(c => {
      const x = FX + c % COLS * CELL, y = FY + Math.floor(c / COLS) * CELL;
      box(x, y, 6, 6);
      box(x + 1, y + 1, 2, 2, false);
      box(x + 4, y + 4, 1, 1, false);
    });
    if (g.food) sprite(ICON.berry, FX + g.food[0] * CELL, FY + g.food[1] * CELL);
    if (g.bonus && (g.bonus.left > 12 || now % 240 < 150)) sprite(ICON.gem, FX + g.bonus.x * CELL, FY + g.bonus.y * CELL);
    if (!g.dying || Math.floor(g.dying / 140) % 2) {
      g.snake.forEach((p, i) => {
        const x = FX + p[0] * CELL, y = FY + p[1] * CELL, prev = g.snake[i - 1];
        if (prev) {
          const dx = prev[0] - p[0], dy = prev[1] - p[1];
          box(x + 1, y + 1, 4, 4);
          if (Math.abs(dx) + Math.abs(dy) === 1) box(x + 1 + dx * 3, y + 1 + dy * 3, 4, 4);
          if (i % 3 === 2) box(x + 2, y + 2, 2, 2, false);
        } else {
          box(x, y, 6, 6);
          box(x + 2 + (g.dir[0] > 0 ? 1 : 0), y + 2 + (g.dir[1] > 0 ? 1 : 0) - (g.dir[0] ? 1 : 0), 2, 2, false);
        }
      });
    }
    if (g.paused) {
      box(36, 50, 120, 50);
      text('Пауза', W / 2, 72, { size: 17, align: 'center', inv: true });
      text('* — заново', W / 2, 91, { size: 12, align: 'center', inv: true });
    }
  },
  key(k) {
    const g = game;
    if (k === 'c' || k === 'back') { if (!g.dying) go('snakeMenu'); return; }
    if (g.dying) return;
    if (k === 'navi') { g.paused = !g.paused; return; }
    if (k === '*' && g.paused) { newGame(); return; }
    const d = TURN[k];
    if (!d || g.paused) return;
    const last = g.queue.length ? g.queue[g.queue.length - 1] : g.dir;
    if (last[0] * d[0] + last[1] * d[1] === 0 && g.queue.length < 2) g.queue.push(d);
  },
  say() { return `Змейка${game.paused ? ', пауза' : ''}. Счёт ${game.score}`; }
};

S.over = {
  hint: ['Enter — играть заново, Backspace — меню игры', 'Длинная клавиша — заново, C — меню игры'],
  draw(now) {
    text('Игра окончена', W / 2, 24, { size: 16, align: 'center' });
    text(game.score, W / 2, 68, { size: 36, align: 'center' });
    if (game.record) {
      if (now % 800 < 560) text('Новый рекорд!', W / 2, 96, { size: 14, align: 'center' });
    } else text('Рекорд: ' + cfg.best, W / 2, 96, { size: 14, align: 'center' });
    soft('Заново');
  },
  key(k) {
    if (k === 'navi') go('snake', 'new');
    else if (k === 'c' || k === 'back') go('snakeMenu');
  },
  say() { return `Игра окончена. Счёт ${game.score}. ${game.record ? 'Новый рекорд!' : 'Рекорд ' + cfg.best}`; }
};

/* ---------- Рингтон: Ф. Таррега, «Большой вальс», 1902 ---------- */
const NOTES = [
  [88, 0.5], [86, 0.5], [78, 1], [80, 1],
  [85, 0.5], [83, 0.5], [74, 1], [76, 1],
  [83, 0.5], [81, 0.5], [73, 1], [76, 1], [81, 3]
];
let acc = 0;
const SCORE = NOTES.map(([m, len]) => { const n = { m, len, at: acc }; acc += len; return n; });
const TOTAL = acc;
const LATIN = ['C', 'C#', 'D', 'D#', 'E', 'F', 'F#', 'G', 'G#', 'A', 'A#', 'B'];
const SOLFA = ['до', 'до-диез', 'ре', 'ре-диез', 'ми', 'фа', 'фа-диез', 'соль', 'соль-диез', 'ля', 'ля-диез', 'си'];
const BARS = 14;
const tune = { beat: 0, idx: -1, playing: false, loop: true, vol: 3, bpm: 180, bars: new Array(BARS).fill(0), stop: null };
function hush() { if (tune.stop) tune.stop(); tune.stop = null; }
function setPlaying(p) {
  hush();
  tune.playing = p;
  if (p) tune.idx = -1;
  phone.classList.toggle('ringing', p);
}
function stopTune() { setPlaying(false); tune.beat = 0; tune.idx = -1; }
function changeTempo(d) { tune.bpm = Math.max(80, Math.min(240, tune.bpm + d * 10)); }

S.tune = {
  hint: ['Ф. Таррега, «Большой вальс». Enter — пуск и пауза, * — сначала, # — повтор, ← → — темп, ↑ ↓ — громкость',
    'Длинная клавиша — пуск и пауза, * — сначала, # — повтор, 4 и 6 — темп, ▲ ▼ — громкость'],
  enter() { stopTune(); tune.bars.fill(0); },
  leave() { stopTune(); },
  tick(dt) {
    let note = null;
    if (tune.playing) {
      tune.beat += dt / 60000 * tune.bpm;
      if (tune.beat >= TOTAL + (tune.loop ? 1 : 0)) {
        if (tune.loop) { tune.beat = 0; tune.idx = -1; }
        else { stopTune(); refresh(); }
      }
    }
    if (tune.playing) {
      const i = SCORE.findIndex(n => tune.beat >= n.at && tune.beat < n.at + n.len);
      if (i !== tune.idx) {
        tune.idx = i;
        if (i >= 0) {
          hush();
          const n = SCORE[i], left = n.at + n.len - tune.beat;
          tune.stop = tone(440 * Math.pow(2, (n.m - 69) / 12), left * 60 / tune.bpm * 0.93, tune.vol * 0.018);
        }
      }
      note = i >= 0 ? SCORE[i] : null;
    }
    for (let b = 0; b < BARS; b++) {
      let target = 0;
      if (note) {
        const c = (note.m - 73) * 0.6, env = 1 - 0.6 * (tune.beat - note.at) / note.len;
        target = env * (Math.exp(-((b - c) ** 2) / 3) + 0.55 * Math.exp(-((b - c - 4) ** 2) / 2) + 0.35 * Math.exp(-((b - c + 4) ** 2) / 2));
      }
      tune.bars[b] = Math.max(Math.min(1, target), tune.bars[b] - dt * 0.0024);
    }
  },
  draw() {
    text('Большой вальс', 3, 12, { max: 130 });
    text(tune.bpm + ' bpm', W - 3, 12, { size: 11, align: 'right' });
    box(0, 16, W, 1);
    SCORE.forEach((n, i) => {
      const x = 5 + n.at * 15, y = 20 + (88 - n.m) * 3, w = n.len * 15 - 1;
      if (i === tune.idx) box(x, y - 1, w, 7);
      else {
        box(x, y, w, 5);
        if (tune.beat < n.at + n.len) box(x + 1, y + 1, w - 2, 3, false);
      }
    });
    const px = 5 + Math.min(TOTAL, tune.beat) * 15;
    for (let y = 18; y < 72; y += 4) box(px, y, 1, 2);
    tune.bars.forEach((v, b) => {
      const segs = Math.max(1, Math.round(v * 10));
      for (let s = 0; s < segs; s++) box(5 + b * 9, 112 - s * 4, 7, 3);
    });
    const n = SCORE[tune.idx];
    if (n) {
      text(LATIN[n.m % 12] + (Math.floor(n.m / 12) - 1), 161, 95, { size: 20, align: 'center' });
      text(SOLFA[n.m % 12], 161, 111, { size: 11, align: 'center', max: 60 });
    } else sprite(ICON.note, 143, 80, 2);
    const vol = cfg.sound ? tune.vol : 0;
    for (let i = 0; i < 5; i++) {
      const h = i < vol ? 4 + i * 2 : 1;
      box(3 + i * 6, 132 - h, 4, h);
    }
    soft(tune.playing ? 'Пауза' : 'Играть');
    text(tune.loop ? 'повтор' : '1 раз', W - 3, 131, { size: 11, align: 'right' });
  },
  key(k) {
    if (k === 'navi') setPlaying(!tune.playing);
    else if (k === '*') { tune.beat = 0; setPlaying(true); }
    else if (k === '#') tune.loop = !tune.loop;
    else if (k === 'left' || k === '4') changeTempo(-1);
    else if (k === 'right' || k === '6') changeTempo(1);
    else if (k === 'up') {
      if (!cfg.sound) { cfg.sound = true; tune.vol = 1; save(); }
      else tune.vol = Math.min(5, tune.vol + 1);
    } else if (k === 'down') tune.vol = Math.max(0, tune.vol - 1);
    else if (k === 'c' && (tune.playing || tune.beat > 0)) stopTune();
    else if (k === 'c' || k === 'back') go('menu');
  },
  say() {
    const vol = cfg.sound ? tune.vol : 0;
    return `Рингтон Большой вальс, ${tune.playing ? 'играет' : 'остановлен'}, темп ${tune.bpm}, громкость ${vol}, ${tune.loop ? 'повтор включён' : 'один раз'}`;
  }
};

/* ---------- Ввод ---------- */
function press(k) {
  if (k === 'power') {
    if (on) { go('home'); on = false; } else { on = true; go('boot'); }
    phone.classList.toggle('off', !on);
    document.querySelector('.power').setAttribute('aria-pressed', String(on));
    refresh();
    return;
  }
  if (!on) return;
  if (cur !== S.snake && cur !== S.tune) tone(k === 'c' || k === 'back' ? 660 : 880, 0.035, 0.02);
  cur.key(k);
  refresh();
}
function hold(k) {
  if (on && cur.hold) { cur.hold(k); refresh(); }
}
function flash(k) {
  const b = Array.from(phone.querySelectorAll('button')).find(el => el.dataset.key === k);
  if (!b) return;
  b.classList.add('down');
  setTimeout(() => b.classList.remove('down'), 120);
}

phone.querySelectorAll('button').forEach(b => {
  const k = b.dataset.key;
  let timer = 0;
  const release = () => { clearTimeout(timer); b.classList.remove('down'); };
  b.addEventListener('mousedown', e => e.preventDefault());
  b.addEventListener('pointerdown', e => {
    if (e.button !== 0) return;
    b.classList.add('down');
    press(k);
    clearTimeout(timer);
    timer = setTimeout(() => hold(k), 600);
  });
  ['pointerup', 'pointercancel', 'pointerleave'].forEach(t => b.addEventListener(t, release));
  /* detail === 0: нажатие с клавиатуры или из вспомогательных технологий */
  b.addEventListener('click', e => { if (e.detail === 0) { flash(k); press(k); } });
});
phone.addEventListener('contextmenu', e => e.preventDefault());

const KEYMAP = {
  ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
  Enter: 'navi', Backspace: 'c', Escape: 'back'
};
const WASD = { KeyW: 'up', KeyA: 'left', KeyS: 'down', KeyD: 'right' };
document.addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey || !on) return;
  const onButton = e.target instanceof Element && e.target.closest('button');
  if (onButton && (e.key === 'Enter' || e.key === ' ')) return;
  let k = KEYMAP[e.key];
  if (!k && cur.type && e.key.length === 1) {
    e.preventDefault();
    cur.type(e.key);
    refresh();
    return;
  }
  if (!k && cur.type && e.key === 'Delete') { e.preventDefault(); askClear(); return; }
  if (!k && cur === S.snake) k = e.key === ' ' ? 'navi' : WASD[e.code];
  if (!k && cur === S.tune && e.key === ' ') k = 'navi';
  if (!k && cur === S.number && e.key === '+') k = '*';
  if (!k && e.key.length === 1 && '0123456789*#'.includes(e.key)) k = e.key;
  if (!k) return;
  e.preventDefault();
  if (e.repeat && !['up', 'down', 'left', 'right', 'c'].includes(k)) return;
  /* удержание Backspace стирает текст, но не выбрасывает из экрана */
  if (e.repeat && k === 'c' && !(cur === S.sms && sms.text)) return;
  flash(k === 'back' ? 'c' : k);
  press(k);
});

document.addEventListener('visibilitychange', () => {
  if (!document.hidden) return;
  if (cur === S.snake && !game.dying) game.paused = true;
  if (cur === S.tune && tune.playing) setPlaying(false);
  refresh();
});

/* Подгоняем экран к целым физическим пикселям, если масштаб к ним близок */
function fit() {
  const u = phone.offsetWidth / 300, dpr = window.devicePixelRatio || 1;
  const k = u * dpr, n = Math.max(1, Math.round(k));
  const s = Math.abs(k - n) / k < 0.04 ? n / dpr : u;
  lcd.style.width = W * s + 'px';
  lcd.style.height = H * s + 'px';
}
window.addEventListener('resize', fit);
if (coarse.addEventListener) coarse.addEventListener('change', refresh);

let last = performance.now();
function frame(now) {
  const dt = Math.max(0, Math.min(100, now - last));
  last = now;
  if (on && cur.tick) cur.tick(dt);
  box(0, 0, W, H, false);
  if (on) cur.draw(now);
  commit();
  requestAnimationFrame(frame);
}

fit();
go('home');
requestAnimationFrame(frame);
