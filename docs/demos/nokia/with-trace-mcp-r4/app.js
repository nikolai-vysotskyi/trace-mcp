(function () {
  'use strict';

  /* ================= Экран ================= */
  const W = 84;
  const H = 48;
  const LCD_BG = '#a4bd5e';
  const LCD_INK = '#1d2b12';

  const canvas = document.getElementById('screen');
  const ctx = canvas.getContext('2d');
  canvas.width = W;
  canvas.height = H;

  /* ================= Шрифт 5x7 ================= */
  const FONT_SRC = {
    ' ': '00000 00000 00000 00000 00000 00000 00000',
    'A': '01110 10001 10001 11111 10001 10001 10001',
    'B': '11110 10001 10001 11110 10001 10001 11110',
    'C': '01110 10001 10000 10000 10000 10001 01110',
    'D': '11110 10001 10001 10001 10001 10001 11110',
    'E': '11111 10000 10000 11110 10000 10000 11111',
    'F': '11111 10000 10000 11110 10000 10000 10000',
    'G': '01110 10001 10000 10111 10001 10001 01110',
    'H': '10001 10001 10001 11111 10001 10001 10001',
    'I': '01110 00100 00100 00100 00100 00100 01110',
    'J': '00111 00010 00010 00010 00010 10010 01100',
    'K': '10001 10010 10100 11000 10100 10010 10001',
    'L': '10000 10000 10000 10000 10000 10000 11111',
    'M': '10001 11011 10101 10101 10001 10001 10001',
    'N': '10001 11001 10101 10011 10001 10001 10001',
    'O': '01110 10001 10001 10001 10001 10001 01110',
    'P': '11110 10001 10001 11110 10000 10000 10000',
    'Q': '01110 10001 10001 10001 10101 10010 01101',
    'R': '11110 10001 10001 11110 10100 10010 10001',
    'S': '01111 10000 10000 01110 00001 00001 11110',
    'T': '11111 00100 00100 00100 00100 00100 00100',
    'U': '10001 10001 10001 10001 10001 10001 01110',
    'V': '10001 10001 10001 10001 10001 01010 00100',
    'W': '10001 10001 10001 10101 10101 11011 10001',
    'X': '10001 10001 01010 00100 01010 10001 10001',
    'Y': '10001 10001 01010 00100 00100 00100 00100',
    'Z': '11111 00001 00010 00100 01000 10000 11111',
    '0': '01110 10001 10011 10101 11001 10001 01110',
    '1': '00100 01100 00100 00100 00100 00100 01110',
    '2': '01110 10001 00001 00010 00100 01000 11111',
    '3': '11110 00001 00001 01110 00001 00001 11110',
    '4': '00010 00110 01010 10010 11111 00010 00010',
    '5': '11111 10000 11110 00001 00001 10001 01110',
    '6': '00110 01000 10000 11110 10001 10001 01110',
    '7': '11111 00001 00010 00100 01000 01000 01000',
    '8': '01110 10001 10001 01110 10001 10001 01110',
    '9': '01110 10001 10001 01111 00001 00010 01100',
    '.': '00000 00000 00000 00000 00000 01100 01100',
    ',': '00000 00000 00000 00000 01100 01100 11000',
    '!': '00100 00100 00100 00100 00100 00000 00100',
    '?': '01110 10001 00001 00010 00100 00000 00100',
    '-': '00000 00000 00000 11111 00000 00000 00000',
    ':': '00000 00100 00000 00000 00000 00100 00000',
    '/': '00001 00010 00010 00100 01000 01000 10000',
    '(': '00010 00100 01000 01000 01000 00100 00010',
    ')': '01000 00100 00010 00010 00010 00100 01000',
    '+': '00000 00100 00100 11111 00100 00100 00000',
    '*': '00000 10101 01110 11111 01110 10101 00000',
    '#': '01010 01010 11111 01010 11111 01010 01010',
    '>': '10000 01000 00100 00010 00100 01000 10000',
    '<': '00001 00010 00100 01000 00100 00010 00001',
    '=': '00000 00000 11111 00000 11111 00000 00000',
    "'": '00100 00100 00000 00000 00000 00000 00000'
  };

  const FONT = {};
  Object.keys(FONT_SRC).forEach(function (ch) {
    FONT[ch] = FONT_SRC[ch].split(' ').map(function (row) { return parseInt(row, 2); });
  });

  /* ================= Примитивы отрисовки ================= */
  function clearScreen() {
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(0, 0, W, H);
  }

  function fill(x, y, w, h, color) {
    ctx.fillStyle = color || LCD_INK;
    ctx.fillRect(x, y, w, h);
  }

  function drawText(text, x, y, color) {
    ctx.fillStyle = color || LCD_INK;
    const str = String(text).toUpperCase();
    for (let i = 0; i < str.length; i++) {
      const g = FONT[str[i]];
      if (!g) continue;
      for (let r = 0; r < 7; r++) {
        const bits = g[r];
        if (!bits) continue;
        for (let c = 0; c < 5; c++) {
          if (bits & (1 << (4 - c))) ctx.fillRect(x + i * 6 + c, y + r, 1, 1);
        }
      }
    }
  }

  function centerText(text, y, color) {
    drawText(text, Math.round((W - (text.length * 6 - 1)) / 2), y, color);
  }

  function titleBar(text, rightText) {
    fill(0, 0, W, 9, LCD_INK);
    drawText(text, 2, 1, LCD_BG);
    if (rightText) drawText(rightText, W - rightText.length * 6 - 1, 1, LCD_BG);
  }

  function hints(left, right) {
    if (left) drawText(left, 1, 40);
    if (right) drawText(right, W - right.length * 6 - 1, 40);
  }

  function drawBox(x, y, w, h) {
    fill(x, y, w, h, LCD_BG);
    ctx.fillStyle = LCD_INK;
    ctx.fillRect(x, y, w, 1);
    ctx.fillRect(x, y + h - 1, w, 1);
    ctx.fillRect(x, y, 1, h);
    ctx.fillRect(x + w - 1, y, 1, h);
  }

  /* ================= Состояние ================= */
  const MENU = [
    { id: 'snake', label: 'Snake' },
    { id: 'sms', label: 'Messages' },
    { id: 'ring', label: 'Ringtone' },
    { id: 'about', label: 'About' }
  ];

  const S = {
    mode: 'boot',
    bootStart: performance.now(),
    menuIndex: 0,
    game: null,
    sms: {
      text: '', tapKey: null, tapIdx: 0, tapTime: 0,
      sendState: 'idle', sendStart: 0, confirmClear: false
    },
    ring: {
      playing: false, unsupported: false, ac: null, master: null,
      analyser: null, data: null, oscs: [], events: [],
      nextLoopT: 0, levels: new Array(10).fill(0), noteName: '--'
    }
  };

  /* ================= Рингтон Nokia Tune ================= */
  const NOTE_FREQ = {
    'A4': 440.00, 'B4': 493.88, 'C#5': 554.37, 'D5': 587.33,
    'E5': 659.25, 'F#5': 739.99, 'G#5': 830.61
  };
  const EIGHTH = 0.17;
  const TUNE_RAW = [
    ['E5', 1], ['D5', 1], ['F#5', 2],
    ['G#5', 1], ['C#5', 1], ['B4', 2],
    ['D5', 1], ['E5', 1], ['B4', 2],
    ['C#5', 1], ['E5', 1], ['A4', 2]
  ];
  const TUNE_SEQ = TUNE_RAW.map(function (item) {
    return { name: item[0], freq: NOTE_FREQ[item[0]], dur: item[1] * EIGHTH };
  });

  function playNote(ac, dest, time, freq, dur) {
    const osc = ac.createOscillator();
    const gain = ac.createGain();
    osc.type = 'square';
    osc.frequency.setValueAtTime(freq, time);
    const peak = 0.12;
    const end = time + dur * 0.92;
    gain.gain.setValueAtTime(0.0001, time);
    gain.gain.exponentialRampToValueAtTime(peak, time + 0.015);
    gain.gain.setValueAtTime(peak, Math.max(time + 0.02, end - 0.03));
    gain.gain.exponentialRampToValueAtTime(0.0001, end);
    osc.connect(gain);
    gain.connect(dest);
    osc.start(time);
    osc.stop(end + 0.02);
    return osc;
  }

  function startTune() {
    const R = S.ring;
    if (R.playing) return;
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) { R.unsupported = true; return; }
    R.unsupported = false;
    const ac = new AC();
    if (ac.state === 'suspended') ac.resume();
    const master = ac.createGain();
    master.gain.value = 1;
    const analyser = ac.createAnalyser();
    analyser.fftSize = 128;
    analyser.smoothingTimeConstant = 0.5;
    master.connect(analyser);
    analyser.connect(ac.destination);
    R.ac = ac;
    R.master = master;
    R.analyser = analyser;
    R.data = new Uint8Array(analyser.fftSize);
    R.playing = true;
    R.oscs = [];
    R.events = [];
    R.levels = new Array(10).fill(0);
    R.noteName = '--';
    R.nextLoopT = ac.currentTime + 0.1;
  }

  function stopTune() {
    const R = S.ring;
    if (!R.playing && !R.ac) return;
    R.playing = false;
    R.oscs.forEach(function (o) { try { o.stop(); } catch (e) { /* уже остановлен */ } });
    R.oscs = [];
    if (R.master) { try { R.master.disconnect(); } catch (e) { /* ignore */ } }
    R.master = null;
    R.analyser = null;
    R.data = null;
    if (R.ac) { try { R.ac.close(); } catch (e) { /* ignore */ } R.ac = null; }
    R.events = [];
    R.levels = new Array(10).fill(0);
    R.noteName = '--';
  }

  function scheduleLoop() {
    const R = S.ring;
    if (!R.ac || !R.playing) return;
    let t = R.nextLoopT;
    if (t < R.ac.currentTime + 0.05) t = R.ac.currentTime + 0.05;
    for (let i = 0; i < TUNE_SEQ.length; i++) {
      const n = TUNE_SEQ[i];
      R.oscs.push(playNote(R.ac, R.master, t, n.freq, n.dur));
      R.events.push({ t: t, dur: n.dur, name: n.name, freq: n.freq });
      t += n.dur;
    }
    R.nextLoopT = t;
    if (R.oscs.length > 80) R.oscs = R.oscs.slice(-40);
  }

  function updateRing() {
    const R = S.ring;
    if (!R.playing || !R.ac) return;
    const ct = R.ac.currentTime;
    let guard = 0;
    while (R.nextLoopT - ct < 0.8 && guard < 4) { scheduleLoop(); guard++; }
    R.events = R.events.filter(function (e) { return e.t + e.dur > ct - 0.4; });

    R.analyser.getByteTimeDomainData(R.data);
    let sum = 0;
    for (let i = 0; i < R.data.length; i++) {
      const v = (R.data[i] - 128) / 128;
      sum += v * v;
    }
    const rms = Math.sqrt(sum / R.data.length);
    const amp = Math.min(1, rms * 5);

    let cur = null;
    for (let i = 0; i < R.events.length; i++) {
      const e = R.events[i];
      if (ct >= e.t && ct < e.t + e.dur) { cur = e; break; }
    }
    let activeIdx = -1;
    let env = 0;
    if (cur) {
      R.noteName = cur.name;
      activeIdx = Math.max(0, Math.min(9, Math.round((cur.freq - 420) / 46)));
      const prog = Math.min(1, (ct - cur.t) / cur.dur);
      env = Math.exp(-2.2 * prog);
    }
    for (let i = 0; i < 10; i++) {
      let target;
      if (i === activeIdx) target = 0.45 + 0.55 * env;
      else if (activeIdx >= 0 && Math.abs(i - activeIdx) === 1) target = 0.2 + 0.25 * env;
      else target = 0.06 + 0.1 * Math.abs(Math.sin(ct * 5 + i * 1.9));
      target *= (0.25 + 0.75 * amp);
      const k = i === activeIdx ? 0.55 : 0.22;
      R.levels[i] += (target - R.levels[i]) * k;
    }
  }

  /* ================= Змейка ================= */
  const CELL = 3;
  const COLS = 26;
  const ROWS = 13;
  const OX = 3;
  const OY = 8;
  let snakeBest = 0;

  function randomFood(occupied) {
    for (let tries = 0; tries < 600; tries++) {
      const p = { x: Math.floor(Math.random() * COLS), y: Math.floor(Math.random() * ROWS) };
      let busy = false;
      for (let i = 0; i < occupied.length; i++) {
        if (occupied[i].x === p.x && occupied[i].y === p.y) { busy = true; break; }
      }
      if (!busy) return p;
    }
    return { x: 0, y: 0 };
  }

  function initGame() {
    const body = [{ x: 6, y: 6 }, { x: 5, y: 6 }, { x: 4, y: 6 }];
    S.game = {
      state: 'ready',
      snake: body.map(function (c) { return { x: c.x, y: c.y }; }),
      dir: { x: 1, y: 0 },
      queue: [],
      food: randomFood(body),
      score: 0,
      tickMs: 180,
      acc: 0
    };
  }

  function restartGame() {
    initGame();
    S.game.state = 'running';
    S.game.acc = 0;
  }

  function gameOver() {
    const g = S.game;
    g.state = 'over';
    if (g.score > snakeBest) snakeBest = g.score;
  }

  function stepGame() {
    const g = S.game;
    if (g.queue.length) {
      const nd = g.queue.shift();
      if (nd.x !== -g.dir.x || nd.y !== -g.dir.y) g.dir = nd;
    }
    const head = g.snake[0];
    const nh = { x: head.x + g.dir.x, y: head.y + g.dir.y };
    if (nh.x < 0 || nh.y < 0 || nh.x >= COLS || nh.y >= ROWS) { gameOver(); return; }
    const eat = (nh.x === g.food.x && nh.y === g.food.y);
    const limit = eat ? g.snake.length : g.snake.length - 1;
    for (let i = 0; i < limit; i++) {
      if (g.snake[i].x === nh.x && g.snake[i].y === nh.y) { gameOver(); return; }
    }
    g.snake.unshift(nh);
    if (eat) {
      g.score += 10;
      g.tickMs = Math.max(75, 180 - Math.floor(g.score / 10) * 8);
      g.food = randomFood(g.snake);
    } else {
      g.snake.pop();
    }
  }

  function updateGame(dt) {
    const g = S.game;
    if (!g || g.state !== 'running') return;
    g.acc += dt;
    let guard = 0;
    while (g.acc >= g.tickMs && guard < 5) {
      g.acc -= g.tickMs;
      stepGame();
      guard++;
      if (g.state !== 'running') break;
    }
    if (g.state !== 'running') g.acc = 0;
  }

  function turn(dx, dy) {
    const g = S.game;
    if (!g) return;
    if (g.state === 'paused' || g.state === 'over') return;
    if (g.state === 'ready') { g.state = 'running'; g.acc = 0; }
    const last = g.queue.length ? g.queue[g.queue.length - 1] : g.dir;
    if (last.x === dx && last.y === dy) return;
    if (last.x === -dx && last.y === -dy) return;
    if (g.queue.length < 2) g.queue.push({ x: dx, y: dy });
  }

  /* ================= SMS ================= */
  const KEY_LETTERS = {
    '1': '.,?!-',
    '2': 'ABC',
    '3': 'DEF',
    '4': 'GHI',
    '5': 'JKL',
    '6': 'MNO',
    '7': 'PQRS',
    '8': 'TUV',
    '9': 'WXYZ'
  };

  function smsTypeChar(ch) {
    const sms = S.sms;
    if (sms.sendState !== 'idle' || sms.confirmClear) return;
    if (sms.text.length >= 160) return;
    sms.text += ch;
    sms.tapKey = null;
  }

  function smsKeypad(key) {
    const sms = S.sms;
    if (sms.sendState !== 'idle' || sms.confirmClear) return;
    if (sms.text.length >= 160) return;
    if (key === '0') {
      sms.text += ' ';
      sms.tapKey = null;
      return;
    }
    const letters = KEY_LETTERS[key];
    if (!letters) return;
    const now = performance.now();
    if (sms.tapKey === key && now - sms.tapTime < 1000 && sms.text.length > 0) {
      sms.tapIdx = (sms.tapIdx + 1) % letters.length;
      sms.text = sms.text.slice(0, -1) + letters[sms.tapIdx];
    } else {
      sms.tapIdx = 0;
      sms.text += letters[0];
    }
    sms.tapKey = key;
    sms.tapTime = now;
  }

  function smsDelete() {
    const sms = S.sms;
    if (sms.sendState !== 'idle' || sms.confirmClear) return;
    sms.text = sms.text.slice(0, -1);
    sms.tapKey = null;
  }

  function smsSend() {
    const sms = S.sms;
    if (sms.sendState !== 'idle' || sms.confirmClear) return;
    if (sms.text.trim().length === 0) return;
    sms.sendState = 'sending';
    sms.sendStart = performance.now();
    sms.tapKey = null;
  }

  function wrapText(text, cols) {
    const out = [];
    let i = 0;
    while (i + cols <= text.length) {
      out.push(text.slice(i, i + cols));
      i += cols;
    }
    out.push(text.slice(i));
    return out;
  }

  /* ================= Навигация ================= */
  function openApp(id) {
    if (id !== 'ring') stopTune();
    if (id === 'snake') {
      S.mode = 'snake';
      initGame();
    } else if (id === 'sms') {
      S.mode = 'sms';
      S.sms.confirmClear = false;
      if (S.sms.sendState === 'sent') S.sms.sendState = 'idle';
    } else if (id === 'ring') {
      S.mode = 'ring';
      if (!S.ring.playing) startTune();
    } else if (id === 'about') {
      S.mode = 'about';
    } else if (id === 'menu') {
      S.mode = 'menu';
    } else {
      S.mode = 'idle';
    }
  }

  function handleSnakeKey(key) {
    const g = S.game;
    if (!g) return;
    switch (key) {
      case 'up': case '2': turn(0, -1); break;
      case 'down': case '8': turn(0, 1); break;
      case 'left': case '4': turn(-1, 0); break;
      case 'right': case '6': turn(1, 0); break;
      case '5':
      case 'softleft':
        if (g.state === 'ready') { g.state = 'running'; g.acc = 0; }
        else if (g.state === 'running') g.state = 'paused';
        else if (g.state === 'paused') { g.state = 'running'; g.acc = 0; }
        else if (g.state === 'over') restartGame();
        break;
      case 'softright':
        S.mode = 'menu';
        break;
      default:
        break;
    }
  }

  function handleSmsKey(key) {
    const sms = S.sms;
    if (sms.sendState === 'sending') return;
    if (sms.sendState === 'sent') {
      if (key === 'softleft' || key === 'softright' || key === 'up' || key === 'down') {
        sms.sendState = 'idle';
        S.mode = 'menu';
      }
      return;
    }
    if (sms.confirmClear) {
      if (key === 'softleft') {
        sms.text = '';
        sms.tapKey = null;
        sms.confirmClear = false;
      } else if (key === 'softright') {
        sms.confirmClear = false;
      }
      return;
    }
    switch (key) {
      case 'softleft': smsSend(); break;
      case 'softright': S.mode = 'menu'; break;
      case '*': smsDelete(); break;
      case '#':
        if (sms.text.length > 0) sms.confirmClear = true;
        break;
      case '0': case '1': case '2': case '3': case '4':
      case '5': case '6': case '7': case '8': case '9':
        smsKeypad(key);
        break;
      default:
        break;
    }
  }

  function pressKey(key) {
    switch (S.mode) {
      case 'idle':
        if (key === 'softleft' || key === 'up' || key === 'down') S.mode = 'menu';
        else if (key === 'softright') openApp('ring');
        break;
      case 'menu':
        if (key === 'up') S.menuIndex = (S.menuIndex + MENU.length - 1) % MENU.length;
        else if (key === 'down') S.menuIndex = (S.menuIndex + 1) % MENU.length;
        else if (key === 'softleft') openApp(MENU[S.menuIndex].id);
        else if (key === 'softright') S.mode = 'idle';
        break;
      case 'about':
        if (key === 'softleft' || key === 'softright' || key === 'up' || key === 'down') S.mode = 'menu';
        break;
      case 'snake':
        handleSnakeKey(key);
        break;
      case 'sms':
        handleSmsKey(key);
        break;
      case 'ring':
        if (key === 'softleft') {
          if (S.ring.playing) stopTune(); else startTune();
        } else if (key === 'softright') {
          stopTune();
          S.mode = 'menu';
        }
        break;
      default:
        break;
    }
  }

  /* ================= Отрисовка экранов ================= */
  function drawBoot() {
    clearScreen();
    centerText('NOKIA', 14);
    fill(25, 25, 34, 1, LCD_INK);
    centerText('3310', 30);
  }

  function drawIdle() {
    clearScreen();
    const d = new Date();
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    const dd = String(d.getDate()).padStart(2, '0');
    const mo = String(d.getMonth() + 1).padStart(2, '0');
    const yy = String(d.getFullYear());

    fill(0, 0, W, 9, LCD_INK);
    drawText('NOKIA', 2, 1, LCD_BG);
    const heights = [2, 4, 6, 7];
    for (let i = 0; i < 4; i++) {
      fill(70 + i * 3, 8 - heights[i], 2, heights[i], LCD_BG);
    }
    centerText(hh + ':' + mm, 16);
    centerText(dd + '.' + mo + '.' + yy, 28);
    hints('Menu', 'Tune');
  }

  function drawMenu() {
    clearScreen();
    titleBar('MENU');
    const VISIBLE = 3;
    let start = S.menuIndex - 1;
    start = Math.max(0, Math.min(start, MENU.length - VISIBLE));
    for (let i = 0; i < VISIBLE; i++) {
      const idx = start + i;
      if (idx >= MENU.length) break;
      const y = 11 + i * 8;
      if (idx === S.menuIndex) {
        fill(0, y - 1, W, 9, LCD_INK);
        drawText('>', 2, y, LCD_BG);
        drawText(MENU[idx].label, 10, y, LCD_BG);
      } else {
        drawText(MENU[idx].label, 10, y);
      }
    }
    if (start > 0) {
      fill(74, 2, 1, 1, LCD_BG);
      fill(73, 3, 3, 1, LCD_BG);
      fill(72, 4, 5, 1, LCD_BG);
    }
    if (start + VISIBLE < MENU.length) {
      fill(78, 4, 5, 1, LCD_BG);
      fill(79, 5, 3, 1, LCD_BG);
      fill(80, 6, 1, 1, LCD_BG);
    }
    hints('OK', 'Back');
  }

  function drawAbout() {
    clearScreen();
    titleBar('ABOUT');
    drawText('NOKIA 3310', 1, 11);
    drawText('SNAKE + SMS', 1, 19);
    drawText('RINGTONE DEMO', 1, 27);
    hints('Back', '');
  }

  function drawGame() {
    const g = S.game;
    if (!g) return;
    clearScreen();
    drawText('SCORE ' + g.score, 1, 0);

    fill(2, 7, 80, 1, LCD_INK);
    fill(2, 47, 80, 1, LCD_INK);
    fill(2, 7, 1, 41, LCD_INK);
    fill(81, 7, 1, 41, LCD_INK);

    const fx = OX + g.food.x * CELL;
    const fy = OY + g.food.y * CELL;
    fill(fx + 1, fy, 1, 1);
    fill(fx, fy + 1, 1, 1);
    fill(fx + 1, fy + 1, 1, 1);
    fill(fx + 2, fy + 1, 1, 1);
    fill(fx + 1, fy + 2, 1, 1);

    for (let i = g.snake.length - 1; i >= 0; i--) {
      const c = g.snake[i];
      fill(OX + c.x * CELL, OY + c.y * CELL, CELL, CELL);
    }

    if (g.state !== 'running') {
      drawBox(9, 11, 66, 28);
      if (g.state === 'ready') {
        centerText('SNAKE', 16);
        centerText('PRESS OK', 26);
      } else if (g.state === 'paused') {
        centerText('PAUSED', 16);
        centerText('SCORE ' + g.score, 26);
      } else {
        centerText('GAME OVER', 16);
        centerText('SCORE ' + g.score, 26);
      }
    }

    let left = 'Start';
    if (g.state === 'running') left = 'Pause';
    else if (g.state === 'paused') left = 'Resume';
    else if (g.state === 'over') left = 'Again';
    hints(left, 'Exit');
  }

  function drawSms(now) {
    const sms = S.sms;
    clearScreen();
    titleBar('SMS', sms.text.length + '/160');

    if (sms.sendState === 'sending') {
      centerText('SENDING', 18);
      const dots = 1 + (Math.floor((now - sms.sendStart) / 300) % 3);
      centerText('.'.repeat(dots), 28);
      return;
    }

    if (sms.sendState === 'sent') {
      centerText('MESSAGE SENT', 16);
      hints('OK', '');
      return;
    }

    if (sms.confirmClear) {
      drawBox(6, 12, 72, 26);
      centerText('ERASE TEXT?', 18);
      hints('OK', 'Cancel');
      return;
    }

    const lines = wrapText(sms.text, 14);
    const visible = lines.slice(-3);
    for (let i = 0; i < visible.length; i++) {
      drawText(visible[i], 1, 11 + i * 8);
    }
    const last = visible[visible.length - 1];
    const cx = 1 + last.length * 6;
    const cy = 11 + (visible.length - 1) * 8 + 6;
    if (Math.floor(now / 530) % 2 === 0) fill(cx, cy, 4, 1, LCD_INK);
    hints('Send', 'Back');
  }

  function drawRing() {
    const R = S.ring;
    clearScreen();
    titleBar('RINGTONE', R.playing ? 'ON' : 'OFF');
    if (!R.playing) {
      centerText(R.unsupported ? 'NO AUDIO' : 'STOPPED', 20);
      hints('Play', 'Exit');
      return;
    }
    drawText('NOTE ' + R.noteName, 2, 10);
    fill(0, 37, W, 1, LCD_INK);
    for (let i = 0; i < 10; i++) {
      const h = Math.max(1, Math.round(R.levels[i] * 20));
      fill(3 + i * 8, 37 - h, 5, h, LCD_INK);
    }
    hints('Stop', 'Exit');
  }

  /* ================= Цикл ================= */
  function update(dt, now) {
    if (S.mode === 'boot' && now - S.bootStart > 1500) S.mode = 'idle';
    if (S.mode === 'snake') updateGame(dt);
    const sms = S.sms;
    if (sms.sendState === 'sending' && now - sms.sendStart > 1500) {
      sms.sendState = 'sent';
      sms.text = '';
      sms.tapKey = null;
    }
    if (S.mode === 'ring') updateRing();
  }

  function render(now) {
    switch (S.mode) {
      case 'boot': drawBoot(); break;
      case 'idle': drawIdle(); break;
      case 'menu': drawMenu(); break;
      case 'about': drawAbout(); break;
      case 'snake': drawGame(); break;
      case 'sms': drawSms(now); break;
      case 'ring': drawRing(); break;
      default: clearScreen();
    }
  }

  /* ================= Кнопки и клавиатура ================= */
  const keyButtons = new Map();

  function flash(btn) {
    btn.classList.add('is-pressed');
    clearTimeout(btn._flashTimer);
    btn._flashTimer = setTimeout(function () { btn.classList.remove('is-pressed'); }, 110);
  }

  function flashKey(key) {
    const list = keyButtons.get(key);
    if (list) list.forEach(flash);
  }

  document.querySelectorAll('[data-key]').forEach(function (btn) {
    const k = btn.dataset.key;
    if (!keyButtons.has(k)) keyButtons.set(k, []);
    keyButtons.get(k).push(btn);
    btn.addEventListener('click', function (ev) {
      pressKey(k);
      flash(btn);
      if (ev.detail > 0) btn.blur();
    });
  });

  document.querySelectorAll('[data-app]').forEach(function (btn) {
    btn.addEventListener('click', function (ev) {
      openApp(btn.dataset.app);
      if (ev.detail > 0) btn.blur();
    });
  });

  document.addEventListener('keydown', function (ev) {
    if (ev.ctrlKey || ev.metaKey || ev.altKey) return;
    const ae = document.activeElement;
    const k = ev.key;
    if (ae && ae.tagName === 'BUTTON' && (k === 'Enter' || k === ' ')) return;

    let handled = true;
    const smsTyping = S.mode === 'sms' && S.sms.sendState === 'idle' && !S.sms.confirmClear;

    if (k === 'Enter') { flashKey('softleft'); pressKey('softleft'); }
    else if (k === 'Escape') { flashKey('softright'); pressKey('softright'); }
    else if (k === 'ArrowUp') { flashKey('up'); pressKey('up'); }
    else if (k === 'ArrowDown') { flashKey('down'); pressKey('down'); }
    else if (k === 'ArrowLeft') { flashKey('left'); pressKey('left'); }
    else if (k === 'ArrowRight') { flashKey('right'); pressKey('right'); }
    else if (k === 'Backspace') {
      if (smsTyping) { smsDelete(); flashKey('*'); }
      else { flashKey('softright'); pressKey('softright'); }
    }
    else if (k === ' ') {
      if (smsTyping) { smsTypeChar(' '); flashKey('0'); }
      else handled = false;
    }
    else if (/^[0-9]$/.test(k)) {
      if (smsTyping) { smsTypeChar(k); flashKey(k); }
      else { flashKey(k); pressKey(k); }
    }
    else if (k === '*') { flashKey('*'); pressKey('*'); }
    else if (k === '#') { flashKey('#'); pressKey('#'); }
    else if (/^[a-zA-Z]$/.test(k)) {
      if (smsTyping) smsTypeChar(k.toUpperCase());
      else handled = false;
    }
    else handled = false;

    if (handled) ev.preventDefault();
  });

  /* ================= Старт ================= */
  let lastT = performance.now();
  function frame(now) {
    const dt = Math.min(80, now - lastT);
    lastT = now;
    update(dt, now);
    render(now);
    requestAnimationFrame(frame);
  }
  requestAnimationFrame(frame);
})();
