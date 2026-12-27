(function () {
  'use strict';

  /* ============ палитра и сетка пиксельного экрана ============ */
  var INK = '#14200b', BG = '#b3d43f';
  var INK_RGB = [20, 32, 11], BG_RGB = [179, 212, 63];
  var GRID = { w: 60, h: 36 };
  var FONT = '"Trebuchet MS","Segoe UI",system-ui,sans-serif';
  var WD = ['вс', 'пн', 'вт', 'ср', 'чт', 'пт', 'сб'];
  var MO = ['янв', 'фев', 'мар', 'апр', 'мая', 'июн', 'июл', 'авг', 'сен', 'окт', 'ноя', 'дек'];

  var canvas = document.getElementById('lcd');
  var ctx = canvas.getContext('2d', { alpha: false });
  var screenBox = document.getElementById('screen');
  var statusEl = document.getElementById('status');
  var soundBtn = document.querySelector('[data-act="sound"]');
  var phoneKeys = {};

  var S = 4, FS = 12, FSB = 16;

  function fit() {
    var r = screenBox.getBoundingClientRect();
    var dpr = Math.min(2, window.devicePixelRatio || 1);
    var w = Math.max(150, Math.round(r.width * dpr));
    var h = Math.max(90, Math.round(r.height * dpr));
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
    S = w / GRID.w;
    FS = Math.max(11 * dpr, Math.round(3.2 * S));
    FSB = Math.max(13 * dpr, Math.round(4.5 * S));
  }

  function fontOf(px) { return 'bold ' + Math.round(px) + 'px ' + FONT; }

  function rect(x, y, w, h, ink) {
    ctx.fillStyle = ink === false ? BG : INK;
    var X = Math.round(x * S), Y = Math.round(y * S);
    ctx.fillRect(X, Y, Math.max(1, Math.round((x + w) * S) - X), Math.max(1, Math.round((y + h) * S) - Y));
  }

  function label(str, x, y, size, align, ink) {
    ctx.fillStyle = ink === false ? BG : INK;
    ctx.font = fontOf(size);
    ctx.textAlign = align || 'left';
    ctx.textBaseline = 'alphabetic';
    ctx.fillText(String(str), Math.round(x * S), Math.round(y * S));
  }

  function threshold() {
    var img = ctx.getImageData(0, 0, canvas.width, canvas.height), d = img.data;
    for (var i = 0; i < d.length; i += 4) {
      var l = d[i] * 0.299 + d[i + 1] * 0.587 + d[i + 2] * 0.114;
      if (l < 128) { d[i] = INK_RGB[0]; d[i + 1] = INK_RGB[1]; d[i + 2] = INK_RGB[2]; }
      else { d[i] = BG_RGB[0]; d[i + 1] = BG_RGB[1]; d[i + 2] = BG_RGB[2]; }
      d[i + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
  }

  function wrapText(str, size, maxW) {
    ctx.font = fontOf(size);
    var words = String(str).split(' '), lines = [], line = '';
    function mw(t) { return ctx.measureText(t).width; }
    for (var i = 0; i < words.length; i++) {
      var test = line ? line + ' ' + words[i] : words[i];
      if (mw(test) <= maxW) { line = test; continue; }
      if (line) { lines.push(line); line = ''; }
      var word = words[i];
      while (mw(word) > maxW && word.length > 1) {
        var cut = word.length;
        while (cut > 1 && mw(word.slice(0, cut)) > maxW) { cut--; }
        lines.push(word.slice(0, cut));
        word = word.slice(cut);
      }
      line = word;
    }
    if (line) { lines.push(line); }
    return lines;
  }

  function pad2(n) { return (n < 10 ? '0' : '') + n; }

  /* ============ звук ============ */
  var audio = { ctx: null, master: null, analyser: null, ring: null, beep: null, freq: null, time: null };

  function ensureAudio() {
    if (audio.ctx) { if (audio.ctx.state === 'suspended') { audio.ctx.resume(); } return audio.ctx; }
    var AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) { return null; }
    var c = new AC();
    var master = c.createGain(); master.gain.value = 0.55;
    var analyser = c.createAnalyser(); analyser.fftSize = 1024; analyser.smoothingTimeConstant = 0.55;
    var ring = c.createGain(); ring.gain.value = 0;
    var beep = c.createGain(); beep.gain.value = 0.5;
    ring.connect(master); beep.connect(master);
    master.connect(analyser); analyser.connect(c.destination);
    audio.ctx = c; audio.master = master; audio.analyser = analyser; audio.ring = ring; audio.beep = beep;
    audio.freq = new Uint8Array(analyser.frequencyBinCount);
    audio.time = new Uint8Array(analyser.fftSize);
    return c;
  }

  function blip(freq, dur, gain) {
    if (!state.sound) { return; }
    var c = ensureAudio(); if (!c) { return; }
    var t = c.currentTime, o = c.createOscillator(), g = c.createGain();
    o.type = 'square'; o.frequency.setValueAtTime(freq || 1400, t);
    g.gain.setValueAtTime(0.0001, t);
    g.gain.linearRampToValueAtTime(gain || 0.05, t + 0.006);
    g.gain.exponentialRampToValueAtTime(0.0001, t + (dur || 0.05));
    o.connect(g); g.connect(audio.beep);
    o.start(t); o.stop(t + (dur || 0.05) + 0.02);
  }

  /* ============ рингтон Nokia ============ */
  var NOTES = { C4: 261.63, D4: 293.66, E4: 329.63, 'F#4': 369.99, G4: 392.0, A4: 440.0, B4: 493.88, C5: 523.25, D5: 587.33, E5: 659.26 };
  var TUNE = [['E5', 1], ['D5', 1], ['F#4', 2], ['G4', 2], ['C5', 1], ['B4', 1], ['D4', 2], ['E4', 2], ['B4', 1], ['A4', 1], ['C4', 2], ['E4', 2], ['A4', 4]];
  var EIGHTH = 0.165;
  var CUM = [], TOTAL = 0;
  (function () { var a = 0; for (var i = 0; i < TUNE.length; i++) { CUM.push(a); a += TUNE[i][1] * EIGHTH; } TOTAL = a; })();

  function ringNote(freq, dur) {
    var c = audio.ctx; if (!c) { return; }
    var t = c.currentTime;
    var o = c.createOscillator(), g = c.createGain(), lp = c.createBiquadFilter();
    lp.type = 'lowpass'; lp.frequency.value = 2600;
    o.type = 'square'; o.frequency.setValueAtTime(freq, t);
    g.gain.setValueAtTime(0.0001, t);
    g.gain.linearRampToValueAtTime(0.3, t + 0.012);
    g.gain.setValueAtTime(0.3, t + Math.max(0.02, dur * 0.55));
    g.gain.exponentialRampToValueAtTime(0.0001, t + dur * 0.94);
    o.connect(lp); lp.connect(g); g.connect(audio.ring);
    o.start(t); o.stop(t + dur);
  }

  function ringStart() {
    var c = ensureAudio(); if (!c) { return; }
    var r = state.ring;
    r.playing = true; r.paused = false; r.offset = 0; r.idx = -1; r.startedAt = c.currentTime;
    audio.ring.gain.cancelScheduledValues(c.currentTime);
    audio.ring.gain.setValueAtTime(1, c.currentTime);
  }
  function ringPauseToggle() {
    var c = ensureAudio(); if (!c || !state.ring.playing) { return; }
    var r = state.ring;
    if (r.paused) {
      r.paused = false; r.startedAt = c.currentTime;
      audio.ring.gain.cancelScheduledValues(c.currentTime);
      audio.ring.gain.setValueAtTime(1, c.currentTime);
    } else {
      r.offset += c.currentTime - r.startedAt;
      r.paused = true;
      audio.ring.gain.cancelScheduledValues(c.currentTime);
      audio.ring.gain.setValueAtTime(0, c.currentTime);
    }
  }
  function ringStop() {
    var r = state.ring;
    r.playing = false; r.paused = false; r.offset = 0; r.idx = -1;
    if (audio.ctx) {
      audio.ring.gain.cancelScheduledValues(audio.ctx.currentTime);
      audio.ring.gain.setValueAtTime(0, audio.ctx.currentTime);
    }
  }
  function updateRing() {
    var r = state.ring;
    if (!r.playing || r.paused || !audio.ctx) { return; }
    var p = (audio.ctx.currentTime - r.startedAt + r.offset) % TOTAL;
    var idx = 0;
    for (var i = 0; i < CUM.length; i++) { if (CUM[i] <= p + 1e-6) { idx = i; } }
    if (idx !== r.idx) { r.idx = idx; ringNote(NOTES[TUNE[idx][0]], TUNE[idx][1] * EIGHTH * 0.94); }
  }
  function audioValue(i) {
    if (!audio.freq) { return 0; }
    var bin = Math.floor(2 + Math.pow(i + 1, 1.7) * 0.5);
    if (bin >= audio.freq.length) { bin = audio.freq.length - 1; }
    return audio.freq[bin] / 255;
  }

  /* ============ состояние ============ */
  var KEYSETS = {
    '1': ['1', ' ', '.', ',', '?', '!', ':', '@', '-', '()'],
    '2': ['А', 'Б', 'В', 'Г'],
    '3': ['Д', 'Е', 'Ё', 'Ж'],
    '4': ['З', 'И', 'Й', 'К'],
    '5': ['Л', 'М', 'Н', 'О'],
    '6': ['П', 'Р', 'С', 'Т'],
    '7': ['У', 'Ф', 'Х', 'Ц'],
    '8': ['Ч', 'Ш', 'Щ', 'Ъ'],
    '9': ['Ы', 'Ь', 'Э', 'Ю'],
    '0': ['0'],
    '*': ['*', '#', '+', '/', '%', '&', '=']
  };
  var KEYPAD = [
    { k: '1', n: '1', s: ' .,?' }, { k: '2', n: '2', s: 'АБВГ' }, { k: '3', n: '3', s: 'ДЕЁЖ' },
    { k: '4', n: '4', s: 'ЗИЙК' }, { k: '5', n: '5', s: 'ЛМНО' }, { k: '6', n: '6', s: 'ПРСТ' },
    { k: '7', n: '7', s: 'УФХЦ' }, { k: '8', n: '8', s: 'ЧШЩЪ' }, { k: '9', n: '9', s: 'ЫЬЭЮ' },
    { k: '*', n: '*', s: 'симв' }, { k: '0', n: '0', s: '0' }, { k: '#', n: '#', s: 'abc' }
  ];
  var INBOX = [
    { from: '+7 921 447-18-02', text: 'Привет! Это Змейка. Съел все точки — и рекорд теперь твой.' },
    { from: 'Nokia 3310', text: 'Батарея держит неделю. Не торопись, сообщение обязательно дойдёт.' },
    { from: '+7 903 220-11-74', text: 'Тот самый рингтон. Включай на всю комнату и танцуй.' }
  ];

  var state = {
    mode: 'idle',
    menuIndex: 0,
    sound: true,
    snake: { cols: 20, rows: 8, body: [], dir: { x: 1, y: 0 }, queue: [], food: null, score: 0, best: 0, running: false, paused: false, over: false, acc: 0 },
    sms: { text: '', pend: null, shift: false, sent: [], feedback: '', fbUntil: 0 },
    list: { i: 0, read: null, scroll: 0 },
    ring: { playing: false, paused: false, idx: -1, offset: 0, startedAt: 0 }
  };

  var MENU = [
    { id: 'snake', title: 'Змейка', badge: null },
    { id: 'sms', title: 'Сообщение', badge: null },
    { id: 'inbox', title: 'Входящие', badge: function () { return INBOX.length; } },
    { id: 'sent', title: 'Исходящие', badge: function () { return state.sms.sent.length; } },
    { id: 'ring', title: 'Рингтон', badge: null }
  ];

  /* ============ клавиатура телефона ============ */
  (function buildKeypad() {
    var host = document.getElementById('keypad');
    KEYPAD.forEach(function (k) {
      var b = document.createElement('button');
      b.type = 'button';
      b.className = 'key key--num';
      b.setAttribute('data-key', k.k);
      b.setAttribute('aria-label', 'Клавиша ' + k.n + (k.s ? ', ' + k.s.trim() : ''));
      var n = document.createElement('span'); n.className = 'key__n'; n.textContent = k.n;
      var s = document.createElement('span'); s.className = 'key__s'; s.textContent = k.s;
      b.appendChild(n); b.appendChild(s);
      host.appendChild(b);
    });
  })();

  Array.prototype.forEach.call(document.querySelectorAll('.phone [data-key]'), function (b) {
    phoneKeys[b.getAttribute('data-key')] = b;
  });

  function flash(key) {
    var el = phoneKeys[key];
    if (!el) { return; }
    el.classList.add('is-pressed');
    clearTimeout(el._t);
    el._t = setTimeout(function () { el.classList.remove('is-pressed'); }, 130);
  }

  function tone(key) {
    if (key === 'up') { return 1500; }
    if (key === 'down') { return 1200; }
    if (key === 'call') { return 1900; }
    if (key === 'end' || key === 'back') { return 620; }
    if (key === 'ok') { return 1650; }
    if (key === 'clear') { return 900; }
    return 1350;
  }

  function press(key) {
    ensureAudio();
    flash(key);
    blip(tone(key), 0.045, 0.045);
    handle(key);
    syncStatus();
  }

  /* ============ логика ============ */
  function resetSnake(start) {
    var s = state.snake;
    s.body = [{ x: 7, y: 4 }, { x: 6, y: 4 }, { x: 5, y: 4 }];
    s.dir = { x: 1, y: 0 }; s.queue = []; s.score = 0; s.over = false; s.paused = false; s.acc = 0;
    s.running = !!start;
    placeFood();
  }
  function placeFood() {
    var s = state.snake, free = [];
    for (var y = 0; y < s.rows; y++) {
      for (var x = 0; x < s.cols; x++) {
        var hit = false;
        for (var i = 0; i < s.body.length; i++) { if (s.body[i].x === x && s.body[i].y === y) { hit = true; break; } }
        if (!hit) { free.push({ x: x, y: y }); }
      }
    }
    s.food = free.length ? free[Math.floor(Math.random() * free.length)] : null;
  }
  function snakeDir(x, y) {
    var s = state.snake;
    var last = s.queue.length ? s.queue[s.queue.length - 1] : s.dir;
    if (last.x === -x && last.y === -y) { return; }
    if (last.x === x && last.y === y) { return; }
    if (s.queue.length < 2) { s.queue.push({ x: x, y: y }); }
  }
  function snakeStep() {
    var s = state.snake;
    if (s.queue.length) { s.dir = s.queue.shift(); }
    var head = { x: s.body[0].x + s.dir.x, y: s.body[0].y + s.dir.y };
    if (head.x < 0 || head.y < 0 || head.x >= s.cols || head.y >= s.rows) { gameOver(); return; }
    for (var i = 0; i < s.body.length; i++) { if (s.body[i].x === head.x && s.body[i].y === head.y) { gameOver(); return; } }
    s.body.unshift(head);
    if (s.food && head.x === s.food.x && head.y === s.food.y) {
      s.score++; blip(1850, 0.05, 0.05); placeFood();
    } else { s.body.pop(); }
  }
  function gameOver() {
    var s = state.snake;
    s.running = false; s.over = true;
    if (s.score > s.best) { s.best = s.score; }
    blip(200, 0.3, 0.07);
  }

  function tapDigit(k) {
    var s = state.sms, now = performance.now();
    if (k === '#') { s.shift = !s.shift; s.pend = null; return; }
    var set = KEYSETS[k];
    if (!set) { return; }
    if (s.pend && s.pend.key === k && now < s.pend.until) {
      s.pend.i = (s.pend.i + 1) % set.length;
      var ch = s.shift ? set[s.pend.i].toUpperCase() : set[s.pend.i];
      s.text = s.text.slice(0, s.pend.at) + ch + s.text.slice(s.pend.at + 1);
    } else {
      s.pend = null;
      if (s.text.length >= 160) { return; }
      var c0 = s.shift ? set[0].toUpperCase() : set[0];
      s.text += c0;
      s.pend = { key: k, i: 0, at: s.text.length - 1, until: now + 1300 };
    }
    s.pend.until = now + 1300;
  }
  function delChar() {
    var s = state.sms;
    if (s.pend) { s.text = s.text.slice(0, s.pend.at) + s.text.slice(s.pend.at + 1); s.pend = null; return; }
    s.text = s.text.slice(0, -1);
  }
  function sendSms() {
    var s = state.sms, now = performance.now();
    if (!s.text.trim()) {
      s.feedback = 'ПУСТОЕ СООБЩЕНИЕ'; s.fbUntil = now + 1500; return;
    }
    var d = new Date();
    s.sent.unshift({ text: s.text, date: pad2(d.getHours()) + ':' + pad2(d.getMinutes()) });
    if (s.sent.length > 12) { s.sent.pop(); }
    s.text = ''; s.pend = null;
    s.feedback = 'СООБЩЕНИЕ ОТПРАВЛЕНО'; s.fbUntil = now + 1600;
  }

  function listItems() {
    if (state.mode === 'inbox') { return INBOX.map(function (m) { return { top: m.from, sub: m.text }; }); }
    return state.sms.sent.map(function (m) { return { top: m.date, sub: m.text }; });
  }

  function setMode(id) {
    if (id === 'snake') { resetSnake(true); state.mode = 'snake'; }
    else if (id === 'sms') { state.sms.pend = null; state.mode = 'sms'; }
    else if (id === 'inbox') { state.list = { i: 0, read: null, scroll: 0 }; state.mode = 'inbox'; }
    else if (id === 'sent') { state.list = { i: 0, read: null, scroll: 0 }; state.mode = 'sent'; }
    else if (id === 'ring') { state.mode = 'ring'; ringStart(); }
    else if (id === 'menu') { state.mode = 'menu'; }
    else { state.mode = id; }
  }

  function openMenu(i) {
    var item = MENU[i];
    if (!item) { return; }
    if (item.id === 'ring') { setMode('ring'); }
    else if (item.id === 'snake') { setMode('snake'); }
    else if (item.id === 'sms') { setMode('sms'); }
    else if (item.id === 'inbox') { setMode('inbox'); }
    else { setMode('sent'); }
  }

  function toggleSound() {
    state.sound = !state.sound;
    if (soundBtn) {
      soundBtn.textContent = 'Звук: ' + (state.sound ? 'вкл' : 'выкл');
      soundBtn.setAttribute('aria-pressed', state.sound ? 'true' : 'false');
    }
  }

  function handle(key) {
    var m = state.mode, s, i;

    if (m === 'idle') {
      if (key === 'left' || key === 'ok' || key === 'call') { state.mode = 'menu'; }
      else if (key === 'right') { toggleSound(); }
      return;
    }

    if (m === 'menu') {
      if (key === 'up') { state.menuIndex = (state.menuIndex + MENU.length - 1) % MENU.length; }
      else if (key === 'down') { state.menuIndex = (state.menuIndex + 1) % MENU.length; }
      else if (key === 'ok' || key === 'call') { openMenu(state.menuIndex); }
      else if (key === 'back' || key === 'end' || key === 'right') { state.mode = 'idle'; }
      return;
    }

    if (m === 'snake') {
      s = state.snake;
      if (key === 'up' || key === '2') { snakeDir(0, -1); }
      else if (key === 'down' || key === '8') { snakeDir(0, 1); }
      else if (key === 'left' || key === '4') { snakeDir(-1, 0); }
      else if (key === 'right' || key === '6') { snakeDir(1, 0); }
      else if (key === 'ok') { if (s.running) { s.paused = !s.paused; } }
      else if (key === 'call') {
        if (!s.running || s.over) { resetSnake(true); }
        else { s.paused = !s.paused; }
      }
      else if (key === 'end' || key === 'back') { state.mode = 'menu'; }
      return;
    }

    if (m === 'sms') {
      if (KEYSETS[key]) { tapDigit(key); }
      else if (key === '#') { tapDigit('#'); }
      else if (key === 'clear' || key === 'right') { delChar(); }
      else if (key === 'call' || key === 'left') { sendSms(); }
      else if (key === 'end' || key === 'back') { state.sms.pend = null; state.mode = 'menu'; }
      return;
    }

    if (m === 'inbox' || m === 'sent') {
      var items = listItems();
      if (state.list.read !== null) {
        if (key === 'back' || key === 'end' || key === 'ok' || key === 'call') { state.list.read = null; }
        else if (key === 'up') { state.list.scroll = Math.max(0, state.list.scroll - 1); }
        else if (key === 'down') { state.list.scroll = state.list.scroll + 1; }
        return;
      }
      if (!items.length) {
        if (key === 'back' || key === 'end') { state.mode = 'menu'; }
        return;
      }
      if (key === 'up') { state.list.i = (state.list.i + items.length - 1) % items.length; }
      else if (key === 'down') { state.list.i = (state.list.i + 1) % items.length; }
      else if (key === 'ok' || key === 'call') { state.list.read = state.list.i; state.list.scroll = 0; }
      else if (key === 'back' || key === 'end') { state.mode = 'menu'; }
      return;
    }

    if (m === 'ring') {
      if (key === 'call') { if (state.ring.playing) { ringStop(); } else { ringStart(); } }
      else if (key === 'ok' || key === 'right') { ringPauseToggle(); }
      else if (key === 'end' || key === 'back') { ringStop(); state.mode = 'menu'; }
      return;
    }
  }

  /* ============ отрисовка экранов ============ */
  function drawStatus() {
    for (var i = 0; i < 4; i++) {
      var h = 1.1 + i * 1.15;
      rect(1 + i * 1.9, 4.8 - h, 1.35, h);
    }
    rect(52.4, 1.0, 6.4, 3.4);
    rect(53.1, 1.6, 5.0, 2.2, false);
    rect(53.1, 1.6, 3.2, 2.2);
    rect(58.8, 1.9, 0.9, 1.6);
  }

  function drawIdle() {
    drawStatus();
    var d = new Date();
    label(pad2(d.getHours()) + ':' + pad2(d.getMinutes()), 30, 19, FSB, 'center');
    label(WD[d.getDay()] + ', ' + d.getDate() + ' ' + MO[d.getMonth()], 30, 25.4, FS, 'center');
    rect(6, 28.4, 48, 0.45);
    label('МЕНЮ', 1, 34.4, FS, 'left');
    label(state.sound ? 'ЗВУК ВКЛ' : 'ЗВУК ВЫКЛ', 59, 34.4, FS, 'right');
  }

  function drawMenu() {
    rect(0, 0, 60, 5);
    label('МЕНЮ', 1.6, 3.6, FS, 'left', false);
    label((state.menuIndex + 1) + '/' + MENU.length, 58.4, 3.6, FS, 'right', false);
    for (var i = 0; i < MENU.length; i++) {
      var y = 6 + i * 5.2, sel = (i === state.menuIndex);
      if (sel) { rect(0, y - 0.7, 60, 4.8); }
      label(MENU[i].title, 2, y + 3.1, FS, 'left', !sel);
      var b = MENU[i].badge ? MENU[i].badge() : null;
      if (b !== null && b !== undefined) { label(b, 58, y + 3.1, FS, 'right', !sel); }
    }
    label('ВЫБРАТЬ', 1, 34.4, FS, 'left');
    label('НАЗАД', 59, 34.4, FS, 'right');
  }

  function drawSnake() {
    var s = state.snake;
    label('СЧЁТ ' + pad2(s.score), 1, 3.9, FS, 'left');
    label('РЕК ' + pad2(s.best), 59, 3.9, FS, 'right');

    if (s.food) {
      var fx = s.food.x * 3, fy = 6 + s.food.y * 3;
      rect(fx + 1.05, fy + 0.55, 0.9, 2.1);
      rect(fx + 0.45, fy + 1.15, 2.1, 0.9);
      rect(fx + 1.35, fy + 0.1, 0.5, 0.5);
    }
    for (var i = s.body.length - 1; i >= 0; i--) {
      rect(s.body[i].x * 3, 6 + s.body[i].y * 3, 3, 3);
    }
    var h = s.body[0], hx = h.x * 3 + 1.5, hy = 6 + h.y * 3 + 1.5;
    if (s.dir.x !== 0) {
      rect(hx + s.dir.x * 0.75 - 0.35, hy - 1.0, 0.7, 0.7, false);
      rect(hx + s.dir.x * 0.75 - 0.35, hy + 0.3, 0.7, 0.7, false);
    } else {
      rect(hx - 1.0, hy + s.dir.y * 0.75 - 0.35, 0.7, 0.7, false);
      rect(hx + 0.3, hy + s.dir.y * 0.75 - 0.35, 0.7, 0.7, false);
    }

    if (!s.running && !s.over) {
      rect(5, 10, 50, 15);
      label('ЗМЕЙКА', 30, 15.6, FSB, 'center', false);
      label('ЗЕЛЁНАЯ КЛАВИША — СТАРТ', 30, 21.6, FS, 'center', false);
    } else if (s.over) {
      rect(4, 9, 52, 18);
      label('ИГРА ОКОНЧЕНА', 30, 13.9, FS, 'center', false);
      label('СЧЁТ ' + s.score + '   РЕКОРД ' + s.best, 30, 19.3, FS, 'center', false);
      label('ЗЕЛЁНАЯ — ЗАНОВО', 30, 24.7, FS, 'center', false);
    } else if (s.paused) {
      rect(17, 14, 26, 8);
      label('ПАУЗА', 30, 19.4, FS, 'center', false);
    }

    label('СТРЕЛКИ — ПОВОРОТ', 1, 34.4, FS, 'left');
    label('ВЫХОД', 59, 34.4, FS, 'right');
  }

  function drawSms() {
    var s = state.sms, now = performance.now();
    rect(0, 0, 60, 5);
    label('СООБЩЕНИЕ', 1.6, 3.6, FS, 'left', false);
    label((s.shift ? 'ABC ' : '') + s.text.length + '/160', 58.4, 3.6, FS, 'right', false);

    var lines = s.text.length ? wrapText(s.text, FS, 56 * S) : [''];
    var shown = Math.min(lines.length, 5), y = 9.4;
    for (var i = 0; i < shown; i++) { label(lines[i], 2, y, FS); y += 4.6; }

    if (Math.floor(now / 480) % 2 === 0) {
      ctx.font = fontOf(FS);
      var last = lines[shown - 1] || '';
      var cx = 2 + ctx.measureText(last).width / S + 0.4;
      rect(cx, y - 4.6 - 3.0, 1.3, 3.2);
    }

    if (s.pend && now < s.pend.until) {
      var set = KEYSETS[s.pend.key], slot = 60 / set.length;
      rect(0, 26.6, 60, 6.4);
      for (var j = 0; j < set.length; j++) {
        if (j === s.pend.i) { rect(slot * j + 0.35, 27.2, slot - 0.7, 5.2, false); }
        label(set[j], slot * j + slot / 2, 31.4, FS, 'center', j === s.pend.i);
      }
    }

    if (s.fbUntil && now < s.fbUntil) {
      rect(5, 13, 50, 10);
      label(s.feedback, 30, 19.4, FS, 'center', false);
    }

    label('ОТПРАВИТЬ', 1, 34.4, FS, 'left');
    label('ОЧИСТИТЬ', 59, 34.4, FS, 'right');
  }

  function drawList() {
    var items = listItems(), i;
    rect(0, 0, 60, 5);
    label(state.mode === 'inbox' ? 'ВХОДЯЩИЕ' : 'ИСХОДЯЩИЕ', 1.6, 3.6, FS, 'left', false);
    label(items.length + '', 58.4, 3.6, FS, 'right', false);

    if (!items.length) {
      label('ПОКА ПУСТО', 30, 19, FSB, 'center');
      label('НАПИШИТЕ СООБЩЕНИЕ', 30, 25, FS, 'center');
      label('НАЗАД', 1, 34.4, FS, 'left');
      return;
    }

    var start = Math.max(0, Math.min(state.list.i - 2, items.length - 5));
    for (i = start; i < Math.min(items.length, start + 5); i++) {
      var y = 6 + (i - start) * 5.2, sel = (i === state.list.i);
      if (sel) { rect(0, y - 0.7, 60, 4.8); }
      label(items[i].top, 2, y + 2.2, FS, 'left', !sel);
      var prev = items[i].sub.length > 26 ? items[i].sub.slice(0, 26) + '…' : items[i].sub;
      label(prev, 2, y + 4.6, FS, 'left', !sel);
    }
    label('ОТКРЫТЬ', 1, 34.4, FS, 'left');
    label('НАЗАД', 59, 34.4, FS, 'right');
  }

  function drawReader() {
    var items = listItems(), item = items[state.list.read];
    rect(0, 0, 60, 5);
    label(state.mode === 'inbox' ? 'ВХОДЯЩЕЕ' : 'ОТПРАВЛЕНО', 1.6, 3.6, FS, 'left', false);
    label(item ? item.top : '', 58.4, 3.6, FS, 'right', false);
    if (!item) { state.list.read = null; return; }

    var lines = wrapText(item.text, FS, 56 * S);
    var maxScroll = Math.max(0, lines.length - 5);
    if (state.list.scroll > maxScroll) { state.list.scroll = maxScroll; }
    if (state.list.scroll < 0) { state.list.scroll = 0; }
    var y = 9.4;
    for (var i = state.list.scroll; i < Math.min(lines.length, state.list.scroll + 5); i++) {
      label(lines[i], 2, y, FS); y += 4.6;
    }
    if (lines.length > 5) {
      label((state.list.scroll + 1) + '-' + Math.min(lines.length, state.list.scroll + 5) + ' из ' + lines.length, 58.4, 32.6, FS, 'right');
    }
    label('ПРОКРУТКА', 1, 34.4, FS, 'left');
    label('НАЗАД', 59, 34.4, FS, 'right');
  }

  function drawRing() {
    var r = state.ring;
    var st = !r.playing ? 'СТОП' : (r.paused ? 'ПАУЗА' : 'ИГРАЕТ');
    rect(0, 0, 60, 5);
    label('РИНГТОН NOKIA', 1.6, 3.6, FS, 'left', false);
    label(st, 58.4, 3.6, FS, 'right', false);

    var name = (r.playing && r.idx >= 0) ? TUNE[r.idx][0] : '--';
    label(name, 2, 10.6, FSB, 'left');
    label(r.playing ? Math.round(NOTES[name] || 0) + ' Гц' : 'NOKIA TUNE', 58, 10.6, FS, 'right');

    var pos = 0;
    if (r.playing && audio.ctx) { pos = ((audio.ctx.currentTime - r.startedAt + r.offset) % TOTAL) / TOTAL; }
    rect(2, 12.9, 56, 0.4);
    rect(2, 12.4, Math.max(0.8, 56 * pos), 1.4);

    var base = 24.5;
    for (var i = 0; i < 20; i++) {
      var v = audioValue(i), h = 0.8 + v * 10.2;
      rect(i * 3, base - h, 2.2, h);
    }

    rect(0, 28.6, 60, 0.35);
    if (audio.time) {
      for (var j = 0; j < 60; j++) {
        var w = (audio.time[Math.floor(j * audio.time.length / 60)] - 128) / 128;
        var hh = Math.abs(w) * 2.4;
        if (w > 0) { rect(j, 28.6 - hh, 1, hh); } else { rect(j, 28.6, 1, hh); }
      }
    }

    label('ЗЕЛЁНАЯ — ПУСК/СТОП', 1, 34.4, FS, 'left');
    label(r.paused ? 'ПРОДОЛЖИТЬ' : 'ПАУЗА', 59, 34.4, FS, 'right');
  }

  function draw() {
    ctx.fillStyle = BG;
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    switch (state.mode) {
      case 'menu': drawMenu(); break;
      case 'snake': drawSnake(); break;
      case 'sms': drawSms(); break;
      case 'inbox': drawList(); break;
      case 'sent': drawList(); break;
      case 'ring': drawRing(); break;
      default: drawIdle();
    }
    if (state.mode === 'inbox' && state.list.read !== null) { drawReader(); }
    if (state.mode === 'sent' && state.list.read !== null) { drawReader(); }
    threshold();
  }

  /* ============ цикл ============ */
  function update(dt) {
    var now = performance.now();
    var s = state.snake;
    if (state.mode === 'snake' && s.running && !s.paused) {
      s.acc += dt;
      var step = Math.max(0.09, 0.19 - s.score * 0.004);
      while (s.acc >= step) { s.acc -= step; snakeStep(); }
    }
    if (state.sms.pend && now > state.sms.pend.until) { state.sms.pend = null; }
    if (state.sms.fbUntil && now > state.sms.fbUntil) { state.sms.fbUntil = 0; state.sms.feedback = ''; }
    if ((state.mode === 'inbox' || state.mode === 'sent') && state.list.read !== null) {
      var items = listItems(), it = items[state.list.read];
      if (it) {
        var n = wrapText(it.text, FS, 56 * S).length;
        var max = Math.max(0, n - 5);
        if (state.list.scroll > max) { state.list.scroll = max; }
        if (state.list.scroll < 0) { state.list.scroll = 0; }
      }
    }
    updateRing();
  }

  function syncStatus() {
    var t = '', s = state.snake;
    switch (state.mode) {
      case 'idle': t = 'Ожидание. Левая мягкая клавиша — меню, правая — звук.'; break;
      case 'menu': t = 'Меню: ' + MENU[state.menuIndex].title + '. Enter — открыть, Esc — назад.'; break;
      case 'snake':
        t = 'Змейка: ' + (s.over ? 'игра окончена, счёт ' + s.score + ', рекорд ' + s.best + '.' :
          !s.running ? 'готова к старту. Зелёная клавиша — начать.' :
            s.paused ? 'пауза, счёт ' + s.score + '.' : 'идёт игра, счёт ' + s.score + ', рекорд ' + s.best + '.');
        break;
      case 'sms': t = 'Сообщение: ' + state.sms.text.length + ' из 160 символов. Отправлено всего: ' + state.sms.sent.length + '.'; break;
      case 'inbox': t = state.list.read !== null ? 'Чтение входящего сообщения.' : 'Входящие: ' + INBOX.length + ' сообщения.'; break;
      case 'sent': t = state.list.read !== null ? 'Чтение отправленного сообщения.' : 'Исходящие: ' + state.sms.sent.length + ' сообщений.'; break;
      case 'ring':
        t = 'Рингтон Nokia: ' + (!state.ring.playing ? 'остановлен.' : state.ring.paused ? 'пауза.' : 'играет, ' + (state.ring.idx >= 0 ? TUNE[state.ring.idx][0] : '') + '.');
        break;
    }
    if (statusEl && statusEl.textContent !== t) { statusEl.textContent = t; }
    var aria = 'Экран телефона: ' + t;
    if (canvas.getAttribute('aria-label') !== aria) { canvas.setAttribute('aria-label', aria); }
  }

  var last = performance.now();
  function frame(t) {
    var dt = Math.min(0.06, (t - last) / 1000); last = t;
    update(dt);
    if (audio.analyser) {
      audio.analyser.getByteFrequencyData(audio.freq);
      audio.analyser.getByteTimeDomainData(audio.time);
    }
    draw();
    syncStatus();
    requestAnimationFrame(frame);
  }

  /* ============ ввод ============ */
  Array.prototype.forEach.call(document.querySelectorAll('[data-key]'), function (b) {
    b.addEventListener('click', function () { press(b.getAttribute('data-key')); });
  });
  Array.prototype.forEach.call(document.querySelectorAll('[data-mode]'), function (b) {
    b.addEventListener('click', function () { ensureAudio(); setMode(b.getAttribute('data-mode')); syncStatus(); });
  });
  Array.prototype.forEach.call(document.querySelectorAll('[data-act]'), function (b) {
    b.addEventListener('click', function () {
      var act = b.getAttribute('data-act');
      if (act === 'sound') { toggleSound(); }
      else if (act === 'ring-toggle') {
        if (state.mode !== 'ring') { setMode('ring'); }
        else if (state.ring.playing) { ringStop(); } else { ringStart(); }
      } else if (act === 'ring-pause') {
        if (state.mode !== 'ring') { setMode('ring'); }
        else { ringPauseToggle(); }
      }
      syncStatus();
    });
  });

  var KMAP = {
    ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
    Enter: 'ok', ' ': 'ok', Escape: 'back', Backspace: 'clear', Delete: 'clear',
    '*': '*', '#': '#'
  };
  for (var d = 0; d <= 9; d++) { KMAP[String(d)] = String(d); }

  window.addEventListener('keydown', function (e) {
    if (e.ctrlKey || e.metaKey || e.altKey) { return; }
    var k = KMAP[e.key];
    if (!k) { return; }
    e.preventDefault();
    press(k);
  });

  if (window.ResizeObserver) { new ResizeObserver(fit).observe(screenBox); }
  window.addEventListener('resize', fit);
  window.addEventListener('orientationchange', fit);

  fit();
  resetSnake(false);
  syncStatus();
  requestAnimationFrame(frame);
})();
