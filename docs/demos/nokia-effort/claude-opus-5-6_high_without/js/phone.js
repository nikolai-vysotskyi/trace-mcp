/* Прошивка «Кирпича»: стек экранов, кнопки, подсветка, вибрация.
   Экран — объект { name, help, draw(f), key(k, rep), hold?(k), tick?(dt), char?(c), enter?(), leave?() }. */
(function () {
  const $ = (s) => document.querySelector(s);
  const { Frame, Panel, width, clip, wrap } = LCD;
  const f = new Frame(), panel = new Panel($('#lcd'));
  const calm = matchMedia('(prefers-reduced-motion: reduce)');
  const pick = (a) => a[Math.floor(Math.random() * a.length)];
  const DIG = /^[0-9*#]$/;

  /* ---------- память ---------- */
  const KEY = 'kirpich-k84';
  const mem = { ring: 0, tones: true, vibro: true, light: 0, vol: 3, muted: false, field: 0, speed: 4, best: {}, draft: '', inbox: [], sent: [] };
  try { Object.assign(mem, JSON.parse(memoryStore.getItem(KEY)) || {}); } catch (e) { /* память недоступна — работаем без неё */ }
  if (!mem.inbox.length) mem.inbox.push({ who: 'Прораб', text: 'Поздравляю с Кирпичом! Ответь на это сообщение: я на связи.', read: false });
  const save = () => { try { memoryStore.setItem(KEY, JSON.stringify(mem)); } catch (e) { /* то же */ } };
  Sound.vol = mem.vol; Sound.muted = mem.muted;
  const bestKey = () => mem.field + ':' + mem.speed;
  const best = () => Math.max(0, ...Object.values(mem.best));
  const unread = () => mem.inbox.filter((m) => !m.read).length;

  /* ---------- стек экранов ---------- */
  const stack = [];
  const top = () => stack[stack.length - 1];
  const show = () => { const s = top(); if (s.enter) s.enter(); drawHelp(); announce(); };
  const push = (s) => { const t = top(); if (t && t.leave) t.leave(); stack.push(s); show(); };
  const pop = () => { if (stack.length < 2) return; const t = stack.pop(); if (t.leave) t.leave(); show(); };
  const swap = (s) => { const t = stack.pop(); if (t.leave) t.leave(); stack.push(s); show(); };
  const home = () => { const t = stack.pop(); if (t && t.leave) t.leave(); stack.length = 0; stack.push(Home); show(); };
  const say = (t) => { const n = $('#status'); if (n.textContent !== t) n.textContent = t; };
  const announce = () => { const s = top(); say(s.say ? s.say() : s.name); };

  /* ---------- общие элементы ---------- */
  const soft = (l, r) => { if (l) f.text(l, 1, 40); if (r) f.right(r, 83, 40); };
  const title = (t, extra) => {
    f.fill(0, 0, 84, 9);
    f.text(clip(t, extra ? 80 - width(extra) - 4 : 80), 2, 1, 0);
    if (extra) f.right(extra, 82, 1, 0);
  };
  const HELP_LIST = [['▲ ▼', 'листать'], ['Выбор', 'открыть'], ['Назад', 'вернуться']];

  function List(name, items, opt = {}) {
    let sel = 0, from = 0;
    const all = () => (typeof items === 'function' ? items() : items);
    const L = {
      name, help: opt.help || HELP_LIST,
      say: () => { const it = all()[sel]; return name + (it ? ': ' + it.label + (it.value ? ' ' + it.value() : '') : ': пусто'); },
      draw() {
        const it = all();
        sel = Math.max(0, Math.min(sel, it.length - 1));
        if (sel < from) from = sel;
        if (sel > from + 2) from = sel - 2;
        title(name, it.length > 3 ? sel + 1 + '/' + it.length : '');
        if (!it.length) f.center(opt.empty || 'Пусто', 20);
        it.slice(from, from + 3).forEach((x, i) => {
          const y = 10 + i * 10, on = from + i === sel, val = x.value ? x.value() : '';
          const mark = x.mark && x.mark();
          f.text(clip(x.label, 80 - (val ? width(val) + 4 : 0) - (mark ? 8 : 0)), 2, y + 1);
          if (val) f.right(val, 82, y + 1);
          if (mark) f.bitmap(Font.glyphs[mark].rows, 76, y + 1);
          if (on) f.invert(0, y, 84, 10);
        });
        soft(it.length ? (it[sel].adj ? '◄ ►' : opt.ok || 'Выбор') : '', 'Назад');
      },
      key(k) {
        const it = all(), n = it.length;
        if (k === 'back') return pop();
        if (!n) return;
        if (k === 'up') sel = (sel + n - 1) % n;
        if (k === 'down') sel = (sel + 1) % n;
        const x = it[sel];
        if (x.adj && (k === 'left' || k === 'right' || k === 'ok')) x.adj(k === 'left' ? -1 : 1);
        else if (k === 'ok' && x.act) return x.act();
        announce();
      },
    };
    return L;
  }

  function Text(name, body, o = {}) {
    const lines = wrap(body, 78).map((l) => body.slice(l.from, l.to).trimEnd());
    let at = 0;
    const max = Math.max(0, lines.length - 3);
    return {
      name, help: [['▲ ▼', 'прокрутить'], ...(o.ok ? [['Выбор', o.ok.toLowerCase()]] : []), ['Назад', 'вернуться']],
      say: () => name + ': ' + body,
      draw() {
        title(name);
        lines.slice(at, at + 3).forEach((l, i) => f.text(l, 1, 11 + i * 9));
        if (max) {
          const h = Math.max(4, Math.round(28 * 3 / lines.length));
          for (let y = 10; y < 38; y += 2) f.px(82, y);
          f.fill(81, 10 + Math.round((28 - h) * at / max), 3, h);
        }
        soft(o.ok, 'Назад');
      },
      key(k) {
        if (k === 'up') at = Math.max(0, at - 1);
        if (k === 'down') at = Math.min(max, at + 1);
        if (k === 'ok' && o.act) o.act();
        if (k === 'back') pop();
      },
    };
  }

  /* ---------- главный экран и набор номера ---------- */
  const DAYS = ['вс', 'пн', 'вт', 'ср', 'чт', 'пт', 'сб'];
  const MON = ['янв', 'фев', 'мар', 'апр', 'мая', 'июн', 'июл', 'авг', 'сен', 'окт', 'ноя', 'дек'];
  const Home = {
    name: 'Главный экран',
    help: [['Выбор', 'меню или новое SMS'], ['Назад', 'имена'], ['▲', 'написать SMS'], ['▼', 'Полоз'], ['0–9', 'набрать номер']],
    draw() {
      for (let i = 0; i < 4; i++) f.fill(1 + i * 3, 5 - i, 2, 2 + i);           // сеть
      if (mem.muted) f.text('тихо', 32, 0);
      f.rect(70, 1, 12, 6); f.fill(82, 3, 1, 2); f.fill(72, 3, 5, 2); f.fill(78, 3, 1, 2); // батарея
      const d = new Date(), p = (n) => String(n).padStart(2, '0');
      const tick = d.getMilliseconds() < 500 || calm.matches;
      let x = f.big(p(d.getHours()), 19, 10);
      if (tick) { f.fill(x + 1, 14, 2, 2); f.fill(x + 1, 20, 2, 2); }
      f.big(p(d.getMinutes()), x + 5, 10);
      const n = unread();
      if (n) {
        const s = n + ' нов' + (n === 1 ? 'ое' : 'ых'), x0 = Math.round((84 - 16 - width(s)) / 2);
        f.bitmap(Font.icons.sms, x0, 27); f.text(s, x0 + 16, 29);
      }
      else f.center(DAYS[d.getDay()] + ', ' + d.getDate() + ' ' + MON[d.getMonth()], 28);
      soft(n ? 'Читать' : 'Меню', 'Имена');
    },
    key(k, rep) {
      if (rep) return;
      if (k === 'ok') { if (unread()) return openMsg(mem.inbox.find((m) => !m.read)); return push(Menu); }
      if (k === 'back') return push(People());
      if (k === 'up') return write();
      if (k === 'down') return push(GameMenu());
      if (k === 'left' || k === 'right') return push(Menu);
      if (DIG.test(k)) push(Dial(k));
    },
  };

  const who = (num) => { const c = CONTACTS.find((x) => x.num === num); return c ? c.name : num; };

  function Dial(first) {
    let n = first;
    return {
      name: 'Набор номера', help: [['Выбор', 'позвонить'], ['Назад', 'стереть цифру'], ['0–9', 'набрать']],
      draw() {
        const known = who(n);
        f.center(known !== n ? known : 'Номер', 2); f.dots(11);
        const tail = n.slice(-8);
        let w = 0; for (const c of tail) w += (DIG.test(c) && c !== '*' && c !== '#' ? 4 : 5) * 2 + 2;
        f.big(tail, Math.max(0, 83 - w), 18);
        soft('Вызов', 'Стереть');
      },
      key(k) {
        if (DIG.test(k) && n.length < 15) n += k;
        if (k === 'back') { n = n.slice(0, -1); if (!n) pop(); }
        if (k === 'ok') swap(Call(n));
      },
    };
  }

  /* Исходящий: никто не берёт трубку, но знакомые перезванивают — и играет выбранный звонок */
  function Call(num) {
    let t = 0, beeps = 0, end = 0;
    return {
      name: 'Вызов', busy: true, help: [['Назад', 'сбросить вызов']],
      draw() {
        f.center(clip(who(num), 82), 6);
        f.center(end ? 'Не отвечает' : 'Вызов' + '.'.repeat(1 + Math.floor(t / 400) % 3), 20);
        for (let i = 0; i < 3; i++) if (!end && Math.floor(t / 250) % 4 > i) { f.fill(26 + i * 12, 31, 8, 4); }
        soft('', end ? 'Назад' : 'Сброс');
      },
      tick(dt) {
        t += dt;
        if (!end && t > beeps * 1700 + 300) { if (beeps++ < 3) Sound.beep(425, 0.8, 0, 'sine'); else { end = t; [0, 0.3, 0.6].forEach((d) => Sound.beep(425, 0.18, d, 'sine')); } }
        if (end && t - end > 1700) this.done();
      },
      done() {
        const c = CONTACTS.find((x) => x.num === num);
        home();
        if (c) later(4500, () => push(Ring(c.name)));
      },
      key(k) { if (k === 'back') end ? this.done() : home(); },
    };
  }

  function Ring(name) {
    return {
      name: 'Входящий вызов', busy: true, say: () => 'Входящий вызов: ' + name, help: [['Выбор', 'ответить'], ['Назад', 'отклонить']],
      enter() { Sound.play(Sound.tunes[mem.ring]); }, leave() { Sound.stop(); },
      draw() { f.center(clip(name, 80), 1); f.dots(9); Viz.wall(11, 27); soft('Ответить', 'Сброс'); },
      key(k) { if (k === 'ok') swap(Talk(name)); if (k === 'back') home(); },
    };
  }
  function Talk(name) {
    let t = 0;
    return {
      name: 'Разговор', busy: true, help: [['Назад', 'положить трубку']],
      draw() {
        f.center(clip(name, 80), 2);
        const s = Math.floor(t / 1000);
        f.big(String(Math.floor(s / 60)).padStart(2, '0') + ':' + String(s % 60).padStart(2, '0'), 19, 17);
        soft('', 'Отбой');
      },
      tick(dt) { if (Math.random() < dt / 170) Sound.beep(150 + Math.random() * 170, 0.07, 0, 'triangle'); t += dt; }, // «бу-бу-бу» в трубке
      key(k) { if (k === 'back') home(); },
    };
  }

  /* ---------- главное меню: полоса значков ---------- */
  const plural = (n, a, b, c) => n + ' ' + (n % 10 === 1 && n % 100 !== 11 ? a : n % 10 > 1 && n % 10 < 5 && (n % 100 < 10 || n % 100 > 20) ? b : c);
  const MENU = [
    { icon: 'sms', label: 'Сообщения', note: () => (unread() ? unread() + ' не прочит.' : 'SMS'), act: () => push(MsgMenu()) },
    { icon: 'game', label: 'Полоз', note: () => (best() ? 'рекорд ' + best() : 'змейка'), act: () => push(GameMenu()) },
    { icon: 'tune', label: 'Мелодии', note: () => clip(Sound.tunes[mem.ring].name, 80), act: () => push(TuneList()) },
    { icon: 'people', label: 'Имена', note: () => plural(CONTACTS.length, 'номер', 'номера', 'номеров'), act: () => push(People()) },
    { icon: 'tools', label: 'Настройки', note: () => 'звук, свет', act: () => push(Setup()) },
  ];
  let menuSel = 0;
  const Menu = {
    name: 'Меню', help: [['◄ ►', 'листать'], ['Выбор', 'открыть'], ['1–5', 'сразу к пункту']],
    say: () => 'Меню: ' + MENU[menuSel].label,
    draw() {
      MENU.forEach((m, i) => { f.bitmap(Font.icons[m.icon], 2 + i * 17, 2); if (i === menuSel) f.invert(i * 17, 0, 16, 16); });
      f.dots(17);
      f.center(MENU[menuSel].label, 20);
      f.center(MENU[menuSel].note(), 29);
      soft('Выбор', 'Назад');
    },
    key(k) {
      if (k === 'left' || k === 'up') menuSel = (menuSel + 4) % 5;
      if (k === 'right' || k === 'down') menuSel = (menuSel + 1) % 5;
      if (k >= '1' && k <= '5') { menuSel = k - 1; return MENU[menuSel].act(); }
      if (k === 'ok') return MENU[menuSel].act();
      if (k === 'back') return pop();
      announce();
    },
  };

  const People = () => List('Имена', CONTACTS.map((c) => ({
    label: c.name, act: () => push(List(c.name, [
      { label: 'Позвонить', act: () => push(Call(c.num)) },
      { label: 'Написать SMS', act: () => write(c.num) },
      { label: '№ ' + c.num, act: () => push(Dial(c.num)) },
    ])),
  })));

  const LIGHT = ['авто', 'всегда', 'выкл'];
  const onoff = (k) => ({ value: () => (mem[k] ? 'да' : 'нет'), adj: () => { mem[k] = !mem[k]; save(); } });
  const Setup = () => List('Настройки', [
    { label: 'Громкость', value: () => String(Sound.vol), adj: (d) => volume(d) },
    { label: 'Тон кнопок', ...onoff('tones') },
    { label: 'Вибро', ...onoff('vibro') },
    { label: 'Свет', value: () => LIGHT[mem.light], adj: (d) => { mem.light = (mem.light + d + 3) % 3; save(); wake(); } },
  ], { help: [['▲ ▼', 'листать'], ['◄ ►', 'изменить'], ['Назад', 'вернуться']] });

  /* ---------- SMS ---------- */
  const openMsg = (m) => {
    m.read = true; save();
    push(Text(m.who, m.text, { ok: 'Ответ', act: () => write((CONTACTS.find((c) => c.name === m.who) || {}).num) }));
  };
  const MsgMenu = () => List('Сообщения', () => [
    { label: mem.draft ? 'Черновик' : 'Написать', act: () => write() },
    { label: 'Входящие', value: () => (unread() ? unread() + ' нов' : String(mem.inbox.length)), act: () => push(List('Входящие', () => mem.inbox.map((m) => ({ label: m.who + ': ' + m.text, mark: () => (m.read ? '' : '♥'), act: () => openMsg(m) })), { ok: 'Читать', empty: 'Писем нет' })) },
    { label: 'Отправленные', value: () => String(mem.sent.length), act: () => push(List('Отправленные', () => mem.sent.map((m) => ({ label: m.who + ': ' + m.text, act: () => push(Text(m.who, m.text)) })), { ok: 'Читать', empty: 'Пока пусто' })) },
  ]);

  function write(to) { push(Compose(to)); }
  function Compose(to) {
    const ed = new Editor(mem.draft);
    let full = 0;
    const keep = () => { mem.draft = ed.text; save(); };
    const tried = (ok) => { if (!ok) { full = performance.now(); Sound.beep(196, 0.12); } };
    const S = {
      name: 'Новое SMS', editing: true,
      say: () => 'Новое SMS' + (to ? ' для ' + who(to) : '') + '. ' + (ed.text || 'Пусто'),
      help: [['2–9', 'буквы, жмите несколько раз'], ['0', 'пробел'], ['1', 'знаки препинания'], ['*', 'смайлики'], ['#', 'Абв, абв, АБВ, Abc, 123'], ['Держать', 'ввести цифру'], ['Назад', 'стереть букву'], ['Выбор', 'отправить'], ['Клавиатура', 'можно печатать сразу']],
      draw() {
        const now = performance.now(), m = measure(ed.text);
        ed.settle(now);
        f.text(ed.modeName, 1, 0);
        if (now - full < 900) f.right('Нет места', 83, 0);
        else f.right(m.left + (m.parts > 1 ? '/' + m.parts : ''), 83, 0);
        f.dots(8);
        const lines = wrap(ed.text, 81), row = this.row(lines);
        const from = Math.max(0, Math.min(row - 1, lines.length - 3));
        lines.slice(from, from + 3).forEach((l, i) => f.text(ed.text.slice(l.from, l.to).replace(/\s+$/, ''), 1, 11 + i * 9));
        const L = lines[row], x = 1 + [...ed.text.slice(L.from, ed.cur)].reduce((s, c) => s + Font.glyphs[c].w + 1, 0), y = 10 + (row - from) * 9;
        if (ed.tap) { const w = Font.glyphs[ed.text[ed.cur - 1]].w; f.invert(x - w - 2, y, w + 2, 9); }
        else if (Math.floor(now / 450) % 2 || calm.matches) f.fill(Math.min(83, x - (ed.cur > L.from ? 0 : 1)), y, 1, 8);
        if (!ed.text) f.text(to ? clip('Для: ' + who(to), 76) : 'Текст', 5, 11);
        soft(ed.text ? 'Отпр.' : '', ed.text ? 'Стереть' : 'Назад');
      },
      row(lines) { let r = lines.findIndex((l) => ed.cur < l.to); return r < 0 ? lines.length - 1 : r; },
      key(k, rep) {
        const now = performance.now();
        if (k === '#') ed.nextMode();
        else if (DIG.test(k)) { if (!rep) tried(ed.press(k, now)); }
        else if (k === 'back') { if (!ed.text) { if (!rep) { keep(); pop(); } return; } ed.erase(); }
        else if (k === 'left') ed.move(-1);
        else if (k === 'right') ed.move(1);
        else if (k === 'up' || k === 'down') {
          const lines = wrap(ed.text, 81), r = this.row(lines), t = lines[r + (k === 'up' ? -1 : 1)];
          if (t) ed.move(Math.min(t.from + ed.cur - lines[r].from, t.to - (t.to < ed.text.length ? 1 : 0)) - ed.cur);
        } else if (k === 'ok' && ed.text.trim()) { keep(); return to ? send(to) : push(Recipients()); }
        keep();
      },
      hold(k) { if (/[0-9]/.test(k)) { ed.hold(k); keep(); } },
      char(c) { if (Font.has(c)) { tried(ed.type(c)); keep(); } },
      leave: keep,
    };
    return S;
  }
  const Recipients = () => List('Кому', [...CONTACTS.map((c) => ({ label: c.name, act: () => send(c.num) })), { label: 'Другой номер', act: () => push(NumberFor()) }]);
  function NumberFor() {
    let n = '';
    return {
      name: 'Номер', help: [['0–9', 'набрать'], ['Выбор', 'отправить'], ['Назад', 'стереть']],
      draw() { title('Номер'); f.text(n || 'Наберите', 3, 17); f.fill(2, 26, 80, 1); soft(n ? 'Отпр.' : '', n ? 'Стереть' : 'Назад'); },
      key(k, rep) {
        if (/^[0-9]$/.test(k) && n.length < 12) n += k;
        if (k === 'back') { if (n) n = n.slice(0, -1); else if (!rep) pop(); }
        if (k === 'ok' && n) send(n);
      },
    };
  }
  function send(num) {
    const text = mem.draft.trim(), parts = measure(text).parts;
    let t = 0, done = false;
    const DUR = 1500 + parts * 300;
    push({
      name: 'Отправка SMS', busy: true, help: [['Выбор', 'готово']], say: () => 'Отправка SMS: ' + who(num),
      draw() {
        const p = Math.min(1, t / DUR);
        f.center(done ? 'Отправлено!' : 'Отправляю…', 2);
        if (done) f.center(clip(who(num), 80), 13);
        else {
          const x = Math.round(4 + p * 82), y = Math.round(12 - Math.sin(p * Math.PI) * 2);
          f.bitmap(Font.icons.sms, x, y);
          for (let i = 1; i < 4; i++) f.fill(x - 3 - i * 5, y + 3 + (i % 2) * 3, 3, 1);
        }
        const n = Math.floor(p * 14);                                   // полоса из кирпичей
        for (let i = 0; i < n; i++) f.fill(i % 7 * 12 + (i < 7 ? 0 : -6), i < 7 ? 32 : 27, 11, 4);
        if (n > 13) f.fill(78, 27, 6, 4);
        if (done) soft('Готово', '');
      },
      tick(dt) {
        t += dt;
        if (!done && t > DUR) {
          done = true; mem.sent.unshift({ who: who(num), text }); mem.sent.length = Math.min(20, mem.sent.length); mem.draft = ''; save();
          Sound.beep(880, 0.08); Sound.beep(1175, 0.12, 0.1); say('SMS отправлено: ' + who(num));
          const c = CONTACTS.find((x) => x.num === num);
          if (c) later(5000 + Math.random() * 3000, () => receive(c));
        }
        if (done && t > DUR + 2500) home();
      },
      key(k) { if (done && (k === 'ok' || k === 'back')) home(); },
    });
  }
  function receive(c) {
    const last = mem.inbox.find((m) => m.who === c.name);
    const m = { who: c.name, text: pick(c.replies.filter((r) => !last || r !== last.text)), read: false };
    mem.inbox.unshift(m); mem.inbox.length = Math.min(20, mem.inbox.length); save();
    [0, 0.14, 0.42, 0.56].forEach((d, i) => Sound.beep(i % 2 ? 1568 : 1175, 0.1, d));
    wake(); buzz(300);
    if (top().editing) return;                                           // не выбиваем из набора: сообщение ждёт на главном экране
    push({
      name: 'Новое SMS', say: () => 'Новое SMS от: ' + m.who, help: [['Выбор', 'прочитать'], ['Назад', 'позже']],
      draw() { f.bitmap(Font.icons.sms, 36, 3 + (Math.floor(performance.now() / 300) % 2)); f.center('Новое SMS', 18); f.center(clip(m.who, 80), 28); soft('Читать', 'Позже'); },
      key(k) { if (k === 'ok') { stack.pop(); openMsg(m); } if (k === 'back') pop(); },
    });
  }
  /* Отложенные события ждут, пока закончится игра, звонок или отправка */
  const queue = [];
  const later = (ms, fn) => queue.push({ at: performance.now() + ms, fn });
  function runQueue(now) {
    if (top().busy) return;
    const i = queue.findIndex((q) => q.at <= now);
    if (i >= 0) queue.splice(i, 1)[0].fn();
  }

  /* ---------- мелодии и визуализатор ---------- */
  const TuneList = () => List('Мелодии', Sound.tunes.map((t, i) => ({ label: t.name, mark: () => (mem.ring === i ? '✓' : ''), act: () => push(Player(i)) })), { ok: 'Играть' });

  const peaks = new Float32Array(17);
  let freqBuf, timeBuf;
  const Viz = {
    /* Кладка: ноты едут рядами кирпичей, звучащая уже уложена */
    wall(y, h) {
      const p = Sound.now; if (!p) return;
      const t = Sound.pos(), { notes, lo, hi } = p.tune, X = 26, V = 26;
      for (let j = y; j < y + h; j += 3) f.px(X, j);
      for (const n of notes) {
        const x = Math.round(X + (n.t - t) * V), w = Math.max(3, Math.round(n.dur * V) - 1);
        if (x > 84 || x + w < 0) continue;
        const ny = y + 1 + Math.round((h - 6) * (hi - n.midi) / Math.max(1, hi - lo));
        const on = t >= n.t && t < n.t + n.dur;
        if (on) f.fill(x - 1, ny - 1, w + 2, 6);
        else if (t >= n.t) f.fill(x, ny, w, 4);
        else f.rect(x, ny, w, 4);
      }
    },
    /* Спектр: настоящий FFT сигнала, столбики сложены из кирпичиков */
    bars(y, h) {
      const an = Sound.an, N = 17, rows = Math.floor(h / 3);
      if (an) { freqBuf = freqBuf || new Uint8Array(an.frequencyBinCount); an.getByteFrequencyData(freqBuf); }
      for (let i = 0; i < N; i++) {
        let v = 0;
        if (an) {
          const hz = (k) => 220 * 2 ** (k * 5 / N), bin = Sound.ctx.sampleRate / an.fftSize;
          for (let b = Math.floor(hz(i) / bin); b <= Math.ceil(hz(i + 1) / bin); b++) v = Math.max(v, freqBuf[b] || 0);
        }
        const lvl = Math.max(0, (v - 70) / 185) * rows;
        peaks[i] = Math.max(lvl, peaks[i] - 0.09);
        for (let r = 0; r < Math.round(lvl); r++) f.fill(i * 5, y + h - 2 - r * 3, 4, 2);
        f.fill(i * 5, y + h - 1 - Math.round(peaks[i]) * 3, 4, 1);
      }
    },
    /* Волна: осциллограмма, привязанная к началу периода */
    wave(y, h) {
      const an = Sound.an, mid = y + (h >> 1);
      if (!an) return f.dots(mid);
      timeBuf = timeBuf || new Uint8Array(an.fftSize);
      an.getByteTimeDomainData(timeBuf);
      let s = 0;
      while (s < 1000 && !(timeBuf[s] < 128 && timeBuf[s + 1] >= 128)) s++;
      if (s === 1000) s = 0;
      let prev = null;
      for (let x = 0; x < 84; x++) {
        const v = (timeBuf[s + x * 4] - 128) / 128, yy = Math.max(y, Math.min(y + h - 1, Math.round(mid - v * h * 0.4)));
        const a = prev == null ? yy : Math.min(prev, yy), b = prev == null ? yy : Math.max(prev, yy);
        f.fill(x, a, 1, b - a + 1); prev = yy;
      }
      for (let x = 0; x < 84; x += 6) f.px(x, mid);
    },
  };
  const VIEWS = [['wall', 'Кладка'], ['bars', 'Спектр'], ['wave', 'Волна']];
  let view = 0;
  function Player(i) {
    const N = Sound.tunes.length;
    let flash = 0;
    const start = () => { peaks.fill(0); Sound.play(Sound.tunes[i]); };
    return {
      name: 'Плеер', player: true,
      say: () => 'Играет: ' + Sound.tunes[i].name + ', ' + Sound.tunes[i].by + '. Вид: ' + VIEWS[view][1],
      help: [['◄ ►', 'вид: кладка, спектр, волна'], ['▲ ▼', 'другая мелодия'], ['5', 'пауза'], ['Выбор', 'поставить на звонок'], ['+ −', 'громкость']],
      enter: start, leave() { Sound.stop(); },
      draw() {
        const now = performance.now(), n = Sound.now && Sound.tick();
        const label = now < flash ? VIEWS[view][1] : n ? n.label : Sound.now ? '' : 'пауза';
        f.text(clip(Sound.tunes[i].name, 80 - width(label)), 1, 0);
        f.right(label, 83, 0);
        if (Sound.now) {
          const p = Math.max(0, Math.min(1, Sound.pos() / Sound.now.tune.total));
          f.dots(8); f.fill(0, 8, Math.round(84 * p), 1);
          Viz[VIEWS[view][0]](10, 28);
        } else { f.dots(8); f.fill(37, 17, 3, 12); f.fill(44, 17, 3, 12); }
        soft(mem.ring === i ? '✓ Звонок' : 'На звонок', 'Назад');
      },
      key(k, rep) {
        if (rep) return;
        if (k === 'left' || k === 'right') { view = (view + (k === 'left' ? 2 : 1)) % 3; flash = performance.now() + 900; }
        if (k === 'up' || k === 'down') { i = (i + (k === 'up' ? N - 1 : 1)) % N; start(); }
        if (k === '5') Sound.now ? Sound.stop() : start();
        if (k === 'ok') { mem.ring = i; save(); }
        if (k === 'back') return pop();
        announce();
      },
    };
  }

  /* ---------- игра ---------- */
  const RULES = 'Собирай зёрна и расти. Длинного полоза можно подсократить: кнопка 5 сбрасывает кожу. ' +
    'За каждое сброшенное звено — очки, но кожа ненадолго остаётся стеной. Мигающий самоцвет стоит как пять зёрен. ' +
    'Сквозь края поля можно проползать. Выше скорость — дороже зёрна.';
  const GameMenu = () => List('Полоз', [
    { label: 'Играть', act: () => push(Game()) },
    { label: 'Поле', value: () => POLOZ.FIELDS[mem.field].name, adj: (d) => { mem.field = (mem.field + d + 4) % 4; save(); } },
    { label: 'Скорость', value: () => String(mem.speed), adj: (d) => { mem.speed = (mem.speed + d + 8) % 9 + 1; save(); } },
    { label: 'Рекорд', value: () => String(mem.best[bestKey()] || 0) },
    { label: 'Правила', act: () => push(Text('Правила', RULES)) },
  ]);

  const TURN = { 2: 'up', 8: 'down', 4: 'left', 6: 'right', up: 'up', down: 'down', left: 'left', right: 'right' };
  function Game() {
    let g, acc, state, t, record, bonus;
    const reset = () => { g = new Poloz(mem.field, mem.speed); acc = 0; t = 0; state = 'ready'; record = false; bonus = null; };
    reset();
    const OY = 8;
    const link = (a, b) => {                                             // перемычка между соседними звеньями
      const [ax, ay] = g.xy(a), [bx, by] = g.xy(b);
      if (Math.abs(ax - bx) + Math.abs(ay - by) !== 1) return;           // через край поля не тянем
      if (ay === by) f.fill(Math.min(ax, bx) * 4 + 3, OY + ay * 4, 1, 3);
      else f.fill(ax * 4, OY + Math.min(ay, by) * 4 + 3, 3, 1);
    };
    const S = {
      name: 'Полоз', busy: true, game: true,
      say: () => 'Полоз. ' + ({ ready: 'Нажмите направление', run: 'Игра идёт', pause: 'Пауза', dead: 'Игра окончена', over: 'Счёт ' + g.score })[state],
      help: [['2 4 6 8', 'или стрелки: ползти'], ['5', 'сбросить кожу (от 8 звеньев)'], ['Назад', 'пауза и выход'], ['Свайп', 'по экрану тоже рулит']],
      pause() { if (state === 'run') { state = 'pause'; announce(); } },
      draw() {
        if (state === 'over') {
          title('Полоз раздавлен');
          f.text('Счёт', 3, 14);
          const s = String(g.score); f.big(s, 82 - s.length * 10, 11);
          f.center(record ? '♥ Новый рекорд ♥' : 'Рекорд ' + (mem.best[bestKey()] || 0), 29);
          return soft('Ещё раз', 'Назад');
        }
        f.text(g.score, 1, 0);
        if (g.gem) f.fill(30, 2, Math.ceil(g.gem.life / POLOZ.GEM_LIFE * 22), 3);
        if (bonus && bonus.t > 0) f.right('+' + bonus.n, 83, 0);
        else if (g.canShed) { if (Math.floor(t / 300) % 3) f.right('5:кожа', 83, 0); }
        else f.right(g.body.length + '/' + POLOZ.SHED_MIN, 83, 0);
        f.invert(0, 0, 84, 8);
        for (const w of g.walls) { const [x, y] = g.xy(w); f.fill(x * 4, OY + y * 4, 4, 3); f.px(x * 4 + (y % 2 ? 1 : 3), OY + y * 4, 0); f.px(x * 4 + (y % 2 ? 1 : 3), OY + y * 4 + 1, 0); f.px(x * 4 + (y % 2 ? 1 : 3), OY + y * 4 + 2, 0); }
        for (const [c, life] of g.skin) {
          if (life < 8 && life % 2) continue;
          const [x, y] = g.xy(c);
          for (let j = 0; j < 3; j++) for (let i = 0; i < 3; i++) if ((i + j) % 2 === 0) f.px(x * 4 + i, OY + y * 4 + j);
        }
        if (g.food != null) { const [x, y] = g.xy(g.food); f.bitmap(['.#.', '#.#', '.#.'], x * 4, OY + y * 4); }
        if (g.gem && Math.floor(t / 140) % 3) { const [x, y] = g.xy(g.gem.at); f.bitmap(['.###.', '#####', '#####', '.###.', '..#..'], x * 4 - 1, OY + y * 4 - 1); }
        if (state !== 'dead' || Math.floor(t / 130) % 2) {
          g.body.forEach((c, i) => {
            const [x, y] = g.xy(c);
            f.fill(x * 4, OY + y * 4, 3, 3);
            if (i % 2 === 0) f.px(x * 4 + 1, OY + y * 4 + 1, 0);          // чешуя через звено; у головы это глаз
            if (i) link(c, g.body[i - 1]);
          });
        }
        if (state === 'ready' || state === 'pause') {
          f.fill(9, 32, 66, 13, 0); f.rect(10, 33, 64, 11);
          f.center(state === 'ready' ? 'Жми 2 4 6 8' : 'Пауза', 35);
        }
      },
      tick(dt) {
        t += dt;
        if (bonus) bonus.t -= dt;
        if (state === 'dead') {
          if (t > 1300) {
            const k = bestKey();
            record = g.score > (mem.best[k] || 0);
            if (record) { mem.best[k] = g.score; save(); [0, 0.1, 0.2, 0.3].forEach((d, i) => Sound.beep([784, 988, 1175, 1568][i], 0.09, d)); }
            state = 'over'; announce();
          }
          return;
        }
        if (state !== 'run') return;
        wake();                                                          // пока игра идёт, свет не гаснет
        acc += Math.min(dt, 200);
        while (acc >= g.interval && state === 'run') {
          acc -= g.interval;
          const e = g.step();
          if (e === 'eat') { Sound.beep(660, 0.04); Sound.beep(990, 0.05, 0.05); }
          if (e === 'gem') { bonus = { n: 5 * g.speed, t: 900 }; [0, 0.05, 0.1].forEach((d, i) => Sound.beep([880, 1320, 1760][i], 0.05, d)); }
          if (e === 'dead') { state = 'dead'; t = 0; buzz(250); [0, 0.12, 0.24].forEach((d, i) => Sound.beep([330, 247, 165][i], 0.11, d)); }
        }
      },
      key(k, rep) {
        if (rep) return;
        if (state === 'over') { if (k === 'ok' || k === '5') { reset(); announce(); } if (k === 'back') pop(); return; }
        if (state === 'dead') return;
        if (k === 'back') { if (state === 'run') return S.pause(); return pop(); }
        if (state !== 'run') { if (TURN[k] || k === 'ok' || k === '5') { state = 'run'; acc = 0; if (TURN[k]) g.turn(TURN[k]); announce(); } return; }
        if (TURN[k]) g.turn(TURN[k]);
        if (k === '5' || k === 'ok') {
          const n = g.shed();
          if (n) { bonus = { n: n * g.speed, t: 900 }; buzz(60); [0, 0.04, 0.08, 0.12].forEach((d, i) => Sound.beep(1400 - i * 260, 0.04, d)); }
        }
      },
    };
    return S;
  }

  /* ---------- корпус: свет, громкость, вибрация ---------- */
  let lightUntil = 0;
  const wake = () => { lightUntil = performance.now() + 15000; };
  function volume(d) { Sound.vol = mem.vol = Math.max(0, Math.min(5, mem.vol + d)); if (d > 0 && mem.muted) mem.muted = Sound.muted = false; Sound.level(); save(); osd = { t: performance.now() + 1100 }; }
  let osd = null;
  const phone = $('.phone');
  let shake = 0;
  const buzz = (ms) => { if (!mem.vibro) return; shake = Math.max(shake, performance.now() + ms); if (navigator.vibrate) navigator.vibrate(ms); };

  const TONE = { ok: 1046, back: 784, up: 932, down: 880, left: 880, right: 932 };
  function press(k, rep) {
    Sound.unlock();
    const dark = mem.light === 0 && performance.now() > lightUntil;
    wake();
    if (k === 'vol+' || k === 'vol-') { volume(k === 'vol+' ? 1 : -1); Sound.beep(988, 0.05); return; }
    if (rep && (k === 'light' || k === 'mute')) return;
    if (k === 'light') { mem.light = dark ? 0 : mem.light === 2 ? 0 : 2; save(); return; }
    if (k === 'mute') { mem.muted = Sound.muted = !mem.muted; Sound.level(); save(); osd = { t: performance.now() + 1100 }; return; }
    const s = top();
    if (mem.tones && !rep && !s.game && !s.player) Sound.beep(TONE[k] || 1200 + (+k || 0) * 40, 0.035);
    s.key(k, rep);
  }

  /* ---------- главный цикл ---------- */
  let last = performance.now(), lastNote = null;
  function loop(now) {
    const dt = Math.min(250, now - last); last = now;
    runQueue(now);
    if (top().tick) top().tick(dt);
    const note = Sound.tick();
    if (note && note !== lastNote) { wake(); if (mem.vibro) shake = Math.max(shake, now + Math.min(140, note.dur * 600)); }
    lastNote = note;
    f.clear();
    top().draw(f);
    if (osd && now < osd.t) {
      f.fill(11, 12, 62, 21, 0); f.rect(12, 13, 60, 19);
      f.center(mem.muted ? 'Без звука' : 'Громкость', 15);
      for (let i = 0; i < 5; i++) { if (!mem.muted && i < Sound.vol) f.fill(19 + i * 10, 25, 8, 4); else f.rect(19 + i * 10, 25, 8, 4); }
    }
    const lit = mem.light === 1 || (mem.light === 0 && now < lightUntil);
    panel.lightTo = lit ? (note && !calm.matches ? 1 : 0.88) : 0;
    phone.classList.toggle('lit', lit);
    const j = now < shake && !calm.matches ? 1 : 0;
    phone.style.transform = j ? `translate(${(Math.random() - 0.5) * 2.4}px, ${(Math.random() - 0.5) * 1.6}px) rotate(${(Math.random() - 0.5) * 0.35}deg)` : '';
    panel.render(f, dt);
    requestAnimationFrame(loop);
  }

  /* ---------- ввод: кнопки корпуса ---------- */
  const btn = (k) => document.querySelector(`[data-k="${k}"]`);
  const REPEAT = new Set(['up', 'down', 'left', 'right', 'back', 'vol+', 'vol-']);
  function startHold(k) {
    let iv;
    const to = setTimeout(() => {
      if (REPEAT.has(k)) iv = setInterval(() => press(k, true), 95);
      else if (top().hold) top().hold(k);
    }, 480);
    return () => { clearTimeout(to); clearInterval(iv); };
  }
  document.querySelectorAll('[data-k]').forEach((b) => {
    const k = b.dataset.k;
    let stop = null;
    const up = () => { if (stop) stop(); stop = null; b.classList.remove('down'); };
    b.addEventListener('pointerdown', (e) => {
      if (e.button) return;
      up(); b.classList.add('down'); press(k, false); stop = startHold(k);
      try { b.setPointerCapture(e.pointerId); } catch (err) { /* указатель уже отпущен */ }
    });
    ['pointerup', 'pointercancel', 'lostpointercapture'].forEach((n) => b.addEventListener(n, up));
    b.addEventListener('mousedown', (e) => e.preventDefault());           // не уводим фокус с клавиатуры
    b.addEventListener('contextmenu', (e) => e.preventDefault());
    b.addEventListener('click', (e) => { if (e.detail === 0) press(k, false); }); // Enter/пробел и экранный диктор
  });

  /* ---------- ввод: клавиатура ---------- */
  const KEYS = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'ok', NumpadEnter: 'ok', Backspace: 'back', Escape: 'back' };
  const WASD = { KeyW: 'up', KeyA: 'left', KeyS: 'down', KeyD: 'right', Space: '5' };
  const held = new Map();
  const release = (code) => { const h = held.get(code); if (!h) return; h(); held.delete(code); };
  addEventListener('keydown', (e) => {
    if (e.ctrlKey || e.metaKey || e.altKey || e.isComposing) return;
    if (e.key === 'Tab') return;
    if (e.target.closest && e.target.closest('button:focus-visible, a:focus-visible') && (e.key === 'Enter' || e.key === ' ')) return;
    const s = top();
    if (s.char && [...e.key].length === 1) { e.preventDefault(); Sound.unlock(); wake(); s.char(e.key); return; }
    if (s.editing && e.key === 'Escape') { e.preventDefault(); if (!e.repeat) { wake(); pop(); } return; }
    let k = KEYS[e.key] || (s.game && WASD[e.code]) || (e.key === ' ' ? 'ok' : null);
    if (!k) k = DIG.test(e.key) ? e.key : e.key === '№' ? '#' : e.key === '+' || e.key === '=' ? 'vol+' : e.key === '-' ? 'vol-' : null;
    if (!k) return;
    e.preventDefault();
    press(k, e.repeat);
    if (!e.repeat) { const b = btn(k); if (b) b.classList.add('down'); held.set(e.code, () => b && b.classList.remove('down')); }
  });
  addEventListener('keyup', (e) => release(e.code));
  const freeze = () => { [...held.keys()].forEach(release); if (top().pause) top().pause(); };
  addEventListener('blur', freeze);
  document.addEventListener('visibilitychange', () => { if (document.hidden) freeze(); });

  /* свайпы по экрану */
  let sw = null;
  const glass = $('.screen');
  glass.addEventListener('pointerdown', (e) => { sw = { x: e.clientX, y: e.clientY, moved: false }; Sound.unlock(); wake(); try { glass.setPointerCapture(e.pointerId); } catch (err) { /* не страшно */ } });
  glass.addEventListener('pointermove', (e) => {
    if (!sw) return;
    const dx = e.clientX - sw.x, dy = e.clientY - sw.y;
    if (Math.max(Math.abs(dx), Math.abs(dy)) < 22) return;
    press(Math.abs(dx) > Math.abs(dy) ? (dx > 0 ? 'right' : 'left') : dy > 0 ? 'down' : 'up', false);
    sw = { x: e.clientX, y: e.clientY };
  });
  ['pointerup', 'pointercancel'].forEach((n) => glass.addEventListener(n, () => { sw = null; }));

  /* ---------- страница вокруг телефона ---------- */
  function drawHelp() {
    const s = top(), dl = $('#keys');
    $('#where').textContent = s.name;
    dl.replaceChildren(...s.help.map(([k, d]) => {
      const row = document.createElement('div'), dt = document.createElement('dt'), dd = document.createElement('dd');
      dt.textContent = k; dd.textContent = d; row.append(dt, dd);
      return row;
    }));
  }
  /* Надписи и значки страницы печатаются тем же шрифтом, что и экран */
  function pixels(host, rows) {
    const w = rows[0].length, NS = 'http://www.w3.org/2000/svg', svg = document.createElementNS(NS, 'svg'), p = document.createElementNS(NS, 'path');
    let d = '';
    rows.forEach((r, y) => { for (let x = 0; x < w; x++) if (r[x] === '#') d += `M${x} ${y}h.9v.9h-.9z`; });
    svg.setAttribute('viewBox', `0 0 ${w} ${rows.length}`); svg.setAttribute('aria-hidden', 'true');
    p.setAttribute('d', d); svg.append(p); host.prepend(svg);
  }
  const typeset = (s) => { const g = [...s].map((c) => Font.glyphs[c]); return Array.from({ length: 7 }, (_, y) => g.map((x) => x.rows[y] || '.'.repeat(x.w)).join('.')); };
  document.querySelectorAll('[data-pixels]').forEach((n) => pixels(n, typeset(n.dataset.pixels)));
  document.querySelectorAll('[data-icon]').forEach((n) => pixels(n, Font.icons[n.dataset.icon]));

  const GO = { game: () => push(GameMenu()), sms: () => write(), tune: () => push(Player(mem.ring)) };
  document.querySelectorAll('[data-go]').forEach((b) => b.addEventListener('click', () => {
    Sound.unlock(); wake(); home(); GO[b.dataset.go]();
    phone.focus({ preventScroll: true });                                // дальше Enter и пробел управляют телефоном
    if (phone.getBoundingClientRect().top < -40) phone.scrollIntoView({ block: 'start', behavior: calm.matches ? 'auto' : 'smooth' });
  }));

  const fit = () => panel.resize(glass.clientWidth);
  new ResizeObserver(fit).observe(glass);
  fit(); wake();
  stack.push(Home); show();
  requestAnimationFrame(loop);
})();
