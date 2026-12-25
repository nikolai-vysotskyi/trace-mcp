(() => {
  'use strict';

  const W = 84;
  const H = 48;
  const BG = '#c7d18b';
  const INK = '#1f2a12';

  const canvas = document.getElementById('screen');
  const ctx = canvas.getContext('2d');
  ctx.imageSmoothingEnabled = false;

  const statusEl = document.getElementById('statusText');
  const hintEl = document.getElementById('hint');
  const softLeftEl = document.getElementById('softLeft');
  const softRightEl = document.getElementById('softRight');

  const modeButtons = Array.from(document.querySelectorAll('.mode-btn'));
  const groups = {
    snake: document.querySelector('[data-group=snake]'),
    sms: document.querySelector('[data-group=sms]'),
    smsConfirm: document.querySelector('[data-group=smsConfirm]'),
    ring: document.querySelector('[data-group=ring]')
  };

  const btnStart = document.getElementById('btnStart');
  const btnPause = document.getElementById('btnPause');
  const btnRestart = document.getElementById('btnRestart');
  const btnSend = document.getElementById('btnSend');
  const btnDeleteChar = document.getElementById('btnDeleteChar');
  const btnClear = document.getElementById('btnClear');
  const btnYes = document.getElementById('btnYes');
  const btnNo = document.getElementById('btnNo');
  const btnPlay = document.getElementById('btnPlay');
  const btnStop = document.getElementById('btnStop');

  // ---------- 1-bit text on the 84x48 LCD ----------
  const textCache = new Map();
  const measureCanvas = document.createElement('canvas');
  const measureCtx = measureCanvas.getContext('2d');
  const INK_R = parseInt(INK.slice(1, 3), 16);
  const INK_G = parseInt(INK.slice(3, 5), 16);
  const INK_B = parseInt(INK.slice(5, 7), 16);

  function fontFor(size, bold) {
    return (bold ? 'bold ' : '') + size + 'px monospace';
  }

  function getTextSprite(str, size, bold) {
    const key = size + '|' + (bold ? 1 : 0) + '|' + str;
    const cached = textCache.get(key);
    if (cached) return cached;
    if (textCache.size > 500) textCache.clear();
    measureCtx.font = fontFor(size, bold);
    const w = Math.max(1, Math.ceil(measureCtx.measureText(str).width));
    const h = size + 4;
    const c = document.createElement('canvas');
    c.width = w + 2;
    c.height = h;
    const x = c.getContext('2d');
    x.font = fontFor(size, bold);
    x.textBaseline = 'top';
    x.fillStyle = '#000';
    x.fillText(str, 1, 1);
    const img = x.getImageData(0, 0, c.width, c.height);
    const d = img.data;
    for (let i = 0; i < d.length; i += 4) {
      if (d[i + 3] > 90) {
        d[i] = INK_R;
        d[i + 1] = INK_G;
        d[i + 2] = INK_B;
        d[i + 3] = 255;
      } else {
        d[i + 3] = 0;
      }
    }
    x.putImageData(img, 0, 0);
    const sprite = { canvas: c, w: w };
    textCache.set(key, sprite);
    return sprite;
  }

  function drawText(g, str, x, y, opts) {
    opts = opts || {};
    const size = opts.size || 8;
    const bold = opts.bold !== false;
    const align = opts.align || 'left';
    const sp = getTextSprite(str, size, bold);
    let pxX = Math.round(x);
    if (align === 'center') pxX = Math.round(x - sp.w / 2);
    else if (align === 'right') pxX = Math.round(x - sp.w);
    g.drawImage(sp.canvas, pxX, Math.round(y));
  }

  function clearScreen(g) {
    g.fillStyle = BG;
    g.fillRect(0, 0, W, H);
  }

  function px(g, x, y, w, h) {
    g.fillStyle = INK;
    g.fillRect(x, y, w || 1, h || 1);
  }

  function setStatus(text) {
    statusEl.textContent = text;
  }

  let mode = 'snake';

  // ---------- Snake ----------
  const COLS = 21;
  const ROWS = 10;
  const CELL = 4;
  const TOP = 8;

  const snake = {
    state: 'idle',
    body: [],
    dir: { x: 1, y: 0 },
    queue: [],
    food: { x: 0, y: 0 },
    score: 0,
    acc: 0,
    stepMs: 140
  };

  function resetSnake() {
    snake.body = [{ x: 5, y: 5 }, { x: 4, y: 5 }, { x: 3, y: 5 }];
    snake.dir = { x: 1, y: 0 };
    snake.queue = [];
    snake.score = 0;
    snake.acc = 0;
    snake.stepMs = 140;
    placeFood();
  }

  function placeFood() {
    const free = [];
    for (let y = 0; y < ROWS; y++) {
      for (let x = 0; x < COLS; x++) {
        let occupied = false;
        for (let i = 0; i < snake.body.length; i++) {
          if (snake.body[i].x === x && snake.body[i].y === y) {
            occupied = true;
            break;
          }
        }
        if (!occupied) free.push({ x: x, y: y });
      }
    }
    if (!free.length) {
      snake.food = { x: -1, y: -1 };
      gameOver();
      return;
    }
    snake.food = free[Math.floor(Math.random() * free.length)];
  }

  function gameOver() {
    snake.state = 'over';
    setStatus('Змейка: игра окончена, счёт ' + snake.score);
    updateUi();
  }

  function stepSnake() {
    if (snake.queue.length) {
      const nd = snake.queue.shift();
      if (!(nd.x === -snake.dir.x && nd.y === -snake.dir.y)) snake.dir = nd;
    }
    const head = snake.body[0];
    const nx = head.x + snake.dir.x;
    const ny = head.y + snake.dir.y;
    if (nx < 0 || nx >= COLS || ny < 0 || ny >= ROWS) {
      gameOver();
      return;
    }
    const eating = nx === snake.food.x && ny === snake.food.y;
    const limit = eating ? snake.body.length : snake.body.length - 1;
    for (let i = 0; i < limit; i++) {
      if (snake.body[i].x === nx && snake.body[i].y === ny) {
        gameOver();
        return;
      }
    }
    snake.body.unshift({ x: nx, y: ny });
    if (eating) {
      snake.score += 1;
      snake.stepMs = Math.max(70, 140 - snake.score * 4);
      placeFood();
      if (snake.state === 'running') setStatus('Змейка: счёт ' + snake.score);
    } else {
      snake.body.pop();
    }
  }

  function updateSnake(dt) {
    if (snake.state !== 'running') return;
    snake.acc += dt;
    while (snake.acc >= snake.stepMs) {
      snake.acc -= snake.stepMs;
      stepSnake();
      if (snake.state !== 'running') break;
    }
  }

  function startSnake() {
    resetSnake();
    snake.state = 'running';
    setStatus('Змейка: играем');
    updateUi();
  }

  function snakePrimary() {
    if (snake.state === 'running') {
      snake.state = 'paused';
      setStatus('Змейка: пауза');
      updateUi();
    } else if (snake.state === 'paused') {
      snake.state = 'running';
      setStatus('Змейка: играем');
      updateUi();
    } else {
      startSnake();
    }
  }

  function restartSnake() {
    startSnake();
  }

  function steer(dx, dy) {
    if (mode !== 'snake') return;
    if (snake.state === 'idle' || snake.state === 'over') startSnake();
    if (snake.state !== 'running') return;
    const ref = snake.queue.length ? snake.queue[snake.queue.length - 1] : snake.dir;
    if (dx === -ref.x && dy === -ref.y) return;
    if (dx === ref.x && dy === ref.y) return;
    if (snake.queue.length < 2) snake.queue.push({ x: dx, y: dy });
  }

  // ---------- SMS ----------
  const SMS_MAX = 160;
  const SMS_COLS = 18;
  const SMS_ROWS = 4;

  const KEYMAP = {
    '1': ['.', ',', '?', '!', '-'],
    '2': ['а', 'б', 'в', 'г'],
    '3': ['д', 'е', 'ж', 'з'],
    '4': ['и', 'й', 'к', 'л'],
    '5': ['м', 'н', 'о', 'п'],
    '6': ['р', 'с', 'т', 'у'],
    '7': ['ф', 'х', 'ц', 'ч'],
    '8': ['ш', 'щ', 'ъ', 'ы'],
    '9': ['ь', 'э', 'ю', 'я'],
    '0': [' ', '0'],
    '*': ['*', '+', '='],
    '#': ['#', '№', '%']
  };

  let smsText = '';
  let smsTap = { key: null, idx: 0, time: 0 };
  let smsConfirm = false;
  let smsSentFlash = 0;

  function smsLines() {
    const full = smsText + (smsText.length < SMS_MAX ? '_' : '');
    const lines = [];
    for (let i = 0; i < full.length; i += SMS_COLS) {
      lines.push(full.slice(i, i + SMS_COLS));
    }
    if (!lines.length) lines.push('_');
    return lines.slice(-SMS_ROWS);
  }

  function smsAddChar(ch) {
    if (smsConfirm) return;
    if (smsText.length >= SMS_MAX) {
      setStatus('SMS: достигнут лимит 160 символов');
      return;
    }
    smsText += ch;
    smsTap.key = null;
    setStatus('SMS: ' + smsText.length + '/' + SMS_MAX + ' символов');
    updateUi();
  }

  function smsKey(key) {
    if (smsConfirm) return;
    const letters = KEYMAP[key];
    if (!letters) return;
    const now = performance.now();
    const cycling = smsTap.key === key && now - smsTap.time < 900;
    if (!cycling && smsText.length >= SMS_MAX) {
      setStatus('SMS: достигнут лимит 160 символов');
      return;
    }
    if (cycling) {
      smsTap.idx = (smsTap.idx + 1) % letters.length;
      smsText = smsText.slice(0, -1) + letters[smsTap.idx];
    } else {
      smsTap.idx = 0;
      smsText += letters[0];
    }
    smsTap.key = key;
    smsTap.time = now;
    setStatus('SMS: ' + smsText.length + '/' + SMS_MAX + ' символов');
    updateUi();
  }

  function smsDeleteChar() {
    if (smsConfirm) return;
    if (!smsText.length) {
      setStatus('SMS: текст пуст');
      return;
    }
    smsText = smsText.slice(0, -1);
    smsTap.key = null;
    setStatus('SMS: ' + smsText.length + '/' + SMS_MAX + ' символов');
    updateUi();
  }

  function smsSend() {
    if (smsConfirm) return;
    if (!smsText.trim()) {
      setStatus('SMS: введите текст сообщения');
      return;
    }
    const count = smsText.length;
    smsText = '';
    smsTap.key = null;
    smsSentFlash = performance.now() + 1600;
    setStatus('SMS: сообщение отправлено (' + count + ' симв.)');
    updateUi();
  }

  function smsClearRequest() {
    if (smsConfirm) return;
    if (!smsText.length) {
      setStatus('SMS: текст уже пуст');
      return;
    }
    smsConfirm = true;
    smsTap.key = null;
    setStatus('SMS: подтвердите очистку');
    updateUi();
  }

  function smsConfirmYes() {
    smsConfirm = false;
    smsText = '';
    smsTap.key = null;
    smsSentFlash = 0;
    setStatus('SMS: текст очищен');
    updateUi();
  }

  function smsConfirmNo() {
    if (!smsConfirm) return;
    smsConfirm = false;
    setStatus('SMS: очистка отменена');
    updateUi();
  }

  // ---------- Ringtone ----------
  const UNIT = 0.19;
  const PHRASE = [
    ['E5', 1], ['D5', 1], ['F#4', 1], ['G#4', 1],
    ['C#5', 1], ['B4', 1], ['D4', 1], ['E4', 1],
    ['B4', 1], ['A4', 1], ['C#4', 1], ['E4', 1],
    ['A4', 2]
  ];
  const TUNE = PHRASE.concat(PHRASE, PHRASE, PHRASE);
  const NOTE_SEMI = { C: 0, 'C#': 1, D: 2, 'D#': 3, E: 4, F: 5, 'F#': 6, G: 7, 'G#': 8, A: 9, 'A#': 10, B: 11 };

  function noteFreq(name) {
    const m = /^([A-G]#?)(\d)$/.exec(name);
    if (!m) return 440;
    const semi = NOTE_SEMI[m[1]] + (parseInt(m[2], 10) + 1) * 12;
    return 440 * Math.pow(2, (semi - 69) / 12);
  }

  let audioCtx = null;
  let masterGain = null;
  const activeOsc = new Set();

  function ensureAudio() {
    if (!audioCtx) {
      const AC = window.AudioContext || window.webkitAudioContext;
      audioCtx = new AC();
      masterGain = audioCtx.createGain();
      masterGain.gain.value = 0.5;
      masterGain.connect(audioCtx.destination);
    }
    if (audioCtx.state === 'suspended') audioCtx.resume();
    return audioCtx;
  }

  function playTone(freq, dur) {
    const ac = ensureAudio();
    const osc = ac.createOscillator();
    const g = ac.createGain();
    osc.type = 'square';
    osc.frequency.value = freq;
    const t = ac.currentTime;
    g.gain.setValueAtTime(0.0001, t);
    g.gain.exponentialRampToValueAtTime(0.16, t + 0.012);
    g.gain.setValueAtTime(0.16, Math.max(t + 0.013, t + dur - 0.03));
    g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
    osc.connect(g);
    g.connect(masterGain);
    osc.start(t);
    osc.stop(t + dur + 0.02);
    activeOsc.add(osc);
    osc.onended = () => {
      activeOsc.delete(osc);
      try { g.disconnect(); } catch (err) { /* уже отключён */ }
    };
  }

  const ring = {
    playing: false,
    idx: 0,
    timer: null,
    current: null,
    levels: new Array(13).fill(0),
    acc: 0
  };

  function ringPlay() {
    if (ring.playing) return;
    ensureAudio();
    ring.playing = true;
    ring.idx = 0;
    ring.levels.fill(0);
    ring.acc = 0;
    scheduleRing();
    setStatus('Рингтон: играет Nokia Tune');
    updateUi();
  }

  function scheduleRing() {
    if (!ring.playing) return;
    const note = TUNE[ring.idx % TUNE.length];
    const name = note[0];
    const units = note[1];
    const dur = units * UNIT;
    ring.current = { name: name, dur: dur, units: units };
    playTone(noteFreq(name), dur);
    ring.timer = setTimeout(() => {
      if (!ring.playing) return;
      ring.idx += 1;
      scheduleRing();
    }, dur * 1000);
  }

  function ringStop() {
    if (ring.timer) {
      clearTimeout(ring.timer);
      ring.timer = null;
    }
    ring.playing = false;
    ring.current = null;
    for (const osc of activeOsc) {
      try { osc.stop(); } catch (err) { /* уже остановлен */ }
    }
    activeOsc.clear();
    setStatus('Рингтон: остановлено');
    updateUi();
  }

  function updateRingVis(dt) {
    ring.acc += dt;
    while (ring.acc >= 55) {
      ring.acc -= 55;
      ring.levels.shift();
      let lvl = 0;
      if (ring.playing && ring.current) {
        const f = noteFreq(ring.current.name);
        const norm = Math.max(0, Math.min(1, (Math.log(f) - Math.log(220)) / (Math.log(900) - Math.log(220))));
        const pulse = Math.abs(Math.sin(performance.now() / 70 + ring.idx));
        lvl = Math.max(0.1, Math.min(1, 0.18 + 0.5 * norm + 0.32 * pulse));
      }
      ring.levels.push(lvl);
    }
    if (!ring.playing) {
      const decay = Math.pow(0.92, dt / 16.7);
      let maxVal = 0;
      for (let i = 0; i < ring.levels.length; i++) {
        ring.levels[i] *= decay;
        if (ring.levels[i] > maxVal) maxVal = ring.levels[i];
      }
      if (maxVal < 0.01) ring.levels.fill(0);
    }
  }

  // ---------- Drawing ----------
  function drawSnake() {
    clearScreen(ctx);
    if (snake.state === 'idle') {
      drawText(ctx, 'ЗМЕЙКА', 42, 4, { size: 10, align: 'center' });
      px(ctx, 10, 23, 10, 3);
      px(ctx, 18, 20, 3, 3);
      px(ctx, 27, 23, 9, 3);
      px(ctx, 34, 26, 3, 3);
      px(ctx, 68, 22, 3, 3);
      drawText(ctx, 'ОК / ПРОБЕЛ — СТАРТ', 42, 36, { size: 6, align: 'center' });
      return;
    }
    if (snake.state === 'over') {
      drawText(ctx, 'ИГРА ОКОНЧЕНА', 42, 6, { size: 8, align: 'center' });
      drawText(ctx, 'СЧЁТ: ' + snake.score, 42, 18, { size: 10, align: 'center' });
      drawText(ctx, 'ОК — ЗАНОВО', 42, 35, { size: 7, align: 'center' });
      return;
    }
    drawText(ctx, 'СЧЁТ ' + snake.score, 2, 0, { size: 7 });
    if (snake.food.x >= 0) {
      px(ctx, snake.food.x * CELL + 1, TOP + snake.food.y * CELL + 1, 2, 2);
    }
    for (let i = snake.body.length - 1; i >= 0; i--) {
      const s = snake.body[i];
      px(ctx, s.x * CELL, TOP + s.y * CELL, CELL, CELL);
    }
    const head = snake.body[0];
    if (head) {
      let ex = head.x * CELL + 1;
      let ey = TOP + head.y * CELL + 1;
      if (snake.dir.x > 0) { ex = head.x * CELL + 2; ey = TOP + head.y * CELL + 1; }
      else if (snake.dir.x < 0) { ex = head.x * CELL + 1; ey = TOP + head.y * CELL + 1; }
      else if (snake.dir.y > 0) { ex = head.x * CELL + 1; ey = TOP + head.y * CELL + 2; }
      else { ex = head.x * CELL + 1; ey = TOP + head.y * CELL + 1; }
      ctx.fillStyle = BG;
      ctx.fillRect(ex, ey, 1, 1);
    }
    if (snake.state === 'paused') {
      ctx.fillStyle = BG;
      ctx.fillRect(21, 18, 42, 12);
      drawText(ctx, 'ПАУЗА', 42, 19, { size: 8, align: 'center' });
    }
  }

  function drawSms() {
    clearScreen(ctx);
    const now = performance.now();
    if (now < smsSentFlash) {
      drawText(ctx, 'СООБЩЕНИЕ', 42, 10, { size: 8, align: 'center' });
      drawText(ctx, 'ОТПРАВЛЕНО', 42, 23, { size: 9, align: 'center' });
      return;
    }
    if (smsConfirm) {
      drawText(ctx, 'ОЧИСТИТЬ ВСЁ?', 42, 7, { size: 8, align: 'center' });
      drawText(ctx, 'ТЕКСТ БУДЕТ УДАЛЁН', 42, 19, { size: 6, align: 'center' });
      drawText(ctx, 'НЕТ', 10, 34, { size: 8 });
      drawText(ctx, 'ДА', 74, 34, { size: 8, align: 'right' });
      return;
    }
    drawText(ctx, 'SMS', 2, 0, { size: 8 });
    drawText(ctx, smsText.length + '/' + SMS_MAX, 82, 1, { size: 7, align: 'right' });
    px(ctx, 0, 9, 84, 1);
    const lines = smsLines();
    for (let i = 0; i < lines.length; i++) {
      drawText(ctx, lines[i], 2, 11 + i * 9, { size: 7 });
    }
  }

  function drawRing() {
    clearScreen(ctx);
    drawText(ctx, 'РИНГТОН', 2, 0, { size: 8 });
    if (ring.playing && ring.current) {
      drawText(ctx, ring.current.name, 82, 1, { size: 7, align: 'right' });
    } else {
      drawText(ctx, 'СТОП', 82, 1, { size: 7, align: 'right' });
    }
    const bw = 5;
    const gap = 1;
    const startX = 3;
    const baseY = 41;
    const maxH = 26;
    for (let i = 0; i < ring.levels.length; i++) {
      const hgt = Math.round(ring.levels[i] * maxH);
      if (hgt > 0) px(ctx, startX + i * (bw + gap), baseY - hgt, bw, hgt);
    }
    px(ctx, 2, 42, 80, 1);
    if (!ring.playing) {
      ctx.fillStyle = BG;
      ctx.fillRect(8, 18, 68, 12);
      drawText(ctx, 'ОК — ИГРАТЬ', 42, 20, { size: 7, align: 'center' });
    }
  }

  function draw() {
    if (mode === 'snake') drawSnake();
    else if (mode === 'sms') drawSms();
    else drawRing();
  }

  // ---------- Mode / UI ----------
  function showGroup(name, on) {
    if (groups[name]) groups[name].hidden = !on;
  }

  function updateUi() {
    modeButtons.forEach((b) => {
      const on = b.dataset.mode === mode;
      b.classList.toggle('active', on);
      b.setAttribute('aria-pressed', on ? 'true' : 'false');
    });
    showGroup('snake', mode === 'snake');
    showGroup('sms', mode === 'sms' && !smsConfirm);
    showGroup('smsConfirm', mode === 'sms' && smsConfirm);
    showGroup('ring', mode === 'ring');

    btnStart.disabled = snake.state === 'running' || snake.state === 'paused';
    btnPause.disabled = snake.state === 'idle' || snake.state === 'over';
    btnPause.textContent = snake.state === 'paused' ? 'Продолжить' : 'Пауза';

    const smsLocked = smsConfirm || smsText.length === 0;
    btnSend.disabled = smsConfirm || smsText.trim().length === 0;
    btnDeleteChar.disabled = smsLocked;
    btnClear.disabled = smsLocked;

    btnPlay.disabled = ring.playing;
    btnStop.disabled = !ring.playing;

    let left = 'Меню';
    let right = 'ОК';
    if (mode === 'snake') {
      if (snake.state === 'running') right = 'Пауза';
      else if (snake.state === 'paused') right = 'Далее';
      else if (snake.state === 'over') right = 'Заново';
      else right = 'Старт';
    } else if (mode === 'sms') {
      if (smsConfirm) {
        left = 'Нет';
        right = 'Да';
      } else {
        right = 'Отпр.';
      }
    } else {
      right = ring.playing ? 'Стоп' : 'Играть';
    }
    softLeftEl.textContent = left;
    softRightEl.textContent = right;
    softLeftEl.setAttribute('aria-label', 'Левая софт-клавиша: ' + left);
    softRightEl.setAttribute('aria-label', 'Правая софт-клавиша: ' + right);

    if (mode === 'snake') {
      if (snake.state === 'idle') hintEl.textContent = 'OK или Пробел — старт. Стрелки, WASD или клавиши 2/4/6/8 — поворот.';
      else if (snake.state === 'running') hintEl.textContent = 'OK или Пробел — пауза. C — начать заново. 2/4/6/8 — руль.';
      else if (snake.state === 'paused') hintEl.textContent = 'OK или Пробел — продолжить. C — начать заново.';
      else hintEl.textContent = 'OK или Пробел — новая игра. C — тоже заново.';
      canvas.setAttribute('aria-label', 'Экран: игра Змейка, счёт ' + snake.score);
    } else if (mode === 'sms') {
      if (smsConfirm) hintEl.textContent = 'OK или Enter — очистить текст. Меню или Esc — отмена.';
      else hintEl.textContent = 'Буквы — с клавиатуры, 0–9 — мультитап. Backspace или C — удалить символ, Enter — отправить.';
      canvas.setAttribute('aria-label', 'Экран: SMS, введено ' + smsText.length + ' из ' + SMS_MAX + ' символов');
    } else {
      hintEl.textContent = 'OK или Пробел — играть или стоп. C — стоп. Играет классическая мелодия Nokia Tune.';
      canvas.setAttribute('aria-label', ring.playing ? 'Экран: визуализатор рингтона, играет' : 'Экран: визуализатор рингтона, остановлен');
    }
  }

  function setMode(next) {
    if (next === mode) {
      updateUi();
      return;
    }
    if (ring.playing) ringStop();
    if (snake.state === 'running') snake.state = 'paused';
    if (smsConfirm) smsConfirm = false;
    mode = next;
    if (mode === 'snake') {
      let st = 'готов к старту';
      if (snake.state === 'paused') st = 'пауза';
      else if (snake.state === 'over') st = 'игра окончена, счёт ' + snake.score;
      setStatus('Змейка: ' + st);
    } else if (mode === 'sms') {
      setStatus('SMS: ' + smsText.length + '/' + SMS_MAX + ' символов');
    } else {
      setStatus('Рингтон: остановлено — нажмите ОК');
    }
    updateUi();
  }

  function nextMode() {
    if (mode === 'snake') return 'sms';
    if (mode === 'sms') return 'ring';
    return 'snake';
  }

  function softRightAction() {
    if (mode === 'snake') {
      snakePrimary();
    } else if (mode === 'sms') {
      if (smsConfirm) smsConfirmYes();
      else smsSend();
    } else {
      if (ring.playing) ringStop();
      else ringPlay();
    }
  }

  function keyCAction() {
    if (mode === 'snake') {
      restartSnake();
    } else if (mode === 'sms') {
      if (smsConfirm) smsConfirmNo();
      else smsDeleteChar();
    } else {
      if (ring.playing) ringStop();
      else setStatus('Рингтон: уже остановлено');
    }
  }

  function navUpAction() {
    if (mode === 'snake') steer(0, -1);
  }

  function navDownAction() {
    if (mode === 'snake') steer(0, 1);
  }

  function numKeyAction(k) {
    if (mode === 'snake') {
      if (k === '2') steer(0, -1);
      else if (k === '8') steer(0, 1);
      else if (k === '4') steer(-1, 0);
      else if (k === '6') steer(1, 0);
      else if (k === '5') snakePrimary();
    } else if (mode === 'sms') {
      if (!smsConfirm) smsKey(k);
    } else if (k === '5') {
      if (ring.playing) ringStop();
      else ringPlay();
    }
  }

  // ---------- Events ----------
  modeButtons.forEach((b) => {
    b.addEventListener('click', () => setMode(b.dataset.mode));
  });

  document.querySelectorAll('.num-key').forEach((b) => {
    b.addEventListener('click', () => numKeyAction(b.dataset.key));
  });

  softLeftEl.addEventListener('click', () => {
    if (mode === 'sms' && smsConfirm) smsConfirmNo();
    else setMode(nextMode());
  });
  softRightEl.addEventListener('click', softRightAction);
  document.getElementById('keyC').addEventListener('click', keyCAction);
  document.getElementById('navUp').addEventListener('click', navUpAction);
  document.getElementById('navDown').addEventListener('click', navDownAction);

  btnStart.addEventListener('click', startSnake);
  btnPause.addEventListener('click', () => {
    if (snake.state === 'running' || snake.state === 'paused') snakePrimary();
  });
  btnRestart.addEventListener('click', restartSnake);
  btnSend.addEventListener('click', smsSend);
  btnDeleteChar.addEventListener('click', smsDeleteChar);
  btnClear.addEventListener('click', smsClearRequest);
  btnYes.addEventListener('click', smsConfirmYes);
  btnNo.addEventListener('click', smsConfirmNo);
  btnPlay.addEventListener('click', ringPlay);
  btnStop.addEventListener('click', ringStop);

  document.addEventListener('click', (e) => {
    if (e.detail > 0 && e.target instanceof Element) {
      const btn = e.target.closest('button');
      if (btn) btn.blur();
    }
  });

  const RU_BY_CODE = {
    KeyQ: 'й', KeyW: 'ц', KeyE: 'у', KeyR: 'к', KeyT: 'е', KeyY: 'н', KeyU: 'г', KeyI: 'ш', KeyO: 'щ', KeyP: 'з',
    BracketLeft: 'х', BracketRight: 'ъ',
    KeyA: 'ф', KeyS: 'ы', KeyD: 'в', KeyF: 'а', KeyG: 'п', KeyH: 'р', KeyJ: 'о', KeyK: 'л', KeyL: 'д',
    Semicolon: 'ж', Quote: 'э',
    KeyZ: 'я', KeyX: 'ч', KeyC: 'с', KeyV: 'м', KeyB: 'и', KeyN: 'т', KeyM: 'ь',
    Comma: 'б', Period: 'ю', Slash: '.', Backquote: 'ё'
  };

  document.addEventListener('keydown', (e) => {
    const target = e.target;
    const focusedButton = target && target.closest ? target.closest('button') : null;
    const isNativeActivation = focusedButton && (e.code === 'Enter' || e.code === 'NumpadEnter' || e.code === 'Space');
    if (isNativeActivation) return;

    const code = e.code;

    if (code === 'Escape') {
      e.preventDefault();
      if (mode === 'sms' && smsConfirm) smsConfirmNo();
      else setMode(nextMode());
      return;
    }

    if (mode === 'snake') {
      if (code === 'ArrowUp' || code === 'KeyW' || code === 'Digit2' || code === 'Numpad2') { e.preventDefault(); steer(0, -1); return; }
      if (code === 'ArrowDown' || code === 'KeyS' || code === 'Digit8' || code === 'Numpad8') { e.preventDefault(); steer(0, 1); return; }
      if (code === 'ArrowLeft' || code === 'KeyA' || code === 'Digit4' || code === 'Numpad4') { e.preventDefault(); steer(-1, 0); return; }
      if (code === 'ArrowRight' || code === 'KeyD' || code === 'Digit6' || code === 'Numpad6') { e.preventDefault(); steer(1, 0); return; }
      if (code === 'Space' || code === 'Enter' || code === 'NumpadEnter' || code === 'Digit5' || code === 'Numpad5') { e.preventDefault(); snakePrimary(); return; }
      if (code === 'KeyC' || code === 'KeyR') { e.preventDefault(); restartSnake(); return; }
      return;
    }

    if (mode === 'sms') {
      if (smsConfirm) {
        if (code === 'Enter' || code === 'NumpadEnter') { e.preventDefault(); smsConfirmYes(); }
        else if (code === 'Backspace' || code === 'KeyC') { e.preventDefault(); smsConfirmNo(); }
        return;
      }
      if (code === 'Enter' || code === 'NumpadEnter') { e.preventDefault(); smsSend(); return; }
      if (code === 'Backspace') { e.preventDefault(); smsDeleteChar(); return; }
      if (code === 'Delete') { e.preventDefault(); smsClearRequest(); return; }
      if (code === 'Space') { e.preventDefault(); smsAddChar(' '); return; }
      let digit = null;
      if (/^Digit[0-9]$/.test(code)) digit = code.slice(5);
      else if (/^Numpad[0-9]$/.test(code)) digit = code.slice(6);
      if (digit !== null) {
        e.preventDefault();
        if (!e.repeat) smsKey(digit);
        return;
      }
      if (code === 'NumpadMultiply') { e.preventDefault(); if (!e.repeat) smsKey('*'); return; }
      if (code === 'NumpadDecimal') { e.preventDefault(); if (!e.repeat) smsKey('#'); return; }
      const ru = RU_BY_CODE[code];
      if (ru) { e.preventDefault(); smsAddChar(ru); return; }
      return;
    }

    if (code === 'Space' || code === 'Enter' || code === 'NumpadEnter') {
      e.preventDefault();
      if (ring.playing) ringStop();
      else ringPlay();
      return;
    }
    if (code === 'KeyC') { e.preventDefault(); ringStop(); return; }
    if (code === 'KeyP') { e.preventDefault(); if (ring.playing) ringStop(); else ringPlay(); return; }
  });

  // ---------- Main loop ----------
  let lastTs = 0;
  function frame(ts) {
    if (!lastTs) lastTs = ts;
    const dt = Math.min(80, ts - lastTs);
    lastTs = ts;
    if (mode === 'snake') updateSnake(dt);
    else if (mode === 'ring') updateRingVis(dt);
    draw();
    requestAnimationFrame(frame);
  }

  resetSnake();
  updateUi();
  setStatus('Змейка: готов к старту');
  requestAnimationFrame(frame);
})();
