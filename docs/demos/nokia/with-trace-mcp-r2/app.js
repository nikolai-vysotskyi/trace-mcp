/* Nokia 3310 — пиксельный экран, Змейка, SMS, визуализатор рингтона */
(function () {
  'use strict';

  /* ================= LCD ================= */
  const W = 84,
    H = 48;
  const BG = '#b7c98b';
  const INK = '#1f260f';

  const canvas = document.getElementById('lcd');
  const ctx = canvas.getContext('2d');
  canvas.width = W;
  canvas.height = H;
  ctx.imageSmoothingEnabled = false;

  /* ================= 5x7 pixel font ================= */
  const FONT = {
    ' ': '00000 00000 00000 00000 00000 00000 00000',
    A: '01110 10001 10001 11111 10001 10001 10001',
    B: '11110 10001 10001 11110 10001 10001 11110',
    C: '01110 10001 10000 10000 10000 10001 01110',
    D: '11110 10001 10001 10001 10001 10001 11110',
    E: '11111 10000 10000 11110 10000 10000 11111',
    F: '11111 10000 10000 11110 10000 10000 10000',
    G: '01110 10001 10000 10111 10001 10001 01110',
    H: '10001 10001 10001 11111 10001 10001 10001',
    I: '01110 00100 00100 00100 00100 00100 01110',
    J: '00111 00010 00010 00010 00010 10010 01100',
    K: '10001 10010 10100 11000 10100 10010 10001',
    L: '10000 10000 10000 10000 10000 10000 11111',
    M: '10001 11011 10101 10101 10001 10001 10001',
    N: '10001 11001 10101 10011 10001 10001 10001',
    O: '01110 10001 10001 10001 10001 10001 01110',
    P: '11110 10001 10001 11110 10000 10000 10000',
    Q: '01110 10001 10001 10001 10101 10011 01101',
    R: '11110 10001 10001 11110 10100 10010 10001',
    S: '01111 10000 10000 01110 00001 00001 11110',
    T: '11111 00100 00100 00100 00100 00100 00100',
    U: '10001 10001 10001 10001 10001 10001 01110',
    V: '10001 10001 10001 10001 10001 01010 00100',
    W: '10001 10001 10001 10101 10101 11011 10001',
    X: '10001 10001 01010 00100 01010 10001 10001',
    Y: '10001 10001 01010 00100 00100 00100 00100',
    Z: '11111 00001 00010 00100 01000 10000 11111',
    0: '01110 10001 10011 10101 11001 10001 01110',
    1: '00100 01100 00100 00100 00100 00100 01110',
    2: '01110 10001 00001 00010 00100 01000 11111',
    3: '11111 00010 00100 00010 00001 10001 01110',
    4: '00010 00110 01010 10010 11111 00010 00010',
    5: '11111 10000 11110 00001 00001 10001 01110',
    6: '00110 01000 10000 11110 10001 10001 01110',
    7: '11111 00001 00010 00100 01000 01000 01000',
    8: '01110 10001 10001 01110 10001 10001 01110',
    9: '01110 10001 10001 01111 00001 00010 01100',
    '.': '00000 00000 00000 00000 00000 01100 01100',
    ',': '00000 00000 00000 00000 00000 00110 01100',
    '!': '00100 00100 00100 00100 00100 00000 00100',
    '?': '01110 10001 00001 00010 00100 00000 00100',
    '-': '00000 00000 00000 11111 00000 00000 00000',
    ':': '00000 00100 00100 00000 00100 00100 00000',
    '/': '00001 00001 00010 00100 01000 10000 10000',
    '+': '00000 00100 00100 11111 00100 00100 00000',
    '*': '00000 10101 01110 11111 01110 10101 00000',
    '(': '00010 00100 01000 01000 01000 00100 00010',
    ')': '01000 00100 00010 00010 00010 00100 01000',
    '@': '01110 10001 10111 10101 10111 10000 01110',
    '=': '00000 00000 11111 00000 11111 00000 00000',
    '#': '01010 01010 11111 01010 11111 01010 01010',
  };

  /* ================= drawing helpers ================= */
  function fillRect(x, y, w, h, color) {
    ctx.fillStyle = color || INK;
    ctx.fillRect(Math.round(x), Math.round(y), Math.round(w), Math.round(h));
  }

  function clear() {
    ctx.fillStyle = BG;
    ctx.fillRect(0, 0, W, H);
  }

  function frame(x, y, w, h, color) {
    fillRect(x, y, w, 1, color);
    fillRect(x, y + h - 1, w, 1, color);
    fillRect(x, y, 1, h, color);
    fillRect(x + w - 1, y, 1, h, color);
  }

  function textWidth(str, s) {
    s = s || 1;
    return String(str).length * 6 * s - s;
  }

  function drawText(str, x, y, s, color) {
    s = s || 1;
    const text = String(str).toUpperCase();
    let cx = Math.round(x);
    const cy = Math.round(y);
    ctx.fillStyle = color || INK;
    for (let i = 0; i < text.length; i++) {
      const g = FONT[text[i]] || FONT['?'];
      const rows = g.split(' ');
      for (let r = 0; r < 7; r++) {
        const row = rows[r];
        for (let c = 0; c < 5; c++) {
          if (row[c] === '1') ctx.fillRect(cx + c * s, cy + r * s, s, s);
        }
      }
      cx += 6 * s;
    }
  }

  function drawTextCenter(str, y, s, color) {
    const scale = s || 1;
    drawText(str, Math.round((W - textWidth(str, scale)) / 2), y, scale, color);
  }

  function drawTextRight(str, xRight, y, s, color) {
    const scale = s || 1;
    drawText(str, xRight - textWidth(str, scale), y, scale, color);
  }

  function bottomBar(left, right) {
    fillRect(0, 40, W, 8, INK);
    drawText(left, 3, 41, 1, BG);
    drawTextRight(right, W - 3, 41, 1, BG);
  }

  function wrapText(text, max) {
    const lines = [];
    const words = String(text).split(' ');
    let cur = '';
    for (let i = 0; i < words.length; i++) {
      let w = words[i];
      if (cur.length === 0) {
        while (w.length > max) {
          lines.push(w.slice(0, max));
          w = w.slice(max);
        }
        cur = w;
      } else if (cur.length + 1 + w.length <= max) {
        cur += ' ' + w;
      } else {
        lines.push(cur);
        while (w.length > max) {
          lines.push(w.slice(0, max));
          w = w.slice(max);
        }
        cur = w;
      }
    }
    lines.push(cur);
    return lines;
  }

  /* ================= state ================= */
  const S = {
    screen: 'idle',
    menuIndex: 0,
    menuItems: ['SNAKE', 'MESSAGES', 'RINGTONE', 'ABOUT'],
    snake: null,
    sms: { text: '', lastKey: null, lastTime: 0, cycle: 0 },
    sentAt: 0,
  };

  const KEYCHARS = {
    1: '.,?!-:1',
    2: 'ABC2',
    3: 'DEF3',
    4: 'GHI4',
    5: 'JKL5',
    6: 'MNO6',
    7: 'PQRS7',
    8: 'TUV8',
    9: 'WXYZ9',
    0: ' 0',
    '*': '*+-/:)(@',
  };

  /* ================= snake ================= */
  function newSnake() {
    const s = {
      cols: 21,
      rows: 10,
      cell: 4,
      top: 8,
      body: [
        { x: 8, y: 5 },
        { x: 7, y: 5 },
        { x: 6, y: 5 },
      ],
      dirX: 1,
      dirY: 0,
      nextX: 1,
      nextY: 0,
      food: null,
      score: 0,
      over: false,
      paused: false,
      acc: 0,
      interval: 170,
    };
    placeFood(s);
    return s;
  }

  function placeFood(s) {
    const free = [];
    for (let y = 0; y < s.rows; y++) {
      for (let x = 0; x < s.cols; x++) {
        let used = false;
        for (let i = 0; i < s.body.length; i++) {
          if (s.body[i].x === x && s.body[i].y === y) {
            used = true;
            break;
          }
        }
        if (!used) free.push({ x: x, y: y });
      }
    }
    s.food = free.length ? free[Math.floor(Math.random() * free.length)] : null;
  }

  function snakeStep() {
    const s = S.snake;
    if (!s || s.over || s.paused) return;
    s.dirX = s.nextX;
    s.dirY = s.nextY;
    const head = s.body[0];
    const nx = head.x + s.dirX;
    const ny = head.y + s.dirY;
    if (nx < 0 || ny < 0 || nx >= s.cols || ny >= s.rows) {
      s.over = true;
      return;
    }
    for (let i = 0; i < s.body.length - 1; i++) {
      if (s.body[i].x === nx && s.body[i].y === ny) {
        s.over = true;
        return;
      }
    }
    s.body.unshift({ x: nx, y: ny });
    if (s.food && nx === s.food.x && ny === s.food.y) {
      s.score++;
      s.interval = Math.max(70, 170 - s.score * 4);
      placeFood(s);
    } else {
      s.body.pop();
    }
  }

  function snakeDir(dx, dy) {
    const s = S.snake;
    if (!s || s.over) return;
    if (dx === -s.dirX && dy === -s.dirY) return;
    if (dx === s.dirX && dy === s.dirY) return;
    s.nextX = dx;
    s.nextY = dy;
  }

  /* ================= audio (Nokia tune) ================= */
  const NOTE_FREQ = {
    D4: 293.66,
    E4: 329.63,
    'F#4': 369.99,
    'G#4': 415.3,
    B4: 493.88,
    'C#5': 554.37,
    D5: 587.33,
    E5: 659.25,
  };

  const TUNE = [
    ['E5', 1],
    ['D5', 1],
    ['F#4', 2],
    ['G#4', 2],
    ['C#5', 1],
    ['B4', 1],
    ['D4', 1],
    ['E4', 1],
    ['B4', 4],
    ['E5', 1],
    ['D5', 1],
    ['F#4', 2],
    ['G#4', 2],
    ['C#5', 1],
    ['B4', 1],
    ['D4', 1],
    ['E4', 1],
    ['C#5', 4],
  ];

  let audioCtx = null,
    osc = null,
    gainNode = null,
    analyser = null,
    freqData = null;
  let playing = false,
    nextLoopAt = 0,
    noteEvents = [];
  const barVals = new Array(14).fill(0);

  function ensureAudio() {
    if (audioCtx) return audioCtx;
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) return null;
    audioCtx = new AC();
    osc = audioCtx.createOscillator();
    osc.type = 'square';
    osc.frequency.value = 440;
    gainNode = audioCtx.createGain();
    gainNode.gain.value = 0;
    analyser = audioCtx.createAnalyser();
    analyser.fftSize = 512;
    analyser.smoothingTimeConstant = 0.6;
    freqData = new Uint8Array(analyser.frequencyBinCount);
    osc.connect(gainNode);
    gainNode.connect(analyser);
    analyser.connect(audioCtx.destination);
    osc.start();
    return audioCtx;
  }

  function scheduleTune(startAt) {
    if (!audioCtx) return;
    let t = Math.max(typeof startAt === 'number' ? startAt : 0, audioCtx.currentTime + 0.06);
    const unit = 0.13;
    const g = gainNode.gain;
    noteEvents = [];
    for (let i = 0; i < TUNE.length; i++) {
      const name = TUNE[i][0];
      const units = TUNE[i][1];
      const f = NOTE_FREQ[name] || 440;
      const step = units * unit;
      const dur = step * 0.88;
      osc.frequency.setValueAtTime(f, t);
      g.setValueAtTime(0, t);
      g.linearRampToValueAtTime(0.16, t + 0.012);
      g.setValueAtTime(0.16, t + dur * 0.6);
      g.linearRampToValueAtTime(0, t + dur * 0.92);
      noteEvents.push({ name: name, start: t, end: t + step });
      t += step;
    }
    nextLoopAt = t;
  }

  function stopTune() {
    playing = false;
    if (audioCtx && gainNode) {
      const now = audioCtx.currentTime;
      gainNode.gain.cancelScheduledValues(now);
      gainNode.gain.setValueAtTime(0, now);
    }
  }

  function togglePlay() {
    if (!ensureAudio()) return;
    if (audioCtx.state === 'suspended') audioCtx.resume();
    if (playing) {
      stopTune();
    } else {
      playing = true;
      noteEvents = [];
      scheduleTune(audioCtx.currentTime + 0.08);
    }
  }

  function currentNote() {
    if (!playing || !noteEvents.length) return '--';
    const ct = audioCtx ? audioCtx.currentTime : 0;
    let name = '--';
    for (let i = 0; i < noteEvents.length; i++) {
      if (ct >= noteEvents[i].start) name = noteEvents[i].name;
    }
    return name;
  }

  /* ================= navigation ================= */
  function openSms() {
    S.sms = { text: '', lastKey: null, lastTime: 0, cycle: 0 };
    S.screen = 'sms';
  }

  function openRingtone() {
    stopTune();
    S.screen = 'ringtone';
  }

  function openMenuItem(i) {
    if (i === 0) {
      S.snake = newSnake();
      S.screen = 'snake';
    } else if (i === 1) openSms();
    else if (i === 2) openRingtone();
    else S.screen = 'about';
  }

  function keyIdle(k) {
    if (k === 'softleft' || k === 'up' || k === 'down') {
      S.screen = 'menu';
      S.menuIndex = 0;
    } else if (k === 'softright') {
      openSms();
    } else if (/^[0-9*#]$/.test(k)) {
      S.screen = 'menu';
      S.menuIndex = 0;
    }
  }

  function keyMenu(k) {
    const n = S.menuItems.length;
    if (k === 'up') S.menuIndex = (S.menuIndex + n - 1) % n;
    else if (k === 'down') S.menuIndex = (S.menuIndex + 1) % n;
    else if (k === 'softleft') openMenuItem(S.menuIndex);
    else if (k === 'softright') S.screen = 'idle';
  }

  const DIRS = {
    up: [0, -1],
    down: [0, 1],
    left: [-1, 0],
    right: [1, 0],
    2: [0, -1],
    8: [0, 1],
    4: [-1, 0],
    6: [1, 0],
  };

  function keySnake(k) {
    const s = S.snake;
    if (!s) {
      S.screen = 'menu';
      return;
    }
    if (s.over) {
      if (k === 'softleft') S.snake = newSnake();
      else if (k === 'softright') {
        S.snake = null;
        S.screen = 'menu';
      }
      return;
    }
    if (k === 'softleft') {
      s.paused = !s.paused;
      return;
    }
    if (k === 'softright') {
      S.snake = null;
      S.screen = 'menu';
      return;
    }
    const d = DIRS[k];
    if (d) snakeDir(d[0], d[1]);
  }

  function keySms(k) {
    const s = S.sms;
    if (k === 'softleft') {
      if (s.text.length === 0) return;
      S.sentAt = performance.now();
      S.screen = 'sent';
      return;
    }
    if (k === 'softright') {
      if (s.text.length > 0) {
        s.text = s.text.slice(0, -1);
        s.lastKey = null;
      } else {
        S.screen = 'menu';
      }
      return;
    }
    const map = KEYCHARS[k];
    if (!map) return;
    const now = performance.now();
    if (s.lastKey === k && now - s.lastTime < 900) {
      s.cycle = (s.cycle + 1) % map.length;
      s.text = s.text.slice(0, -1) + map[s.cycle];
    } else {
      s.cycle = 0;
      if (s.text.length < 160) s.text += map[0];
    }
    s.lastKey = k;
    s.lastTime = now;
  }

  function keyRing(k) {
    if (k === 'softleft') togglePlay();
    else if (k === 'softright') {
      stopTune();
      S.screen = 'menu';
    }
  }

  function press(key) {
    flashKey(key);
    switch (S.screen) {
      case 'idle':
        keyIdle(key);
        break;
      case 'menu':
        keyMenu(key);
        break;
      case 'snake':
        keySnake(key);
        break;
      case 'sms':
        keySms(key);
        break;
      case 'sent':
        S.screen = 'menu';
        break;
      case 'ringtone':
        keyRing(key);
        break;
      case 'about':
        if (key === 'softleft' || key === 'softright' || key === 'up' || key === 'down')
          S.screen = 'menu';
        break;
    }
  }

  /* ================= screens ================= */
  function drawIdle() {
    for (let i = 0; i < 4; i++) {
      const h = 2 + i * 2;
      fillRect(3 + i * 3, 10 - h, 2, h);
    }
    frame(71, 3, 10, 6);
    fillRect(73, 5, 6, 2);
    fillRect(81, 4, 1, 4);

    const d = new Date();
    const hh = String(d.getHours());
    const mm = String(d.getMinutes());
    const clock = (hh.length < 2 ? '0' + hh : hh) + ':' + (mm.length < 2 ? '0' + mm : mm);
    drawTextCenter(clock, 16, 2);

    drawTextCenter('NOKIA', 32, 1);
    bottomBar('MENU', 'SMS');
  }

  function drawMenu() {
    const items = S.menuItems;
    for (let i = 0; i < items.length; i++) {
      const y = 2 + i * 10;
      if (i === S.menuIndex) {
        fillRect(0, y - 1, W, 9, INK);
        drawText(items[i], 4, y, 1, BG);
      } else {
        drawText(items[i], 4, y, 1);
      }
    }
    bottomBar('SELECT', 'BACK');
  }

  function drawAbout() {
    drawTextCenter('NOKIA 3310', 2, 1);
    drawTextCenter('LCD 84X48', 11, 1);
    drawTextCenter('SNAKE / SMS', 20, 1);
    drawTextCenter('NOKIA TUNE', 29, 1);
    bottomBar('OK', 'BACK');
  }

  function drawSnake() {
    const s = S.snake;
    if (!s) return;
    drawText('SCORE', 2, 1, 1);
    drawTextRight(String(s.score), W - 2, 1, 1);

    if (s.food) {
      fillRect(s.food.x * s.cell + 1, s.top + s.food.y * s.cell + 1, 2, 2);
    }
    for (let i = s.body.length - 1; i >= 0; i--) {
      fillRect(s.body[i].x * s.cell, s.top + s.body[i].y * s.cell, s.cell, s.cell);
    }

    if (s.over) {
      fillRect(0, 16, W, 20, INK);
      drawTextCenter('GAME OVER', 19, 1, BG);
      drawTextCenter('SCORE ' + s.score, 29, 1, BG);
      bottomBar('NEW', 'EXIT');
    } else if (s.paused) {
      fillRect(0, 18, W, 12, INK);
      drawTextCenter('PAUSED', 21, 1, BG);
      bottomBar('RESUME', 'EXIT');
    }
  }

  function drawSms(t) {
    const s = S.sms;
    drawText('SMS', 2, 1, 1);
    drawTextRight(s.text.length + '/160', W - 2, 1, 1);
    fillRect(0, 8, W, 1);

    const lines = wrapText(s.text, 13);
    let curLine = lines.length - 1;
    let curCol = lines[curLine].length;
    if (curCol >= 13) {
      lines.push('');
      curLine++;
      curCol = 0;
    }
    const start = Math.max(0, curLine - 3);
    for (let i = start; i <= curLine && i < start + 4; i++) {
      drawText(lines[i], 2, 9 + (i - start) * 8, 1);
    }
    if (Math.floor(t / 420) % 2 === 0) {
      fillRect(2 + curCol * 6, 9 + (curLine - start) * 8, 5, 7);
    }
    bottomBar('SEND', s.text.length ? 'CLEAR' : 'BACK');
  }

  function drawSent(t) {
    const el = t - S.sentAt;
    if (el < 900) {
      drawTextCenter('SENDING', 12, 1);
      frame(12, 26, 60, 8);
      const w = Math.round((el / 900) * 56);
      if (w > 0) fillRect(14, 28, w, 4);
    } else {
      drawTextCenter('MESSAGE', 8, 1);
      drawTextCenter('SENT', 18, 1);
      const lines = wrapText(S.sms.text, 13);
      drawTextCenter(lines[0] || '', 28, 1);
    }
    bottomBar('OK', 'OK');
  }

  function drawRing(t) {
    drawText('NOKIA TUNE', 2, 1, 1);
    drawTextRight(currentNote(), W - 2, 1, 1);

    let data = null;
    if (playing && analyser) {
      analyser.getByteFrequencyData(freqData);
      data = freqData;
    }
    const base = 39;
    const maxH = 26;
    const sr = audioCtx ? audioCtx.sampleRate : 44100;
    const binHz = sr / 512;
    for (let i = 0; i < 14; i++) {
      let target;
      if (data) {
        const f0 = 150 * Math.pow(4000 / 150, i / 14);
        const f1 = 150 * Math.pow(4000 / 150, (i + 1) / 14);
        let b0 = Math.floor(f0 / binHz);
        let b1 = Math.floor(f1 / binHz);
        if (b1 <= b0) b1 = b0 + 1;
        let m = 0;
        for (let b = b0; b < b1 && b < data.length; b++) {
          if (data[b] > m) m = data[b];
        }
        target = m / 255;
      } else {
        target = 0.04 + 0.05 * Math.abs(Math.sin(t / 500 + i * 0.7));
      }
      barVals[i] += (target - barVals[i]) * 0.4;
      let h = Math.round(barVals[i] * maxH);
      if (h < 1) h = 1;
      if (h > maxH) h = maxH;
      fillRect(i * 6, base - h, 5, h);
    }
    bottomBar(playing ? 'STOP' : 'PLAY', 'BACK');
  }

  function render(t) {
    clear();
    switch (S.screen) {
      case 'idle':
        drawIdle();
        break;
      case 'menu':
        drawMenu();
        break;
      case 'snake':
        drawSnake();
        break;
      case 'sms':
        drawSms(t);
        break;
      case 'sent':
        drawSent(t);
        break;
      case 'ringtone':
        drawRing(t);
        break;
      case 'about':
        drawAbout();
        break;
    }
  }

  /* ================= main loop ================= */
  function update(dt, t) {
    if (S.screen === 'snake' && S.snake) {
      const s = S.snake;
      if (!s.over && !s.paused) {
        s.acc += dt;
        let guard = 0;
        while (s.acc >= s.interval && guard++ < 6) {
          s.acc -= s.interval;
          snakeStep();
          if (s.over) break;
        }
      }
    }
    if (S.screen === 'sent' && t - S.sentAt > 2600) S.screen = 'menu';
    if (playing && audioCtx && nextLoopAt && audioCtx.currentTime >= nextLoopAt - 0.2) {
      scheduleTune(nextLoopAt);
    }
  }

  let lastT = performance.now();
  function loop(t) {
    const dt = Math.min(120, t - lastT);
    lastT = t;
    update(dt, t);
    render(t);
    requestAnimationFrame(loop);
  }

  /* ================= input ================= */
  function flashKey(key) {
    const el = document.querySelector('[data-key="' + key + '"]');
    if (!el) return;
    el.classList.add('pressed');
    setTimeout(function () {
      el.classList.remove('pressed');
    }, 110);
  }

  function bindPad() {
    const keys = document.querySelectorAll('[data-key]');
    for (let i = 0; i < keys.length; i++) {
      (function (el) {
        const key = el.getAttribute('data-key');
        el.addEventListener('pointerdown', function (e) {
          e.preventDefault();
          press(key);
        });
        el.addEventListener('contextmenu', function (e) {
          e.preventDefault();
        });
      })(keys[i]);
    }
  }

  const KEYBOARD = {
    ArrowUp: 'up',
    ArrowDown: 'down',
    ArrowLeft: 'left',
    ArrowRight: 'right',
    Enter: 'softleft',
    ' ': 'softleft',
    Escape: 'softright',
    Backspace: 'softright',
    Delete: 'softright',
  };

  window.addEventListener('keydown', function (e) {
    let k = null;
    if (KEYBOARD[e.key]) k = KEYBOARD[e.key];
    else if (e.key.length === 1 && '0123456789*#'.indexOf(e.key) >= 0) k = e.key;
    if (!k) return;
    e.preventDefault();
    press(k);
  });

  bindPad();
  requestAnimationFrame(loop);
})();
