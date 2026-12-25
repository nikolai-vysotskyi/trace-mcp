(() => {
  'use strict';

  const W = 84;
  const H = 48;
  const LCD_BG = '#b9d46b';
  const INK = '#1e2b15';
  const canvas = document.getElementById('screen');
  const ctx = canvas.getContext('2d');
  ctx.imageSmoothingEnabled = false;

  function setFont(size, bold) {
    if (bold === undefined) bold = true;
    ctx.font = (bold ? 'bold ' : '') + size + 'px monospace';
    ctx.textBaseline = 'top';
  }

  function clearScreen() {
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(0, 0, W, H);
  }

  function text(str, x, y, size, bold, align, color) {
    if (size === undefined) size = 7;
    if (bold === undefined) bold = true;
    if (align === undefined) align = 'left';
    if (color === undefined) color = INK;
    setFont(size, bold);
    ctx.fillStyle = color;
    ctx.textAlign = align;
    ctx.fillText(str, x, y);
    ctx.textAlign = 'left';
  }

  function px(x, y, w, h, color) {
    ctx.fillStyle = color === undefined ? INK : color;
    ctx.fillRect(x, y, w, h);
  }

  function spacedText(str, centerX, y, size, spacing, color) {
    if (color === undefined) color = INK;
    setFont(size, true);
    ctx.fillStyle = color;
    const widths = [];
    let total = 0;
    for (let i = 0; i < str.length; i++) {
      const w = ctx.measureText(str[i]).width;
      widths.push(w);
      total += w;
      if (i < str.length - 1) total += spacing;
    }
    let x = centerX - total / 2;
    for (let i = 0; i < str.length; i++) {
      ctx.fillText(str[i], x, y);
      x += widths[i] + spacing;
    }
  }

  function wrapText(str, maxWidth, size, bold) {
    setFont(size, bold);
    const lines = [];
    let line = '';
    for (let i = 0; i < str.length; i++) {
      const ch = str[i];
      const test = line + ch;
      if (line !== '' && ctx.measureText(test).width > maxWidth) {
        lines.push(line);
        line = ch;
      } else {
        line = test;
      }
    }
    lines.push(line);
    return lines;
  }

  function drawSoftLabels(left, right, color) {
    if (left) text(left, 3, 41, 6, true, 'left', color);
    if (right) text(right, W - 3, 41, 6, true, 'right', color);
  }

  function drawSignal(x, y, color) {
    if (color === undefined) color = INK;
    for (let i = 0; i < 4; i++) {
      px(x + i * 3, y + 5 - (i + 1), 2, i + 1, color);
    }
  }

  function drawBattery(x, y, color) {
    if (color === undefined) color = INK;
    px(x, y + 1, 10, 1, color);
    px(x, y + 5, 10, 1, color);
    px(x, y + 2, 1, 4, color);
    px(x + 9, y + 2, 1, 4, color);
    px(x + 10, y + 3, 1, 2, color);
    px(x + 2, y + 3, 6, 2, color);
  }

  function drawMenuIcon(id, x, y, color) {
    if (id === 'snake') {
      px(x, y + 3, 2, 1, color);
      px(x + 1, y + 2, 1, 1, color);
      px(x + 2, y + 2, 2, 1, color);
      px(x + 3, y + 1, 1, 2, color);
      px(x + 4, y + 1, 1, 1, color);
    } else if (id === 'sms') {
      px(x, y + 1, 6, 1, color);
      px(x, y + 2, 1, 2, color);
      px(x + 5, y + 2, 1, 2, color);
      px(x, y + 4, 6, 1, color);
      px(x + 1, y + 2, 1, 1, color);
      px(x + 2, y + 3, 1, 1, color);
      px(x + 3, y + 3, 1, 1, color);
      px(x + 4, y + 2, 1, 1, color);
    } else if (id === 'ringtone') {
      px(x + 3, y, 1, 5, color);
      px(x + 4, y, 2, 1, color);
      px(x + 1, y + 3, 2, 2, color);
    } else {
      px(x + 2, y, 1, 1, color);
      px(x + 2, y + 2, 1, 3, color);
      px(x + 1, y + 2, 1, 1, color);
      px(x + 3, y + 2, 1, 1, color);
    }
  }

  const MENU = [
    { id: 'snake', label: 'Змейка' },
    { id: 'sms', label: 'SMS' },
    { id: 'ringtone', label: 'Рингтон' },
    { id: 'info', label: 'О телефоне' },
  ];

  function createSmsState() {
    return { text: '', lastKey: null, lastTime: 0, cycleIndex: 0, status: 'edit', sentAt: 0 };
  }

  const state = {
    mode: 'home',
    menuIndex: 0,
    snake: null,
    sms: createSmsState(),
    now: performance.now(),
  };

  let audioCtx = null;
  let analyser = null;
  let masterGain = null;
  let freqData = null;
  const ring = {
    playing: false,
    noteIndex: 0,
    timer: null,
    currentOsc: null,
    currentGain: null,
    gen: 0,
  };

  const TUNE = [
    { m: 76, d: 0.16 },
    { m: 74, d: 0.16 },
    { m: 78, d: 0.16 },
    { m: 80, d: 0.16 },
    { m: 83, d: 0.3 },
    { m: 81, d: 0.16 },
    { m: 85, d: 0.16 },
    { m: 88, d: 0.16 },
    { m: 81, d: 0.16 },
    { m: 85, d: 0.16 },
    { m: 88, d: 0.16 },
    { m: 93, d: 0.16 },
    { m: 95, d: 0.16 },
    { m: 97, d: 0.16 },
    { m: 100, d: 0.3 },
    { m: 93, d: 0.3 },
  ];

  function midiToFreq(m) {
    return 440 * Math.pow(2, (m - 69) / 12);
  }

  function ensureAudio() {
    if (!audioCtx) {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return false;
      audioCtx = new AC();
      masterGain = audioCtx.createGain();
      masterGain.gain.value = 0.55;
      analyser = audioCtx.createAnalyser();
      analyser.fftSize = 512;
      analyser.smoothingTimeConstant = 0.8;
      freqData = new Uint8Array(analyser.frequencyBinCount);
      masterGain.connect(analyser);
      analyser.connect(audioCtx.destination);
    }
    if (audioCtx.state === 'suspended') audioCtx.resume();
    return true;
  }

  function scheduleNote(gen) {
    if (!ring.playing || gen !== ring.gen || !audioCtx) return;
    const note = TUNE[ring.noteIndex % TUNE.length];
    ring.noteIndex++;
    const t = audioCtx.currentTime + 0.03;
    const dur = note.d;
    const osc = audioCtx.createOscillator();
    const g = audioCtx.createGain();
    osc.type = 'square';
    osc.frequency.setValueAtTime(midiToFreq(note.m), t);
    g.gain.setValueAtTime(0.0001, t);
    g.gain.exponentialRampToValueAtTime(0.13, t + 0.012);
    g.gain.setValueAtTime(0.13, t + Math.max(0.02, dur * 0.62));
    g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
    osc.connect(g);
    g.connect(masterGain);
    osc.start(t);
    osc.stop(t + dur + 0.03);
    ring.currentOsc = osc;
    ring.currentGain = g;
    osc.onended = () => {
      try {
        osc.disconnect();
      } catch (e) {}
      try {
        g.disconnect();
      } catch (e) {}
    };
    ring.timer = setTimeout(() => scheduleNote(gen), dur * 1000);
  }

  function startRingtone() {
    if (ring.playing) return;
    if (!ensureAudio()) return;
    ring.playing = true;
    ring.noteIndex = 0;
    ring.gen++;
    scheduleNote(ring.gen);
  }

  function stopRingtone() {
    ring.playing = false;
    ring.gen++;
    if (ring.timer) {
      clearTimeout(ring.timer);
      ring.timer = null;
    }
    if (ring.currentOsc) {
      try {
        ring.currentOsc.stop();
      } catch (e) {}
      try {
        ring.currentOsc.disconnect();
      } catch (e) {}
      ring.currentOsc = null;
    }
    if (ring.currentGain) {
      try {
        ring.currentGain.disconnect();
      } catch (e) {}
      ring.currentGain = null;
    }
  }

  function getHighScore() {
    try {
      const v = parseInt(localStorage.getItem('nokia3310_snake_high') || '0', 10);
      return v > 0 ? v : 0;
    } catch (e) {
      return 0;
    }
  }

  function setHighScore(v) {
    try {
      localStorage.setItem('nokia3310_snake_high', String(v));
    } catch (e) {}
  }

  function placeFood(s) {
    for (let tries = 0; tries < 1000; tries++) {
      const x = Math.floor(Math.random() * s.cols);
      const y = Math.floor(Math.random() * s.rows);
      let busy = false;
      for (let i = 0; i < s.body.length; i++) {
        if (s.body[i].x === x && s.body[i].y === y) busy = true;
      }
      if (!busy) {
        s.food = { x: x, y: y };
        return;
      }
    }
  }

  function newSnake() {
    const s = {
      cols: 28,
      rows: 11,
      offsetY: 8,
      cell: 3,
      body: [
        { x: 6, y: 5 },
        { x: 5, y: 5 },
        { x: 4, y: 5 },
      ],
      dir: { x: 1, y: 0 },
      pendingDir: { x: 1, y: 0 },
      food: { x: 15, y: 5 },
      score: 0,
      high: getHighScore(),
      gameOver: false,
      paused: false,
      acc: 0,
      interval: 140,
    };
    placeFood(s);
    return s;
  }

  function startSnake() {
    stopRingtone();
    state.snake = newSnake();
    state.mode = 'snake';
  }

  function toggleSnakePause() {
    const s = state.snake;
    if (!s || s.gameOver) return;
    s.paused = !s.paused;
    s.acc = 0;
  }

  function setSnakeDir(x, y) {
    const s = state.snake;
    if (!s || s.gameOver) return;
    if (s.dir.x === -x && s.dir.y === -y) return;
    s.pendingDir = { x: x, y: y };
  }

  function snakeStep() {
    const s = state.snake;
    if (!s || s.gameOver || s.paused) return;
    s.dir = s.pendingDir;
    const head = { x: s.body[0].x + s.dir.x, y: s.body[0].y + s.dir.y };
    const willEat = head.x === s.food.x && head.y === s.food.y;
    const hitWall = head.x < 0 || head.y < 0 || head.x >= s.cols || head.y >= s.rows;
    let hitSelf = false;
    const limit = willEat ? s.body.length : s.body.length - 1;
    for (let i = 0; i < limit; i++) {
      if (s.body[i].x === head.x && s.body[i].y === head.y) hitSelf = true;
    }
    if (hitWall || hitSelf) {
      s.gameOver = true;
      if (s.score > s.high) {
        s.high = s.score;
        setHighScore(s.high);
      }
      return;
    }
    s.body.unshift(head);
    if (willEat) {
      s.score++;
      if (s.score > s.high) {
        s.high = s.score;
        setHighScore(s.high);
      }
      placeFood(s);
      s.interval = Math.max(65, 140 - s.score * 4);
      s.acc = 0;
    } else {
      s.body.pop();
    }
  }

  const MULTITAP = {
    1: '.,?!-',
    2: 'АБВГ',
    3: 'ДЕЖЗ',
    4: 'ИЙКЛ',
    5: 'МНОП',
    6: 'РСТУ',
    7: 'ФХЦЧ',
    8: 'ШЩЪЫ',
    9: 'ЬЭЮЯ',
    0: ' ',
    '*': '+',
    '#': ' ',
  };

  function appendSmsChar(ch) {
    const sms = state.sms;
    if (sms.text.length >= 160) return;
    sms.text += ch;
  }

  function smsInputDigit(key) {
    const sms = state.sms;
    if (sms.status !== 'edit') return;
    const group = MULTITAP[key];
    if (!group) return;
    const now = performance.now();
    if (group.length === 1) {
      appendSmsChar(group[0]);
      sms.lastKey = null;
      return;
    }
    if (sms.lastKey === key && now - sms.lastTime < 1000 && sms.text.length > 0) {
      const idx = (sms.cycleIndex + 1) % group.length;
      sms.cycleIndex = idx;
      sms.text = sms.text.slice(0, -1) + group[idx];
      if (sms.text.length > 160) sms.text = sms.text.slice(0, 160);
    } else {
      sms.cycleIndex = 0;
      appendSmsChar(group[0]);
    }
    sms.lastKey = key;
    sms.lastTime = now;
  }

  function smsAppendKeyboard(ch) {
    const sms = state.sms;
    if (sms.status !== 'edit') return;
    if (sms.text.length >= 160) return;
    sms.text += ch;
    sms.lastKey = null;
  }

  function smsBackspace() {
    const sms = state.sms;
    if (sms.status !== 'edit') return;
    sms.text = sms.text.slice(0, -1);
    sms.lastKey = null;
  }

  function smsSend() {
    const sms = state.sms;
    if (sms.status !== 'edit' || sms.text.trim() === '') return;
    sms.status = 'sending';
    sms.sentAt = performance.now();
    sms.lastKey = null;
  }

  function renderHome() {
    clearScreen();
    const d = new Date();
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    text(hh + ':' + mm, W / 2, 1, 6, true, 'center');
    drawSignal(2, 1);
    drawBattery(72, 1);
    spacedText('NOKIA', W / 2, 15, 13, 1.5);
    text('3310', W / 2, 31, 7, true, 'center');
    drawSoftLabels('Меню', 'SMS');
  }

  function renderMenu() {
    clearScreen();
    text('Меню', 3, 1, 7, true);
    px(0, 9, W, 1, INK);
    for (let i = 0; i < MENU.length; i++) {
      const y = 11 + i * 7;
      const selected = i === state.menuIndex;
      if (selected) px(1, y - 1, W - 2, 7, INK);
      const col = selected ? LCD_BG : INK;
      drawMenuIcon(MENU[i].id, 4, y, col);
      text(MENU[i].label, 13, y, 6, true, 'left', col);
    }
    drawSoftLabels('Выбрать', 'Назад');
  }

  function renderSnake() {
    clearScreen();
    const s = state.snake;
    if (!s) return;
    text('Змейка ' + s.score, 2, 1, 6, true);
    text('Рек ' + s.high, W - 2, 1, 6, true, 'right');
    px(0, 7, W, 1, INK);
    const fx = s.food.x * s.cell;
    const fy = s.offsetY + s.food.y * s.cell;
    px(fx, fy + 1, 3, 1, INK);
    px(fx + 1, fy, 1, 3, INK);
    for (let i = 0; i < s.body.length; i++) {
      const seg = s.body[i];
      px(seg.x * s.cell, s.offsetY + seg.y * s.cell, 3, 3, INK);
    }
    if (s.gameOver) {
      ctx.globalAlpha = 0.86;
      px(0, 0, W, H, INK);
      ctx.globalAlpha = 1;
      text('Игра окончена', W / 2, 11, 7, true, 'center', LCD_BG);
      text('Счёт: ' + s.score, W / 2, 21, 6, true, 'center', LCD_BG);
      text('Рекорд: ' + s.high, W / 2, 28, 6, true, 'center', LCD_BG);
      drawSoftLabels('Играть', 'Выход', LCD_BG);
    } else if (s.paused) {
      ctx.globalAlpha = 0.86;
      px(0, 0, W, H, INK);
      ctx.globalAlpha = 1;
      text('ПАУЗА', W / 2, 14, 8, true, 'center', LCD_BG);
      text('Счёт: ' + s.score, W / 2, 26, 6, true, 'center', LCD_BG);
      drawSoftLabels('Продолж', 'Выход', LCD_BG);
    } else {
      drawSoftLabels('Пауза', 'Выход');
    }
  }

  function renderSms(now) {
    clearScreen();
    const sms = state.sms;
    text('SMS', 3, 1, 7, true);
    text(sms.text.length + '/160', W - 3, 1, 6, true, 'right');
    px(0, 9, W, 1, INK);
    if (sms.status === 'sending') {
      const elapsed = now - sms.sentAt;
      const progress = Math.min(1, elapsed / 1100);
      text('Отправка', W / 2, 14, 7, true, 'center');
      const dots = '.'.repeat(1 + Math.floor((now / 250) % 3));
      text(dots, W / 2, 24, 8, true, 'center');
      px(10, 35, 64, 5, INK);
      px(11, 36, 62, 3, LCD_BG);
      px(11, 36, Math.round(62 * progress), 3, INK);
      drawSoftLabels('', 'Отмена');
      return;
    }
    if (sms.status === 'sent') {
      text('Отправлено!', W / 2, 16, 8, true, 'center');
      drawMenuIcon('sms', W / 2 - 3, 29, INK);
      drawSoftLabels('ОК', '');
      return;
    }
    const lines = wrapText(sms.text, 78, 6, true);
    const show = lines.slice(-4);
    const startY = 12;
    if (sms.text.length === 0) {
      ctx.globalAlpha = 0.5;
      text('Введите текст', 7, startY, 6, true);
      ctx.globalAlpha = 1;
    } else {
      for (let i = 0; i < show.length; i++) {
        text(show[i], 3, startY + i * 7, 6, true);
      }
    }
    const lineIndex = show.length - 1;
    let cursorX = 3;
    if (sms.text.length > 0) {
      setFont(6, true);
      cursorX = 3 + ctx.measureText(show[lineIndex]).width;
    }
    if (Math.floor(now / 500) % 2 === 0 && cursorX < W - 3) {
      px(Math.round(cursorX), startY + lineIndex * 7, 1, 6, INK);
    }
    drawSoftLabels('Отпр', 'Назад');
  }

  function renderRingtone() {
    clearScreen();
    text('Рингтон', 3, 1, 7, true);
    text('Nokia Tune', W - 3, 2, 6, true, 'right');
    px(0, 9, W, 1, INK);
    const bars = 12;
    const barW = 4;
    const gap = (W - bars * barW) / (bars - 1);
    const baseY = 37;
    const maxH = 25;
    if (ring.playing && analyser && freqData) {
      analyser.getByteFrequencyData(freqData);
      for (let i = 0; i < bars; i++) {
        const idx = 3 + Math.floor((i / (bars - 1)) * 39);
        const v = freqData[idx] || 0;
        const h = Math.max(2, Math.round((v / 255) * maxH));
        const x = Math.round(i * (barW + gap));
        px(x, baseY - h, barW, h, INK);
      }
      px(2, baseY, W - 4, 1, INK);
    } else {
      text('Нажмите Играть', W / 2, 21, 6, true, 'center');
      for (let i = 0; i < bars; i++) {
        const x = Math.round(i * (barW + gap));
        const h = 2 + (i % 3);
        px(x, baseY - h, barW, h, INK);
      }
      px(2, baseY, W - 4, 1, INK);
    }
    drawSoftLabels(ring.playing ? 'Стоп' : 'Играть', 'Назад');
  }

  function renderInfo() {
    clearScreen();
    text('О телефоне', 3, 1, 7, true);
    px(0, 9, W, 1, INK);
    text('Nokia 3310', W / 2, 13, 7, true, 'center');
    text('Экран 84x48', W / 2, 22, 6, true, 'center');
    text('Змейка, SMS, Рингтон', W / 2, 30, 6, true, 'center');
    drawSoftLabels('', 'Назад');
  }

  function render(now) {
    if (state.mode === 'home') renderHome(now);
    else if (state.mode === 'menu') renderMenu();
    else if (state.mode === 'snake') renderSnake();
    else if (state.mode === 'sms') renderSms(now);
    else if (state.mode === 'ringtone') renderRingtone();
    else if (state.mode === 'info') renderInfo();
  }

  function openHome() {
    stopRingtone();
    state.snake = null;
    state.mode = 'home';
  }

  function openMenu(reset) {
    stopRingtone();
    state.snake = null;
    state.mode = 'menu';
    if (reset) state.menuIndex = 0;
  }

  function startSms() {
    stopRingtone();
    state.snake = null;
    state.sms = createSmsState();
    state.mode = 'sms';
  }

  function openRingtone() {
    stopRingtone();
    state.snake = null;
    state.mode = 'ringtone';
  }

  function openInfo() {
    stopRingtone();
    state.snake = null;
    state.mode = 'info';
  }

  function activateMenuItem() {
    const item = MENU[state.menuIndex];
    if (item.id === 'snake') startSnake();
    else if (item.id === 'sms') startSms();
    else if (item.id === 'ringtone') openRingtone();
    else openInfo();
  }

  function toggleRingtone() {
    if (ring.playing) stopRingtone();
    else startRingtone();
  }

  function handleNavKey(key) {
    const mode = state.mode;
    if (mode === 'home') {
      if (key === 'select' || key === 'soft-left' || key === 'up' || key === 'down') openMenu(true);
      else if (key === 'soft-right') startSms();
      return;
    }
    if (mode === 'menu') {
      if (key === 'up') state.menuIndex = (state.menuIndex + MENU.length - 1) % MENU.length;
      else if (key === 'down') state.menuIndex = (state.menuIndex + 1) % MENU.length;
      else if (key === 'select' || key === 'soft-left') activateMenuItem();
      else if (key === 'soft-right' || key === 'left') state.mode = 'home';
      return;
    }
    if (mode === 'snake') {
      const s = state.snake;
      if (!s) return;
      if (s.gameOver) {
        if (key === 'soft-left' || key === 'select' || key === 'left') startSnake();
        else if (key === 'soft-right' || key === 'right') {
          state.snake = null;
          state.mode = 'menu';
        }
        return;
      }
      if (key === 'up') setSnakeDir(0, -1);
      else if (key === 'down') setSnakeDir(0, 1);
      else if (key === 'left') setSnakeDir(-1, 0);
      else if (key === 'right') setSnakeDir(1, 0);
      else if (key === 'select' || key === 'soft-left') toggleSnakePause();
      else if (key === 'soft-right') {
        state.snake = null;
        state.mode = 'menu';
      }
      return;
    }
    if (mode === 'sms') {
      const sms = state.sms;
      if (sms.status === 'sending') {
        if (key === 'soft-right' || key === 'left') sms.status = 'edit';
        return;
      }
      if (sms.status === 'sent') {
        if (key === 'soft-left' || key === 'soft-right' || key === 'select' || key === 'left')
          openMenu();
        return;
      }
      if (key === 'soft-left' || key === 'select') smsSend();
      else if (key === 'soft-right' || key === 'left') openMenu();
      return;
    }
    if (mode === 'ringtone') {
      if (key === 'soft-left' || key === 'select') toggleRingtone();
      else if (key === 'soft-right' || key === 'left') {
        stopRingtone();
        openMenu();
      }
      return;
    }
    if (mode === 'info') {
      if (key === 'soft-right' || key === 'left' || key === 'select') openMenu();
      return;
    }
  }

  function handleKey(key) {
    if (
      key === 'up' ||
      key === 'down' ||
      key === 'left' ||
      key === 'right' ||
      key === 'select' ||
      key === 'soft-left' ||
      key === 'soft-right'
    ) {
      handleNavKey(key);
      return;
    }
    if (state.mode === 'snake') {
      if (key === '2') setSnakeDir(0, -1);
      else if (key === '8') setSnakeDir(0, 1);
      else if (key === '4') setSnakeDir(-1, 0);
      else if (key === '6') setSnakeDir(1, 0);
      else if (key === '5') toggleSnakePause();
    } else if (state.mode === 'sms') {
      smsInputDigit(key);
    } else if (state.mode === 'ringtone') {
      if (key === '5') toggleRingtone();
    }
  }

  function handleSmsPhysical(e) {
    const sms = state.sms;
    if (sms.status !== 'edit') return false;
    const key = e.key;
    if (key === 'Backspace') {
      e.preventDefault();
      smsBackspace();
      return true;
    }
    if (key === ' ') {
      e.preventDefault();
      smsAppendKeyboard(' ');
      return true;
    }
    if (key === 'Enter') {
      e.preventDefault();
      smsSend();
      return true;
    }
    if (key === 'Escape') {
      e.preventDefault();
      openMenu();
      return true;
    }
    if (key.length === 1 && /[a-zа-яё]/i.test(key)) {
      e.preventDefault();
      smsAppendKeyboard(key.toUpperCase());
      return true;
    }
    return false;
  }

  function onKeyDown(e) {
    if (state.mode === 'sms') {
      if (handleSmsPhysical(e)) return;
    }
    const key = e.key;
    if (state.mode === 'snake' && key === ' ') {
      e.preventDefault();
      toggleSnakePause();
      return;
    }
    if (state.mode === 'ringtone' && (key === ' ' || key === 'Enter')) {
      e.preventDefault();
      toggleRingtone();
      return;
    }
    if (state.mode === 'snake') {
      const l = key.toLowerCase();
      if (l === 'w') {
        e.preventDefault();
        setSnakeDir(0, -1);
        return;
      }
      if (l === 's') {
        e.preventDefault();
        setSnakeDir(0, 1);
        return;
      }
      if (l === 'a') {
        e.preventDefault();
        setSnakeDir(-1, 0);
        return;
      }
      if (l === 'd') {
        e.preventDefault();
        setSnakeDir(1, 0);
        return;
      }
    }
    let nav = null;
    if (key === 'ArrowUp') nav = 'up';
    else if (key === 'ArrowDown') nav = 'down';
    else if (key === 'ArrowLeft') nav = 'left';
    else if (key === 'ArrowRight') nav = 'right';
    else if (key === 'Enter') nav = 'select';
    else if (key === 'Escape' || key === 'Backspace') nav = 'soft-right';
    if (nav) {
      e.preventDefault();
      handleNavKey(nav);
      return;
    }
    if (key.length === 1 && '0123456789*#'.indexOf(key) !== -1) {
      e.preventDefault();
      handleKey(key);
    }
  }

  const buttons = document.querySelectorAll('[data-key]');
  for (let i = 0; i < buttons.length; i++) {
    buttons[i].addEventListener('click', function () {
      const k = this.getAttribute('data-key');
      this.blur();
      handleKey(k);
    });
  }
  document.addEventListener('keydown', onKeyDown);

  let lastFrame = performance.now();
  function frame(now) {
    const dt = Math.min(100, now - lastFrame);
    lastFrame = now;
    state.now = now;
    if (state.mode === 'snake' && state.snake) {
      const s = state.snake;
      if (!s.paused && !s.gameOver) {
        s.acc += dt;
        while (s.acc >= s.interval) {
          s.acc -= s.interval;
          snakeStep();
          if (s.gameOver) {
            s.acc = 0;
            break;
          }
        }
      }
    }
    if (state.mode === 'sms' && state.sms.status === 'sending') {
      if (now - state.sms.sentAt > 1100) {
        state.sms.status = 'sent';
        state.sms.sentAt = now;
      }
    }
    render(now);
    requestAnimationFrame(frame);
  }
  requestAnimationFrame(frame);
})();
