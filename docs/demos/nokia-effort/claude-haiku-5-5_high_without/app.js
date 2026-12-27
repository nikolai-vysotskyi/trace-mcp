/* Nokia 3310 — эмулятор в браузере. Без зависимостей и сборки. */
(() => {
  'use strict';

  /* ==========================================================
   * 1. Экран 84×48 (разрешение оригинального 3310)
   *    Рисуем обычным canvas-API, затем приводим пиксели к
   *    двум цветам LCD — получается монохромный «пиксельный» экран.
   * ========================================================== */

  const W = 84;
  const H = 48;
  const LCD_LIGHT = [196, 214, 156];
  const LCD_DARK = [34, 46, 22];
  const ROW = [9, 16, 23, 30];          // y-координаты строк текста
  // Моноширинный шрифт 8 px: после бинаризации (порог 150) остаётся читаемым, строки — с шагом 7 px
  const FONT = '8px Menlo, Consolas, "DejaVu Sans Mono", monospace';
  const FONT_BIG = 'bold 15px Menlo, Consolas, "DejaVu Sans Mono", monospace';

  const lcd = document.getElementById('lcd');
  const ctx = lcd.getContext('2d', { willReadFrequently: true });

  const blink = () => Math.floor(performance.now() / 450) % 2 === 0;

  function clearScreen() {
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, W, H);
  }

  function rect(x, y, w, h, color = '#000') {
    ctx.fillStyle = color;
    ctx.fillRect(x, y, w, h);
  }

  function measure(s, font = FONT) {
    ctx.font = font;
    return ctx.measureText(s).width;
  }

  function text(x, y, s, { align = 'left', color = '#000', font = FONT } = {}) {
    if (!s) return;
    const w = measure(s, font);
    const dx = align === 'center' ? x - w / 2 : align === 'right' ? x - w : x;
    ctx.font = font;
    ctx.fillStyle = color;
    ctx.textBaseline = 'top';
    ctx.fillText(s, Math.round(dx), y);
  }

  // Спрайт из строк: '#' — пиксель, '.' — пусто
  function sprite(x, y, rows, color = '#000') {
    ctx.fillStyle = color;
    rows.forEach((row, j) => {
      for (let i = 0; i < row.length; i++) {
        if (row[i] === '#') ctx.fillRect(x + i, y + j, 1, 1);
      }
    });
  }

  function fit(s, maxW) {
    if (measure(s) <= maxW) return s;
    let r = s;
    while (r && measure(r + '…') > maxW) r = r.slice(0, -1);
    return r + '…';
  }

  // Перенос по словам с учётом реальной ширины текста
  function wrap(str, maxW) {
    const lines = [];
    let cur = '';
    for (const ch of str) {
      if (ch === '\n') { lines.push(cur); cur = ''; continue; }
      if (measure(cur + ch) <= maxW) { cur += ch; continue; }
      const sp = cur.lastIndexOf(' ');
      if (sp > 0) { lines.push(cur.slice(0, sp)); cur = cur.slice(sp + 1) + ch; }
      else { lines.push(cur); cur = ch; }
    }
    lines.push(cur);
    return lines;
  }

  function topbar(title, right = '') {
    rect(0, 0, W, 8);
    text(2, 0, fit(title, right ? 44 : W - 4), { color: '#fff' });
    if (right) text(W - 2, 0, right, { align: 'right', color: '#fff' });
  }

  function softkeys(left, right, center) {
    rect(0, 38, W, 1);
    text(1, 40, left);
    text(W - 1, 40, right, { align: 'right' });
    if (center) text(W / 2, 40, center, { align: 'center' });
  }

  function statusBar() {
    [2, 3, 4, 5].forEach((h, i) => rect(1 + i * 2, 7 - h, 1, h));   // сеть
    rect(W - 13, 1, 10, 6);                                          // батарея
    rect(W - 12, 2, 8, 4, '#fff');
    rect(W - 12, 2, 6, 4);
    rect(W - 3, 3, 1, 2);
  }

  // Преобразование в две краски LCD
  function present() {
    const img = ctx.getImageData(0, 0, W, H);
    const d = img.data;
    for (let i = 0; i < d.length; i += 4) {
      const lum = d[i] * 0.3 + d[i + 1] * 0.59 + d[i + 2] * 0.11;
      const c = lum < 150 ? LCD_DARK : LCD_LIGHT;
      d[i] = c[0]; d[i + 1] = c[1]; d[i + 2] = c[2]; d[i + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
  }

  /* ==========================================================
   * 2. Стек экранов и ввод
   * ========================================================== */

  const stack = [];
  const current = () => stack[stack.length - 1];

  function push(s) {
    stack.push(s);
    if (s.enter) s.enter();
  }

  function pop() {
    if (stack.length < 2) return;
    const s = stack.pop();
    if (s.leave) s.leave();
  }

  function popTo(id) {
    while (stack.length > 1 && current().id !== id) pop();
  }

  function goHome() {
    while (stack.length > 1) pop();
  }

  function press(k) {
    if (k === 'call') k = 'ok';
    if (k === 'end') { goHome(); return; }
    const s = current();
    const handled = s.key ? s.key(k) : false;
    if (!handled && k === 'rsk') pop();      // C / назад по умолчанию
  }

  /* ==========================================================
   * 3. Хранилище
   * ========================================================== */

  const store = {
    get(key, fallback) {
      try {
        const v = memoryStore.getItem(key);
        return v === null ? fallback : JSON.parse(v);
      } catch (e) {
        return fallback;
      }
    },
    set(key, value) {
      try { memoryStore.setItem(key, JSON.stringify(value)); } catch (e) { /* хранилище недоступно */ }
    },
  };

  const OUT_KEY = 'nokia3310.outbox';
  const outbox = () => store.get(OUT_KEY, []);
  const saveOutbox = (list) => store.set(OUT_KEY, list.slice(0, 50));

  /* ==========================================================
   * 4. Пиксельные иконки (10 px в ширину)
   * ========================================================== */

  const ICON_MSG = [
    '##########',
    '#........#',
    '#.#....#.#',
    '#..#..#..#',
    '#...##...#',
    '#........#',
    '##########',
  ];

  const ICON_SNAKE = [
    '#########.',
    '........#.',
    '#########.',
    '#.........',
    '##########',
  ];

  const ICON_NOTE = [
    '......##..',
    '......#.#.',
    '......#...',
    '......#...',
    '......#...',
    '..###.#...',
    '.#####....',
    '.#####....',
  ];

  const ICON_CHECK = [
    '......#',
    '.....#.',
    '#...#..',
    '.#.#...',
    '..#....',
  ];

  /* ==========================================================
   * 5. Главный экран (ожидание)
   * ========================================================== */

  const home = {
    id: 'home',
    draw() {
      statusBar();
      const d = new Date();
      const pad = (n) => String(n).padStart(2, '0');
      text(W / 2, 11, `${pad(d.getHours())}:${pad(d.getMinutes())}`, { align: 'center', font: FONT_BIG });
      text(W / 2, 28, `${pad(d.getDate())}.${pad(d.getMonth() + 1)}.${d.getFullYear()}`, { align: 'center' });
      softkeys('Меню', '');
    },
    key(k) {
      if (k === 'lsk' || k === 'ok') { push(menu); return true; }
      return false;
    },
  };

  /* ==========================================================
   * 6. Главное меню — три иконки в ряд
   * ========================================================== */

  const menu = {
    id: 'menu',
    sel: 0,
    apps: [
      { label: 'Сообщ', icon: ICON_MSG, open: () => push(messages) },
      { label: 'Игра', icon: ICON_SNAKE, open: () => push(makeSnake()) },
      { label: 'Звук', icon: ICON_NOTE, open: () => push(music) },
    ],
    draw() {
      topbar('Меню');
      const cw = 28;
      this.apps.forEach((app, i) => {
        const x = i * cw;
        const on = i === this.sel;
        const c = on ? '#fff' : '#000';
        if (on) rect(x + 1, 10, cw - 2, 27);
        const iw = app.icon[0].length;
        sprite(x + Math.floor((cw - iw) / 2), 13, app.icon, c);
        text(x + cw / 2, 29, app.label, { align: 'center', color: c });
      });
      softkeys('Открыть', 'Назад');
    },
    key(k) {
      const n = this.apps.length;
      if (k === 'left' || k === 'up') this.sel = (this.sel + n - 1) % n;
      else if (k === 'right' || k === 'down') this.sel = (this.sel + 1) % n;
      else if (k === 'lsk' || k === 'ok') this.apps[this.sel].open();
      else return false;
      return true;
    },
  };

  /* ==========================================================
   * 7. Универсальный список (с прокруткой)
   * ========================================================== */

  function makeList({ id, title, items, empty = 'Пусто' }) {
    let sel = 0;
    let scroll = 0;
    return {
      id,
      draw() {
        const list = items();
        sel = Math.max(0, Math.min(sel, list.length - 1));
        topbar(title);
        if (!list.length) text(W / 2, ROW[1], empty, { align: 'center' });
        if (sel < scroll) scroll = sel;
        if (sel >= scroll + ROW.length) scroll = sel - ROW.length + 1;
        for (let r = 0; r < ROW.length; r++) {
          const i = scroll + r;
          if (i >= list.length) break;
          const on = i === sel;
          if (on) rect(0, ROW[r] - 1, W, 7);
          text(3, ROW[r], fit(list[i].label, W - 8), { color: on ? '#fff' : '#000' });
        }
        softkeys('Выбрать', 'Назад');
      },
      key(k) {
        const list = items();
        if (k === 'up') sel = Math.max(0, sel - 1);
        else if (k === 'down') sel = Math.max(0, Math.min(list.length - 1, sel + 1));
        else if ((k === 'ok' || k === 'lsk') && list[sel]) list[sel].action();
        else return false;
        return true;
      },
    };
  }

  /* ==========================================================
   * 8. Сообщения: новое, отправленные, просмотр
   * ========================================================== */

  const messages = makeList({
    id: 'messages',
    title: 'Сообщения',
    items: () => [
      { label: 'Новое сообщение', action: () => push(composeTo()) },
      { label: `Отправленные (${outbox().length})`, action: () => push(sentList()) },
    ],
  });

  function sentList() {
    return makeList({
      id: 'sent',
      title: 'Отправленные',
      empty: 'Нет сообщений',
      items: () => outbox().map((m) => ({
        label: `${m.to.slice(-6)} ${m.text.replace(/\s+/g, ' ')}`,
        action: () => push(readMessage(m.t)),
      })),
    });
  }

  function readMessage(t) {
    let scroll = 0;
    const find = () => outbox().find((m) => m.t === t);
    return {
      id: 'read',
      update() {
        if (!find()) pop();            // сообщение удалено
      },
      draw() {
        const m = find();
        if (!m) return;
        topbar('Сообщение');
        const lines = wrap(m.text, W - 4);
        scroll = Math.max(0, Math.min(scroll, lines.length - ROW.length));
        lines.slice(scroll, scroll + ROW.length).forEach((l, i) => text(2, ROW[i], l));
        softkeys('Удалить', 'Назад');
      },
      key(k) {
        const m = find();
        if (!m) return false;
        const maxScroll = Math.max(0, wrap(m.text, W - 4).length - ROW.length);
        if (k === 'up') scroll = Math.max(0, scroll - 1);
        else if (k === 'down') scroll = Math.min(maxScroll, scroll + 1);
        else if (k === 'lsk') { saveOutbox(outbox().filter((x) => x.t !== t)); pop(); }
        else return false;
        return true;
      },
    };
  }

  // Шаг 1: номер получателя
  function composeTo() {
    let num = '';
    return {
      id: 'to',
      draw() {
        topbar('Новое');
        text(2, ROW[0], 'Кому:');
        text(2, ROW[1], num);
        if (blink()) rect(2 + measure(num), ROW[1], 1, 6);
        text(2, ROW[3], 'Введите номер');
        softkeys('Далее', num ? 'Стереть' : 'Назад');
      },
      key(k) {
        if (/^\d$/.test(k)) { if (num.length < 15) num += k; return true; }
        if (k === '*') { if (!num) num = '+'; return true; }
        if (k === 'rsk') { if (!num) return false; num = num.slice(0, -1); return true; }
        if (k === 'lsk' || k === 'ok') {
          if (num.replace('+', '')) push(composeText(num));
          return true;
        }
        return false;
      },
    };
  }

  // Мультитап: как на классических Nokia
  const MAX_LEN = 160;
  const TAP_MS = 900;
  const MAP_RU = {
    '1': ['.', ',', '?', '!', '-', '@', '1'],
    '2': 'абвг2'.split(''),
    '3': 'деёж3'.split(''),
    '4': 'зийк4'.split(''),
    '5': 'лмно5'.split(''),
    '6': 'прст6'.split(''),
    '7': 'уфхц7'.split(''),
    '8': 'чшщъ8'.split(''),
    '9': 'ыьэюя9'.split(''),
    '0': [' ', '0'],
  };
  const MAP_EN = {
    '1': ['.', ',', '?', '!', '-', '@', '1'],
    '2': 'abc2'.split(''),
    '3': 'def3'.split(''),
    '4': 'ghi4'.split(''),
    '5': 'jkl5'.split(''),
    '6': 'mno6'.split(''),
    '7': 'pqrs7'.split(''),
    '8': 'tuv8'.split(''),
    '9': 'wxyz9'.split(''),
    '0': [' ', '0'],
  };

  let lang = 'ru';     // ru | en — общая для всех сообщений
  let caps = false;    // заглавные буквы

  // Шаг 2: текст
  function composeText(to) {
    let body = '';
    let mt = { key: null, idx: 0, t: 0 };
    const fmt = (ch) => (caps ? ch.toUpperCase() : ch);

    function typeDigit(k) {
      const seq = (lang === 'ru' ? MAP_RU : MAP_EN)[k];
      if (!seq) return;
      const now = performance.now();
      if (mt.key === k && body && now - mt.t < TAP_MS) {
        // тот же символ в пределах таймаута — следующая буква на той же клавише
        mt.idx = (mt.idx + 1) % seq.length;
        body = body.slice(0, -1) + fmt(seq[mt.idx]);
      } else {
        if (body.length >= MAX_LEN) return;
        mt = { key: k, idx: 0, t: now };
        body += fmt(seq[0]);
      }
      mt.t = now;
    }

    return {
      id: 'text',
      draw() {
        topbar('Текст', `${lang === 'ru' ? 'Абв' : 'Abc'} ${caps ? 'A' : 'a'}`);
        const lines = wrap(body, W - 4).slice(-ROW.length);
        lines.forEach((l, i) => text(2, ROW[i], l));
        if (blink()) {
          const last = lines.length - 1;
          rect(2 + measure(lines[last]), ROW[last], 1, 6);
        }
        softkeys('Отпр.', 'Стер.', `${body.length}/${MAX_LEN}`);
      },
      key(k) {
        if (/^\d$/.test(k)) { typeDigit(k); return true; }
        if (k === '*') { caps = !caps; return true; }
        if (k === '#') { lang = lang === 'ru' ? 'en' : 'ru'; mt.key = null; return true; }
        if (k === 'lsk' || k === 'ok') {
          const text_ = body.trim();
          if (text_) push(sending(to, text_));
          return true;
        }
        if (k === 'rsk') {
          if (!body) return false;      // пусто — вернуться назад
          body = body.slice(0, -1);
          mt.key = null;
          return true;
        }
        return false;
      },
    };
  }

  // Шаг 3: «отправка» (имитация) с сохранением в «Отправленные»
  function sending(to, msgText) {
    let phase = 'busy';
    let t = 0;
    return {
      id: 'sending',
      enter() {
        saveOutbox([{ t: Date.now(), to, text: msgText }, ...outbox()]);
      },
      update(dt) {
        t += dt;
        if (phase === 'busy' && t > 1.2) { phase = 'ok'; t = 0; }
        else if (phase === 'ok' && t > 1.0) popTo('messages');
      },
      draw() {
        topbar('Отправка');
        if (phase === 'busy') {
          text(W / 2, ROW[1], 'Отправка' + '.'.repeat(Math.floor(t * 3) % 4), { align: 'center' });
          rect(10, 28, 64, 5);
          rect(11, 29, 62, 3, '#fff');
          rect(11, 29, Math.round(62 * Math.min(1, t / 1.2)), 3);
        } else {
          sprite(Math.floor((W - ICON_CHECK[0].length) / 2), 13, ICON_CHECK);
          text(W / 2, 27, 'Отправлено', { align: 'center' });
        }
      },
      key() {
        return true;                    // во время отправки клавиши не работают
      },
    };
  }

  /* ==========================================================
   * 9. Змейка
   * ========================================================== */

  const SNAKE_HI_KEY = 'nokia3310.snake.hi';
  const COLS = 21;          // 84 / 4
  const ROWS = 10;          // 40 / 4
  const CELL = 4;
  const TOP = 8;            // под строкой заголовка

  const DIRS = {
    up: { x: 0, y: -1 }, '2': { x: 0, y: -1 },
    down: { x: 0, y: 1 }, '8': { x: 0, y: 1 },
    left: { x: -1, y: 0 }, '4': { x: -1, y: 0 },
    right: { x: 1, y: 0 }, '6': { x: 1, y: 0 },
  };

  function panel(lines) {
    const h = lines.length * 7 + 6;
    const y = Math.round(28 - h / 2);
    rect(3, y - 1, 78, h + 2);
    rect(4, y, 76, h, '#fff');
    lines.forEach((l, i) => text(W / 2, y + 3 + i * 7, l, { align: 'center' }));
  }

  function makeSnake() {
    let hi = store.get(SNAKE_HI_KEY, 0);
    let snake;
    let dir;
    let queue;
    let food;
    let score;
    let state;   // ready | play | pause | over
    let acc;

    const occupied = (p) => snake.some((s) => s.x === p.x && s.y === p.y);

    function placeFood() {
      const free = [];
      for (let y = 0; y < ROWS; y++) {
        for (let x = 0; x < COLS; x++) {
          if (!occupied({ x, y })) free.push({ x, y });
        }
      }
      if (!free.length) { food = null; return false; }
      food = free[Math.floor(Math.random() * free.length)];
      return true;
    }

    function reset() {
      snake = [{ x: 5, y: 5 }, { x: 4, y: 5 }, { x: 3, y: 5 }];
      dir = { x: 1, y: 0 };
      queue = [];
      score = 0;
      acc = 0;
      placeFood();
      state = 'ready';
    }

    function start() {
      reset();
      state = 'play';
    }

    function over() {
      state = 'over';
      if (score > hi) {
        hi = score;
        store.set(SNAKE_HI_KEY, hi);
      }
    }

    function step() {
      if (queue.length) dir = queue.shift();
      const head = { x: snake[0].x + dir.x, y: snake[0].y + dir.y };
      if (head.x < 0 || head.y < 0 || head.x >= COLS || head.y >= ROWS) return over();
      const eat = food && head.x === food.x && head.y === food.y;
      const body = eat ? snake : snake.slice(0, -1);
      if (body.some((p) => p.x === head.x && p.y === head.y)) return over();
      snake.unshift(head);
      if (eat) {
        score++;
        if (!placeFood()) over();      // поле заполнено — победа
      } else {
        snake.pop();
      }
    }

    function turn(d) {
      if (state !== 'play') return;
      const last = queue.length ? queue[queue.length - 1] : dir;
      if (d.x === last.x && d.y === last.y) return;
      if (d.x === -last.x && d.y === -last.y) return;   // разворот на 180° запрещён
      if (queue.length < 2) queue.push(d);
    }

    reset();

    return {
      id: 'snake',
      update(dt) {
        if (state !== 'play') return;
        acc += dt * 1000;
        const interval = Math.max(75, 170 - score * 5);
        while (acc >= interval && state === 'play') {
          acc -= interval;
          step();
        }
      },
      draw() {
        topbar('Змейка', `Счёт ${score}`);

        if (food) {
          const fx = food.x * CELL;
          const fy = TOP + food.y * CELL;
          rect(fx + 1, fy, 1, 3);
          rect(fx, fy + 1, 3, 1);
        }
        snake.forEach((p, i) => {
          const x = p.x * CELL;
          const y = TOP + p.y * CELL;
          rect(x, y, 3, 3);
          if (i === 0) rect(x + 1, y + 1, 1, 1, '#fff');
        });

        if (state === 'ready') panel(['Змейка', 'OK — старт']);
        else if (state === 'pause') panel(['Пауза', 'OK — продолжить']);
        else if (state === 'over') panel(['Конец игры', `Счёт: ${score}`, `Рекорд: ${hi}`, 'OK — заново']);
      },
      key(k) {
        if (DIRS[k]) { turn(DIRS[k]); return true; }
        if (k === 'ok') {
          if (state === 'play') state = 'pause';
          else if (state === 'pause') state = 'play';
          else start();
          return true;
        }
        return false;
      },
    };
  }

  /* ==========================================================
   * 10. Музыка: классическая мелодия + визуализатор
   * ========================================================== */

  const BEAT = 0.28;        // секунд на четверть
  const BARS = 20;
  const TUNE = [
    ['E5', 659.25, 0.5], ['D5', 587.33, 0.5], ['F#4', 369.99, 1], ['G#4', 415.30, 1],
    ['C#5', 554.37, 0.5], ['B4', 493.88, 0.5], ['D4', 293.66, 1], ['E4', 329.63, 1],
    ['B4', 493.88, 0.5], ['A4', 440.00, 0.5], ['C#4', 277.18, 1], ['E4', 329.63, 1],
    ['A4', 440.00, 2],
  ];

  let audio = null;        // { ctx, master, analyser, data }
  let playback = null;     // { sched, nodes, end }
  let noAudio = false;
  const levels = new Array(BARS).fill(0);

  function getAudio() {
    if (audio) return audio;
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) return null;
    const actx = new AC();
    const master = actx.createGain();
    master.gain.value = 0.25;
    const analyser = actx.createAnalyser();
    analyser.fftSize = 1024;
    analyser.smoothingTimeConstant = 0.5;
    master.connect(analyser);
    analyser.connect(actx.destination);
    audio = { ctx: actx, master, analyser, data: new Uint8Array(analyser.frequencyBinCount) };
    return audio;
  }

  function stopTune() {
    if (!playback) return;
    for (const o of playback.nodes) {
      try { o.stop(); } catch (e) { /* уже остановлен */ }
    }
    playback = null;
  }

  function startTune() {
    const a = getAudio();
    if (!a) return false;
    if (a.ctx.state === 'suspended') a.ctx.resume();
    stopTune();

    // Меандр (square) — «тон» старых Nokia
    let t = a.ctx.currentTime + 0.15;
    const sched = [];
    const nodes = [];
    for (const [name, freq, beats] of TUNE) {
      const dur = beats * BEAT;
      const osc = a.ctx.createOscillator();
      const gain = a.ctx.createGain();
      osc.type = 'square';
      osc.frequency.value = freq;
      gain.gain.setValueAtTime(0, t);
      gain.gain.linearRampToValueAtTime(0.8, t + 0.01);
      gain.gain.setValueAtTime(0.8, t + dur * 0.8);
      gain.gain.linearRampToValueAtTime(0, t + dur * 0.95);
      osc.connect(gain).connect(a.master);
      osc.start(t);
      osc.stop(t + dur);
      nodes.push(osc);
      sched.push({ name, start: t, end: t + dur });
      t += dur;
    }
    playback = { sched, nodes, end: t };
    return true;
  }

  const music = {
    id: 'music',
    update() {
      const a = audio;
      const live = !!(playback && a && a.ctx.currentTime < playback.end);
      if (playback && !live) stopTune();
      if (live) a.analyser.getByteFrequencyData(a.data);
      for (let i = 0; i < BARS; i++) {
        let target = 0;
        if (live) {
          // логарифмическая шкала частот: от ~130 Гц до ~13 кГц
          const bin = Math.round(3 * Math.pow(100, i / (BARS - 1)));
          target = Math.min(1, Math.pow(a.data[bin] / 255, 0.8) * 1.3);
        }
        levels[i] = target > levels[i] ? target : levels[i] * 0.86;
      }
    },
    draw() {
      topbar('Музыка');
      text(2, ROW[0], 'Nokia Tune');
      if (playback && audio) {
        const now = audio.ctx.currentTime;
        const cur = playback.sched.find((n) => now >= n.start && now < n.end);
        text(W - 2, ROW[0], cur ? cur.name : '', { align: 'right' });
      }
      if (noAudio) text(2, ROW[1], 'Нет звука');
      for (let i = 0; i < BARS; i++) {
        const h = Math.max(1, Math.round(levels[i] * 20));
        rect(2 + i * 4, 36 - h + 1, 3, h);
      }
      softkeys(playback ? 'Стоп' : 'Играть', 'Назад');
    },
    key(k) {
      if (k === 'ok' || k === 'lsk') {
        if (playback) stopTune();
        else noAudio = !startTune();
        return true;
      }
      return false;
    },
    leave() {
      stopTune();
    },
  };

  /* ==========================================================
   * 11. Цикл кадров
   * ========================================================== */

  stack.push(home);
  let lastFrame = performance.now();

  function frame(now) {
    const dt = Math.min(0.1, (now - lastFrame) / 1000);
    lastFrame = now;
    const before = current();
    if (before.update) before.update(dt);
    const s = current();        // update() мог сменить экран
    clearScreen();
    s.draw();
    present();
    requestAnimationFrame(frame);
  }
  requestAnimationFrame(frame);

  /* ==========================================================
   * 12. Ввод: мышь/касания по кнопкам и клавиатура
   * ========================================================== */

  function flash(k) {
    const el = document.querySelector(`[data-key="${k}"]`);
    if (!el) return;
    el.classList.add('active');
    clearTimeout(el._flashTimer);
    el._flashTimer = setTimeout(() => el.classList.remove('active'), 120);
  }

  document.querySelectorAll('[data-key]').forEach((el) => {
    const key = el.dataset.key;
    el.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      press(key);
    });
  });

  const KEYS = {
    ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
    Enter: 'ok', ' ': 'ok', Backspace: 'rsk', Delete: 'rsk', Escape: 'end',
    q: 'lsk', Q: 'lsk', e: 'rsk', E: 'rsk', g: 'call', G: 'call',
    '*': '*', '#': '#',
  };
  for (const d of '0123456789') KEYS[d] = d;
  const REPEATABLE = new Set(['up', 'down', 'left', 'right', 'rsk']);

  window.addEventListener('keydown', (e) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const k = KEYS[e.key];
    if (!k) return;
    e.preventDefault();
    if (e.repeat && !REPEATABLE.has(k) && !/^\d$/.test(k)) return;
    flash(k);
    press(k);
  });
})();
