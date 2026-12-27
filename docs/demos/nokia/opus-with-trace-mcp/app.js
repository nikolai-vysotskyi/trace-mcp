'use strict';
(() => {
  const W = 100, H = 68;
  const $ = id => document.getElementById(id);
  const lcd = $('lcd'), glass = $('glass'), keysBox = $('keys'), live = $('live');
  const ctx = lcd.getContext('2d');
  const img = ctx.createImageData(W, H);
  const buf = new Uint8Array(W * H);
  const ON = [31, 43, 20], OFF = [169, 194, 74];

  const store = {
    get(k, d) { try { const v = localStorage.getItem('n3310.' + k); return v === null ? d : JSON.parse(v); } catch (e) { return d; } },
    set(k, v) { try { localStorage.setItem('n3310.' + k, JSON.stringify(v)); } catch (e) { /* хранилище недоступно */ } }
  };
  const say = t => { live.textContent = t; lcd.setAttribute('aria-label', 'Экран телефона: ' + t); };

  /* ---------- Пиксельная графика ---------- */
  const px = (x, y, v = 1) => { if (x >= 0 && y >= 0 && x < W && y < H) buf[y * W + x] = v; };
  const rect = (x, y, w, h, v = 1) => { for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) px(x + i, y + j, v); };
  const frameRect = (x, y, w, h) => { rect(x, y, w, 1); rect(x, y + h - 1, w, 1); rect(x, y, 1, h); rect(x + w - 1, y, 1, h); };
  const flush = () => {
    for (let i = 0; i < buf.length; i++) {
      const c = buf[i] ? ON : OFF, p = i * 4;
      img.data[p] = c[0]; img.data[p + 1] = c[1]; img.data[p + 2] = c[2]; img.data[p + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
  };

  // Глифы рисуются fillText и сводятся к двум цветам по порогу
  const gc = document.createElement('canvas');
  gc.width = 24; gc.height = 14;
  const g2 = gc.getContext('2d', { willReadFrequently: true });
  const glyphs = new Map();
  const glyph = ch => {
    let g = glyphs.get(ch);
    if (g) return g;
    g = { pts: [], w: 4 };
    if (ch !== ' ') {
      g2.clearRect(0, 0, 24, 14);
      g2.font = 'bold 11px Arial, Helvetica, Liberation Sans, sans-serif';
      g2.fillStyle = '#000';
      g2.fillText(ch, 3, 10);
      const d = g2.getImageData(0, 0, 24, 14).data;
      let lo = 99, hi = 0;
      for (let y = 0; y < 14; y++) for (let x = 0; x < 24; x++) {
        if (d[(y * 24 + x) * 4 + 3] > 112) { g.pts.push([x, y]); lo = Math.min(lo, x); hi = Math.max(hi, x); }
      }
      if (g.pts.length) { g.pts.forEach(p => { p[0] -= lo; }); g.w = hi - lo + 2; }
    }
    glyphs.set(ch, g);
    return g;
  };
  const width = s => { let w = 0; for (const c of s) w += glyph(c).w; return w; };
  const text = (s, x, y, v = 1, k = 1) => {
    for (const c of s) {
      const g = glyph(c);
      for (const p of g.pts) rect(x + p[0] * k, y + p[1] * k, k, k, v);
      x += g.w * k;
    }
  };
  const center = (s, y, v = 1, k = 1) => text(s, Math.round((W - width(s) * k) / 2), y, v, k);
  const right = (s, y, v = 1) => text(s, W - 1 - width(s), y, v);
  const fitText = (s, w) => {
    if (width(s) <= w) return s;
    while (s && width(s + '...') > w) s = s.slice(0, -1);
    return s + '...';
  };
  const wrap = (s, w) => {
    const out = [];
    let cur = '';
    for (const ch of s) {
      if (width(cur + ch) <= w) { cur += ch; continue; }
      const sp = cur.lastIndexOf(' ');
      if (ch === ' ') { out.push(cur + ch); cur = ''; }
      else if (sp > 0) { out.push(cur.slice(0, sp + 1)); cur = cur.slice(sp + 1) + ch; }
      else { out.push(cur); cur = ch; }
    }
    out.push(cur);
    return out;
  };
  const sprite = (rows, x, y, v = 1) => rows.forEach((r, j) => [...r].forEach((c, i) => { if (c === '#') px(x + i, y + j, v); }));
  const ICON = {
    snake: ['####.....', '#..#.....', '#..#...##', '...#...#.', '...#...#.', '...#####.'],
    mail: ['#########', '##.....##', '#.#...#.#', '#..#.#..#', '#...#...#', '#.......#', '#########'],
    note: ['..######.', '..#....#.', '..#....#.', '..#....#.', '###..###.', '###..###.']
  };
  const header = s => { text(fitText(s, 96), 2, 0); rect(0, 12, W, 1); };
  const soft = s => center(s, 55);

  /* ---------- Звук ---------- */
  let ac = null, master, env, osc, analyser;
  const audio = () => {
    if (!ac) {
      const A = window.AudioContext || window.webkitAudioContext;
      if (!A) return null;
      ac = new A();
      master = ac.createGain(); master.gain.value = .06; master.connect(ac.destination);
      analyser = ac.createAnalyser(); analyser.fftSize = 512; analyser.smoothingTimeConstant = .6; analyser.connect(master);
      env = ac.createGain(); env.gain.value = 0; env.connect(analyser);
      osc = ac.createOscillator(); osc.type = 'square'; osc.connect(env); osc.start();
    }
    if (ac.state !== 'running') ac.resume().catch(() => {});
    return ac;
  };
  const beep = (f, len) => {
    if (!audio()) return;
    const o = ac.createOscillator(), g = ac.createGain(), t = ac.currentTime;
    o.type = 'square'; o.frequency.value = f;
    g.gain.setValueAtTime(.7, t); g.gain.linearRampToValueAtTime(0, t + len);
    o.connect(g); g.connect(master); o.start(t); o.stop(t + len);
  };

  /* ---------- Общие экраны ---------- */
  let cur;
  const show = s => { cur = s; if (s.say) say(s.say); };
  const isUp = k => k === 'up' || k === '2';
  const isDown = k => k === 'down' || k === '8';

  function list(title, items, back) {
    let sel = 0;
    const n = items.length;
    return {
      say: title + ': ' + items[0].label,
      draw() {
        header(title);
        const top = Math.max(0, Math.min(sel - 1, n - 3));
        items.slice(top, top + 3).forEach((it, i) => {
          const y = 14 + i * 13, on = top + i === sel, x = it.icon ? 15 : 3;
          if (on) rect(0, y, 96, 13);
          if (it.icon) sprite(it.icon, 3, y + 3, on ? 0 : 1);
          text(fitText(it.label, 94 - x), x, y, on ? 0 : 1);
        });
        rect(98, 14, 1, 39);
        rect(97, 14 + Math.round(sel * 33 / Math.max(1, n - 1)), 3, 6);
        soft('Выбрать');
      },
      key(k) {
        if (isUp(k) || isDown(k)) { sel = (sel + (isUp(k) ? n - 1 : 1)) % n; say(items[sel].label); }
        else if (k === 'ok') items[sel].run();
        else if (k === 'c') back();
      }
    };
  }
  const lines3 = q => {
    const l = wrap(q, 96).slice(0, 4);
    l.forEach((s, i) => center(s.trim(), Math.round(27 - l.length * 6.5) + i * 13));
  };
  const confirm = (q, yes, no) => ({
    say: q + ' Меню: да, C: нет',
    draw() { lines3(q); text('Да', 3, 55); right('C: нет', 55); },
    key(k) { if (k === 'ok') yes(); else if (k === 'c') no(); }
  });
  const notice = (q, next) => {
    let t = 0;
    return {
      say: q,
      tick(dt) { t += dt; if (t > 2200) next(); },
      draw() { lines3(q); soft('OK'); },
      key(k) { if (k === 'ok' || k === 'c') next(); }
    };
  };

  /* ---------- Ожидание и меню ---------- */
  const home = () => show({
    say: 'Режим ожидания. Нажмите Меню',
    draw() {
      const d = new Date(), p = n => String(n).padStart(2, '0');
      for (let i = 0; i < 4; i++) { rect(1, 40 - i * 9, 2 + i, 7); rect(97 - i, 40 - i * 9, 2 + i, 7); }
      center(p(d.getHours()) + ':' + p(d.getMinutes()), 8, 1, 2);
      center(d.toLocaleDateString('ru-RU', { day: 'numeric', month: 'short' }), 37);
      soft('Меню');
    },
    key(k) {
      if (k === 'ok' || k === 'up' || k === 'down') menu();
      else if (k === '1') snakeMenu();
      else if (k === '2') smsMenu();
      else if (k === '3') tune();
    }
  });
  const menu = () => show(list('Меню', [
    { label: 'Змейка', icon: ICON.snake, run: snakeMenu },
    { label: 'Сообщения', icon: ICON.mail, run: smsMenu },
    { label: 'Рингтон', icon: ICON.note, run: tune }
  ], home));

  /* ---------- Змейка ---------- */
  const GW = 24, GH = 13;
  const DIR = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0], 2: [0, -1], 8: [0, 1], 4: [-1, 0], 6: [1, 0] };
  let best = store.get('best', 0), game = null;

  const placeFood = g => {
    const free = [];
    for (let y = 0; y < GH; y++) for (let x = 0; x < GW; x++) if (!g.body.some(b => b[0] === x && b[1] === y)) free.push([x, y]);
    g.food = free.length ? free[Math.floor(Math.random() * free.length)] : null;
    g.big = g.eaten % 5 === 4;
  };
  const newGame = () => {
    game = { body: [[9, 6], [8, 6], [7, 6], [6, 6]], dir: [1, 0], queue: [], score: 0, eaten: 0, acc: 0, time: 0, paused: false };
    placeFood(game);
    show(snake());
  };
  function snakeMenu() {
    const items = [];
    if (game) items.push({ label: 'Продолжить', run: () => { game.paused = false; show(snake()); } });
    items.push({ label: 'Новая игра', run: newGame });
    items.push({ label: 'Рекорд: ' + best, run: () => {
      if (!best) show(notice('Рекорда пока нет', snakeMenu));
      else show(confirm('Сбросить рекорд?', () => { best = 0; store.set('best', 0); snakeMenu(); }, snakeMenu));
    } });
    show(list('Змейка', items, menu));
  }
  function endGame(win) {
    const score = game.score, record = score > best;
    if (record) { best = score; store.set('best', best); }
    game = null;
    beep(win ? 880 : 140, .35);
    const title = win ? 'Победа!' : 'Игра окончена';
    show({
      say: title + ' Счёт ' + score + (record ? '. Новый рекорд' : ''),
      draw() {
        center(title, 2); rect(8, 15, 84, 1);
        center('Счёт: ' + score, 20);
        center(record ? 'Новый рекорд!' : 'Рекорд: ' + best, 35);
        soft('Заново');
      },
      key(k) { if (k === 'ok') newGame(); else if (k === 'c') snakeMenu(); }
    });
  }
  const step = g => {
    if (g.queue.length) g.dir = g.queue.shift();
    const x = g.body[0][0] + g.dir[0], y = g.body[0][1] + g.dir[1];
    const eat = g.food && g.food[0] === x && g.food[1] === y;
    const solid = eat ? g.body : g.body.slice(0, -1);
    if (x < 0 || y < 0 || x >= GW || y >= GH || solid.some(b => b[0] === x && b[1] === y)) { endGame(false); return; }
    g.body.unshift([x, y]);
    if (!eat) { g.body.pop(); return; }
    g.score += g.big ? 3 : 1;
    g.eaten++;
    beep(g.big ? 1320 : 880, .07);
    placeFood(g);
    if (!g.food) endGame(true); else say('Счёт ' + g.score);
  };
  const setPause = v => { if (game) { game.paused = v; say(v ? 'Пауза. C: выход' : 'Игра идёт'); } };
  const snake = () => ({
    say: 'Змейка. Ход: 2, 4, 6, 8 или стрелки. Меню: пауза',
    game: true,
    tick(dt) {
      const g = game;
      if (!g || g.paused) return;
      g.time += dt; g.acc += dt;
      const every = Math.max(75, 175 - g.eaten * 4);
      if (g.acc >= every) { g.acc = Math.min(g.acc - every, every); step(g); }
    },
    draw() {
      const g = game;
      if (!g) return;
      text('Счёт ' + g.score, 1, 0);
      right('Рек ' + Math.max(best, g.score), 0);
      frameRect(0, 13, 99, 55);
      const X = c => 2 + c * 4, Y = c => 15 + c * 4;
      g.body.forEach((b, i) => {
        rect(X(b[0]), Y(b[1]), 3, 3);
        const n = g.body[i + 1];
        if (n) rect(X(b[0]) + (n[0] > b[0] ? 3 : n[0] < b[0] ? -1 : 0), Y(b[1]) + (n[1] > b[1] ? 3 : n[1] < b[1] ? -1 : 0), n[0] === b[0] ? 3 : 1, n[0] === b[0] ? 1 : 3);
      });
      px(X(g.body[0][0]) + 1, Y(g.body[0][1]) + 1, 0);
      if (g.food) {
        const x = X(g.food[0]), y = Y(g.food[1]);
        if (!g.big) { px(x + 1, y); px(x, y + 1); px(x + 2, y + 1); px(x + 1, y + 2); }
        else if (g.time % 400 < 280) { rect(x, y, 3, 3); px(x + 1, y + 1, 0); }
      }
      if (g.paused) {
        rect(12, 24, 76, 33, 0); frameRect(13, 25, 74, 31);
        center('Пауза', 27); center('C: выход', 40);
      }
    },
    key(k) {
      const g = game;
      if (!g) return;
      if (k === 'ok' || k === '5') setPause(!g.paused);
      else if (k === 'c') { if (g.paused) snakeMenu(); else setPause(true); }
      else if (DIR[k] && !g.paused) {
        const d = DIR[k], last = g.queue.length ? g.queue[g.queue.length - 1] : g.dir;
        if (g.queue.length < 2 && d[0] !== last[0] && d[1] !== last[1]) g.queue.push(d);
      }
    }
  });

  /* ---------- SMS ---------- */
  const RU = { 1: '.,?!-:)1', 2: 'абвг2', 3: 'деёжз3', 4: 'ийкл4', 5: 'мноп5', 6: 'рсту6', 7: 'фхцч7', 8: 'шщъы8', 9: 'ьэюя9', 0: ' 0' };
  const EN = { 1: '.,?!-:)1', 2: 'abc2', 3: 'def3', 4: 'ghi4', 5: 'jkl5', 6: 'mno6', 7: 'pqrs7', 8: 'tuv8', 9: 'wxyz9', 0: ' 0' };
  let draft = store.get('draft', ''), sent = store.get('sent', []);
  let lang = 'ru', mode = 0;
  const limit = s => (/[а-яё]/i.test(s) ? 70 : 160);
  const modeName = () => (lang === 'ru' ? ['Абв', 'абв', 'АБВ', '123'] : ['Abc', 'abc', 'ABC', '123'])[mode];
  const setDraft = s => { draft = s; store.set('draft', s); };

  function smsMenu() {
    show(list('Сообщения', [
      { label: draft ? 'Черновик' : 'Написать', run: () => show(compose()) },
      { label: 'Отправленные', run: sentList },
      { label: 'Удалить все', run: () => {
        if (!sent.length) show(notice('Нет сообщений', smsMenu));
        else show(confirm('Удалить все сообщения?', () => { sent = []; store.set('sent', sent); show(notice('Сообщения удалены', smsMenu)); }, smsMenu));
      } }
    ], menu));
  }
  function sentList() {
    if (!sent.length) { show(notice('Нет сообщений', smsMenu)); return; }
    show(list('Отправленные', sent.map((m, i) => ({ label: m.to, run: () => show(viewSms(i)) })), smsMenu));
  }
  const viewSms = i => {
    const m = sent[i], ls = wrap(m.text, 93);
    let top = 0;
    return {
      say: 'Сообщение на ' + m.to + ': ' + m.text,
      draw() {
        header(m.to);
        ls.slice(top, top + 3).forEach((s, j) => text(s, 2, 14 + j * 13));
        if (ls.length > 3) { rect(98, 14, 1, 39); rect(97, 14 + Math.round(top * 33 / (ls.length - 3)), 3, 6); }
        soft('Удалить');
      },
      key(k) {
        if (isUp(k)) top = Math.max(0, top - 1);
        else if (isDown(k)) top = Math.min(Math.max(0, ls.length - 3), top + 1);
        else if (k === 'ok') show(confirm('Удалить сообщение?', () => { sent.splice(i, 1); store.set('sent', sent); sentList(); }, () => show(viewSms(i))));
        else if (k === 'c') sentList();
      }
    };
  };
  const clearDraft = () => show(confirm('Очистить весь текст?', () => { setDraft(''); show(compose()); }, () => show(compose())));

  function compose() {
    let tap = null, blink = 0, up = 0;
    const put = (base, ch) => {
      const s = base + ch;
      if (s.length > limit(s)) { say('Достигнут предел длины сообщения'); beep(200, .1); return false; }
      setDraft(s); up = 0; blink = 0;
      return true;
    };
    const swapLang = () => { lang = lang === 'ru' ? 'en' : 'ru'; tap = null; say(lang === 'ru' ? 'Русский ввод' : 'Английский ввод'); };
    const options = () => show(list('Опции', [
      { label: 'Отправить', run: () => {
        if (draft.trim()) show(numberEntry()); else show(notice('Сначала введите текст', () => show(compose())));
      } },
      { label: 'Очистить', run: () => { if (draft) clearDraft(); else show(compose()); } },
      { label: lang === 'ru' ? 'Язык: рус.' : 'Язык: англ.', run: () => { swapLang(); show(compose()); } },
      { label: 'Выйти', run: smsMenu }
    ], () => show(compose())));
    return {
      say: 'Новое сообщение. Набирайте текст. Меню: опции, C: стереть',
      editor: true,
      tick(dt) { blink = (blink + dt) % 1000; if (tap && (tap.t += dt) > 900) tap = null; },
      draw() {
        text(modeName(), 2, 0);
        right(draft.length + '/' + limit(draft), 0);
        rect(0, 12, W, 1);
        const ls = wrap(draft, 94), max = Math.max(0, ls.length - 3);
        up = Math.min(up, max);
        const part = ls.slice(max - up, max - up + 3);
        part.forEach((s, i) => text(s, 2, 14 + i * 13));
        if (!up && blink < 550) rect(2 + width(part[part.length - 1]), 15 + (part.length - 1) * 13, 1, 10);
        soft('Опции');
      },
      type(ch) { tap = null; put(draft, ch); },
      key(k) {
        if (k === 'ok') options();
        else if (k === 'esc') smsMenu();
        else if (k === 'cLong') { if (draft) clearDraft(); }
        else if (k === 'c') { tap = null; up = 0; if (draft) setDraft([...draft].slice(0, -1).join('')); else smsMenu(); }
        else if (k === 'up') up++;
        else if (k === 'down') up = Math.max(0, up - 1);
        else if (k === '*') swapLang();
        else if (k === '#') { mode = (mode + 1) % 4; tap = null; say('Режим ' + ['с заглавной', 'строчные', 'прописные', 'цифры'][mode]); }
        else if (/^[0-9]$/.test(k)) {
          if (mode === 3) { put(draft, k); return; }
          const set = (lang === 'ru' ? RU : EN)[k];
          const again = tap && tap.k === k;
          const base = again ? tap.base : draft, i = again ? (tap.i + 1) % set.length : 0;
          const big = mode === 2 || (mode === 0 && (!base || /[.?!] *$/.test(base)));
          if (put(base, big ? set[i].toUpperCase() : set[i])) tap = { k, i, base, t: 0 };
        }
      }
    };
  }
  function numberEntry() {
    let num = '';
    const add = ch => { if (num.length < 14 && (/[0-9]/.test(ch) || (ch === '+' && !num))) num += ch; };
    return {
      say: 'Введите номер получателя',
      editor: true,
      draw() {
        header('Номер:');
        text(num, 2, 22);
        rect(2 + width(num), 23, 1, 10);
        if (!num) center('* это +', 38);
        soft('Отправить');
      },
      type: add,
      key(k) {
        if (k === 'ok') {
          if (num.replace('+', '').length < 3) { say('Номер слишком короткий'); beep(200, .1); }
          else show(sending(num));
        } else if (k === 'esc' || (k === 'c' && !num)) show(compose());
        else if (k === 'c') num = num.slice(0, -1);
        else if (k === 'cLong') num = '';
        else add(k === '*' ? '+' : k);
      }
    };
  }
  function sending(to) {
    let t = 0;
    return {
      say: 'Отправка сообщения',
      tick(dt) {
        t += dt;
        if (t < 1700) return;
        sent.unshift({ to, text: draft });
        sent = sent.slice(0, 20);
        store.set('sent', sent);
        setDraft('');
        beep(1046, .12);
        show(notice('Сообщение отправлено', smsMenu));
      },
      draw() {
        center('Отправка', 6);
        const x = Math.floor(t / 1700 * 82);
        sprite(ICON.mail, x, 28);
        for (let i = 0; i < x; i += 4) px(i, 31);
        rect(4, 45, 92, 1);
        rect(4, 44, Math.floor(t / 1700 * 92), 3);
        soft('C: отмена');
      },
      key(k) { if (k === 'c') show(compose()); }
    };
  }

  /* ---------- Рингтон: фраза из «Гран-вальса» Ф. Тарреги (1902) ---------- */
  const NOTES = [['E6', 88, .5], ['D6', 86, .5], ['F#5', 78, 1], ['G#5', 80, 1], ['C#6', 85, .5], ['B5', 83, .5], ['D5', 74, 1], ['E5', 76, 1],
    ['B5', 83, .5], ['A5', 81, .5], ['C#5', 73, 1], ['E5', 76, 1], ['A5', 81, 3]];
  const STARTS = [];
  const TOTAL = NOTES.reduce((s, n) => { STARTS.push(s); return s + n[2]; }, 0);
  let pauseTune = () => {};

  function tune() {
    let on = false, pos = 0, idx = -1, bpm = 180, view = 0, tip = 0;
    const views = ['Ноты', 'Спектр', 'Волна'];
    const hush = () => { if (ac) { env.gain.cancelScheduledValues(0); env.gain.setValueAtTime(0, ac.currentTime); } };
    const strike = n => {
      if (!audio()) return;
      const t = ac.currentTime, d = n[2] * 60 / bpm, g = env.gain;
      osc.frequency.setValueAtTime(440 * Math.pow(2, (n[1] - 69) / 12), t);
      g.cancelScheduledValues(0);
      g.setValueAtTime(0, t);
      g.linearRampToValueAtTime(1, t + .006);
      g.setValueAtTime(1, t + d * .82);
      g.linearRampToValueAtTime(0, t + d * .95);
    };
    const pause = () => { if (on) { on = false; idx = -1; hush(); say('Рингтон: пауза'); } };
    pauseTune = pause;
    show({
      say: 'Рингтон. Меню: играть, 2 и 8: вид, 4 и 6: темп',
      tick(dt) {
        tip = Math.max(0, tip - dt);
        if (!on) return;
        pos = (pos + dt / 1000 * bpm / 60) % TOTAL;
        let i = NOTES.length - 1;
        while (STARTS[i] > pos) i--;
        if (i !== idx) { idx = i; strike(NOTES[i]); }
      },
      draw() {
        text(tip ? 'Темп ' + bpm : views[view], 2, 0);
        if (on && idx >= 0) right(NOTES[idx][0], 0);
        rect(0, 12, W, 1);
        if (view === 0) {
          NOTES.forEach((n, i) => {
            const x = 2 + STARTS[i] * 8, y = 46 - (n[1] - 73) * 2, w = n[2] * 8 - 1;
            if (on && i === idx) rect(x, y - 1, w, 4); else rect(x, y, w, 2);
          });
          const head = 2 + Math.floor(pos * 8);
          for (let y = 14; y < 50; y += 2) px(head, y);
        } else if (view === 1) {
          const d = new Uint8Array(256);
          if (ac && on) analyser.getByteFrequencyData(d);
          for (let i = 0; i < 16; i++) {
            const h = Math.round(Math.max(d[i * 3 + 3], d[i * 3 + 4], d[i * 3 + 5]) / 255 * 11);
            rect(3 + i * 6, 48, 5, 1);
            for (let j = 0; j < h; j++) rect(3 + i * 6, 46 - j * 3, 5, 2);
          }
        } else {
          const d = new Uint8Array(512).fill(128);
          if (ac && on) analyser.getByteTimeDomainData(d);
          let s = 1;
          while (s < 300 && !(d[s - 1] < 128 && d[s] >= 128)) s++;
          let last = null;
          for (let x = 2; x < 98; x++) {
            const v = Math.max(-1, Math.min(1, (d[s + x * 2] - 128) / 128)), y = 31 - Math.round(v * 13);
            const from = last === null ? y : Math.min(last, y), to = last === null ? y : Math.max(last, y);
            rect(x, from, 1, to - from + 2);
            last = y;
          }
        }
        rect(2, 53, 96, 1);
        rect(2, 52, Math.floor(pos / TOTAL * 96), 3);
        soft(on ? 'Пауза' : 'Играть');
      },
      key(k) {
        if (k === 'ok' || k === '5') {
          if (on) pause(); else { audio(); on = true; idx = -1; say('Рингтон играет'); }
        } else if (k === 'c') {
          if (on || pos) { on = false; pos = 0; idx = -1; hush(); say('Рингтон остановлен'); }
          else { pauseTune = () => {}; menu(); }
        } else if (isUp(k) || isDown(k)) { view = (view + (isUp(k) ? 2 : 1)) % 3; say('Вид: ' + views[view]); }
        else if (k === '4' || k === 'left' || k === '6' || k === 'right') {
          bpm = Math.max(80, Math.min(260, bpm + (k === '4' || k === 'left' ? -20 : 20)));
          tip = 1200; say('Темп ' + bpm);
        } else if (k === '0') { pos = 0; idx = -1; say('Сначала'); }
      }
    });
  }

  /* ---------- Клавиши ---------- */
  const press = k => {
    if ((k === 'esc' || k === 'cLong') && !cur.editor) { if (k === 'esc') cur.key('c'); return; }
    cur.key(k);
  };
  const btns = {};
  const addKey = (k, label, html, x, y, w, t, r, cls) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'key ' + (cls || '');
    b.setAttribute('aria-label', label);
    b.innerHTML = html;
    Object.entries({ x, y, w, t, r: r + 'deg' }).forEach(([n, v]) => b.style.setProperty('--' + n, v));
    let hold = 0;
    b.addEventListener('mousedown', e => e.preventDefault());
    b.addEventListener('contextmenu', e => e.preventDefault());
    b.addEventListener('pointerdown', e => {
      if (e.button) return;
      press(k);
      if (k === 'c') hold = setTimeout(() => press('cLong'), 700);
    });
    ['pointerup', 'pointerleave', 'pointercancel'].forEach(n => b.addEventListener(n, () => clearTimeout(hold)));
    b.addEventListener('click', e => { if (e.detail === 0) press(k); });
    keysBox.appendChild(b);
    btns[k] = b;
  };
  addKey('c', 'C: стереть или назад', 'C', 110, 556, 94, 54, 10, 'c');
  addKey('ok', 'Меню, выбор', '', 240, 556, 150, 58, 0, 'ok');
  addKey('up', 'Вверх', '&#9650;&#xFE0E;', 370, 535, 88, 40, -8, 'up');
  addKey('down', 'Вниз', '&#9660;&#xFE0E;', 376, 577, 88, 40, -8, 'down');
  const LET = { 1: ['.,?', '!-:'], 2: ['abc', 'абвг'], 3: ['def', 'дежз'], 4: ['ghi', 'ийкл'], 5: ['jkl', 'мноп'], 6: ['mno', 'рсту'], 7: ['pqrs', 'фхцч'], 8: ['tuv', 'шщъы'], 9: ['wxyz', 'ьэюя'], '*': ['рус', 'eng'], 0: ['про-', 'бел'], '#': ['Абв', '123'] };
  ['1', '2', '3', '4', '5', '6', '7', '8', '9', '*', '0', '#'].forEach((k, i) => {
    const c = i % 3, r = Math.floor(i / 3), l = LET[k];
    const label = k === '*' ? 'Звёздочка: язык ввода' : k === '#' ? 'Решётка: регистр' : k === '0' ? '0, пробел' : k === '1' ? '1, знаки препинания' : k + ', ' + l[1];
    addKey(k, label, '<span>' + k + '</span><small>' + l[0] + '<br>' + l[1] + '</small>', 110 + c * 130, 664 + r * 88 + (c === 1 ? 12 : 0), 114, 64, [7, 0, -7][c], '');
  });

  const KEYMAP = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'ok', ' ': 'ok', Backspace: 'c', Delete: 'c', Escape: 'esc' };
  document.addEventListener('keydown', e => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    audio();
    const focused = e.target instanceof Element && e.target.closest('button');
    if (focused && (e.key === 'Enter' || e.key === ' ')) return;
    if (cur.type && e.key.length === 1) { e.preventDefault(); cur.type(e.key); return; }
    const k = KEYMAP[e.key] || (/^[0-9*#]$/.test(e.key) ? e.key : null);
    if (!k) return;
    e.preventDefault();
    if (e.repeat && !(k === 'up' || k === 'down' || (k === 'c' && cur.editor && draft))) return;
    const b = btns[k === 'esc' ? 'c' : k];
    if (b) { b.classList.add('on'); setTimeout(() => b.classList.remove('on'), 120); }
    press(k);
  });
  // На сенсорных экранах звук разрешается только после отпускания пальца
  document.addEventListener('pointerup', audio);
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) return;
    pauseTune();
    if (cur.game && game && !game.paused) setPause(true);
  });

  /* ---------- Размер экрана и цикл ---------- */
  const fit = () => {
    const r = glass.getBoundingClientRect(), dpr = window.devicePixelRatio || 1;
    const raw = Math.min(r.width / W, r.height / H);
    let s = Math.floor(raw * dpr) / dpr;
    if (s < raw * .85) s = raw;
    const snap = (o, size, own) => Math.round((o + (size - own) / 2) * dpr) / dpr - o;
    lcd.style.width = W * s + 'px';
    lcd.style.height = H * s + 'px';
    lcd.style.left = snap(r.left, r.width, W * s) + 'px';
    lcd.style.top = snap(r.top, r.height, H * s) + 'px';
  };
  window.addEventListener('resize', fit);
  if (window.ResizeObserver) new ResizeObserver(fit).observe(glass);
  fit();
  home();

  let prev = performance.now();
  const loop = now => {
    const dt = Math.max(0, Math.min(100, now - prev));
    prev = now;
    if (cur.tick) cur.tick(dt);
    buf.fill(0);
    cur.draw();
    flush();
    requestAnimationFrame(loop);
  };
  requestAnimationFrame(loop);
})();
