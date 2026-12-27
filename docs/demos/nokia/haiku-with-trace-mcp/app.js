(() => {
  'use strict';

  const W = 168;
  const H = 96;
  const DARK = [24, 38, 16];
  const LIGHT = [172, 194, 136];
  const INK = '#000';
  const PAPER = '#fff';
  const FX = 4;
  const FY = 14;
  const CELL = 4;
  const GRID = 20;
  const SNAKE_KEY = 'nokia-snake-hi';
  const SMS_KEY = 'nokia-sms-out';
  const MENU = ['Змейка', 'Сообщения', 'Мелодия'];
  const VIEW_NAMES = { menu: 'меню', snake: 'игра Змейка', sms: 'составление SMS', tone: 'визуализатор мелодии' };
  const STATUS = { ready: 'Готов', running: 'Идёт', paused: 'Пауза', over: 'Конец' };
  const MT = { '1': '.,!?1', '2': 'abc2', '3': 'def3', '4': 'ghi4', '5': 'jkl5', '6': 'mno6', '7': 'pqrs7', '8': 'tuv8', '9': 'wxyz9', '0': ' 0' };
  const NOTES = [
    ['E5', 659.25, 0.5], ['D5', 587.33, 0.5], ['F#4', 369.99, 1], ['G#4', 415.30, 1],
    ['C#5', 554.37, 0.5], ['B4', 493.88, 0.5], ['D4', 293.66, 1], ['E4', 329.63, 1],
    ['B4', 493.88, 0.5], ['A4', 440.00, 0.5], ['C#4', 277.18, 1], ['E4', 329.63, 1], ['A4', 440.00, 2]
  ];
  const BEAT = 0.3;
  const STARTS = [];
  let TOTAL = 0;
  NOTES.forEach(n => { STARTS.push(TOTAL); TOTAL += n[2] * BEAT; });

  const lcd = document.createElement('canvas');
  lcd.width = W;
  lcd.height = H;
  const g = lcd.getContext('2d', { willReadFrequently: true });
  g.font = 'bold 11px Arial, Helvetica, sans-serif';
  g.textBaseline = 'top';

  const display = document.getElementById('screen');
  const dctx = display.getContext('2d');
  const frame = dctx.createImageData(W, H);

  const now = () => performance.now();
  const rnd = n => Math.floor(Math.random() * n);
  const load = (k, d) => {
    try { const v = localStorage.getItem(k); return v === null ? d : JSON.parse(v); } catch (e) { return d; }
  };
  const save = (k, v) => {
    try { localStorage.setItem(k, JSON.stringify(v)); } catch (e) { /* storage unavailable */ }
  };

  const S = { view: 'menu', menuIdx: 0, toast: null, snake: null, sms: null, tone: null };
  let mt = { key: null, idx: 0, time: 0 };
  let shownView = '';

  /* ---------- drawing helpers ---------- */
  function box(x, y, w, h, c) { g.fillStyle = c; g.fillRect(x, y, w, h); }
  function txt(s, x, y, c = INK, align = 'left') { g.fillStyle = c; g.textAlign = align; g.fillText(s, x, y); }
  function panel(x, y, w, h) {
    box(x, y, w, h, PAPER);
    g.strokeStyle = INK; g.lineWidth = 1;
    g.strokeRect(x + 0.5, y + 0.5, w - 1, h - 1);
  }
  function field(x, y, w, h, active) {
    if (active) box(x, y, w, h, INK);
    else { g.strokeStyle = INK; g.lineWidth = 1; g.strokeRect(x + 0.5, y + 0.5, w - 1, h - 1); }
  }
  function header(title) {
    box(0, 0, W, 12, INK);
    txt(title, 3, 1, PAPER);
    for (let i = 0; i < 4; i++) { const h = 2 + i * 2; box(134 + i * 3, 10 - h, 2, h, PAPER); }
    g.strokeStyle = PAPER; g.lineWidth = 1;
    g.strokeRect(150.5, 2.5, 12, 6);
    box(152, 4, 8, 3, PAPER);
    box(163, 4, 1, 3, PAPER);
  }
  function softkeys(left, right) {
    box(0, 82, W, 1, INK);
    if (left) txt(left, 3, 84);
    if (right) txt(right, W - 3, 84, INK, 'right');
  }
  function fit(s, maxW) {
    if (g.measureText(s).width <= maxW) return s;
    let r = s;
    while (r.length && g.measureText(r + '…').width > maxW) r = r.slice(0, -1);
    return r + '…';
  }
  function wrap(s, maxW) {
    const lines = [];
    let cur = '';
    for (const ch of s) {
      const t = cur + ch;
      if (cur && g.measureText(t).width > maxW) { lines.push(cur); cur = ch; } else cur = t;
    }
    lines.push(cur);
    return lines;
  }

  /* ---------- menu ---------- */
  function drawMenu() {
    header('МЕНЮ');
    MENU.forEach((name, i) => {
      const y = 17 + i * 17;
      const sel = i === S.menuIdx;
      if (sel) box(4, y - 1, W - 8, 15, INK);
      txt(`${i + 1}. ${name}`, 8, y, sel ? PAPER : INK);
    });
    softkeys('Выбор', '');
  }
  function menuKey(k) {
    if (k === 'ArrowUp') S.menuIdx = (S.menuIdx + MENU.length - 1) % MENU.length;
    else if (k === 'ArrowDown') S.menuIdx = (S.menuIdx + 1) % MENU.length;
    else if (k === 'Enter' || k === 'F1') openApp(S.menuIdx);
    else if (/^[1-3]$/.test(k)) openApp(Number(k) - 1);
  }
  function openApp(i) {
    S.menuIdx = i;
    if (i === 0) { S.snake = newSnake(); S.view = 'snake'; }
    else if (i === 1) { S.sms.mode = 'compose'; S.sms.confirm = false; S.view = 'sms'; }
    else { S.tone = newTone(); S.view = 'tone'; }
  }
  function goMenu() {
    closeTone(S.tone);
    S.tone = newTone();
    S.snake = null;
    S.view = 'menu';
  }

  /* ---------- snake ---------- */
  function placeFood(body) {
    let f;
    do { f = { x: rnd(GRID), y: rnd(GRID) }; } while (body.some(p => p.x === f.x && p.y === f.y));
    return f;
  }
  function newSnake() {
    const body = [{ x: 10, y: 10 }, { x: 9, y: 10 }, { x: 8, y: 10 }];
    return {
      body, dir: { x: 1, y: 0 }, next: { x: 1, y: 0 }, food: placeFood(body),
      score: 0, hi: load(SNAKE_KEY, 0), state: 'ready', last: 0, interval: 150, confirm: false
    };
  }
  function snakeStart(sn) { sn.state = 'running'; sn.last = now(); }
  function snakeStep(sn) {
    sn.dir = sn.next;
    const head = { x: sn.body[0].x + sn.dir.x, y: sn.body[0].y + sn.dir.y };
    const eat = head.x === sn.food.x && head.y === sn.food.y;
    const solid = eat ? sn.body : sn.body.slice(0, -1);
    const outside = head.x < 0 || head.y < 0 || head.x >= GRID || head.y >= GRID;
    if (outside || solid.some(p => p.x === head.x && p.y === head.y)) {
      sn.state = 'over';
      if (sn.score > sn.hi) { sn.hi = sn.score; save(SNAKE_KEY, sn.hi); }
      return;
    }
    sn.body.unshift(head);
    if (eat) {
      sn.score++;
      sn.food = placeFood(sn.body);
      sn.interval = Math.max(60, 150 - sn.score * 4);
    } else {
      sn.body.pop();
    }
  }
  function snakePrimary(sn) {
    if (sn.state === 'running') sn.state = 'paused';
    else if (sn.state === 'over') { S.snake = newSnake(); snakeStart(S.snake); }
    else snakeStart(sn);
  }
  function snakeKey(k) {
    const sn = S.snake;
    if (sn.confirm) {
      if (k === 'F1' || k === 'Enter') {
        sn.hi = 0;
        save(SNAKE_KEY, 0);
        sn.confirm = false;
        toast('Рекорд сброшен');
      } else if (k === 'F2' || k === 'Escape') {
        sn.confirm = false;
      }
      return;
    }
    switch (k) {
      case 'ArrowUp': if (sn.dir.y === 0) sn.next = { x: 0, y: -1 }; break;
      case 'ArrowDown': if (sn.dir.y === 0) sn.next = { x: 0, y: 1 }; break;
      case 'ArrowLeft': if (sn.dir.x === 0) sn.next = { x: -1, y: 0 }; break;
      case 'ArrowRight': if (sn.dir.x === 0) sn.next = { x: 1, y: 0 }; break;
      case 'Enter': case 'Space': case '5': case 'F1': snakePrimary(sn); break;
      case 'F2': if (sn.state !== 'running') sn.confirm = true; break;
      case 'Escape': goMenu(); break;
      default: break;
    }
  }
  function drawSnake() {
    const sn = S.snake;
    header('ЗМЕЙКА');
    g.strokeStyle = INK; g.lineWidth = 1;
    g.strokeRect(3.5, 13.5, 81, 81);
    sn.body.forEach((p, i) => {
      const x = FX + p.x * CELL;
      const y = FY + p.y * CELL;
      if (i === 0) { box(x, y, 4, 4, INK); box(x + 1, y + 1, 1, 1, PAPER); }
      else box(x, y, 3, 3, INK);
    });
    const fx = FX + sn.food.x * CELL;
    const fy = FY + sn.food.y * CELL;
    box(fx, fy, 3, 3, INK);
    box(fx + 1, fy + 1, 1, 1, PAPER);

    txt('Счёт', 90, 16);
    txt(String(sn.score), 166, 16, INK, 'right');
    txt('Рекорд', 90, 30);
    txt(String(sn.hi), 166, 30, INK, 'right');
    txt(STATUS[sn.state], 90, 50);

    if (sn.confirm) {
      panel(6, 33, 76, 32);
      txt('Сбросить', 44, 40, INK, 'center');
      txt('рекорд?', 44, 52, INK, 'center');
    } else if (sn.state !== 'running') {
      panel(6, 37, 76, 24);
      const msg = { ready: 'Нажмите OK', paused: 'Пауза', over: 'Конец игры' }[sn.state];
      txt(msg, 44, 43, INK, 'center');
    }

    if (sn.confirm) softkeys('Да', 'Нет');
    else {
      const left = { ready: 'Старт', running: 'Пауза', paused: 'Продолжить', over: 'Заново' }[sn.state];
      softkeys(left, sn.state === 'running' ? '' : 'Рекорд');
    }
  }

  /* ---------- SMS ---------- */
  function newSms() {
    return { mode: 'compose', field: 'to', to: '', text: '', out: load(SMS_KEY, []), sel: 0, confirm: false };
  }
  function multiTap(k) {
    const m = S.sms;
    const seq = MT[k];
    const t = now();
    if (mt.key === k && t - mt.time < 900 && m.text.length) {
      mt.idx = (mt.idx + 1) % seq.length;
      m.text = m.text.slice(0, -1) + seq[mt.idx];
    } else {
      mt = { key: k, idx: 0, time: t };
      if (m.text.length < 160) m.text += seq[0];
    }
    mt.time = t;
  }
  function appendText(c) {
    mt.key = null;
    if (S.sms.text.length < 160) S.sms.text += c;
  }
  function smsSend() {
    const m = S.sms;
    if (m.to.replace(/\D/g, '').length < 3) { toast('Введите номер'); return; }
    if (!m.text.trim()) { toast('Пустое сообщение'); return; }
    const d = new Date();
    const time = String(d.getHours()).padStart(2, '0') + ':' + String(d.getMinutes()).padStart(2, '0');
    m.out.unshift({ to: m.to, text: m.text.trim(), time });
    save(SMS_KEY, m.out);
    m.text = '';
    m.sel = 0;
    mt.key = null;
    toast('SMS отправлено');
  }
  function smsKey(k) {
    const m = S.sms;
    if (m.mode === 'outbox') {
      if (m.confirm) {
        if (k === 'F1' || k === 'Enter') {
          m.out.splice(m.sel, 1);
          save(SMS_KEY, m.out);
          m.sel = Math.max(0, Math.min(m.sel, m.out.length - 1));
          m.confirm = false;
          toast('SMS удалено');
        } else if (k === 'F2' || k === 'Escape') {
          m.confirm = false;
        }
        return;
      }
      if (k === 'ArrowUp') m.sel = Math.max(0, m.sel - 1);
      else if (k === 'ArrowDown') m.sel = Math.min(Math.max(0, m.out.length - 1), m.sel + 1);
      else if (k === 'F2' && m.out.length) m.confirm = true;
      else if (k === 'F1' || k === '#') m.mode = 'compose';
      else if (k === 'Escape') goMenu();
      return;
    }
    if (k === 'Escape') { goMenu(); return; }
    if (k === '#') { m.mode = 'outbox'; m.sel = 0; return; }
    if (k === '*') { m.field = m.field === 'to' ? 'text' : 'to'; mt.key = null; return; }
    if (k === 'F1') { smsSend(); return; }
    if (k === 'F2' || k === 'Backspace') {
      mt.key = null;
      if (m.field === 'to') m.to = m.to.slice(0, -1);
      else m.text = m.text.slice(0, -1);
      return;
    }
    if (/^[0-9]$/.test(k)) {
      if (m.field === 'to') { if (m.to.length < 16) m.to += k; }
      else multiTap(k);
      return;
    }
    if (m.field === 'to') {
      if (k === '+' && !m.to.length) m.to = '+';
      return;
    }
    if (k === 'Space') { appendText(' '); return; }
    if (k.length === 1) appendText(k);
  }
  function drawSms(t) {
    const m = S.sms;
    if (m.mode === 'outbox') { drawOutbox(); return; }
    header('НОВОЕ SMS');
    const blink = Math.floor(t / 450) % 2 === 0;

    txt('Кому:', 3, 14);
    const toAct = m.field === 'to';
    field(3, 24, 162, 12, toAct);
    txt(m.to + (toAct && blink ? '|' : ''), 6, 25, toAct ? PAPER : INK);

    txt('Текст:', 3, 38);
    txt(`${m.text.length}/160`, 165, 38, INK, 'right');
    const tAct = m.field === 'text';
    field(3, 48, 162, 32, tAct);
    const lines = wrap(m.text + (tAct && blink ? '|' : ''), 154).slice(-3);
    lines.forEach((ln, i) => txt(ln, 6, 50 + i * 10, tAct ? PAPER : INK));

    softkeys('Отпр.', 'Стереть');
  }
  function drawOutbox() {
    const m = S.sms;
    header('ОТПРАВЛЕНО');
    if (!m.out.length) {
      txt('Нет сообщений', 84, 36, INK, 'center');
    } else {
      const start = Math.min(Math.max(0, m.sel - 1), Math.max(0, m.out.length - 4));
      for (let i = 0; i < 4 && start + i < m.out.length; i++) {
        const idx = start + i;
        const it = m.out[idx];
        const y = 15 + i * 16;
        const sel = idx === m.sel;
        if (sel) box(3, y - 1, 162, 15, INK);
        txt(fit(`${it.to}: ${it.text}`, 154), 7, y, sel ? PAPER : INK);
      }
    }
    if (m.confirm) {
      panel(10, 30, 148, 30);
      txt('Удалить SMS?', 84, 39, INK, 'center');
      softkeys('Да', 'Нет');
    } else {
      softkeys('Новое', m.out.length ? 'Удалить' : '');
    }
  }

  /* ---------- ringtone visualizer ---------- */
  function newTone() { return { ctx: null, analyser: null, t0: 0, done: false }; }
  function closeTone(t) {
    if (t && t.ctx) {
      t.ctx.close().catch(() => {});
      t.ctx = null;
    }
  }
  function toneElapsed(t) { return t.ctx ? t.ctx.currentTime - t.t0 : -1; }
  function toneBuild(t) {
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) { toast('Звук недоступен'); return false; }
    const ctx = new AC();
    const analyser = ctx.createAnalyser();
    analyser.fftSize = 256;
    analyser.smoothingTimeConstant = 0.6;
    const master = ctx.createGain();
    master.gain.value = 0.8;
    master.connect(analyser);
    analyser.connect(ctx.destination);
    const t0 = ctx.currentTime + 0.1;
    NOTES.forEach((n, i) => {
      const f = n[1];
      const len = n[2] * BEAT;
      const at = t0 + STARTS[i];
      const o = ctx.createOscillator();
      const gn = ctx.createGain();
      o.type = 'square';
      o.frequency.value = f;
      gn.gain.setValueAtTime(0, at);
      gn.gain.linearRampToValueAtTime(0.3, at + 0.015);
      gn.gain.setValueAtTime(0.3, at + len * 0.8);
      gn.gain.linearRampToValueAtTime(0, at + len * 0.95);
      o.connect(gn);
      gn.connect(master);
      o.start(at);
      o.stop(at + len);
    });
    t.ctx = ctx;
    t.analyser = analyser;
    t.t0 = t0;
    ctx.resume();
    return true;
  }
  function toneToggle() {
    let t = S.tone;
    if (t.done) { closeTone(t); t = S.tone = newTone(); }
    if (!t.ctx) { toneBuild(t); return; }
    if (t.ctx.state === 'running') t.ctx.suspend();
    else t.ctx.resume();
  }
  function toneRestart() {
    closeTone(S.tone);
    S.tone = newTone();
    toneToggle();
  }
  function toneKey(k) {
    switch (k) {
      case 'Enter': case 'F1': case 'Space': toneToggle(); break;
      case '5': toneRestart(); break;
      case 'F2': case 'Escape': goMenu(); break;
      default: break;
    }
  }
  function drawTone() {
    const tn = S.tone;
    header('МЕЛОДИЯ');
    const el = toneElapsed(tn);
    let idx = -1;
    if (el >= 0) {
      for (let i = 0; i < NOTES.length; i++) {
        if (el >= STARTS[i] && el < STARTS[i] + NOTES[i][2] * BEAT) { idx = i; break; }
      }
    }
    const ended = tn.done;
    const playing = !!tn.ctx && tn.ctx.state === 'running' && !ended;
    txt(ended ? 'Конец мелодии' : `Нота: ${idx >= 0 ? NOTES[idx][0] : '—'}`, 3, 15);
    txt('5 — сначала', 165, 15, INK, 'right');

    const bins = new Uint8Array(tn.analyser ? tn.analyser.frequencyBinCount : 128);
    if (tn.analyser && playing) tn.analyser.getByteFrequencyData(bins);
    const BARS = 14;
    const BW = 8;
    const GAP = 3;
    const x0 = Math.floor((W - (BARS * BW + (BARS - 1) * GAP)) / 2);
    const base = 70;
    for (let i = 0; i < BARS; i++) {
      const v = bins[1 + Math.floor((i * 18) / BARS)] || 0;
      const h = Math.max(1, Math.round((v / 255) * 40));
      box(x0 + i * (BW + GAP), base - h + 1, BW, h, INK);
    }
    box(x0, base + 1, BARS * BW + (BARS - 1) * GAP, 1, INK);

    g.strokeStyle = INK; g.lineWidth = 1;
    g.strokeRect(2.5, 73.5, 163, 4);
    const pr = ended ? 1 : el > 0 ? Math.min(1, el / TOTAL) : 0;
    box(3, 74, Math.round(161 * pr), 3, INK);

    softkeys(playing ? 'Пауза' : ended ? 'Заново' : 'Играть', 'Назад');
  }

  /* ---------- toast ---------- */
  function toast(text) {
    S.toast = { text, until: now() + 1400 };
  }
  function drawToast() {
    if (!S.toast) return;
    if (now() > S.toast.until) { S.toast = null; return; }
    const w = Math.ceil(g.measureText(S.toast.text).width) + 10;
    const x = Math.round((W - w) / 2);
    box(x, 40, w, 13, INK);
    txt(S.toast.text, W / 2, 42, PAPER, 'center');
  }

  /* ---------- main loop ---------- */
  function handleKey(k) {
    if (S.view === 'menu') menuKey(k);
    else if (S.view === 'snake') snakeKey(k);
    else if (S.view === 'sms') smsKey(k);
    else if (S.view === 'tone') toneKey(k);
  }
  function update(t) {
    const sn = S.snake;
    if (sn && sn.state === 'running' && t - sn.last >= sn.interval) {
      sn.last = t;
      snakeStep(sn);
    }
    const tn = S.tone;
    if (tn && tn.ctx && tn.ctx.state === 'running' && toneElapsed(tn) >= TOTAL + 0.3) {
      tn.done = true;
      tn.ctx.suspend();
    }
  }
  function blit() {
    const src = g.getImageData(0, 0, W, H).data;
    const dst = frame.data;
    for (let p = 0; p < src.length; p += 4) {
      const c = (src[p] + src[p + 1] + src[p + 2]) / 3 < 128 ? DARK : LIGHT;
      dst[p] = c[0];
      dst[p + 1] = c[1];
      dst[p + 2] = c[2];
      dst[p + 3] = 255;
    }
    dctx.putImageData(frame, 0, 0);
  }
  function render(t) {
    g.fillStyle = PAPER;
    g.fillRect(0, 0, W, H);
    if (S.view === 'menu') drawMenu();
    else if (S.view === 'snake') drawSnake();
    else if (S.view === 'sms') drawSms(t);
    else drawTone();
    drawToast();
    blit();
    if (shownView !== S.view) {
      shownView = S.view;
      display.setAttribute('aria-label', 'Экран телефона: ' + VIEW_NAMES[S.view]);
    }
  }
  function loop() {
    const t = now();
    update(t);
    render(t);
    requestAnimationFrame(loop);
  }

  /* ---------- input ---------- */
  function flash(k) {
    const b = document.querySelector(`button[data-key='${k}']`);
    if (!b) return;
    b.classList.add('lit');
    clearTimeout(b._litTimer);
    b._litTimer = setTimeout(() => b.classList.remove('lit'), 120);
  }
  function press(k) {
    flash(k);
    handleKey(k);
  }
  const NAMED = new Set(['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Enter', 'Escape', 'Backspace', 'F1', 'F2', 'Space']);
  window.addEventListener('keydown', e => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const k = e.key === ' ' ? 'Space' : e.key;
    if (!(k.length === 1 || NAMED.has(k))) return;
    e.preventDefault();
    if (e.repeat && (k === 'Enter' || k === 'Space' || k === 'F1' || k === 'F2')) return;
    press(k);
  });
  document.querySelectorAll('button[data-key]').forEach(b => {
    b.addEventListener('pointerdown', e => {
      e.preventDefault();
      press(b.dataset.key);
    });
  });

  function fitPhone() {
    const s = Math.min((window.innerWidth * 0.94) / 380, (window.innerHeight * 0.9) / 660);
    document.documentElement.style.setProperty('--s', s.toFixed(4));
  }
  window.addEventListener('resize', fitPhone);
  fitPhone();

  S.sms = newSms();
  requestAnimationFrame(loop);
})();
