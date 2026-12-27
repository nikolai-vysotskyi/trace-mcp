(() => {
  // ===== Экран: монохромный буфер 84x48, как у Nokia 3310 =====
  const W = 84, H = 48;
  const BG = [199, 215, 163];   // LCD-фон
  const INK = [43, 58, 31];     // цвет пикселя
  const fb = new Uint8Array(W * H);

  const canvas = document.getElementById('lcd');
  const ctx = canvas.getContext('2d');
  const img = ctx.createImageData(W, H);

  // ===== Пиксельный шрифт 3x5 =====
  const FONT = {
    A: [' # ', '# #', '###', '# #', '# #'], B: ['## ', '# #', '## ', '# #', '## '],
    C: [' ##', '#  ', '#  ', '#  ', ' ##'], D: ['## ', '# #', '# #', '# #', '## '],
    E: ['###', '#  ', '## ', '#  ', '###'], F: ['###', '#  ', '## ', '#  ', '#  '],
    G: [' ##', '#  ', '# #', '# #', ' ##'], H: ['# #', '# #', '###', '# #', '# #'],
    I: ['###', ' # ', ' # ', ' # ', '###'], J: ['  #', '  #', '  #', '# #', ' # '],
    K: ['# #', '# #', '## ', '# #', '# #'], L: ['#  ', '#  ', '#  ', '#  ', '###'],
    M: ['###', '###', '# #', '# #', '# #'], N: ['# #', '###', '###', '# #', '# #'],
    O: [' # ', '# #', '# #', '# #', ' # '], P: ['## ', '# #', '## ', '#  ', '#  '],
    Q: [' # ', '# #', '# #', '###', '  #'], R: ['## ', '# #', '## ', '# #', '# #'],
    S: [' ##', '#  ', ' # ', '  #', '## '], T: ['###', ' # ', ' # ', ' # ', ' # '],
    U: ['# #', '# #', '# #', '# #', '###'], V: ['# #', '# #', '# #', '# #', ' # '],
    W: ['# #', '# #', '###', '###', '# #'], X: ['# #', '# #', ' # ', '# #', '# #'],
    Y: ['# #', '# #', ' # ', ' # ', ' # '], Z: ['###', '  #', ' # ', '#  ', '###'],
    0: ['###', '# #', '# #', '# #', '###'], 1: [' # ', '## ', ' # ', ' # ', '###'],
    2: ['## ', '  #', ' # ', '#  ', '###'], 3: ['###', '  #', ' ##', '  #', '###'],
    4: ['# #', '# #', '###', '  #', '  #'], 5: ['###', '#  ', '###', '  #', '###'],
    6: ['###', '#  ', '###', '# #', '###'], 7: ['###', '  #', '  #', '  #', '  #'],
    8: ['###', '# #', '###', '# #', '###'], 9: ['###', '# #', '###', '  #', '###'],
    '.': ['   ', '   ', '   ', '   ', ' # '], ',': ['   ', '   ', '   ', ' # ', '#  '],
    '!': [' # ', ' # ', ' # ', '   ', ' # '], '?': ['## ', '  #', ' # ', '   ', ' # '],
    ':': ['   ', ' # ', '   ', ' # ', '   '], '-': ['   ', '   ', '###', '   ', '   '],
    '+': ['   ', ' # ', '###', ' # ', '   '], '/': ['  #', '  #', ' # ', '#  ', '#  '],
    ' ': ['   ', '   ', '   ', '   ', '   '],
  };

  // ===== Примитивы рисования =====
  const px = (x, y, v) => { if (x >= 0 && y >= 0 && x < W && y < H) fb[y * W + x] = v; };
  const rect = (x, y, w, h, v = 1) => {
    for (let j = y; j < y + h; j++) for (let i = x; i < x + w; i++) px(i, j, v);
  };
  const frame = (x, y, w, h, v = 1) => {
    rect(x, y, w, 1, v); rect(x, y + h - 1, w, 1, v);
    rect(x, y, 1, h, v); rect(x + w - 1, y, 1, h, v);
  };
  const tw = (s) => (s.length ? s.length * 4 - 1 : 0);
  const text = (x, y, s, v = 1) => {
    s = String(s).toUpperCase();
    for (let k = 0; k < s.length; k++) {
      const g = FONT[s[k]] || FONT[' '];
      for (let r = 0; r < 5; r++)
        for (let c = 0; c < 3; c++)
          if (g[r][c] === '#') px(x + k * 4 + c, y + r, v);
    }
  };
  const textR = (xr, y, s, v = 1) => text(xr - tw(s), y, s, v);
  const textC = (y, s, v = 1) => text(Math.round((W - tw(s)) / 2), y, s, v);
  const clearFb = () => fb.fill(0);
  const rnd = (n) => Math.floor(Math.random() * n);

  const statusBar = () => {
    const d = new Date();
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    text(1, 1, `${hh}:${mm}`);
    for (let i = 0; i < 4; i++) rect(50 + i * 3, 6 - i, 2, i + 1); // сигнал
    frame(68, 1, 13, 6);                                           // батарейка
    rect(70, 2, 9, 4);
    rect(81, 3, 1, 2);
    rect(0, 7, W, 1);
  };
  const footer = (left, right) => {
    rect(0, 41, W, 1);
    if (left) text(1, 43, left);
    if (right) textR(W - 2, 43, right);
  };

  // ===== Состояние приложения =====
  let screen = 'menu';
  const ITEMS = ['SNAKE', 'SMS', 'RINGTONE'];
  let sel = 0;

  // ----- Меню -----
  const drawMenu = () => {
    clearFb();
    statusBar();
    ITEMS.forEach((name, i) => {
      const y = 11 + i * 10;
      if (i === sel) { rect(0, y - 2, W, 9); text(4, y, name, 0); }
      else text(4, y, name);
    });
    footer('OPEN', '');
  };

  // ----- Змейка -----
  const CS = 4, COLS = 21, ROWS = 10, PY = 8; // игровое поле: y = 8..47
  const BASE_INTERVAL = 150;
  let snake, dir, nextDir, food, score, over, paused, acc, interval;

  const placeFood = () => {
    let f;
    do { f = { x: rnd(COLS), y: rnd(ROWS) }; }
    while (snake.some((s) => s.x === f.x && s.y === f.y));
    food = f;
  };
  const snakeReset = () => {
    snake = [{ x: 10, y: 5 }, { x: 9, y: 5 }, { x: 8, y: 5 }];
    dir = { x: 1, y: 0 };
    nextDir = { x: 1, y: 0 };
    score = 0; over = false; paused = false; acc = 0;
    interval = BASE_INTERVAL;
    placeFood();
  };
  const snakeStep = () => {
    dir = nextDir;
    const h = { x: snake[0].x + dir.x, y: snake[0].y + dir.y };
    if (h.x < 0 || h.y < 0 || h.x >= COLS || h.y >= ROWS ||
        snake.some((s) => s.x === h.x && s.y === h.y)) {
      over = true;
      return;
    }
    snake.unshift(h);
    if (h.x === food.x && h.y === food.y) {
      score++;
      interval = Math.max(60, BASE_INTERVAL - score * 6);
      placeFood();
    } else {
      snake.pop();
    }
  };
  const setDir = (dx, dy) => {
    if (dx === -nextDir.x && dy === -nextDir.y) return; // нельзя развернуться на 180°
    nextDir = { x: dx, y: dy };
  };
  const drawSnake = () => {
    clearFb();
    text(1, 1, `SCORE ${score}`);
    rect(0, 7, W, 1);
    snake.forEach((s) => rect(s.x * CS, PY + s.y * CS, 3, 3));
    rect(food.x * CS + 1, PY + food.y * CS + 1, 2, 2);
    if (over) {
      frame(12, 17, 60, 16, 1);
      rect(13, 18, 58, 14, 0);
      textC(19, 'GAME OVER');
      textC(25, 'OK:RETRY');
    } else if (paused) {
      frame(24, 18, 36, 11, 1);
      rect(25, 19, 34, 9, 0);
      textC(21, 'PAUSE');
    }
  };

  // ----- SMS -----
  const MULTI = {
    1: '.,?!1', 2: 'ABC2', 3: 'DEF3', 4: 'GHI4', 5: 'JKL5',
    6: 'MNO6', 7: 'PQRS7', 8: 'TUV8', 9: 'WXYZ9', 0: ' 0', '*': '+-:',
  };
  const MAX_SMS = 160, SMS_COLS = 21;
  let msg = '', lastKey = null, lastT = 0, cyc = 0, sentUntil = 0, outbox = 0;

  const smsDigit = (k) => {
    const now = performance.now();
    if (k === '#') { if (msg.length < MAX_SMS) msg += ' '; lastKey = null; return; }
    const chars = MULTI[k];
    if (k === lastKey && now - lastT < 900 && msg.length) {
      cyc = (cyc + 1) % chars.length;               // мультитап: замена последнего символа
      msg = msg.slice(0, -1) + chars[cyc];
    } else {
      cyc = 0;
      if (msg.length < MAX_SMS) msg += chars[0];
    }
    lastKey = k; lastT = now;
  };
  const smsDelete = () => { msg = msg.slice(0, -1); lastKey = null; };
  const smsSend = () => {
    if (!msg.trim()) return;
    outbox++;
    msg = ''; lastKey = null;
    sentUntil = performance.now() + 1300;
  };
  const wrap = (s, w) => {
    const out = [];
    for (let i = 0; i < s.length; i += w) out.push(s.slice(i, i + w));
    if (!out.length) out.push('');
    return out;
  };
  const drawSms = (now) => {
    clearFb();
    text(1, 1, 'NEW SMS');
    textR(W - 1, 1, `OUT ${outbox}`);
    rect(0, 7, W, 1);
    if (now < sentUntil) {
      frame(12, 16, 60, 16, 1);
      rect(13, 17, 58, 14, 0);
      textC(21, 'SENT');
      return;
    }
    const lines = wrap(msg.toUpperCase(), SMS_COLS).slice(-5);
    const rows = [9, 15, 21, 27, 33];
    lines.forEach((l, i) => text(1, rows[i], l));
    const last = lines.length - 1;
    if (Math.floor(now / 500) % 2 === 0) {          // мигающий курсор
      const cx = Math.min(lines[last].length * 4, 80);
      rect(1 + cx, rows[last] + 5, 3, 1);
    }
    rect(0, 39, W, 1);
    text(1, 43, 'SEND');
    textR(W - 2, 43, `${msg.length}/${MAX_SMS}`);
  };

  // ----- Рингтон: визуализатор -----
  const BEAT = 0.28; // секунды на четверть
  // Мелодия (Nokia tune / Gran Vals): [нота, частота Гц, длительность в долях]
  const TUNE = [
    ['E5', 659.25, 0.5], ['D5', 587.33, 0.5], ['F#4', 369.99, 1], ['G#4', 415.3, 1],
    ['C#5', 554.37, 0.5], ['B4', 493.88, 0.5], ['D4', 293.66, 1], ['E4', 329.63, 1],
    ['B4', 493.88, 0.5], ['A4', 440, 0.5], ['C#4', 277.18, 1], ['E4', 329.63, 1],
    ['A4', 440, 2],
  ];
  const starts = [];
  {
    let acc2 = 0;
    TUNE.forEach(([, , b], i) => { starts[i] = acc2; acc2 += b * BEAT; });
  }
  const TOTAL = TUNE.reduce((s, [, , b]) => s + b, 0) * BEAT;

  let actx = null, analyser = null, oscs = [], ringStart = 0, playing = false, ringBuf = null;

  const ensureAudio = () => {
    if (!actx) {
      actx = new (window.AudioContext || window.webkitAudioContext)();
      analyser = actx.createAnalyser();
      analyser.fftSize = 256;
      analyser.connect(actx.destination);
      ringBuf = new Uint8Array(analyser.fftSize);
    }
    if (actx.state === 'suspended') actx.resume();
  };
  const ringStop = () => {
    oscs.forEach((o) => { try { o.stop(); o.disconnect(); } catch (e) { /* уже остановлен */ } });
    oscs = [];
    playing = false;
  };
  const ringPlay = () => {
    ensureAudio();
    ringStop();
    const t0 = actx.currentTime + 0.05;
    let t = t0;
    for (const [, f, b] of TUNE) {
      const d = b * BEAT;
      const o = actx.createOscillator();
      o.type = 'square';                      // характерный «пищащий» тембр
      o.frequency.value = f;
      const g = actx.createGain();
      g.gain.setValueAtTime(0.0001, t);
      g.gain.exponentialRampToValueAtTime(0.2, t + 0.01);
      g.gain.setValueAtTime(0.2, t + d * 0.8);
      g.gain.exponentialRampToValueAtTime(0.0001, t + d * 0.95);
      o.connect(g);
      g.connect(analyser);
      o.start(t);
      o.stop(t + d);
      oscs.push(o);
      t += d;
    }
    ringStart = t0;
    playing = true;
  };
  const ringIndex = () => {
    if (!playing) return -1;
    const el = actx.currentTime - ringStart;
    let idx = -1;
    for (let i = 0; i < TUNE.length; i++) if (el >= starts[i]) idx = i;
    return idx;
  };
  const drawRing = () => {
    clearFb();
    text(1, 1, 'RINGTONE');
    textR(W - 1, 1, playing ? 'STOP' : 'PLAY');
    rect(0, 7, W, 1);

    const idx = ringIndex();
    const BASE = 30, SP = 6;
    TUNE.forEach(([, f], i) => {
      const h = Math.round(4 + ((f - 270) / 430) * 18);
      const x = 1 + i * SP, top = BASE - h;
      if (i < idx) rect(x, top, 4, h);                 // уже сыграно — залито
      else if (i === idx) {                            // текущая нота + маркер
        rect(x, top, 4, h);
        rect(x - 1, top - 2, 6, 1);
      } else frame(x, top, 4, h);                      // ещё не сыграно — контур
    });
    rect(0, BASE, W, 1);

    textC(32, idx >= 0 ? TUNE[idx][0] : 'READY');

    // Осциллограф (реальный сигнал из AnalyserNode)
    if (playing && analyser) {
      analyser.getByteTimeDomainData(ringBuf);
      for (let x = 0; x < W; x++) {
        const si = Math.floor((x * ringBuf.length) / W);
        const v = (ringBuf[si] - 128) / 128;
        const y = Math.round(42 - v * 20);
        px(x, Math.min(46, Math.max(38, y)), 1);
      }
    } else {
      for (let x = 0; x < W; x += 2) px(x, 42, 1);
    }
  };

  // ===== Ввод =====
  const openItem = (i) => {
    sel = i;
    if (i === 0) { if (!snake || over) snakeReset(); screen = 'snake'; }
    else if (i === 1) screen = 'sms';
    else if (i === 2) screen = 'ring';
  };

  const press = (k) => {
    if (k === 'esc') { ringStop(); screen = 'menu'; return; }
    switch (screen) {
      case 'menu':
        if (k === 'up') sel = (sel + ITEMS.length - 1) % ITEMS.length;
        else if (k === 'down') sel = (sel + 1) % ITEMS.length;
        else if (k === 'ok') openItem(sel);
        else if (k === '1' || k === '2' || k === '3') openItem(Number(k) - 1);
        break;

      case 'snake':
        if (k === 'up') setDir(0, -1);
        else if (k === 'down') setDir(0, 1);
        else if (k === 'left') setDir(-1, 0);
        else if (k === 'right') setDir(1, 0);
        else if (k === 'ok') { if (over) snakeReset(); else paused = !paused; }
        else if (k === 'back') { paused = true; screen = 'menu'; }
        break;

      case 'sms':
        if (/^[0-9*#]$/.test(k)) smsDigit(k);
        else if (k === 'ok') smsSend();
        else if (k === 'back') { if (msg.length) smsDelete(); else screen = 'menu'; }
        break;

      case 'ring':
        if (k === 'ok') { if (playing) ringStop(); else ringPlay(); }
        else if (k === 'back') { ringStop(); screen = 'menu'; }
        break;
    }
  };

  // Клавиатура
  const KEYMAP = {
    ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
    Enter: 'ok', Backspace: 'back', Escape: 'esc',
  };
  const flash = (k) => {
    const b = document.querySelector(`.phone [data-key="${CSS.escape(k)}"]`);
    if (!b) return;
    b.classList.add('pressed');
    setTimeout(() => b.classList.remove('pressed'), 120);
  };
  document.addEventListener('keydown', (e) => {
    const k = KEYMAP[e.key] || (/^[0-9*#]$/.test(e.key) ? e.key : null);
    if (!k) return;
    e.preventDefault();
    press(k);
    flash(k);
  });

  // Кнопки мышью/тачем
  document.querySelectorAll('[data-key]').forEach((b) => {
    b.addEventListener('pointerdown', () => {
      press(b.dataset.key);
      b.classList.add('pressed');
      setTimeout(() => b.classList.remove('pressed'), 120);
    });
  });

  // ===== Игровой цикл =====
  const update = (dt) => {
    if (screen === 'snake' && !paused && !over) {
      acc += dt;
      while (acc >= interval && !over) { acc -= interval; snakeStep(); }
    }
    if (playing && actx && actx.currentTime - ringStart >= TOTAL) playing = false;
  };
  const blit = () => {
    const d = img.data;
    for (let i = 0; i < W * H; i++) {
      const c = fb[i] ? INK : BG;
      d[i * 4] = c[0]; d[i * 4 + 1] = c[1]; d[i * 4 + 2] = c[2]; d[i * 4 + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
  };
  const render = (now) => {
    switch (screen) {
      case 'menu': drawMenu(); break;
      case 'snake': drawSnake(); break;
      case 'sms': drawSms(now); break;
      case 'ring': drawRing(); break;
    }
    blit();
  };

  let last = performance.now();
  const loop = (now) => {
    update(now - last);
    last = now;
    render(now);
    requestAnimationFrame(loop);
  };
  requestAnimationFrame(loop);
})();
