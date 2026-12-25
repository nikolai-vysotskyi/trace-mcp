(function () {
  'use strict';

  /* ================= экран ================= */
  const W = 84,
    H = 48;
  const BG = '#b7c94a';
  const FG = '#16200a';
  const FONT = 'bold 8px "Courier New", Courier, monospace';

  const canvas = document.getElementById('screen');
  const ctx = canvas.getContext('2d');
  ctx.imageSmoothingEnabled = false;

  /* ================= примитивы ================= */
  function clearScreen() {
    ctx.fillStyle = BG;
    ctx.fillRect(0, 0, W, H);
  }

  function fillRect(x, y, w, h, color) {
    ctx.fillStyle = color || FG;
    ctx.fillRect(x, y, w, h);
  }

  function strokeRect(x, y, w, h, color) {
    ctx.fillStyle = color || FG;
    ctx.fillRect(x, y, w, 1);
    ctx.fillRect(x, y + h - 1, w, 1);
    ctx.fillRect(x, y, 1, h);
    ctx.fillRect(x + w - 1, y, 1, h);
  }

  function txt(s, x, y, opts) {
    opts = opts || {};
    s = String(s);
    ctx.font = FONT;
    ctx.textBaseline = 'top';
    ctx.textAlign = 'left';
    const w = ctx.measureText(s).width;
    const align = opts.align || 'left';
    let bx = x;
    if (align === 'center') bx = x - w / 2;
    else if (align === 'right') bx = x - w;
    bx = Math.round(bx);
    if (opts.inv) {
      ctx.fillStyle = FG;
      ctx.fillRect(bx - 1, y - 1, Math.ceil(w) + 2, 10);
      ctx.fillStyle = opts.color || BG;
    } else {
      ctx.fillStyle = opts.color || FG;
    }
    ctx.fillText(s, bx, y);
    return w;
  }

  function titleBar(label, right) {
    fillRect(0, 0, W, 9);
    txt(label, 2, 0, { color: BG });
    if (right) txt(right, W - 2, 0, { color: BG, align: 'right' });
  }

  function box(title, lines) {
    const bw = 78,
      bx = 3;
    const bh = 16 + lines.length * 9;
    const by = Math.max(2, Math.round((H - bh) / 2));
    fillRect(bx, by, bw, bh, BG);
    strokeRect(bx, by, bw, bh, FG);
    txt(title, W / 2, by + 4, { align: 'center' });
    lines.forEach(function (line, i) {
      txt(line, W / 2, by + 15 + i * 9, { align: 'center' });
    });
  }

  function wrapText(text, maxW) {
    ctx.font = FONT;
    const lines = [];
    let line = '';
    for (const ch of text) {
      if (ch === '\n') {
        lines.push(line);
        line = '';
        continue;
      }
      const test = line + ch;
      if (line && ctx.measureText(test).width > maxW) {
        lines.push(line);
        line = ch === ' ' ? '' : ch;
      } else {
        line = test;
      }
    }
    lines.push(line);
    return lines;
  }

  /* ================= состояние ================= */
  const MENU = [
    { id: 'snake', label: 'Змейка' },
    { id: 'sms', label: 'Сообщения' },
    { id: 'ring', label: 'Рингтон' },
    { id: 'about', label: 'О телефоне' },
  ];

  const state = {
    view: 'idle',
    menuIndex: 0,
    snake: null,
    sms: null,
    ring: { playing: false, startPerf: 0, note: '' },
  };

  /* ================= аудио ================= */
  let actx = null;
  let master = null;
  let analyser = null;
  let freqData = null;

  function ensureAudio() {
    if (actx) {
      if (actx.state === 'suspended') actx.resume();
      return actx;
    }
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) return null;
    actx = new AC();
    master = actx.createGain();
    master.gain.value = 0.13;
    analyser = actx.createAnalyser();
    analyser.fftSize = 256;
    analyser.smoothingTimeConstant = 0.72;
    analyser.minDecibels = -90;
    analyser.maxDecibels = -10;
    freqData = new Uint8Array(analyser.frequencyBinCount);
    master.connect(analyser);
    analyser.connect(actx.destination);
    return actx;
  }

  function beep(freq) {
    if (!actx) return;
    const t = actx.currentTime;
    const osc = actx.createOscillator();
    osc.type = 'square';
    osc.frequency.setValueAtTime(freq || 1180, t);
    const g = actx.createGain();
    g.gain.setValueAtTime(0.0001, t);
    g.gain.exponentialRampToValueAtTime(0.09, t + 0.006);
    g.gain.exponentialRampToValueAtTime(0.0001, t + 0.05);
    osc.connect(g);
    g.connect(master);
    osc.start(t);
    osc.stop(t + 0.07);
  }

  /* ---------- ноты и мелодия ---------- */
  const NOTE_NAMES = ['C', 'C#', 'D', 'D#', 'E', 'F', 'F#', 'G', 'G#', 'A', 'A#', 'B'];
  const FREQ = {};
  for (let oct = 1; oct <= 7; oct++) {
    NOTE_NAMES.forEach(function (n, i) {
      FREQ[n + oct] = 440 * Math.pow(2, (12 * (oct - 4) + (i - 9)) / 12);
    });
  }

  // Классическая мелодия Nokia (Gran Vals)
  const TUNE = [
    ['E6', 1],
    ['D6', 1],
    ['F#5', 2],
    ['G#5', 1],
    ['C#6', 1],
    ['B5', 2],
    ['D5', 1],
    ['E5', 1],
    ['B5', 2],
    ['C#6', 1],
    ['E5', 1],
    ['F#5', 2],
  ];
  const UNIT = 0.155;
  const SCHED = [];
  (function () {
    let t = 0;
    for (const item of TUNE) {
      const dur = item[1] * UNIT;
      SCHED.push({ note: item[0], t0: t, dur: dur });
      t += dur;
    }
    SCHED.total = t;
  })();

  let ringNodes = [];

  function stopRing() {
    ringNodes.forEach(function (osc) {
      try {
        osc.stop();
      } catch (e) {}
      try {
        osc.disconnect();
      } catch (e) {}
    });
    ringNodes = [];
    state.ring.playing = false;
    state.ring.note = '';
  }

  function playRing() {
    const a = ensureAudio();
    if (!a) return;
    stopRing();
    const base = a.currentTime + 0.08;
    for (const ev of SCHED) {
      const f = FREQ[ev.note];
      if (!f) continue;
      const s = base + ev.t0;
      const d = ev.dur;
      const osc = a.createOscillator();
      osc.type = 'square';
      osc.frequency.setValueAtTime(f, s);
      const g = a.createGain();
      g.gain.setValueAtTime(0.0001, s);
      g.gain.exponentialRampToValueAtTime(0.55, s + Math.min(0.022, d * 0.22));
      g.gain.setValueAtTime(0.55, s + d * 0.58);
      g.gain.exponentialRampToValueAtTime(0.0001, s + d * 0.97);
      osc.connect(g);
      g.connect(master);
      osc.start(s);
      osc.stop(s + d + 0.03);
      ringNodes.push(osc);
    }
    state.ring.playing = true;
    state.ring.startPerf = performance.now() + 80;
    state.ring.note = SCHED[0].note;
  }

  function updateRing() {
    if (!state.ring.playing) return;
    const elapsed = (performance.now() - state.ring.startPerf) / 1000;
    if (elapsed >= SCHED.total) {
      stopRing();
      return;
    }
    let cur = SCHED[0];
    for (const ev of SCHED) {
      if (elapsed >= ev.t0) cur = ev;
    }
    state.ring.note = cur.note;
  }

  /* ================= змейка ================= */
  const COLS = 21,
    ROWS = 12,
    CELL = 4;

  function newSnake() {
    return {
      body: [
        { x: 6, y: 6 },
        { x: 5, y: 6 },
        { x: 4, y: 6 },
      ],
      dir: { x: 1, y: 0 },
      queue: [],
      food: null,
      score: 0,
      state: 'ready',
      acc: 0,
      stepMs: 200,
    };
  }

  function snakeFood() {
    const s = state.snake;
    const free = [];
    for (let y = 0; y < ROWS; y++) {
      for (let x = 0; x < COLS; x++) {
        if (
          !s.body.some(function (p) {
            return p.x === x && p.y === y;
          })
        ) {
          free.push({ x: x, y: y });
        }
      }
    }
    s.food = free.length ? free[(Math.random() * free.length) | 0] : null;
  }

  function stepSnake() {
    const s = state.snake;
    if (!s || s.state !== 'run') return;
    if (s.queue.length) s.dir = s.queue.shift();

    const head = s.body[0];
    const nx = head.x + s.dir.x;
    const ny = head.y + s.dir.y;

    if (nx < 0 || ny < 0 || nx >= COLS || ny >= ROWS) {
      s.state = 'over';
      return;
    }

    const eating = s.food && nx === s.food.x && ny === s.food.y;
    const body = eating ? s.body : s.body.slice(0, -1);
    if (
      body.some(function (p) {
        return p.x === nx && p.y === ny;
      })
    ) {
      s.state = 'over';
      return;
    }

    s.body.unshift({ x: nx, y: ny });
    if (eating) {
      s.score++;
      s.food = null;
      snakeFood();
      s.stepMs = Math.max(80, 200 - s.score * 6);
    } else {
      s.body.pop();
    }
  }

  /* ================= SMS ================= */
  const MAX_SMS = 160;
  const LAYOUTS = {
    ru: {
      0: ' 0+',
      1: '.,?!1-',
      2: 'абвг',
      3: 'деёжз',
      4: 'ийкл',
      5: 'мноп',
      6: 'рсту',
      7: 'фхцч',
      8: 'шщъы',
      9: 'ьэюя',
      '*': '*',
      '#': '#',
    },
    en: {
      0: ' 0+',
      1: '.,?!1-',
      2: 'abc',
      3: 'def',
      4: 'ghi',
      5: 'jkl',
      6: 'mno',
      7: 'pqrs',
      8: 'tuv',
      9: 'wxyz',
      '*': '*',
      '#': '#',
    },
  };

  function newSms() {
    return {
      text: '',
      layout: 'ru',
      lastKey: null,
      lastTime: 0,
      cycle: 0,
      status: 'edit',
      statusStart: 0,
    };
  }

  function smsKey(k) {
    const sms = state.sms;
    if (!sms || sms.status !== 'edit') return;

    if (k === '#') {
      sms.layout = sms.layout === 'ru' ? 'en' : 'ru';
      sms.lastKey = null;
      return;
    }

    const chars = LAYOUTS[sms.layout][k];
    if (!chars) return;

    const now = performance.now();
    const repeat = sms.lastKey === k && now - sms.lastTime < 900;

    if (repeat && sms.text.length) {
      sms.cycle = (sms.cycle + 1) % chars.length;
      sms.text = sms.text.slice(0, -1) + chars[sms.cycle];
    } else {
      if (sms.text.length >= MAX_SMS) return;
      sms.cycle = 0;
      sms.text += chars[0];
    }

    sms.lastKey = k;
    sms.lastTime = now;
  }

  function smsChar(ch) {
    const sms = state.sms;
    if (!sms || sms.status !== 'edit') return;
    if (sms.text.length >= MAX_SMS) return;
    sms.text += ch;
    sms.lastKey = null;
  }

  /* ================= переходы ================= */
  function openView(view) {
    stopRing();
    state.view = view;
    if (view === 'menu') state.menuIndex = 0;
    if (view === 'snake') {
      state.snake = newSnake();
      snakeFood();
    }
    if (view === 'sms') state.sms = newSms();
    if (view !== 'sms') state.sms = null;
  }

  /* ================= нажатия ================= */
  function press(key) {
    try {
      ensureAudio();
    } catch (e) {}
    beep(key === 'soft-right' ? 640 : 1180);

    switch (state.view) {
      case 'idle':
        if (key === 'up' || key === 'down' || key === 'soft-left' || key === '5') openView('menu');
        break;
      case 'menu':
        menuPress(key);
        break;
      case 'about':
        if (
          key === 'soft-right' ||
          key === 'soft-left' ||
          key === '5' ||
          key === 'up' ||
          key === 'down'
        )
          openView('menu');
        break;
      case 'snake':
        snakePress(key);
        break;
      case 'sms':
        smsPress(key);
        break;
      case 'ring':
        ringPress(key);
        break;
    }
  }

  function menuPress(key) {
    const n = MENU.length;
    if (key === 'up' || key === '2') {
      state.menuIndex = (state.menuIndex - 1 + n) % n;
    } else if (key === 'down' || key === '8') {
      state.menuIndex = (state.menuIndex + 1) % n;
    } else if (key === 'soft-left' || key === '5') {
      const id = MENU[state.menuIndex].id;
      if (id === 'snake' || id === 'sms' || id === 'ring') openView(id);
      else openView('about');
    } else if (key === 'soft-right') {
      openView('idle');
    }
  }

  function snakePress(key) {
    const s = state.snake;
    if (!s) return;

    if (key === 'soft-right') {
      openView('menu');
      return;
    }

    if (key === '5' || key === 'soft-left') {
      if (s.state === 'ready') {
        s.state = 'run';
      } else if (s.state === 'over') {
        state.snake = newSnake();
        snakeFood();
      }
      return;
    }

    const dirs = {
      up: { x: 0, y: -1 },
      2: { x: 0, y: -1 },
      down: { x: 0, y: 1 },
      8: { x: 0, y: 1 },
      left: { x: -1, y: 0 },
      4: { x: -1, y: 0 },
      right: { x: 1, y: 0 },
      6: { x: 1, y: 0 },
    };
    const d = dirs[key];
    if (!d) return;

    if (s.state === 'ready') s.state = 'run';
    if (s.state !== 'run') return;

    const last = s.queue.length ? s.queue[s.queue.length - 1] : s.dir;
    if (d.x === -last.x && d.y === -last.y) return;
    if (d.x === last.x && d.y === last.y) return;
    if (s.queue.length < 2) s.queue.push(d);
  }

  function smsPress(key) {
    const sms = state.sms;
    if (!sms) return;

    if (sms.status !== 'edit') {
      if (key === 'soft-right') {
        openView('idle');
      }
      return;
    }

    if (key === 'soft-left') {
      if (sms.text.trim().length) {
        sms.status = 'sending';
        sms.statusStart = performance.now();
      }
      return;
    }

    if (key === 'soft-right') {
      if (sms.text.length) {
        sms.text = sms.text.slice(0, -1);
        sms.lastKey = null;
      } else {
        openView('menu');
      }
      return;
    }

    if (key.length === 1) smsKey(key);
  }

  function ringPress(key) {
    if (key === 'soft-left' || key === '5') {
      if (state.ring.playing) stopRing();
      else playRing();
    } else if (key === 'soft-right') {
      stopRing();
      openView('menu');
    }
  }

  /* ================= отрисовка ================= */
  function drawSignal(x, y) {
    for (let i = 0; i < 4; i++) {
      const h = 2 + i;
      fillRect(x + i * 3, y + 8 - h, 2, h);
    }
  }

  function drawBattery(x, y) {
    strokeRect(x, y + 2, 9, 5);
    fillRect(x + 9, y + 3, 1, 3);
    fillRect(x + 2, y + 4, 5, 2);
  }

  function renderIdle() {
    clearScreen();
    txt('NOKIA', 2, 1);
    drawSignal(56, 0);
    drawBattery(73, 0);
    fillRect(0, 10, W, 1);

    const d = new Date();
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    ctx.font = 'bold 16px "Courier New", Courier, monospace';
    ctx.textBaseline = 'top';
    ctx.textAlign = 'center';
    ctx.fillStyle = FG;
    ctx.fillText(hh + ':' + mm, W / 2, 16);

    txt('Меню', 2, 39);
  }

  function renderMenu() {
    clearScreen();
    titleBar('Меню');
    for (let i = 0; i < MENU.length; i++) {
      const y = 10 + i * 9;
      if (i === state.menuIndex) txt(MENU[i].label, 4, y, { inv: true });
      else txt(MENU[i].label, 4, y);
    }
  }

  function renderAbout() {
    clearScreen();
    titleBar('О телефоне');
    txt('Nokia 3310', 4, 11);
    txt('Прошивка 5.13', 4, 20);
    txt('Змейка, SMS,', 4, 29);
    txt('рингтон.', 4, 38);
  }

  function renderSnake() {
    clearScreen();
    const s = state.snake;
    if (!s) return;

    if (s.food) {
      const fx = s.food.x * CELL;
      const fy = s.food.y * CELL;
      fillRect(fx + 1, fy, 2, 1);
      fillRect(fx, fy + 1, 4, 2);
      fillRect(fx + 1, fy + 3, 2, 1);
    }

    for (let i = s.body.length - 1; i >= 0; i--) {
      const p = s.body[i];
      fillRect(p.x * CELL, p.y * CELL, CELL, CELL);
    }

    fillRect(W - 16, 0, 16, 9, BG);
    fillRect(W - 16, 9, 16, 1, FG);
    txt(String(s.score), W - 2, 0, { align: 'right' });

    if (s.state === 'ready') {
      box('ЗМЕЙКА', ['5 - ИГРАТЬ']);
    } else if (s.state === 'over') {
      box('ИГРА ОКОНЧЕНА', ['СЧЁТ: ' + s.score, '5 - ЗАНОВО']);
    }
  }

  function renderSms() {
    clearScreen();
    const sms = state.sms;
    if (!sms) return;

    titleBar('SMS ' + (sms.layout === 'ru' ? 'АБВ' : 'ABC'), sms.text.length + '/160');

    const lines = wrapText(sms.text, W - 4);
    const visible = lines.slice(-3);
    visible.forEach(function (line, i) {
      txt(line, 2, 11 + i * 9);
    });

    if (sms.status === 'edit' && Math.floor(performance.now() / 500) % 2 === 0) {
      const last = visible[visible.length - 1] || '';
      ctx.font = FONT;
      const wLast = ctx.measureText(last).width;
      fillRect(Math.round(2 + wLast) + 1, 11 + (visible.length - 1) * 9 + 1, 4, 7);
    }

    fillRect(0, 38, W, 1);
    txt('Отпр', 2, 39);
    txt('Стер', W - 2, 39, { align: 'right' });

    if (sms.status === 'sending') {
      const p = Math.min(1, (performance.now() - sms.statusStart) / 1400);
      fillRect(8, 15, 68, 18, BG);
      strokeRect(8, 15, 68, 18, FG);
      txt('Отправка', W / 2, 17, { align: 'center' });
      fillRect(11, 28, Math.max(1, Math.round(62 * p)), 3, FG);
    } else if (sms.status === 'sent') {
      fillRect(8, 16, 68, 15, BG);
      strokeRect(8, 16, 68, 15, FG);
      txt('Отправлено', W / 2, 19, { align: 'center' });
    }
  }

  function renderRing() {
    clearScreen();
    titleBar('Рингтон', state.ring.playing ? 'ИГРАЕТ' : 'СТОП');

    const bars = 20;
    const bw = 3;
    const gap = 1;
    const x0 = 2;
    const base = 37;

    if (analyser && freqData) {
      analyser.getByteFrequencyData(freqData);
      for (let i = 0; i < bars; i++) {
        const v = freqData[i + 2] / 255;
        const h = Math.max(1, Math.round(v * 26));
        fillRect(x0 + i * (bw + gap), base - h, bw, h);
      }
    }

    fillRect(0, 38, W, 1);
    if (state.ring.playing) {
      txt('Нота ' + state.ring.note, 2, 39);
    } else {
      txt('5 - играть', 2, 39);
    }
  }

  function render() {
    switch (state.view) {
      case 'menu':
        renderMenu();
        break;
      case 'about':
        renderAbout();
        break;
      case 'snake':
        renderSnake();
        break;
      case 'sms':
        renderSms();
        break;
      case 'ring':
        renderRing();
        break;
      default:
        renderIdle();
    }
  }

  /* ================= цикл ================= */
  function update(dt) {
    const now = performance.now();

    if (state.view === 'snake' && state.snake && state.snake.state === 'run') {
      const s = state.snake;
      s.acc += dt;
      while (s.acc >= s.stepMs && s.state === 'run') {
        s.acc -= s.stepMs;
        stepSnake();
      }
    }

    if (state.view === 'ring') updateRing();

    if (state.view === 'sms' && state.sms) {
      const sms = state.sms;
      if (sms.status === 'sending' && now - sms.statusStart > 1400) {
        sms.status = 'sent';
        sms.statusStart = now;
      } else if (sms.status === 'sent' && now - sms.statusStart > 1300) {
        openView('idle');
      }
    }
  }

  let lastTs = 0;
  function frame(ts) {
    if (!lastTs) lastTs = ts;
    const dt = Math.min(60, ts - lastTs);
    lastTs = ts;
    update(dt);
    render();
    requestAnimationFrame(frame);
  }

  /* ================= ввод ================= */
  function keyFromEvent(e) {
    const k = e.key;
    if (k === 'ArrowUp') return 'up';
    if (k === 'ArrowDown') return 'down';
    if (k === 'ArrowLeft') return 'left';
    if (k === 'ArrowRight') return 'right';
    if (k === 'Enter') return 'soft-left';
    if (k === 'Escape' || k === 'Backspace') return 'soft-right';
    if (/^[0-9*#]$/.test(k)) return k;
    return null;
  }

  function flashKey(k) {
    const btn = document.querySelector('button[data-key="' + k + '"]');
    if (!btn) return;
    btn.classList.add('pressed');
    setTimeout(function () {
      btn.classList.remove('pressed');
    }, 110);
  }

  document.addEventListener('keydown', function (e) {
    const k = keyFromEvent(e);
    if (k) {
      e.preventDefault();
      press(k);
      flashKey(k);
      return;
    }
    if (e.key.length === 1 && /[a-zA-Zа-яА-ЯёЁ .,!?-]/.test(e.key) && state.view === 'sms') {
      e.preventDefault();
      try {
        ensureAudio();
      } catch (err) {}
      smsChar(e.key);
    }
  });

  document.querySelectorAll('button[data-key]').forEach(function (btn) {
    btn.addEventListener('click', function (e) {
      e.preventDefault();
      press(btn.dataset.key);
    });
  });

  /* ================= старт ================= */
  requestAnimationFrame(frame);
})();
