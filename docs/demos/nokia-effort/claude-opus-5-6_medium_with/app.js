'use strict';
(() => {
  const W = 168, H = 120;
  const INK = [31, 42, 22], PAPER = [181, 202, 141];
  const canvas = document.getElementById('screen');
  const out = canvas.getContext('2d');
  const buf = document.createElement('canvas');
  buf.width = W; buf.height = H;
  const g = buf.getContext('2d', { willReadFrequently: true });
  const live = document.getElementById('live');

  /* ---------- Хранилище ---------- */
  const load = (k, d) => {
    try { const v = JSON.parse(memoryStore.getItem('n3310.' + k)); return v === null ? d : v; } catch (e) { return d; }
  };
  const save = (k, v) => { try { memoryStore.setItem('n3310.' + k, JSON.stringify(v)); } catch (e) { /* хранилище недоступно */ } };

  const say = (t) => { live.textContent = t; canvas.setAttribute('aria-label', 'Экран телефона: ' + t); };

  /* ---------- Рисование: всё сводится к двум цветам ---------- */
  const box = (x, y, w, h, c) => { g.fillStyle = c || '#000'; g.fillRect(Math.round(x), Math.round(y), Math.round(w), Math.round(h)); };
  const frameBox = (x, y, w, h) => { box(x, y, w, 1); box(x, y + h - 1, w, 1); box(x, y, 1, h); box(x + w - 1, y, 1, h); };
  const setFont = (s) => { g.font = 'bold ' + (s || 12) + 'px Arial, Helvetica, sans-serif'; };
  const width = (t, s) => { setFont(s); return g.measureText(t).width; };
  function text(t, x, y, o) {
    o = o || {};
    const w = width(t, o.s);
    if (o.a === 'center') x -= w / 2;
    if (o.a === 'right') x -= w;
    g.textBaseline = 'alphabetic';
    g.fillStyle = o.inv ? '#fff' : '#000';
    g.fillText(t, Math.round(x), y);
  }
  const soft = (t) => text(t, 84, 116, { a: 'center', s: 13 });
  function clip(t, max, s) {
    if (width(t, s) <= max) return t;
    while (t && width(t + '…', s) > max) t = t.slice(0, -1);
    return t + '…';
  }
  function wrap(t, max, s) {
    const lines = [];
    let start = 0, space = -1;
    for (let i = 0; i < t.length; i++) {
      if (width(t.slice(start, i + 1), s) > max && i > start) {
        const next = space >= start ? space + 1 : i;
        lines.push({ s: t.slice(start, next), start });
        start = next;
        space = -1;
      }
      if (t[i] === ' ') space = i;
    }
    lines.push({ s: t.slice(start), start });
    return lines;
  }
  function flush() {
    const im = g.getImageData(0, 0, W, H), d = im.data;
    for (let i = 0; i < d.length; i += 4) {
      const c = (d[i] + d[i + 1] + d[i + 2]) / 3 < 140 ? INK : PAPER;
      d[i] = c[0]; d[i + 1] = c[1]; d[i + 2] = c[2]; d[i + 3] = 255;
    }
    out.putImageData(im, 0, 0);
  }

  /* ---------- Звук ---------- */
  let ac = null, tuneGain = null;
  let keySound = load('keys', true);
  function audio() {
    if (!ac) {
      const A = window.AudioContext || window.webkitAudioContext;
      if (!A) return null;
      try { ac = new A(); } catch (e) { return null; }
      tuneGain = ac.createGain();
      tuneGain.gain.value = tune.vol / 5;
      tuneGain.connect(ac.destination);
    }
    if (ac.state !== 'running') ac.resume().catch(() => {});
    return ac;
  }
  function tone(freq, at, dur, vol, dest) {
    const o = ac.createOscillator(), v = ac.createGain();
    o.type = 'square';
    o.frequency.value = freq;
    v.gain.setValueAtTime(0.0001, at);
    v.gain.linearRampToValueAtTime(vol, at + 0.006);
    v.gain.setValueAtTime(vol, at + Math.max(0.007, dur - 0.02));
    v.gain.linearRampToValueAtTime(0.0001, at + dur);
    o.connect(v); v.connect(dest || ac.destination);
    o.start(at); o.stop(at + dur + 0.01);
    return o;
  }
  function beep(f, d) { if (keySound && audio()) tone(f || 1250, ac.currentTime, d || 0.05, 0.035); }

  /* ---------- Навигация ---------- */
  const S = {};
  let on = true, name = 'home', cur;
  function go(n, arg) {
    if (cur && cur.leave) cur.leave();
    name = n; cur = S[n];
    if (cur.enter) cur.enter(arg);
    if (cur.label) say(typeof cur.label === 'function' ? cur.label() : cur.label);
  }

  function list(title, items, back) {
    let sel = 0;
    const tell = () => { const it = items()[sel]; return title + (it ? ': ' + it.t : ': пусто'); };
    return {
      enter(keep) { if (keep !== 'keep') sel = 0; sel = Math.max(0, Math.min(sel, items().length - 1)); },
      label: tell,
      draw() {
        const all = items();
        text(title, 4, 12);
        if (all.length) text((sel + 1) + '/' + all.length, 164, 12, { a: 'right' });
        box(0, 16, W, 1);
        const top = Math.max(0, Math.min(sel - 1, all.length - 4));
        all.slice(top, top + 4).forEach((it, i) => {
          const y = 20 + i * 20, act = top + i === sel;
          if (act) box(2, y, 164, 19);
          text(clip(it.t, 154, 13), 7, y + 14, { s: 13, inv: act });
        });
        if (!all.length) text('Пусто', 84, 62, { a: 'center', s: 14 });
        soft(all.length ? 'Выбрать' : 'Назад');
      },
      key(k) {
        const all = items();
        if (k === 'c' || k === 'back') return go(back);
        if (!all.length) { if (k === 'menu') go(back); return; }
        if (k === 'up' || k === '2') sel = (sel + all.length - 1) % all.length;
        else if (k === 'down' || k === '8') sel = (sel + 1) % all.length;
        else if (k === 'menu' || k === '5' || k === 'right') { all[sel].run(); return; }
        else return;
        say(tell());
      }
    };
  }

  let ask = { q: '', yes() {}, no() {} };
  const confirmBox = (q, yes, no) => { ask = { q, yes, no }; go('confirm'); };
  S.confirm = {
    label: () => ask.q + ' Меню — да, C — нет',
    draw() {
      frameBox(3, 3, 162, 90);
      wrap(ask.q, 146, 14).forEach((l, i) => text(l.s.trim(), 84, 28 + i * 18, { a: 'center', s: 14 }));
      text('C — нет', 84, 84, { a: 'center' });
      soft('Да');
    },
    key(k) { if (k === 'menu') ask.yes(); else if (k === 'c' || k === 'back') ask.no(); }
  };

  let info = { t: '', next() {}, end: 0 };
  const note = (t, next, ms) => { info = { t, next, end: performance.now() + (ms || 1800) }; go('note'); };
  S.note = {
    label: () => info.t,
    draw(now) {
      frameBox(3, 3, 162, 114);
      const l = wrap(info.t, 146, 14);
      l.forEach((v, i) => text(v.s.trim(), 84, 66 - l.length * 9 + i * 18, { a: 'center', s: 14 }));
      if (now > info.end) info.next();
    },
    key() { info.next(); }
  };

  /* ---------- Главный экран и меню ---------- */
  S.home = {
    label: 'главный экран. Нажмите Меню',
    draw() {
      for (let i = 0; i < 5; i++) {
        box(3, 76 - i * 13, 3 + i * 2, 9);
        box(162 - i * 2, 76 - i * 13, 3 + i * 2, 9);
      }
      const d = new Date(), p = (n) => String(n).padStart(2, '0');
      text(p(d.getHours()) + ':' + p(d.getMinutes()), 84, 46, { a: 'center', s: 30 });
      text(d.toLocaleDateString('ru-RU', { day: 'numeric', month: 'long' }), 84, 68, { a: 'center', s: 12 });
      text('Nokia 3310', 84, 88, { a: 'center', s: 12 });
      soft('Меню');
    },
    key(k) {
      if (k === 'menu') go('menu');
      else if (k === 'up' || k === 'down') go('menu');
      else if (menu[+k - 1]) menu[+k - 1].run();
    }
  };

  const menu = [
    { t: 'Змейка', run: () => go('snakeMenu'), icon() {
      box(60, 34, 42, 7); box(95, 34, 7, 20); box(66, 47, 36, 7); box(66, 47, 7, 20); box(66, 60, 40, 7);
      box(102, 57, 12, 12); box(108, 60, 2, 2, '#fff'); box(114, 62, 5, 2);
    } },
    { t: 'Сообщения', run: () => go('messages'), icon: () => envelope(58, 34) },
    { t: 'Рингтон', run: () => go('tune'), icon() {
      box(72, 32, 5, 32); box(98, 32, 5, 32); box(72, 32, 31, 8);
      box(63, 60, 14, 8); box(65, 58, 10, 12); box(89, 60, 14, 8); box(91, 58, 10, 12);
    } },
    { t: 'Звук клавиш', run() {
      keySound = !keySound; save('keys', keySound); beep(1500, 0.08);
      note('Звук клавиш ' + (keySound ? 'включён' : 'выключен'), () => go('menu', 'keep'), 1100);
    }, icon() {
      box(62, 44, 10, 14);
      for (let i = 0; i < 12; i++) box(72 + i, 44 - i, 1, 14 + i * 2);
      if (keySound) { box(90, 43, 3, 16); box(97, 38, 3, 26); box(104, 33, 3, 36); }
      else for (let i = 0; i < 16; i++) { box(90 + i, 43 + i, 3, 2); box(105 - i, 43 + i, 3, 2); }
    } }
  ];
  function envelope(x, y) {
    box(x, y, 52, 34, '#fff');
    frameBox(x, y, 52, 34); frameBox(x + 1, y + 1, 50, 32);
    for (let i = 0; i < 26; i++) { const q = Math.floor(i * 0.7); box(x + i, y + q, 1, 3); box(x + 51 - i, y + q, 1, 3); }
  }
  let mi = 0;
  S.menu = {
    enter(keep) { if (keep !== 'keep') mi = 0; },
    label: () => 'меню, ' + (mi + 1) + ' из ' + menu.length + ': ' + menu[mi].t,
    draw() {
      text(menu[mi].t, 84, 18, { a: 'center', s: 16 });
      menu[mi].icon();
      text(String(mi + 1), 154, 12, { a: 'right' });
      box(163, 4, 1, 92);
      box(161, 4 + mi * 23, 5, 23);
      text('▲', 20, 48, { a: 'center' }); text('▼', 20, 66, { a: 'center' });
      soft('Выбрать');
    },
    key(k) {
      if (k === 'c' || k === 'back') return go('home');
      if (k === 'menu') return menu[mi].run();
      if (k === 'up' || k === 'left') mi = (mi + menu.length - 1) % menu.length;
      else if (k === 'down' || k === 'right') mi = (mi + 1) % menu.length;
      else if (menu[+k - 1]) { mi = +k - 1; return menu[mi].run(); }
      say(S.menu.label());
    }
  };

  /* ---------- Змейка ---------- */
  const COLS = 26, ROWS = 16, CELL = 6, OX = 6, OY = 20;
  const SPEED = [230, 180, 140, 105, 80];
  const DIR = { up: [0, -1], 2: [0, -1], down: [0, 1], 8: [0, 1], left: [-1, 0], 4: [-1, 0], right: [1, 0], 6: [1, 0] };
  let speed = load('speed', 2), best = load('best', 0), game = null;

  S.snakeMenu = list('Змейка', () => [
    { t: 'Новая игра', run: () => go('snake') },
    { t: 'Скорость: ' + speed + ' из 5', run() { speed = speed % 5 + 1; save('speed', speed); say('Скорость ' + speed); } },
    { t: 'Рекорд: ' + best, run() {
      confirmBox('Сбросить рекорд?', () => { best = 0; save('best', 0); go('snakeMenu', 'keep'); }, () => go('snakeMenu', 'keep'));
    } }
  ], 'menu');

  function freeCell() {
    const free = [];
    for (let y = 0; y < ROWS; y++) for (let x = 0; x < COLS; x++) {
      if (!game.body.some((b) => b[0] === x && b[1] === y) &&
        !(game.food && game.food[0] === x && game.food[1] === y) &&
        !(game.bonus && game.bonus.p[0] === x && game.bonus.p[1] === y)) free.push([x, y]);
    }
    return free.length ? free[Math.floor(Math.random() * free.length)] : null;
  }
  function newGame() {
    game = { body: [], dir: [1, 0], queue: [], score: 0, eaten: 0, food: null, bonus: null, ready: true, last: 0 };
    for (let i = 0; i < 5; i++) game.body.push([9 - i, 11]);
    game.food = freeCell();
  }
  function endGame() {
    game.record = game.score > best;
    if (game.record) { best = game.score; save('best', best); }
    beep(220, 0.3);
    go('over');
  }
  function step() {
    if (game.queue.length) game.dir = game.queue.shift();
    const h = [game.body[0][0] + game.dir[0], game.body[0][1] + game.dir[1]];
    const eat = game.food && h[0] === game.food[0] && h[1] === game.food[1];
    const solid = eat ? game.body : game.body.slice(0, -1);
    if (h[0] < 0 || h[1] < 0 || h[0] >= COLS || h[1] >= ROWS || solid.some((b) => b[0] === h[0] && b[1] === h[1])) return endGame();
    game.body.unshift(h);
    if (eat) {
      game.score += speed; game.eaten++;
      beep(1600, 0.06);
      game.food = null;
      game.food = freeCell();
      if (!game.food) return endGame();
      if (game.eaten % 5 === 0 && !game.bonus) { const p = freeCell(); if (p) game.bonus = { p, left: 45 }; }
      say('Счёт ' + game.score);
    } else game.body.pop();
    if (game.bonus) {
      const b = game.bonus;
      if (h[0] === b.p[0] && h[1] === b.p[1]) { game.score += speed * 5; game.bonus = null; beep(2100, 0.12); say('Бонус! Счёт ' + game.score); }
      else if (--b.left <= 0) game.bonus = null;
    }
  }
  S.snake = {
    enter(resume) { if (resume !== 'resume') newGame(); game.last = performance.now(); },
    label: () => 'Змейка. Стрелки или 2, 4, 6, 8 — ход, 5 — пауза',
    draw(now) {
      if (!game.ready && now - game.last >= SPEED[speed - 1]) {
        game.last = now; step();
        if (name !== 'snake') return;
      }
      text('Счёт ' + game.score, 4, 12);
      text(game.bonus ? 'Бонус ' + game.bonus.left : 'Рек. ' + best, 164, 12, { a: 'right' });
      frameBox(OX - 3, OY - 3, COLS * CELL + 5, ROWS * CELL + 5);
      game.body.forEach((b, i) => {
        const x = OX + b[0] * CELL, y = OY + b[1] * CELL;
        box(x, y, 5, 5);
        const n = game.body[i + 1];
        if (n) {
          if (n[0] < b[0]) box(x - 1, y, 1, 5); else if (n[0] > b[0]) box(x + 5, y, 1, 5);
          else if (n[1] < b[1]) box(x, y - 1, 5, 1); else box(x, y + 5, 5, 1);
        }
        if (i === 0) box(x + 2, y + 1, 2, 2, '#fff');
        else if (i % 2 === 0) box(x + 2, y + 2, 1, 1, '#fff');
      });
      if (game.food) {
        const x = OX + game.food[0] * CELL, y = OY + game.food[1] * CELL;
        box(x + 1, y + 1, 3, 4); box(x, y + 2, 5, 2); box(x + 2, y, 2, 1);
      }
      if (game.bonus && (game.bonus.left > 10 || game.bonus.left % 2)) {
        const x = OX + game.bonus.p[0] * CELL, y = OY + game.bonus.p[1] * CELL;
        box(x + 2, y, 1, 5); box(x, y + 2, 5, 1); box(x + 1, y + 1, 1, 1); box(x + 3, y + 1, 1, 1); box(x + 1, y + 3, 1, 1); box(x + 3, y + 3, 1, 1);
      }
      if (game.ready) {
        box(22, 30, 124, 44, '#fff'); frameBox(22, 30, 124, 44);
        text('2 4 6 8 — ход', 84, 48, { a: 'center', s: 13 });
        text('5 — пауза', 84, 65, { a: 'center', s: 13 });
      }
    },
    key(k) {
      const d = DIR[k];
      if (d) {
        const from = game.queue.length ? game.queue[game.queue.length - 1] : game.dir;
        if (game.queue.length < 3 && d[0] + from[0] !== 0 | d[1] + from[1] !== 0 && (d[0] !== from[0] || d[1] !== from[1])) game.queue.push(d);
        if (game.ready) { game.ready = false; game.last = performance.now(); }
      } else if (k === 'menu' || k === '5') {
        if (game.ready) { game.ready = false; game.last = performance.now(); } else go('pause');
      } else if (k === 'c' || k === 'back') {
        if (game.ready) go('snakeMenu'); else go('pause');
      }
    }
  };
  S.pause = list('Пауза', () => [
    { t: 'Продолжить', run: () => go('snake', 'resume') },
    { t: 'Заново', run: () => go('snake') },
    { t: 'Выйти', run: () => go('snakeMenu') }
  ], 'snakeMenu');
  const pauseKey = S.pause.key;
  S.pause.key = (k) => (k === 'c' || k === 'back' ? go('snake', 'resume') : pauseKey(k));
  S.over = {
    label: () => 'Игра окончена. Счёт ' + game.score + (game.record ? ', новый рекорд' : ', рекорд ' + best),
    draw() {
      text('Игра окончена', 84, 20, { a: 'center', s: 15 });
      text(String(game.score), 84, 60, { a: 'center', s: 34 });
      text(game.record ? 'Новый рекорд!' : 'Рекорд: ' + best, 84, 82, { a: 'center', s: 13 });
      box(20, 94, 128, 1);
      soft('Заново');
    },
    key(k) { if (k === 'menu') go('snake'); else if (k === 'c' || k === 'back') go('snakeMenu'); }
  };

  /* ---------- SMS ---------- */
  const MAX = 160, MODES = ['абв', 'АБВ', 'abc', '123'];
  const RU = { 2: 'абвг', 3: 'деёжз', 4: 'ийкл', 5: 'мноп', 6: 'рсту', 7: 'фхцч', 8: 'шщъы', 9: 'ьэюя' };
  const EN = { 2: 'abc', 3: 'def', 4: 'ghi', 5: 'jkl', 6: 'mno', 7: 'pqrs', 8: 'tuv', 9: 'wxyz' };
  let draft = load('draft', ''), pos = draft.length, mode = 0, tap = null, outbox = load('outbox', []), number = '';
  const setDraft = (t, p) => { draft = t; pos = p; save('draft', t); };

  S.messages = list('Сообщения', () => [
    { t: draft ? 'Продолжить SMS' : 'Написать SMS', run: () => go('sms') },
    { t: 'Отправленные: ' + outbox.length, run: () => go('outbox') }
  ], 'menu');

  function insert(ch) {
    if (draft.length >= MAX) { beep(300, 0.12); say('Достигнут предел 160 знаков'); return false; }
    setDraft(draft.slice(0, pos) + ch + draft.slice(pos), pos + 1);
    return true;
  }
  function charsFor(k) {
    if (k === '*') return '+@:;()"/*';
    if (mode === 3) return k;
    if (k === '1') return '.,?!-1';
    if (k === '0') return ' 0';
    const s = (mode === 2 ? EN : RU)[k] + k;
    return mode === 1 ? s.toUpperCase() : s;
  }
  const askClear = () => confirmBox('Очистить весь текст?', () => { setDraft('', 0); go('sms'); }, () => go('sms'));
  S.sms = {
    enter() { tap = null; pos = draft.length; },
    label: () => 'Новое сообщение. ' + (draft || 'Введите текст'),
    draw(now) {
      if (tap && now - tap.t > 900) tap = null;
      text(MODES[mode], 4, 12);
      text(draft.length + '/' + MAX, 164, 12, { a: 'right' });
      box(0, 16, W, 1);
      const lines = wrap(draft, 156, 13);
      let row = 0;
      lines.forEach((l, i) => { if (l.start <= pos) row = i; });
      const top = Math.max(0, row - 4);
      lines.slice(top, top + 5).forEach((l, i) => text(l.s, 5, 31 + i * 16, { s: 13 }));
      if (tap || Math.floor(now / 450) % 2 === 0) {
        const x = 5 + width(draft.slice(lines[row].start, pos), 13), y = 20 + (row - top) * 16;
        if (tap) box(x - 7, y + 13, 7, 2); else box(Math.min(x, 164), y, 2, 14);
      }
      if (!draft) text('Введите текст', 12, 31, { s: 13 });
      soft('Опции');
    },
    key(k) {
      if (k === 'menu') return go('smsOptions');
      if (k === 'back') return go('messages');
      if (k === 'c') {
        tap = null;
        if (!draft) return go('messages');
        if (pos > 0) { setDraft(draft.slice(0, pos - 1) + draft.slice(pos), pos - 1); say(draft || 'Текст пуст'); }
        return;
      }
      if (k === 'up' || k === 'left') { tap = null; pos = Math.max(0, pos - 1); return; }
      if (k === 'down' || k === 'right') { tap = null; pos = Math.min(draft.length, pos + 1); return; }
      if (k === '#') { tap = null; mode = (mode + 1) % 4; say('Ввод: ' + ['строчные', 'заглавные', 'латиница', 'цифры'][mode]); return; }
      const set = charsFor(k), now = performance.now();
      if (tap && tap.k === k && now - tap.t < 900 && set.length > 1) {
        tap.i = (tap.i + 1) % set.length; tap.t = now;
        setDraft(draft.slice(0, pos - 1) + set[tap.i] + draft.slice(pos), pos);
      } else if (insert(set[0])) tap = set.length > 1 ? { k, i: 0, t: now } : null;
      say(draft);
    }
  };
  S.smsOptions = list('Опции', () => [
    { t: 'Отправить', run: () => (draft.trim() ? go('number') : note('Сначала введите текст', () => go('sms'))) },
    { t: 'Очистить текст', run: () => (draft ? askClear() : go('sms')) },
    { t: 'В черновик и выйти', run: () => go('messages') }
  ], 'sms');
  S.number = {
    enter() { number = ''; },
    label: 'Введите номер получателя',
    draw(now) {
      text('Номер получателя:', 4, 14);
      frameBox(3, 34, 162, 30);
      text(number, 9, 55, { s: 16 });
      if (Math.floor(now / 450) % 2 === 0) box(10 + width(number, 16), 40, 2, 18);
      text('*  вводит  +', 84, 84, { a: 'center' });
      soft('Отправить');
    },
    key(k) {
      if (k === 'back') return go('sms');
      if (k === 'c') { if (!number) return go('sms'); number = number.slice(0, -1); }
      else if (k === 'menu') {
        if (number.replace('+', '').length < 3) return note('Введите не менее 3 цифр', () => go('number'));
        return go('sending');
      } else if (k === '*') { if (!number) number = '+'; }
      else if (k.length === 1 && k >= '0' && k <= '9' && number.length < 15) number += k;
      say('Номер: ' + (number || 'пусто'));
    }
  };
  let sendAt = 0;
  S.sending = {
    enter() { sendAt = performance.now(); },
    label: 'Отправка сообщения',
    draw(now) {
      const p = Math.min(1, (now - sendAt) / 2000);
      text('Отправка…', 84, 18, { a: 'center', s: 15 });
      envelope(10 + Math.floor(p * 96), 32);
      frameBox(14, 80, 140, 10); box(16, 82, 136 * p, 6);
      text('C — отмена', 84, 112, { a: 'center' });
      if (p === 1) {
        outbox.unshift({ to: number, text: draft, at: Date.now() });
        outbox = outbox.slice(0, 20);
        save('outbox', outbox); setDraft('', 0);
        beep(1800, 0.12);
        note('Отправлено! (демо, без сети)', () => go('messages'), 2200);
      }
    },
    key(k) { if (k === 'c' || k === 'back') note('Отправка отменена', () => go('sms'), 1200); }
  };
  let shown = 0, scroll = 0;
  S.outbox = list('Отправленные', () => outbox.map((m, i) => ({ t: m.text, run() { shown = i; go('message'); } })), 'messages');
  S.message = {
    enter() { scroll = 0; },
    label: () => 'Кому ' + outbox[shown].to + ': ' + outbox[shown].text,
    draw() {
      const m = outbox[shown], lines = wrap(m.text, 152, 13);
      scroll = Math.max(0, Math.min(scroll, lines.length - 5));
      text(clip('Кому: ' + m.to, 160), 4, 12);
      box(0, 16, W, 1);
      lines.slice(scroll, scroll + 5).forEach((l, i) => text(l.s, 5, 31 + i * 16, { s: 13 }));
      if (lines.length > 5) { box(164, 20, 1, 78); box(162, 20 + scroll / (lines.length - 5) * 62, 5, 16); }
      soft('Удалить');
    },
    key(k) {
      if (k === 'c' || k === 'back') go('outbox', 'keep');
      else if (k === 'up' || k === '2') scroll--;
      else if (k === 'down' || k === '8') scroll++;
      else if (k === 'menu') confirmBox('Удалить сообщение?', () => { outbox.splice(shown, 1); save('outbox', outbox); go('outbox', 'keep'); }, () => go('message'));
    }
  };

  /* ---------- Рингтон: фраза из «Большого вальса» Ф. Тарреги (1902) ---------- */
  const UNIT = 60 / 180 / 2;
  const NOTES = [[88, 1], [86, 1], [78, 2], [80, 2], [85, 1], [83, 1], [74, 2], [76, 2], [83, 1], [81, 1], [73, 2], [76, 2], [81, 4]];
  const NAMES = ['C', 'C#', 'D', 'D#', 'E', 'F', 'F#', 'G', 'G#', 'A', 'A#', 'B'];
  let units = 0;
  const SCORE = NOTES.map((n) => { const o = { m: n[0], at: units, len: n[1] }; units += n[1]; return o; });
  const TOTAL = units * UNIT;
  const tune = { playing: false, pos: 0, t0: 0, nodes: [], loop: false, vol: load('vol', 3), volUntil: 0 };
  const levels = new Array(19).fill(0);
  const tunePos = () => (tune.playing ? tune.pos + (performance.now() - tune.t0) / 1000 : tune.pos);
  function silence() {
    tune.nodes.forEach((n) => { try { n.stop(); n.disconnect(); } catch (e) { /* уже остановлен */ } });
    tune.nodes = [];
  }
  function playTune(from) {
    silence();
    tune.pos = from; tune.playing = true;
    if (audio()) {
      const base = ac.currentTime + 0.03;
      SCORE.forEach((n) => {
        const s = n.at * UNIT, e = (n.at + n.len) * UNIT - 0.015;
        if (e - from < 0.03) return;
        const start = Math.max(s, from);
        tune.nodes.push(tone(440 * Math.pow(2, (n.m - 69) / 12), base + start - from, e - start, 0.09, tuneGain));
      });
    }
    tune.t0 = performance.now() + 30;
  }
  function pauseTune() { tune.pos = Math.max(0, Math.min(tunePos(), TOTAL)); tune.playing = false; silence(); }
  S.tune = {
    enter() { playTune(0); },
    leave() { pauseTune(); tune.pos = 0; levels.fill(0); },
    label: () => 'Рингтон Гран-вальс играет. Меню — пауза, вверх и вниз — громкость, решётка — повтор, 0 — сначала',
    draw(now) {
      let p = Math.max(0, tunePos());
      if (tune.playing && p >= TOTAL + 0.15) {
        if (tune.loop) playTune(0); else { pauseTune(); tune.pos = 0; say('Мелодия закончилась'); }
        p = 0;
      }
      const u = p / UNIT;
      const idx = SCORE.findIndex((n) => u >= n.at && u < n.at + n.len);
      const n = SCORE[idx], active = tune.playing && n;
      text(now < tune.volUntil ? 'Громкость ' + tune.vol + '/5' : 'Гран-вальс', 4, 12, { s: 13 });
      if (n && (tune.playing || p > 0)) text(NAMES[n.m % 12] + (Math.floor(n.m / 12) - 1), 164, 12, { a: 'right', s: 13 });
      box(0, 16, W, 1);
      SCORE.forEach((s, i) => {
        const x = 7 + s.at * 7, y = 66 - (s.m - 73) * 3, w = s.len * 7 - 1;
        if (i === idx && active) box(x, y - 1, w, 7);
        else if (s.at + s.len <= u) box(x, y, w, 5);
        else frameBox(x, y, w, 5);
      });
      const px = 7 + Math.min(u, units) * 7;
      for (let y = 18; y < 73; y += 3) box(px, y, 1, 2);
      for (let i = 0; i < levels.length; i++) {
        let t = 0;
        if (active) {
          const root = (n.m - 73) / 15 * 9, env = Math.exp(-(u - n.at) * UNIT * 2.6);
          [[0, 1], [4, 0.7], [7, 0.5], [9, 0.35]].forEach((h) => { t += h[1] * env * Math.max(0, 1 - Math.abs(i - root - h[0]) / 2.2); });
        }
        levels[i] = Math.max(Math.min(1, t), levels[i] - 0.05, 0);
        const bars = 1 + Math.round(levels[i] * 7);
        for (let j = 0; j < bars; j++) box(8 + i * 8, 99 - j * 3, 6, 2);
      }
      text((idx < 0 ? 0 : idx + 1) + '/' + SCORE.length, 4, 115, { s: 11 });
      soft(tune.playing ? 'Пауза' : 'Играть');
      if (tune.loop) text('Повтор', 165, 115, { a: 'right', s: 11 });
    },
    key(k) {
      if (k === 'c' || k === 'back') return go('menu', 'keep');
      if (k === 'menu' || k === '5') {
        if (tune.playing) { pauseTune(); say('Пауза'); } else { playTune(tune.pos >= TOTAL ? 0 : tune.pos); say('Играет'); }
      } else if (k === '0') { playTune(0); say('Сначала'); }
      else if (k === '#') { tune.loop = !tune.loop; say('Повтор ' + (tune.loop ? 'включён' : 'выключен')); }
      else if (k === 'up' || k === 'down') {
        tune.vol = Math.max(0, Math.min(5, tune.vol + (k === 'up' ? 1 : -1)));
        tune.volUntil = performance.now() + 1200;
        save('vol', tune.vol);
        if (tuneGain) tuneGain.gain.value = tune.vol / 5;
        say('Громкость ' + tune.vol + ' из 5');
      }
    }
  };

  /* ---------- Ввод ---------- */
  function press(k) {
    if (k === 'power' || (!on && k === 'menu')) {
      on = !on;
      if (on) { beep(1500, 0.1); note('Добро пожаловать!', () => go('home'), 1200); }
      else { go('home'); say('телефон выключен. Меню или кнопка питания — включить'); }
      return;
    }
    if (!on) return;
    if (name !== 'tune' && name !== 'snake') {
      const i = '123456789*0#'.indexOf(k);
      beep(i < 0 ? 1250 : 900 + i * 60);
    }
    cur.key(k);
  }
  const buttons = {};
  let hold = 0;
  document.querySelectorAll('button[data-key]').forEach((b) => {
    const k = b.dataset.key;
    buttons[k] = b;
    b.addEventListener('mousedown', (e) => e.preventDefault());
    b.addEventListener('contextmenu', (e) => e.preventDefault());
    b.addEventListener('pointerdown', (e) => {
      if (e.button) return;
      press(k);
      clearTimeout(hold);
      if (k === 'c' && name === 'sms') hold = setTimeout(() => { if (name === 'sms' && draft) askClear(); }, 700);
    });
    ['pointerup', 'pointercancel', 'pointerleave'].forEach((t) => b.addEventListener(t, () => clearTimeout(hold)));
    b.addEventListener('click', (e) => { if (e.detail === 0) press(k); });
  });

  const MAP = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'menu', Escape: 'back', Backspace: 'c', Delete: 'c' };
  function flash(k) {
    const b = buttons[k === 'back' ? 'c' : k];
    if (!b) return;
    b.classList.add('down');
    setTimeout(() => b.classList.remove('down'), 110);
  }
  document.addEventListener('keydown', (e) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const focused = e.target.closest && e.target.closest('button');
    if (focused && (e.key === 'Enter' || e.key === ' ')) return;
    let k = MAP[e.key];
    if (!k && e.key.length === 1) {
      if (on && name === 'sms') { e.preventDefault(); tap = null; if (insert(e.key)) { beep(1250); say(draft); } return; }
      if (e.key === ' ') k = name === 'snake' || name === 'tune' ? '5' : name === 'pause' ? 'back' : 'menu';
      else if (e.key === '+') k = '*';
      else if ('0123456789*#'.includes(e.key)) k = e.key;
    }
    if (!k) return;
    e.preventDefault();
    if (e.repeat && !(name === 'sms' && k !== 'menu' && k !== 'back')) return;
    if (e.repeat && k === 'c' && !draft) return;
    flash(k);
    press(k);
  });
  document.addEventListener('pointerup', () => { if (ac && ac.state !== 'running') ac.resume().catch(() => {}); });
  const away = () => {
    if (name === 'snake' && !game.ready) go('pause');
    if (name === 'tune' && tune.playing) pauseTune();
  };
  document.addEventListener('visibilitychange', () => { if (document.hidden) away(); });
  window.addEventListener('blur', away);

  /* ---------- Размер экрана: целые пиксели, когда это возможно ---------- */
  function fit() {
    const avail = canvas.parentElement.clientWidth * 0.96, dpr = window.devicePixelRatio || 1;
    const k = Math.floor(avail * dpr / W);
    const css = k * W >= avail * dpr * 0.85 ? k * W / dpr : avail;
    canvas.style.width = css + 'px';
    canvas.style.height = css * H / W + 'px';
  }
  window.addEventListener('resize', fit);
  fit();

  function frame() {
    box(0, 0, W, H, '#fff');
    if (on) {
      const before = name;
      cur.draw(performance.now());
      if (name !== before) { box(0, 0, W, H, '#fff'); cur.draw(performance.now()); }
    }
    flush();
    requestAnimationFrame(frame);
  }
  go('home');
  frame();
})();
