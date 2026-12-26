// Операционная система «Сойки»: экраны, SMS, мелодии, настройки, клавиатура.
const $ = s => document.querySelector(s);
const pad = n => String(n).padStart(2, '0');
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));

/* ---------- память ---------- */
const CONTACTS = [
  { name: 'Бабушка', num: '20-14', say: ['Внучок, печатай крупнее, я без очков.', 'Поняла. Шапку надел?', 'Приезжай в субботу, пироги будут с капустой.'] },
  { name: 'Лёха', num: '31-07', say: ['Ок. Ты до Бурелома в Полозе дошёл?', 'Ха, принято! Созвон вечером.', 'Гриб ешь, он хвост укорачивает.'] },
  { name: 'Мама', num: '20-15', say: ['Хорошо. Купи хлеба по дороге.', 'Ты поел?', 'Целую. Позвони, как доедешь.'] },
  { name: 'Мастерская', num: '55-12', say: ['Ваш телефон готов. Он и не ломался.', 'Работаем с 9 до 18, обед с 13.', 'Приняли. Номер заявки 312.'] },
];
const LIGHTS = [
  { name: 'Янтарь', bg: '#f0b04a', ink: '43,24,8' },
  { name: 'Мята', bg: '#8fdcae', ink: '10,40,32' },
  { name: 'Лёд', bg: '#a9d4f2', ink: '12,28,58' },
];
const DARK = { bg: '#a3a78f', ink: '34,37,28' };
const store = {
  best: 0, speed: 2, ring: 0, vol: 3, keys: true, vibro: true, light: 0, view: 0, drafts: [], sent: [],
  inbox: [
    { who: 'Лёха', at: Date.now() - 5400e3, text: 'Полоз затягивает! Шесть желудей — и открывается нора на следующий уровень.' },
    { who: 'Сойка', at: Date.now() - 9000e3, read: true, text: 'Добро пожаловать! Кнопка # меняет регистр и язык, долгое нажатие ставит цифру.' },
  ],
};
try { Object.assign(store, JSON.parse(localStorage.getItem('soyka-c12') || '{}')); } catch {}
const save = () => { try { localStorage.setItem('soyka-c12', JSON.stringify(store)); } catch {} };
const stamp = at => { const d = new Date(at); return `${pad(d.getDate())}.${pad(d.getMonth() + 1)} ${pad(d.getHours())}:${pad(d.getMinutes())}`; };

/* ---------- общие детали интерфейса ---------- */
function softkeys(g, l, r) {
  g.dots(54);
  if (l) g.text(l, 2, 56);
  if (r) g.text(r, 94, 56, { align: 'r' });
}
function header(g, s, right) {
  g.text(s, 2, 0);
  if (right) g.text(right, 94, 0, { align: 'r' });
  g.dots(9);
}
function layout(text, width = 90) { // перенос по словам; возвращает отрезки строк
  const out = []; let a = 0, w = 0, sp = -1;
  for (let i = 0; i < text.length; i++) {
    const cw = (GLYPHS[text[i]] || GLYPHS['?']).w + 1;
    if (text[i] === ' ') { sp = i; w += cw; continue; }
    if (w + cw - 1 > width && i > a) {
      const b = sp >= a ? sp + 1 : i;
      out.push([a, b]); a = b; sp = -1;
      w = 0; for (let j = a; j < i; j++) w += (GLYPHS[text[j]] || GLYPHS['?']).w + 1;
    }
    w += cw;
  }
  out.push([a, text.length]);
  return out;
}

class List {
  constructor(title, items, o = {}) { this.title = title; this.src = items; this.i = 0; this.top = 0; this.t0 = 0; Object.assign(this, { l: 'Выбрать', r: 'Назад', empty: 'Пусто' }, o); }
  get items() { return typeof this.src === 'function' ? this.src() : this.src; }
  draw(g, t) {
    const it = this.items; this.i = clamp(this.i, 0, Math.max(0, it.length - 1));
    header(g, this.title, it.length ? `${this.i + 1}/${it.length}` : '');
    if (!it.length) g.text(this.empty, 48, 27, { align: 'c' });
    this.top = clamp(this.top, this.i - 3, this.i);
    const bar = it.length > 4;
    for (let r = 0; r < 4 && this.top + r < it.length; r++) {
      const e = it[this.top + r], on = this.top + r === this.i, y = 11 + r * 11;
      const end = bar ? 91 : 96;
      if (on) g.rect(0, y - 1, end, 11);
      const val = e.val ? e.val() : '', vw = val ? LCD.width(val) + 5 : 0;
      const room = end - 4 - vw, w = LCD.width(e.name);
      let x = 3;
      if (on && w > room) { const over = w - room + 6, p = (t - this.t0) % (over / 18 + 2); x -= Math.round(clamp((p - 1) * 18, 0, over)); }
      g.text(e.name, x, y + 1, { v: on ? 0 : 1, min: 2, max: end - 2 - vw });
      if (val) g.text(val, end - 3, y + 1, { v: on ? 0 : 1, align: 'r' });
    }
    if (bar) { for (let y = 11; y < 53; y += 2) g.px(93, y); g.rect(92, 11 + Math.round(this.i / (it.length - 1) * 34), 3, 8); }
    softkeys(g, it.length ? this.l : '', this.r);
  }
  key(k) {
    const it = this.items, n = it.length;
    if (k === 'R') return os.pop();
    if (!n) return;
    if (k === 'up' || k === 'down') { this.i = (this.i + (k === 'up' ? n - 1 : 1)) % n; this.t0 = os.t; }
    else if (k === 'L' || k === 'OK') it[this.i].go?.();
    else if ((k === 'left' || k === 'right') && it[this.i].adj) it[this.i].adj(k === 'left' ? -1 : 1);
    else if (+k >= 1 && +k <= n) { this.i = k - 1; it[this.i].go?.(); }
  }
  say() { const e = this.items[this.i]; return e ? `${this.title}: ${e.name}${e.val ? ', ' + e.val() : ''}` : `${this.title}: ${this.empty}`; }
}

class Notice { // короткое сообщение на весь экран
  constructor(text, then, time = 1.5) { this.title = text; this.then = then; this.left = time; }
  draw(g) {
    const ln = layout(this.title, 82), y = 32 - ln.length * 5;
    g.frame(3, y - 8, 90, ln.length * 10 + 15);
    ln.forEach(([a, b], i) => g.text(this.title.slice(a, b).trim(), 48, y + i * 10, { align: 'c' }));
  }
  update(dt) { if ((this.left -= dt) <= 0) this.key(); }
  key() { if (this.done) return; this.done = true; os.pop(); this.then?.(); }
}

/* ---------- главный экран и меню ---------- */
class Idle {
  title = 'Главный экран';
  draw(g) {
    const d = new Date();
    for (let i = 0; i < 5; i++) g.rect(1, 48 - i * 9, 2 + i, 6 - (i === 0 ? 1 : 0));
    g.rect(92, 10, 2, 1); g.frame(90, 11, 6, 40); g.rect(92, 13, 2, 36);
    const un = store.inbox.filter(m => !m.read).length;
    if (un) { g.frame(11, 1, 13, 9); g.line(11, 1, 17, 6); g.line(23, 1, 17, 6); g.text(String(un), 27, 2); }
    else g.text('СОЙКА', 48, 2, { align: 'c' });
    if (!store.vol) g.text('без звука', 86, 2, { align: 'r' });
    const h = pad(d.getHours()), m = pad(d.getMinutes());
    g.text(h, 43, 16, { k: 3, align: 'r' }); g.text(m, 52, 16, { k: 3 });
    if (d.getMilliseconds() < 500) { g.rect(46, 21, 3, 3); g.rect(46, 30, 3, 3); }
    g.text(['вс', 'пн', 'вт', 'ср', 'чт', 'пт', 'сб'][d.getDay()] + ', ' + d.getDate() + ' ' +
      ['янв', 'фев', 'мар', 'апр', 'мая', 'июн', 'июл', 'авг', 'сен', 'окт', 'ноя', 'дек'][d.getMonth()], 48, 42, { align: 'c' });
    softkeys(g, 'Меню', un ? 'Читать' : 'Полоз');
  }
  key(k) {
    if (k === 'L' || k === 'OK') os.push(new Menu());
    else if (k === 'R') os.push(store.inbox.some(m => !m.read) ? inboxList() : new SnakeTitle());
    else if (k === 'down') os.push(contactsList());
    else if (/^[\d*#]$/.test(k)) os.push(new Dial(k));
  }
}

const ICONS = [
  (g, x, y, t) => { // конверт
    const f = Math.round(4 + 4 * Math.sin(t * 3));
    g.frame(x - 17, y - 11, 34, 22); g.line(x - 17, y - 11, x - 1, y + f - 3); g.line(x + 16, y - 11, x, y + f - 3);
    g.line(x - 16, y + 9, x - 7, y + 1); g.line(x + 15, y + 9, x + 6, y + 1);
  },
  (g, x, y, t) => { // полоз
    for (let i = -18; i < 15; i++) { const s = y + Math.round(Math.sin(i / 3.6 + t * 5) * 6); g.rect(x + i, s - 2, 1, 5); if (((i + 18) % 6) < 2 && i < 10) g.px(x + i, s, 0); if (i === 12) g.px(x + i, s - 1, 0); if (i === 14 && t % 1 < .5) g.rect(x + 15, s, 3, 1); }
  },
  (g, x, y, t) => { // ноты
    const b = Math.round(Math.abs(Math.sin(t * 4)) * 3), Y = y - b;
    g.rect(x - 7, Y - 9, 2, 17); g.rect(x + 8, Y - 11, 2, 17); g.line(x - 7, Y - 9, x + 9, Y - 11); g.line(x - 7, Y - 8, x + 9, Y - 10); g.line(x - 7, Y - 7, x + 9, Y - 9);
    for (const [a, c] of [[x - 12, Y + 6], [x + 3, Y + 4]]) { g.rect(a + 1, c, 5, 6); g.rect(a, c + 1, 7, 4); }
  },
  (g, x, y) => { // книжка
    g.frame(x - 13, y - 12, 26, 25); g.rect(x - 9, y - 12, 1, 25);
    for (let i = 0; i < 4; i++) g.rect(x - 15, y - 9 + i * 6, 4, 2);
    g.rect(x - 1, y - 7, 6, 6); g.rect(x - 4, y + 1, 12, 6); g.px(x - 4, y + 1, 0); g.px(x + 7, y + 1, 0);
  },
  (g, x, y, t) => { // регуляторы
    for (let i = 0; i < 3; i++) { const yy = y - 9 + i * 9, p = Math.round(Math.sin(t * 2 + i * 2) * 10); g.rect(x - 16, yy, 33, 1); g.rect(x + p - 2, yy - 3, 5, 7); g.rect(x + p - 1, yy - 2, 3, 5, 0); }
  },
];
const APPS = [['Сообщения', () => smsMenu()], ['Змейка «Полоз»', () => new SnakeTitle()], ['Мелодии', () => tunesList()], ['Контакты', () => contactsList()], ['Настройки', () => settings()]];
class Menu {
  i = 0; x = 0;
  get title() { return 'Меню: ' + APPS[this.i][0]; }
  update(dt) { this.x *= Math.exp(-dt * 16); if (Math.abs(this.x) < .5) this.x = 0; }
  draw(g, t) {
    ICONS[this.i](g, 48 + Math.round(this.x), 19, t);
    g.text(APPS[this.i][0], 48, 38, { align: 'c' });
    for (let i = 0; i < 5; i++) i === this.i ? g.rect(34 + i * 6, 49, 4, 3) : g.rect(35 + i * 6, 50, 2, 1);
    for (let i = 0; i < 4; i++) { g.rect(3 + i, 19 - i, 1, i * 2 + 1); g.rect(92 - i, 19 - i, 1, i * 2 + 1); }
    softkeys(g, 'Выбрать', 'Назад');
  }
  key(k) {
    if (k === 'L' || k === 'OK') os.push(APPS[this.i][1]());
    else if (k === 'R') os.pop();
    else if (k === 'left' || k === 'up') { this.i = (this.i + 4) % 5; this.x = -50; }
    else if (k === 'right' || k === 'down') { this.i = (this.i + 1) % 5; this.x = 50; }
    else if (+k >= 1 && +k <= 5) { this.i = k - 1; os.push(APPS[this.i][1]()); }
  }
}

/* ---------- SMS ---------- */
const CYR = ['', '', 'абвг', 'дежзё', 'ийкл', 'мноп', 'рсту', 'фхцч', 'шщъы', 'ьэюя'];
const LAT = ['', '', 'abc', 'def', 'ghi', 'jkl', 'mno', 'pqrs', 'tuv', 'wxyz'];
const PUNCT = '.,!?:;-()"\'', SYMB = '*+=/@#%&№_<>';
const MODES = ['Абв', 'абв', 'АБВ', 'Abc', 'abc', '123'];
const MAX = 201; // три части по 67 знаков
const parts = s => s.length === 0 ? [70, 1] : (() => {
  const uni = /[^\x20-\x7e]/.test(s), one = uni ? 70 : 160, many = uni ? 67 : 153;
  if (s.length <= one) return [one - s.length, 1];
  const n = Math.ceil(s.length / many); return [n * many - s.length, n];
})();

class Editor {
  title = 'Новое сообщение'; busy = true; editing = true; top = 0;
  constructor(text = '', to = null) { this.s = text; this.p = text.length; this.to = to; this.mode = 0; this.tap = null; this.blink = 0; }
  update(dt) { this.blink += dt; if (this.tap && (this.tap.left -= dt) <= 0) this.tap = null; }
  upper() {
    const m = MODES[this.mode];
    if (m === 'АБВ') return true;
    return (m === 'Абв' || m === 'Abc') && /(^|[.!?]\s+)$/.test(this.s.slice(0, this.p));
  }
  insert(c) {
    if (this.s.length >= MAX) { Sound.beep(300, .1); return false; }
    this.s = this.s.slice(0, this.p) + c + this.s.slice(this.p); this.p += c.length; this.blink = 0; return true;
  }
  type(c) { this.tap = null; if (GLYPHS[c]) this.insert(c); }
  del() { if (this.p) { this.s = this.s.slice(0, this.p - 1) + this.s.slice(this.p); this.p--; } this.tap = null; this.blink = 0; }
  key(k, long) {
    if (/^\d$/.test(k)) {
      if (long) { // удержание заменяет букву цифрой
        if (this.tap?.k === k) this.del();
        this.tap = null; this.insert(k); return;
      }
      const m = MODES[this.mode];
      const set = m === '123' ? k : k === '0' ? ' 0' : k === '1' ? PUNCT + '1' : (/[a-z]/i.test(m) ? LAT : CYR)[k] + k;
      if (this.tap?.k === k && set.length > 1) {
        const t = this.tap; t.i = (t.i + 1) % set.length; t.left = .9;
        this.s = this.s.slice(0, this.p - 1) + (t.up ? set[t.i].toUpperCase() : set[t.i]) + this.s.slice(this.p); this.blink = 0; return;
      }
      const up = this.upper();
      if (this.insert(up ? set[0].toUpperCase() : set[0])) this.tap = set.length > 1 ? { k, i: 0, up, left: .9 } : null;
      return;
    }
    this.tap = null;
    if (k === '#') this.mode = (this.mode + 1) % MODES.length;
    else if (k === '*') os.push(new Symbols(this));
    else if (k === 'left') this.p = Math.max(0, this.p - 1);
    else if (k === 'right') this.p = Math.min(this.s.length, this.p + 1);
    else if (k === 'up' || k === 'down') {
      const L = layout(this.s), r = this.row(L), n = clamp(r + (k === 'up' ? -1 : 1), 0, L.length - 1);
      if (n !== r) this.p = Math.min(L[n][0] + this.p - L[r][0], n < L.length - 1 ? L[n][1] - 1 : L[n][1]);
    }
    else if (k === 'R') this.s ? this.del() : os.pop();
    else if (k === 'L' || k === 'OK') this.options();
    this.blink = 0;
  }
  row(L) { let r = 0; L.forEach(([a], i) => { if (this.p >= a) r = i; }); return r; }
  options() {
    const has = this.s.trim();
    os.push(new List('Опции', [
      ...(has ? [{ name: 'Отправить', go: () => { os.pop(); this.to ? send(this.s, this.to) : os.push(recipients(this.s)); } },
        { name: 'В черновики', go: () => { store.drafts.unshift({ at: Date.now(), text: this.s }); save(); os.pop(); os.pop(); os.push(new Notice('Сохранено')); } },
        { name: 'Стереть всё', go: () => { this.s = ''; this.p = 0; os.pop(); } }] : []),
      { name: 'Выйти без отправки', go: () => { os.pop(); os.pop(); } },
    ]));
  }
  draw(g) {
    const [left, n] = parts(this.s);
    g.text(MODES[this.mode], 2, 0); g.text(`${left}/${n}`, 94, 0, { align: 'r' }); g.dots(9);
    const L = layout(this.s), r = this.row(L);
    this.top = clamp(this.top, r - 3, r);
    for (let i = 0; i < 4 && this.top + i < L.length; i++) {
      const [a, b] = L[this.top + i], y = 11 + i * 11; g.text(this.s.slice(a, b), 2, y);
      if (this.top + i === r) {
        const w = LCD.width(this.s.slice(a, this.p)), x = this.p > a ? 3 + w : 1;
        if (this.tap) { const cw = LCD.width(this.s[this.p - 1]); g.rect(x - 1 - cw, y + 9, cw, 1); }
        else if (this.blink % 1 < .55) g.rect(Math.min(95, x), y - 1, 1, 10);
      }
    }
    softkeys(g, 'Опции', this.s ? 'Стереть' : 'Назад');
  }
  say() { return `Текст: ${this.s || 'пусто'}. Режим ${MODES[this.mode]}`; }
}
class Symbols {
  title = 'Выбор символа'; busy = true; i = 0; set = [...(PUNCT + SYMB + '«»—')];
  constructor(ed) { this.ed = ed; }
  draw(g) {
    header(g, 'Символ');
    this.set.forEach((c, i) => { const x = 3 + (i % 9) * 10, y = 13 + ((i / 9) | 0) * 13, on = i === this.i; if (on) g.rect(x, y - 2, 10, 12); g.text(c, x + 5, y, { v: on ? 0 : 1, align: 'c' }); });
    softkeys(g, 'Вставить', 'Назад');
  }
  key(k) {
    const d = { left: -1, right: 1, up: -9, down: 9, 4: -1, 6: 1, 2: -9, 8: 9 }[k], n = this.set.length;
    if (d) { const j = this.i + d; if (j >= 0 && j < n) this.i = j; }
    else if (k === 'L' || k === 'OK' || k === '5') { os.pop(); this.ed.type(this.set[this.i]); }
    else if (k === 'R' || k === '*') os.pop();
  }
  say() { return 'Символ ' + this.set[this.i]; }
}
const recipients = text => new List('Кому', [...CONTACTS.map(c => ({ name: c.name, go: () => send(text, c.name) })),
  { name: 'Ввести номер', go: () => os.push(new Dial('', n => send(text, n))) }]);
function send(text, who) { os.home(); os.push(new Menu()); os.push(smsMenu()); os.push(new Sending(text, who)); }
class Sending {
  title = 'Отправка сообщения'; busy = true; p = 0;
  constructor(text, who) { this.text = text; this.who = who; }
  update(dt) {
    this.p += dt / 2.4;
    if (this.p < 1 || this.done) return;
    this.done = true;
    store.sent.unshift({ who: this.who, at: Date.now(), text: this.text }); store.sent.length = Math.min(store.sent.length, 30); save();
    Sound.beep(1568, .07); Sound.beep(2093, .1, .08);
    os.pop(); os.push(new Notice('Отправлено: ' + this.who));
    const c = CONTACTS.find(c => c.name === this.who);
    if (c) setTimeout(() => receive(c), 4500 + Math.random() * 3000);
  }
  draw(g, t) {
    header(g, 'Отправка');
    const x = 14 + this.p * 58, y = 30 - Math.sin(this.p * Math.PI) * 10;
    g.rect(3, 47, 1, 6); g.line(3, 47, 0, 43); g.line(3, 47, 6, 43);
    g.rect(90, 28, 2, 25); g.line(86, 53, 90, 38); g.line(95, 53, 91, 38);
    for (let r = 1; r < 4; r++) if ((t * 4 | 0) % 4 >= r) for (let a = -4; a <= 4; a++) g.px(91 - Math.cos(a / 6) * r * 4, 27 + Math.sin(a / 6) * r * 4);
    const X = Math.round(x), Y = Math.round(y);
    g.rect(X - 7, Y - 5, 15, 11, 0); g.frame(X - 7, Y - 5, 15, 11); g.line(X - 7, Y - 5, X, Y + 1); g.line(X + 7, Y - 5, X, Y + 1);
    for (let i = 1; i < 6; i++) if (this.p > i * .04) g.px(X - 8 - i * 3, Y + i);
    g.text(Math.round(this.p * 100) + '%', 48, 56, { align: 'c' });
  }
  key(k) { if (k === 'R') { os.pop(); os.push(new Editor(this.text, this.who)); } }
}
function receive(c) {
  const last = store.inbox.find(m => m.who === c.name)?.text;
  const pool = c.say.filter(s => s !== last);
  store.inbox.unshift({ who: c.name, at: Date.now(), text: pool[Math.random() * pool.length | 0] });
  store.inbox.length = Math.min(store.inbox.length, 30); save();
  os.news = true;
  if (!Sound.cur) Sound.sms();
  os.buzz(300); os.wake();
}
class Incoming {
  title = 'Новое сообщение';
  draw(g, t) {
    ICONS[0](g, 48, 18, t);
    const m = store.inbox.find(m => !m.read);
    g.text(m ? 'SMS: ' + m.who : 'Сообщение', 48, 38, { align: 'c' }); softkeys(g, 'Читать', 'Позже');
  }
  key(k) { if (k === 'R') os.pop(); else if (k === 'L' || k === 'OK') { const m = store.inbox.find(m => !m.read) || store.inbox[0]; os.replace(new Reader(store.inbox, m, true)); } }
}
class Reader {
  constructor(box, m, reply) { this.box = box; this.m = m; this.reply = reply; this.top = 0; this.lines = layout(m.text, 87); if (!m.read) { m.read = true; save(); } this.title = `${m.who || 'Черновик'}: ${m.text}`; }
  draw(g) {
    const s = stamp(this.m.at), w = LCD.width(s.slice(6));
    g.text(this.m.who || 'Черновик', 2, 0, { max: 90 - w }); g.text(s.slice(6), 94, 0, { align: 'r' }); g.dots(9);
    for (let i = 0; i < 4 && this.top + i < this.lines.length; i++) g.text(this.m.text.slice(...this.lines[this.top + i]), 2, 11 + i * 11);
    const n = this.lines.length - 4;
    if (n > 0) { for (let y = 11; y < 53; y += 2) g.px(93, y); g.rect(92, 11 + Math.round(this.top / n * 34), 3, 8); }
    softkeys(g, this.reply ? 'Ответить' : 'Править', 'Назад');
  }
  key(k) {
    if (k === 'R') os.pop();
    else if (k === 'up') this.top = Math.max(0, this.top - 1);
    else if (k === 'down') this.top = clamp(this.top + 1, 0, Math.max(0, this.lines.length - 4));
    else if (k === 'L' || k === 'OK') os.push(this.reply ? new Editor('', this.m.who) : new Editor(this.m.text));
  }
}
const box = (title, key, reply) => new List(title, () => store[key].map(m => ({
  name: (key === 'inbox' && !m.read ? '* ' : '') + (m.who ? m.who + ': ' : '') + m.text, go: () => os.push(new Reader(store[key], m, reply)),
})), { l: 'Читать' });
const inboxList = () => box('Входящие', 'inbox', true);
const count = k => () => String(store[k].length);
const smsMenu = () => new List('Сообщения', [
  { name: 'Написать', go: () => os.push(new Editor()) },
  { name: 'Входящие', val: () => { const u = store.inbox.filter(m => !m.read).length; return u ? `${u} нов.` : String(store.inbox.length); }, go: () => os.push(inboxList()) },
  { name: 'Отправленные', val: count('sent'), go: () => os.push(box('Отправл.', 'sent', false)) },
  { name: 'Черновики', val: count('drafts'), go: () => os.push(box('Черновики', 'drafts', false)) },
]);

/* ---------- звонки ---------- */
class Dial {
  title = 'Набор номера'; busy = true;
  constructor(s, then) { this.s = s; this.then = then; }
  draw(g) {
    if (this.then) header(g, 'Номер');
    const rows = this.s.match(/.{1,8}/g) || [''];
    rows.slice(-2).forEach((r, i) => g.text(r, 93, 14 + i * 18, { k: 2, align: 'r' }));
    softkeys(g, this.s ? this.then ? 'Готово' : 'Вызов' : '', this.s ? 'Стереть' : 'Назад');
  }
  key(k) {
    if (/^[\d*#]$/.test(k)) { if (this.s.length < 16) this.s += k; }
    else if (k === 'R') { if (!this.s) return os.pop(); this.s = this.s.slice(0, -1); if (!this.s && !this.then) os.pop(); }
    else if ((k === 'L' || k === 'OK') && this.s) this.then ? this.then(this.s) : os.replace(new Call(this.s));
  }
  say() { return 'Номер ' + this.s; }
}
class Call {
  busy = true; t = 0; beeps = 0;
  constructor(who) { this.who = who; this.title = 'Вызов: ' + who; }
  update(dt) {
    this.t += dt;
    if (this.beeps < 3 && this.t > 1.2 + this.beeps * 3) { this.beeps++; this.v = Sound.beep(425, 1); }
    if (this.t > 10) { os.pop(); os.push(new Notice('Абонент не отвечает', null, 2)); }
  }
  draw(g, t) {
    g.text(this.t < 1.2 ? 'Соединение' : 'Вызов', 48, 6, { align: 'c' });
    for (let i = 0; i < 5; i++) (t * 5 | 0) % 6 > i ? g.rect(28 + i * 9, 22, 5, 5) : g.rect(30 + i * 9, 24, 1, 1);
    g.text(this.who, 48, 37, { align: 'c' }); softkeys(g, '', 'Отбой');
  }
  key(k) { if (k === 'R') { this.v?.stop(); os.pop(); } }
  leave() { this.v?.stop(); }
}
class Ringing {
  title = 'Входящий вызов: Лёха'; busy = true; lit = true; talk = null;
  constructor() { Sound.play(TUNES[store.ring]); os.buzz(700); }
  update(dt) {
    if (this.talk !== null) { this.talk += dt; return; }
    if (Sound.pos() > Sound.cur?.tune.len + .8) { if (this.again) return this.key('R'); this.again = true; Sound.play(TUNES[store.ring]); os.buzz(700); }
  }
  draw(g, t) {
    if (this.talk !== null) {
      g.text('Лёха', 48, 8, { align: 'c' }); g.text(`${pad(this.talk / 60 | 0)}:${pad(this.talk % 60 | 0)}`, 48, 24, { k: 2, align: 'c' });
      softkeys(g, '', 'Отбой'); return;
    }
    if (t % .8 < .55) g.text('Вам звонит', 48, 3, { align: 'c' });
    g.text('Лёха', 48, 14, { k: 2, align: 'c' });
    drawRoll(g, 34, 51, 20);
    softkeys(g, 'Ответить', 'Отбой');
  }
  key(k) { if (k === 'R') os.pop(); else if ((k === 'L' || k === 'OK') && this.talk === null) { Sound.stop(); this.talk = 0; } }
  leave() { Sound.stop(); }
}
const contactsList = () => new List('Контакты', CONTACTS.map(c => ({ name: c.name, val: () => c.num, go: () => os.push(new List(c.name, [
  { name: 'Написать SMS', go: () => os.push(new Editor('', c.name)) }, { name: 'Позвонить', go: () => os.push(new Call(c.name)) }])) })));

/* ---------- мелодии и визуализатор ---------- */
function drawRoll(g, y0, y1, speed = 26, tune = Sound.cur?.tune, pos = Sound.pos()) {
  if (!tune) return;
  const head = 26, span = Math.max(1, tune.hi - tune.lo);
  for (let y = y0; y <= y1; y += 3) g.px(head, y);
  for (const n of tune.notes) {
    const x = Math.round(head + (n.t - pos) * speed), w = Math.max(2, Math.round(n.d * speed) - 1);
    if (x > W || x + w < 0) continue;
    const y = Math.round(y1 - 2 - (n.midi - tune.lo) / span * (y1 - y0 - 3));
    if (pos >= n.t && pos < n.t + n.d * .9) { g.rect(x, y - 2, w, 6); g.rect(head - 1, y - 1, 3, 4, 0); g.rect(head, y - 3, 1, 8); }
    else if (pos >= n.t) for (let i = 0; i < w; i++) g.px(x + i, y + (x + i & 1));
    else g.rect(x, y, w, 2);
  }
}
const VIEWS = ['Ноты', 'Спектр', 'Волна'];
class Player {
  busy = true; lit = true; at = 0; peaks = new Float32Array(16); vals = new Float32Array(16);
  constructor(i) { this.i = i; this.start(0); }
  get tune() { return TUNES[this.i]; }
  get title() { return `Мелодия: ${this.tune.name}, ${this.tune.by}. Вид: ${VIEWS[store.view]}`; }
  start(from) { this.on = true; Sound.play(this.tune, from); }
  leave() { Sound.stop(); }
  blur() { if (this.on) { this.at = Math.max(0, Sound.pos()); this.on = false; Sound.stop(); } }
  update(dt) {
    if (this.on) { this.at = Math.max(0, Sound.pos()); if (this.at > this.tune.len + .3) this.start(0); }
    if (this.tip > 0) this.tip -= dt;
    // спектр: 16 логарифмических полос от 400 Гц до 8 кГц
    if (Sound.an) {
      const a = this.f ||= new Uint8Array(Sound.an.frequencyBinCount); Sound.an.getByteFrequencyData(a);
      const hzBin = Sound.ctx.sampleRate / Sound.an.fftSize;
      for (let b = 0; b < 16; b++) {
        const lo = 400 * 20 ** (b / 16) / hzBin | 0, hi = Math.max(lo + 1, Math.ceil(400 * 20 ** ((b + 1) / 16) / hzBin));
        let m = 0; for (let i = lo; i < hi; i++) m = Math.max(m, a[i]);
        const v = this.on ? clamp((m / 255 - .3) / .62, 0, 1) : 0;
        this.vals[b] = v; this.peaks[b] = Math.max(v, this.peaks[b] - dt * .7);
      }
    }
  }
  draw(g) {
    const tune = this.tune, note = this.on ? Sound.note() : null, y1 = 47;
    if (this.tip > 0) g.text(this.tipText, 2, 0);
    else g.text(note ? NOTE_RU[note.pc] : this.on ? '...' : 'Пауза', 2, 0);
    g.text(VIEWS[store.view], 94, 0, { align: 'r' }); g.dots(9);
    if (store.view === 0) drawRoll(g, 12, y1, 30, tune, this.at);
    else if (store.view === 1) for (let b = 0; b < 16; b++) {
      const h = Math.round(this.vals[b] * 34), x = b * 6 + 1;
      for (let j = 0; j < h; j++) if (j % 3 !== 2) g.rect(x, y1 - j, 4, 1);
      g.rect(x, y1 - 1 - Math.round(this.peaks[b] * 34), 4, 1);
    } else {
      const mid = 29; let py = mid;
      if (Sound.an && this.on) {
        const a = this.w ||= new Uint8Array(Sound.an.fftSize); Sound.an.getByteTimeDomainData(a);
        let s = 1; while (s < 1000 && !(a[s - 1] < 128 && a[s] >= 128)) s++;
        for (let x = 0; x < W; x++) { const y = clamp(Math.round(mid - (a[s + x * 2] - 128) / 128 * 17), 12, y1); g.line(x, py, x, y); g.px(x, y + 1); py = y; }
      } else g.rect(0, mid, W, 1);
    }
    g.dots(51); g.rect(0, 50, Math.round(clamp(this.at / tune.len, 0, 1) * W), 3);
    softkeys(g, store.ring === this.i ? 'На звонке' : 'На звонок', 'Назад');
  }
  key(k) {
    if (k === 'R') os.pop();
    else if (k === 'L') { store.ring = this.i; save(); this.flash('Выбрано'); }
    else if (k === 'OK' || k === '5') this.on ? this.blur() : this.start(this.at);
    else if (k === 'left' || k === 'right') { store.view = (store.view + (k === 'left' ? 2 : 1)) % 3; save(); }
    else if (k === 'up' || k === 'down') { setVol(k === 'up' ? 1 : -1); this.flash('Громк. ' + store.vol); }
  }
  flash(s) { this.tipText = s; this.tip = 1.2; }
}
const tunesList = () => new List('Мелодии', TUNES.map((t, i) => ({ name: t.name, val: () => store.ring === i ? '*' : '', go: () => os.push(new Player(i)) })), { l: 'Слушать' });

function setVol(d) { store.vol = clamp(store.vol + d, 0, 5); Sound.setVol(store.vol); save(); }
const settings = () => {
  const flip = k => ({ val: () => store[k] ? 'вкл' : 'выкл', go: () => { store[k] = !store[k]; save(); if (k === 'vibro' && store[k]) os.buzz(250); }, adj() { this.go(); } });
  const lamp = d => { store.light = (store.light + d + 3) % 3; save(); os.wake(); };
  return new List('Настройки', [
    { name: 'Громкость', val: () => String(store.vol), go: () => { store.vol = store.vol === 5 ? -1 : store.vol; setVol(1); Sound.beep(1568, .1); }, adj: d => { setVol(d); Sound.beep(1568, .1); } },
    { name: 'Экран', val: () => LIGHTS[store.light].name, go: () => lamp(1), adj: lamp },
    { name: 'Звук кнопок', ...flip('keys') },
    { name: 'Вибрация', ...flip('vibro') },
    { name: 'Позвонить себе', go: () => os.push(new Ringing()) },
  ], { l: 'Сменить' });
};

/* ---------- ядро ---------- */
const os = {
  stack: [new Idle()], t: 0, awake: 0, news: false,
  get top() { return this.stack[this.stack.length - 1]; },
  push(s) { this.stack.push(s); },
  pop() { if (this.stack.length > 1) this.stack.pop().leave?.(); },
  replace(s) { this.stack.pop().leave?.(); this.stack.push(s); },
  home() { while (this.stack.length > 1) this.pop(); },
  wake() { this.awake = 15; },
  buzz(ms) {
    if (!store.vibro) return;
    try { navigator.vibrate?.(ms); } catch {}
    const p = $('.phone'); p.classList.add('buzz'); clearTimeout(this.bz); this.bz = setTimeout(() => p.classList.remove('buzz'), ms);
  },
  press(k, long) {
    Sound.init(); this.wake();
    if (long && k === 'R' && !this.top.editing) { this.home(); return; }
    if (store.keys && !long && !(this.top instanceof SnakeGame)) Sound.click();
    this.top.key(k, long);
  },
};
Sound.vol = store.vol;
const lcd = new LCD($('#lcd'), $('.glass'));
const feathers = [...document.querySelectorAll('.grille i')];
let last = performance.now(), litNote = -1, themeKey = '', spoken = '';
function frame(now) {
  const dt = Math.min(.1, (now - last) / 1000); last = now; os.t += dt;
  os.top.update?.(dt);
  if (os.news && !os.top.busy) { os.news = false; os.push(new Incoming()); }
  lcd.clear(); os.top.draw(lcd, os.t);
  os.awake -= dt; if (os.top.lit || os.top instanceof SnakeGame) os.wake();
  const on = os.awake > 0, key = on ? 'l' + store.light : 'd';
  if (key !== themeKey) {
    themeKey = key; const th = on ? LIGHTS[store.light] : DARK; lcd.setTheme(th);
    document.documentElement.style.setProperty('--lcd', th.bg); $('.phone').classList.toggle('lit', on);
  }
  lcd.present(dt);
  const pc = Sound.note()?.pc ?? -1;
  if (pc !== litNote) { feathers[litNote]?.classList.remove('on'); feathers[pc]?.classList.add('on'); litNote = pc; }
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);
setInterval(() => { // текст экрана для программ чтения
  const s = os.top.say?.() || os.top.title; if (s !== spoken) { spoken = s; $('#say').textContent = s; }
}, 700);
document.addEventListener('visibilitychange', () => { if (document.hidden) os.top.blur?.(); });

/* ---------- ввод ---------- */
const held = new Map(); // источник → таймер удержания
function down(k, src, btn) {
  if (held.has(src)) return;
  btn?.classList.add('down');
  os.press(k);
  const h = { btn };
  if (/^\d$/.test(k) || k === 'R') h.t = setTimeout(() => {
    os.press(k, true);
    if (k === 'R' && os.top.editing) h.r = setInterval(() => os.top.editing && os.top.s ? os.top.del() : clearInterval(h.r), 70);
  }, 550);
  else if (/up|down|left|right/.test(k)) h.t = setTimeout(() => { h.r = setInterval(() => { if (!(os.top instanceof SnakeGame)) os.press(k); }, 130); }, 420);
  held.set(src, h);
}
function up(src) { const h = held.get(src); if (!h) return; clearTimeout(h.t); clearInterval(h.r); h.btn?.classList.remove('down'); held.delete(src); }
const buttons = {};
document.querySelectorAll('[data-k]').forEach(b => {
  const k = b.dataset.k; buttons[k] = b;
  b.addEventListener('mousedown', e => e.preventDefault()); // мышь не забирает фокус
  b.addEventListener('pointerdown', e => { if (e.button) return; try { b.setPointerCapture(e.pointerId); } catch {} down(k, 'p' + e.pointerId, b); });
  for (const ev of ['pointerup', 'pointercancel', 'lostpointercapture']) b.addEventListener(ev, e => up('p' + e.pointerId));
  b.addEventListener('click', e => { if (e.detail === 0) os.press(k); }); // Enter/пробел и вспомогательные технологии
  b.addEventListener('contextmenu', e => e.preventDefault());
});
const KEYMAP = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'L', Backspace: 'R', Escape: 'R', ' ': 'OK' };
addEventListener('keydown', e => {
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  if (document.activeElement?.dataset?.k && (e.key === 'Enter' || e.key === ' ')) return;
  let k = KEYMAP[e.key];
  if (os.top.editing && e.key.length === 1 && !/[\d*#]/.test(e.key)) { e.preventDefault(); Sound.init(); os.wake(); if (store.keys) Sound.click(); os.top.type(e.key); return; }
  if (os.top.editing && e.key === 'Escape') { e.preventDefault(); if (!e.repeat) os.press('L'); return; }
  if (!k && /^[\d*#]$/.test(e.key)) k = e.key;
  if (!k) return;
  e.preventDefault();
  if (!e.repeat) down(k, 'k' + e.code, buttons[k]);
});
addEventListener('keyup', e => up('k' + e.code));
addEventListener('blur', () => { [...held.keys()].forEach(up); });
// экран: смахивание — стрелка, касание — OK
let sw = null; const glass = $('.glass');
glass.addEventListener('pointerdown', e => { sw = [e.clientX, e.clientY, false]; glass.setPointerCapture(e.pointerId); });
glass.addEventListener('pointermove', e => {
  if (!sw) return; const dx = e.clientX - sw[0], dy = e.clientY - sw[1];
  if (Math.max(Math.abs(dx), Math.abs(dy)) < 22) return;
  os.press(Math.abs(dx) > Math.abs(dy) ? dx > 0 ? 'right' : 'left' : dy > 0 ? 'down' : 'up'); sw = [e.clientX, e.clientY, true];
});
glass.addEventListener('pointerup', () => { if (sw && !sw[2]) os.press('OK'); sw = null; });
glass.addEventListener('pointercancel', () => { sw = null; });
os.wake();
