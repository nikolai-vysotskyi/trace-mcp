// Nokia 3310: экран 84×48 с пиксельной графикой, меню, SMS, Змейка и мелодия.
(() => {
  'use strict';

  // ---------- Константы экрана ----------
  const W = 84;
  const H = 48;
  const ROWS = 4;            // строк списка на экране
  const ROW_Y = 9;           // y первой строки тела (шапка 0..7)
  const SOFT_Y = 41;         // y строки софт-клавиш
  const FONT = '8px Menlo, Consolas, "DejaVu Sans Mono", monospace';
  const FONT_BIG = 'bold 16px Menlo, Consolas, "DejaVu Sans Mono", monospace';
  const BLACK = '#000';
  const WHITE = '#fff';
  const INK = [28, 38, 22];      // «чернила» LCD
  const PAPER = [166, 186, 132]; // фон LCD
  const MAX_SMS = 160;
  const THRESHOLD = 150;         // порог пиксельной обработки

  // ---------- Буфер рисования (ч/б) и видимый LCD ----------
  const work = document.createElement('canvas');
  work.width = W;
  work.height = H;
  const g = work.getContext('2d', { willReadFrequently: true });
  const lcdCanvas = document.getElementById('lcd');
  const lcd = lcdCanvas.getContext('2d');
  const lcdImg = lcd.createImageData(W, H);

  function tw(s) { g.font = FONT; return g.measureText(s).width; }

  function clr() {
    g.fillStyle = WHITE;
    g.fillRect(0, 0, W, H);
  }

  function rect(x, y, w, h, c = BLACK) {
    g.fillStyle = c;
    g.fillRect(x, y, w, h);
  }

  function txt(s, x, y, o = {}) {
    g.font = o.font || FONT;
    g.fillStyle = o.c || BLACK;
    g.textAlign = o.align || 'left';
    g.textBaseline = 'top';
    g.fillText(String(s), x, y);
  }

  // Обрезка строки по ширине с многоточием
  function fit(s, maxW) {
    s = String(s);
    if (tw(s) <= maxW) return s;
    let k = s.length;
    while (k > 0 && tw(s.slice(0, k) + '..') > maxW) k--;
    return s.slice(0, k) + '..';
  }

  // Перенос текста по словам
  function wrap(s, maxW) {
    const out = [];
    for (const para of String(s).split('\n')) {
      let line = '';
      for (const word of para.split(' ')) {
        const cand = line ? line + ' ' + word : word;
        if (tw(cand) <= maxW) { line = cand; continue; }
        if (line) out.push(line);
        line = word;
        while (tw(line) > maxW) {
          let k = line.length - 1;
          while (k > 1 && tw(line.slice(0, k)) > maxW) k--;
          out.push(line.slice(0, k));
          line = line.slice(k);
        }
      }
      out.push(line);
    }
    return out;
  }

  // Пороговая обработка: любой серый → чернила или фон (эффект настоящего LCD)
  function present() {
    const src = g.getImageData(0, 0, W, H).data;
    const d = lcdImg.data;
    for (let i = 0; i < src.length; i += 4) {
      const c = src[i] < THRESHOLD ? INK : PAPER;
      d[i] = c[0];
      d[i + 1] = c[1];
      d[i + 2] = c[2];
      d[i + 3] = 255;
    }
    lcd.putImageData(lcdImg, 0, 0);
  }

  // Общие элементы интерфейса
  function header(title, right) {
    txt(fit(title, right ? 40 : 60), 1, 0);
    if (right) {
      txt(right, 62, 0, { align: 'right' });
      return;
    }
    // Уровень сигнала
    for (let i = 0; i < 4; i++) rect(64 + i * 2, 7 - (2 + i), 1, 2 + i);
    // Батарея
    rect(74, 0, 8, 1);
    rect(74, 6, 8, 1);
    rect(74, 0, 1, 7);
    rect(81, 0, 1, 7);
    rect(75, 2, 5, 3);
  }

  function softKeys(l, r) {
    if (l) txt(l, 1, SOFT_Y);
    if (r) txt(r, W - 1, SOFT_Y, { align: 'right' });
  }

  function box(lines) {
    const w = 72;
    const h = lines.length * 8 + 6;
    const x = Math.round((W - w) / 2);
    const y = Math.round((H - h) / 2);
    rect(x - 1, y - 1, w + 2, h + 2, BLACK);
    rect(x, y, w, h, WHITE);
    lines.forEach((l, i) => txt(l, W / 2, y + 3 + i * 8, { align: 'center' }));
  }

  function pad(n) { return String(n).padStart(2, '0'); }
  function hhmm(d = new Date()) { return `${pad(d.getHours())}:${pad(d.getMinutes())}`; }

  // ---------- Звук ----------
  let ac = null;
  function audio() {
    if (!ac) {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (AC) ac = new AC();
    }
    if (ac && ac.state === 'suspended') ac.resume();
    return ac;
  }

  // Короткий щелчок клавиши
  function beep() {
    const a = audio();
    if (!a) return;
    const o = a.createOscillator();
    const gn = a.createGain();
    const t = a.currentTime;
    o.type = 'square';
    o.frequency.value = 1900;
    gn.gain.setValueAtTime(0.04, t);
    gn.gain.linearRampToValueAtTime(0, t + 0.02);
    o.connect(gn);
    gn.connect(a.destination);
    o.start(t);
    o.stop(t + 0.03);
  }

  // ---------- Состояние ----------
  const st = {
    screen: 'idle',
    stack: [],
    menu: { idx: 0, scroll: 0 },
    inbox: { idx: 0, scroll: 0 },
    outbox: { idx: 0, scroll: 0 },
    view: { msg: null, scroll: 0 },
    draft: '',
    lang: 'ru',
    caps: false,
    notice: null,
    sending: null,
    inMsgs: [
      { from: 'Nokia', text: 'Добро пожаловать в Nokia 3310! * — смена языка, # — регистр.', time: '09:00' },
      { from: 'Мама', text: 'Ты поел? Позвони вечером.', time: '18:30' },
    ],
    outMsgs: [],
  };

  function notice(text, ms = 1800) {
    st.notice = { text, until: performance.now() + ms };
  }

  function receive(m) {
    st.inMsgs.unshift(m);
    notice('Новое SMS: ' + m.from);
  }

  // ---------- Навигация ----------
  function switchTo(name) {
    const old = S[st.screen];
    if (old && old.leave) old.leave();
    st.screen = name;
    const cur = S[name];
    if (cur && cur.enter) cur.enter();
  }

  function go(name) {
    st.stack.push(st.screen);
    switchTo(name);
  }

  function back() {
    const prev = st.stack.pop() || 'idle';
    switchTo(prev);
  }

  // Списки: курсор и прокрутка
  function listKeys(L, n, k) {
    if (k === 'up') L.idx = Math.max(0, L.idx - 1);
    else if (k === 'down') L.idx = Math.min(n - 1, L.idx + 1);
    else return false;
    if (L.idx < L.scroll) L.scroll = L.idx;
    if (L.idx >= L.scroll + ROWS) L.scroll = L.idx - ROWS + 1;
    return true;
  }

  function drawList(rows, L) {
    rows.slice(L.scroll, L.scroll + ROWS).forEach((r, i) => {
      const y = ROW_Y + i * 8;
      const sel = L.scroll + i === L.idx;
      if (sel) rect(0, y, W, 8, BLACK);
      txt(fit(r, W - 4), 2, y, { c: sel ? WHITE : BLACK });
    });
  }

  // ---------- Мультитап ----------
  const LAT = { '0': ' 0', '1': '.,?!-1', '2': 'abc2', '3': 'def3', '4': 'ghi4', '5': 'jkl5', '6': 'mno6', '7': 'pqrs7', '8': 'tuv8', '9': 'wxyz9' };
  const RU = { '0': ' 0', '1': '.,?!-1', '2': 'абвг2', '3': 'дежз3', '4': 'ийкл4', '5': 'мноп5', '6': 'рстуф6', '7': 'хцчш7', '8': 'щъыьэ8', '9': 'юя9' };
  const mt = { key: null, i: 0, t: 0 };

  function typeDigit(d) {
    const set = (st.lang === 'ru' ? RU : LAT)[d];
    if (!set) return;
    const chr = (i) => (st.caps ? set[i].toUpperCase() : set[i]);
    const now = performance.now();
    if (mt.key === d && now - mt.t < 900 && st.draft.length > 0) {
      // Повторное нажатие той же клавиши — перебор символов
      mt.i = (mt.i + 1) % set.length;
      st.draft = st.draft.slice(0, -1) + chr(mt.i);
    } else {
      if (st.draft.length >= MAX_SMS) return;
      mt.key = d;
      mt.i = 0;
      st.draft += chr(0);
    }
    mt.t = now;
  }

  function sendSms() {
    if (!st.draft.trim()) return notice('Пустое сообщение');
    st.sending = { until: performance.now() + 1200, text: st.draft };
  }

  function finishSending() {
    const text = st.sending.text;
    st.sending = null;
    st.outMsgs.unshift({ from: 'Я', text, time: hhmm() });
    st.draft = '';
    st.outbox.idx = 0;
    st.outbox.scroll = 0;
    st.screen = 'outbox';  // «назад» вернёт в меню
    notice('Отправлено');
    setTimeout(() => receive({ from: 'Мама', text: 'Ок, получила! Целую', time: hhmm() }), 3000);
  }

  // ---------- Мелодия (классическая «Nokia Tune») ----------
  const TUNE = [
    ['E5', 0.5], ['D5', 0.5], ['F#4', 1], ['G#4', 1],
    ['C#5', 0.5], ['B4', 0.5], ['D4', 1], ['E4', 1],
    ['B4', 0.5], ['A4', 0.5], ['C#4', 1], ['E4', 1],
    ['A4', 2],
  ];
  const TEMPO = 140;
  const SEMI = { C: 0, D: 2, E: 4, F: 5, G: 7, A: 9, B: 11 };

  function hz(name) {
    const m = /^([A-G])(#?)(\d)$/.exec(name);
    const midi = (+m[3] + 1) * 12 + SEMI[m[1]] + (m[2] ? 1 : 0);
    return 440 * Math.pow(2, (midi - 69) / 12);
  }

  const ring = {
    playing: false,
    done: false,
    master: null,
    analyser: null,
    freq: null,
    wave: null,
    notes: [],
    oscs: [],
    cur: -1,
    t0: 0,
    end: 0,
  };

  function ringInit() {
    if (ring.master) return true;
    const a = audio();
    if (!a) return false;
    ring.master = a.createGain();
    ring.master.gain.value = 0.5;
    ring.analyser = a.createAnalyser();
    ring.analyser.fftSize = 256;
    ring.analyser.smoothingTimeConstant = 0.5;
    ring.master.connect(ring.analyser);
    ring.analyser.connect(a.destination);
    ring.freq = new Uint8Array(ring.analyser.frequencyBinCount);
    ring.wave = new Uint8Array(ring.analyser.fftSize);
    return true;
  }

  function tone(f, t, dur) {
    const a = audio();
    const o = a.createOscillator();
    const gn = a.createGain();
    o.type = 'square';
    o.frequency.value = f;
    gn.gain.setValueAtTime(0, t);
    gn.gain.linearRampToValueAtTime(0.35, t + 0.01);
    gn.gain.setValueAtTime(0.35, t + dur - 0.03);
    gn.gain.linearRampToValueAtTime(0, t + dur);
    o.connect(gn);
    gn.connect(ring.master);
    o.start(t);
    o.stop(t + dur + 0.02);
    ring.oscs.push(o);
  }

  function ringStop() {
    ring.oscs.forEach((o) => { try { o.stop(); } catch (_) { /* уже остановлен */ } });
    ring.oscs = [];
    ring.playing = false;
    ring.cur = -1;
  }

  function ringStart() {
    if (!ringInit()) return notice('Нет звука');
    ringStop();
    const a = audio();
    const q = 60 / TEMPO;
    let t = a.currentTime + 0.1;
    ring.t0 = t;
    ring.notes = TUNE.map(([name, beats]) => {
      const dur = beats * q;
      tone(hz(name), t, dur * 0.88);
      const n = { name, start: t, dur };
      t += dur;
      return n;
    });
    ring.end = t;
    ring.playing = true;
    ring.done = false;
  }

  function ringUpdate() {
    if (!ring.playing) return;
    const t = audio().currentTime;
    ring.cur = ring.notes.findIndex((n) => t >= n.start && t < n.start + n.dur);
    if (t > ring.end) {
      ringStop();
      ring.done = true;
    }
  }

  // ---------- Змейка (поле 21×10 клеток по 4 px) ----------
  const SN = { cols: 21, rows: 10, top: 8 };
  const DIRS = {
    up: [0, -1], '2': [0, -1],
    down: [0, 1], '8': [0, 1],
    left: [-1, 0], '4': [-1, 0],
    right: [1, 0], '6': [1, 0],
  };
  const snake = {
    body: [],
    dir: { x: 1, y: 0 },
    next: { x: 1, y: 0 },
    food: null,
    score: 0,
    best: 0,
    status: 'ready', // ready | run | pause | over
    acc: 0,
  };

  function foodSpot() {
    const occ = new Set(snake.body.map((b) => b.x + ',' + b.y));
    const free = [];
    for (let y = 0; y < SN.rows; y++) {
      for (let x = 0; x < SN.cols; x++) {
        if (!occ.has(x + ',' + y)) free.push({ x, y });
      }
    }
    return free[Math.floor(Math.random() * free.length)] || null;
  }

  function snakeReset() {
    const cx = 10;
    const cy = 5;
    snake.body = [{ x: cx, y: cy }, { x: cx - 1, y: cy }, { x: cx - 2, y: cy }];
    snake.dir = { x: 1, y: 0 };
    snake.next = { x: 1, y: 0 };
    snake.score = 0;
    snake.status = 'ready';
    snake.acc = 0;
    snake.food = foodSpot();
  }

  function snakeOver() {
    snake.status = 'over';
    snake.best = Math.max(snake.best, snake.score);
  }

  function snakeStep() {
    snake.dir = snake.next;
    const head = { x: snake.body[0].x + snake.dir.x, y: snake.body[0].y + snake.dir.y };
    if (head.x < 0 || head.y < 0 || head.x >= SN.cols || head.y >= SN.rows) return snakeOver();
    const eat = snake.food && head.x === snake.food.x && head.y === snake.food.y;
    const solid = eat ? snake.body : snake.body.slice(0, -1);
    if (solid.some((b) => b.x === head.x && b.y === head.y)) return snakeOver();
    snake.body.unshift(head);
    if (eat) {
      snake.score++;
      snake.food = foodSpot();
    } else {
      snake.body.pop();
    }
    if (!snake.food) snakeOver();   // поле заполнено
  }

  function snakeUpdate(dt) {
    if (snake.status !== 'run') return;
    snake.acc += dt;
    const interval = Math.max(70, 170 - snake.score * 6);
    while (snake.acc >= interval && snake.status === 'run') {
      snake.acc -= interval;
      snakeStep();
    }
  }

  // ---------- Экраны ----------
  const MENU = [
    { t: 'Написать SMS', run: () => go('compose') },
    { t: 'Входящие', run: () => go('inbox') },
    { t: 'Отправленные', run: () => go('outbox') },
    { t: 'Змейка', run: () => go('snake') },
    { t: 'Мелодия', run: () => go('ringtone') },
  ];

  function openMsg(list, idx) {
    if (!list[idx]) return;
    st.view = { msg: list[idx], scroll: 0 };
    go('msg');
  }

  const S = {
    idle: {
      draw() {
        const d = new Date();
        header('');
        txt(`${pad(d.getHours())}:${pad(d.getMinutes())}`, W / 2, 14, { font: FONT_BIG, align: 'center' });
        txt(`${pad(d.getDate())}.${pad(d.getMonth() + 1)}.${d.getFullYear()}`, W / 2, 33, { align: 'center' });
        softKeys('Меню', '');
      },
      key(k) {
        if (k === 'ok' || k === 'softL' || k === 'up' || k === 'down') return go('menu');
        if (/^\d$/.test(k)) {
          go('compose');
          typeDigit(k);
        }
      },
    },

    menu: {
      enter() { /* индекс сохраняется */ },
      draw() {
        header('Меню');
        drawList(MENU.map((m) => m.t), st.menu);
        softKeys('Выбор', 'Назад');
      },
      key(k) {
        if (listKeys(st.menu, MENU.length, k)) return;
        if (k === 'ok' || k === 'softL') MENU[st.menu.idx].run();
        else if (k === 'softR' || k === 'c') back();
      },
    },

    compose: {
      enter() { mt.key = null; },
      draw(now) {
        const cursor = Math.floor(now / 500) % 2 === 0 ? '_' : '';
        const lang = st.lang === 'ru' ? 'РУС' : 'ENG';
        header(`SMS ${lang} ${st.caps ? 'AB' : 'ab'}`, `${st.draft.length}/${MAX_SMS}`);
        const lines = wrap(st.draft + cursor, 80);
        lines.slice(-4).forEach((l, i) => txt(l, 1, ROW_Y + i * 8));
        softKeys('Отпр.', 'Назад');
      },
      key(k) {
        if (/^\d$/.test(k)) return typeDigit(k);
        mt.key = null;
        if (k === '*') st.lang = st.lang === 'ru' ? 'en' : 'ru';
        else if (k === '#') st.caps = !st.caps;
        else if (k === 'c') st.draft = st.draft.slice(0, -1);
        else if (k === 'softL' || k === 'ok') sendSms();
        else if (k === 'softR') back();
      },
    },

    inbox: {
      enter() { st.inbox.idx = Math.min(st.inbox.idx, Math.max(0, st.inMsgs.length - 1)); },
      draw() {
        header('Входящие', String(st.inMsgs.length));
        if (!st.inMsgs.length) txt('Нет сообщений', W / 2, 20, { align: 'center' });
        else drawList(st.inMsgs.map((m) => `${m.from}: ${m.text}`), st.inbox);
        softKeys(st.inMsgs.length ? 'Открыть' : '', 'Назад');
      },
      key(k) {
        if (listKeys(st.inbox, st.inMsgs.length, k)) return;
        if (k === 'ok' || k === 'softL') openMsg(st.inMsgs, st.inbox.idx);
        else if (k === 'softR' || k === 'c') back();
      },
    },

    outbox: {
      enter() { st.outbox.idx = Math.min(st.outbox.idx, Math.max(0, st.outMsgs.length - 1)); },
      draw() {
        header('Отправленные', String(st.outMsgs.length));
        if (!st.outMsgs.length) txt('Пусто', W / 2, 20, { align: 'center' });
        else drawList(st.outMsgs.map((m) => `${m.time} ${m.text}`), st.outbox);
        softKeys(st.outMsgs.length ? 'Открыть' : '', 'Назад');
      },
      key(k) {
        if (listKeys(st.outbox, st.outMsgs.length, k)) return;
        if (k === 'ok' || k === 'softL') openMsg(st.outMsgs, st.outbox.idx);
        else if (k === 'softR' || k === 'c') back();
      },
    },

    msg: {
      draw() {
        const m = st.view.msg;
        header(m.from, m.time);
        const lines = wrap(m.text, 80);
        lines.slice(st.view.scroll, st.view.scroll + ROWS).forEach((l, i) => txt(l, 1, ROW_Y + i * 8));
        softKeys('Ответ', 'Назад');
      },
      key(k) {
        const lines = wrap(st.view.msg.text, 80);
        const maxScroll = Math.max(0, lines.length - ROWS);
        if (k === 'up') st.view.scroll = Math.max(0, st.view.scroll - 1);
        else if (k === 'down') st.view.scroll = Math.min(maxScroll, st.view.scroll + 1);
        else if (k === 'softL' || k === 'ok') { st.draft = ''; go('compose'); }
        else if (k === 'softR' || k === 'c') back();
      },
    },

    snake: {
      enter() {
        if (snake.status === 'over' || !snake.body.length) snakeReset();
      },
      leave() {
        if (snake.status === 'run') snake.status = 'pause';
      },
      draw() {
        header(`Счёт ${snake.score}`);
        snake.body.forEach((b, i) => {
          const x = b.x * 4;
          const y = SN.top + b.y * 4;
          if (i === 0) rect(x, y, 4, 4);
          else rect(x, y, 3, 3);
        });
        if (snake.food) rect(snake.food.x * 4 + 1, SN.top + snake.food.y * 4 + 1, 2, 2);
        if (snake.status === 'ready') box(['Змейка', 'OK - старт']);
        else if (snake.status === 'pause') box(['Пауза', 'OK - далее']);
        else if (snake.status === 'over') box(['Конец игры', `Счёт: ${snake.score}`, `Рекорд: ${snake.best}`, 'OK - заново']);
      },
      key(k) {
        if (k in DIRS) {
          if (snake.status === 'over') return;
          const [x, y] = DIRS[k];
          if (x === -snake.dir.x && y === -snake.dir.y) return; // разворот на 180° запрещён
          snake.next = { x, y };
          if (snake.status === 'ready' || snake.status === 'pause') snake.status = 'run';
          return;
        }
        if (k === 'ok') {
          if (snake.status === 'over') snakeReset();
          snake.status = snake.status === 'run' ? 'pause' : 'run';
        } else if (k === 'softR' || k === 'c') {
          back();
        }
      },
    },

    ringtone: {
      leave() { ringStop(); },
      draw() {
        const playing = ring.playing;
        const right = playing && ring.cur >= 0 ? `${ring.cur + 1}/${TUNE.length}` : '';
        header('Мелодия', right);

        // Название текущей ноты
        let label = 'Нажмите Играть';
        if (playing) label = ring.cur >= 0 ? TUNE[ring.cur][0] : '...';
        else if (ring.done) label = 'Готово';
        txt(label, W / 2, ROW_Y, { align: 'center' });

        // Осциллограф
        if (playing && ring.analyser) {
          ring.analyser.getByteTimeDomainData(ring.wave);
          ring.analyser.getByteFrequencyData(ring.freq);
        }
        for (let x = 0; x < W; x++) {
          let v = 0;
          if (playing && ring.wave) v = (ring.wave[Math.floor((x * ring.wave.length) / W)] - 128) / 128;
          v = Math.max(-1, Math.min(1, v * 3));
          rect(x, Math.round(18 - v * 6), 1, 1);
        }

        // Спектр: 12 столбиков
        for (let i = 0; i < 12; i++) {
          const val = playing && ring.freq ? ring.freq[1 + i] / 255 : 0;
          const h = Math.max(1, Math.round(val * 12));
          rect(1 + i * 7, 36 - h, 4, h);
        }

        // Прогресс
        let prog = 0;
        if (playing && ring.end > ring.t0) {
          const t = audio().currentTime;
          prog = Math.max(0, Math.min(1, (t - ring.t0) / (ring.end - ring.t0)));
        } else if (ring.done) {
          prog = 1;
        }
        rect(0, 38, Math.round(W * prog), 1);

        softKeys(playing ? 'Стоп' : 'Играть', 'Назад');
      },
      key(k) {
        if (k === 'ok' || k === 'softL') {
          if (ring.playing) ringStop();
          else ringStart();
        } else if (k === 'softR' || k === 'c') {
          back();
        }
      },
    },
  };

  // ---------- Ввод ----------
  function press(k) {
    if (k === 'call') {
      beep();
      notice('Нет сети');
      return;
    }
    beep();
    if (st.sending) {
      if (k === 'end') st.sending = null;
      return;
    }
    if (k === 'end') {
      st.stack = [];
      switchTo('idle');
      return;
    }
    const scr = S[st.screen];
    if (scr && scr.key) scr.key(k);
  }

  const btnFor = (k) => document.querySelector(`[data-key="${k}"]`);

  function flash(k) {
    const b = btnFor(k);
    if (!b) return;
    b.classList.add('down');
    clearTimeout(b._t);
    b._t = setTimeout(() => b.classList.remove('down'), 120);
  }

  // Экранные кнопки: мышь и касание
  document.querySelectorAll('[data-key]').forEach((b) => {
    const k = b.dataset.key;
    b.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      b.classList.add('down');
      press(k);
    });
    const up = () => b.classList.remove('down');
    b.addEventListener('pointerup', up);
    b.addEventListener('pointerleave', up);
    b.addEventListener('pointercancel', up);
  });

  // Клавиатура
  const KEYS = {
    ArrowUp: 'up',
    ArrowDown: 'down',
    ArrowLeft: 'left',
    ArrowRight: 'right',
    Enter: 'ok',
    Backspace: 'c',
    Delete: 'c',
    Escape: 'end',
  };
  const REPEATABLE = ['up', 'down', 'left', 'right', 'c', '2', '4', '6', '8'];

  document.addEventListener('keydown', (e) => {
    let k = null;
    if (/^[0-9*#]$/.test(e.key)) k = e.key;
    else if (KEYS[e.key]) k = KEYS[e.key];
    else {
      const low = e.key.toLowerCase();
      if (low === 'q') k = 'softL';
      else if (low === 'e') k = 'softR';
      else if (low === 'g') k = 'call';
    }
    if (!k) return;
    e.preventDefault();
    if (e.repeat && !REPEATABLE.includes(k)) return;
    flash(k);
    press(k);
  });

  // ---------- Цикл кадров ----------
  function update(now, dt) {
    if (st.sending && now >= st.sending.until) finishSending();
    snakeUpdate(dt);
    ringUpdate();
  }

  let last = performance.now();
  function frame(now) {
    const dt = Math.min(100, now - last);
    last = now;
    update(now, dt);
    clr();
    const scr = S[st.screen];
    if (scr && scr.draw) scr.draw(now);
    if (st.sending) box(['Отправка...']);
    if (st.notice && now < st.notice.until) box([st.notice.text]);
    present();
    requestAnimationFrame(frame);
  }

  switchTo('idle');
  requestAnimationFrame(frame);
})();
