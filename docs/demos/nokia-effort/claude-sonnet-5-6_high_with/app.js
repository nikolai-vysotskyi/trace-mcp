(function () {
  'use strict';
  const W = 96, H = 64;
  const BG = [199, 240, 216], INK = [67, 82, 61];
  const canvas = document.getElementById('lcd');
  const ctx = canvas.getContext('2d', { willReadFrequently: true });
  const phone = document.getElementById('phone');
  const statusEl = document.getElementById('status');
  ctx.font = 'bold 11px Tahoma, Arial, sans-serif';

  function load(key, fallback) {
    try { const v = JSON.parse(memoryStore.getItem('n3310.' + key)); return v === null ? fallback : v; } catch (e) { return fallback; }
  }
  function save(key, value) {
    try { memoryStore.setItem('n3310.' + key, JSON.stringify(value)); } catch (e) { /* storage is unavailable */ }
  }

  let screen = 'boot';
  let since = performance.now();
  let menuIndex = 0;
  let toastData = null;
  let confirmData = null;
  let beeps = load('beeps', true);
  let best = load('best', 0);
  let level = load('level', 4);
  let walls = load('walls', true);
  let archive = load('archive', []);
  let archiveIndex = 0, archiveScroll = 0;
  let snakeIndex = 0;
  let game = null;
  let number = '';
  const sms = { text: '', cur: 0, lang: 'ru', mode: 0, tap: null };

  function go(name) { screen = name; since = performance.now(); sms.tap = null; }
  function toast(lines, then, ms) { toastData = { lines: lines, then: then, ms: ms || 1500 }; go('toast'); }
  function ask(lines, back, yes) { confirmData = { lines: lines, back: back, yes: yes }; go('confirm'); }

  /* ---------- sound ---------- */
  let ac = null, analyser = null, voice = null;
  function audio() {
    const A = window.AudioContext || window.webkitAudioContext;
    if (!A) return null;
    if (!ac) {
      ac = new A();
      analyser = ac.createAnalyser();
      analyser.fftSize = 256;
      analyser.smoothingTimeConstant = 0.5;
      analyser.connect(ac.destination);
    }
    if (ac.state === 'suspended') ac.resume();
    return ac;
  }
  function tone(freq, dur, vol, out) {
    const o = ac.createOscillator(), g = ac.createGain(), t = ac.currentTime;
    o.type = 'square';
    o.frequency.value = freq;
    g.gain.setValueAtTime(vol, t);
    g.gain.setValueAtTime(vol, t + dur * 0.8);
    g.gain.linearRampToValueAtTime(0, t + dur);
    o.connect(g);
    g.connect(out || ac.destination);
    o.start(t);
    o.stop(t + dur);
    return o;
  }

  /* ---------- Nokia Tune (F. Tarrega, Gran Vals) ---------- */
  const UNIT = 1 / 6;
  let total = 0;
  const NOTES = [[76,1],[74,1],[66,2],[68,2],[73,1],[71,1],[62,2],[64,2],[71,1],[69,1],[61,2],[64,2],[69,4]].map(function (n) {
    const note = { midi: n[0], start: total, dur: n[1], freq: 440 * Math.pow(2, (n[0] - 69) / 12) };
    total += n[1];
    return note;
  });
  const NAMES = { 61: 'До#', 62: 'Ре', 64: 'Ми', 66: 'Фа#', 68: 'Соль#', 69: 'Ля', 71: 'Си', 73: 'До#', 74: 'Ре', 76: 'Ми' };
  const tune = { playing: false, pos: 0, idx: -1, loop: true, view: 0 };

  function silence() { if (voice) { try { voice.stop(); } catch (e) { /* already stopped */ } voice = null; } }
  function pauseTune() { tune.playing = false; tune.idx = -1; silence(); }
  function stopTune() { pauseTune(); tune.pos = 0; }
  function updateTune(dt) {
    if (!tune.playing) return;
    tune.pos += dt;
    const u = tune.pos / UNIT;
    if (u >= total) {
      tune.idx = -1;
      if (!tune.loop) stopTune();
      else if (tune.pos > total * UNIT + 1.2) tune.pos = 0;
      return;
    }
    const i = NOTES.findIndex(function (n) { return u >= n.start && u < n.start + n.dur; });
    if (i !== tune.idx) {
      tune.idx = i;
      if (ac) voice = tone(NOTES[i].freq, NOTES[i].dur * UNIT * 0.95, 0.07, analyser);
    }
  }

  /* ---------- snake ---------- */
  const COLS = 23, ROWS = 12;
  const DIRS = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };
  function placeFood() {
    const free = [];
    for (let y = 0; y < ROWS; y++) for (let x = 0; x < COLS; x++) {
      if (!game.body.some(function (s) { return s[0] === x && s[1] === y; })) free.push([x, y]);
    }
    game.food = free.length ? free[Math.floor(Math.random() * free.length)] : null;
  }
  function newGame() {
    game = { body: [[8, 6], [7, 6], [6, 6], [5, 6]], dir: 'right', queue: [], score: 0, paused: false, acc: 0, record: false, food: null };
    placeFood();
    go('game');
  }
  function turn(d) {
    if (game.paused) return;
    const last = game.queue.length ? game.queue[game.queue.length - 1] : game.dir;
    if (DIRS[d][0] + DIRS[last][0] === 0 && DIRS[d][1] + DIRS[last][1] === 0) return;
    if (d !== last && game.queue.length < 3) game.queue.push(d);
  }
  function gameOver() {
    go('over');
    if (ac && beeps) tone(160, 0.4, 0.06);
  }
  function step() {
    if (game.queue.length) game.dir = game.queue.shift();
    const v = DIRS[game.dir];
    let x = game.body[0][0] + v[0], y = game.body[0][1] + v[1];
    if (walls && (x < 0 || y < 0 || x >= COLS || y >= ROWS)) return gameOver();
    x = (x + COLS) % COLS;
    y = (y + ROWS) % ROWS;
    const eat = game.food && x === game.food[0] && y === game.food[1];
    const solid = eat ? game.body : game.body.slice(0, -1);
    if (solid.some(function (s) { return s[0] === x && s[1] === y; })) return gameOver();
    game.body.unshift([x, y]);
    if (!eat) { game.body.pop(); return; }
    game.score += level;
    if (game.score > best) { best = game.score; game.record = true; save('best', best); }
    if (ac && beeps) tone(1400, 0.06, 0.04);
    placeFood();
    if (!game.food) gameOver();
  }
  function snakeItems() {
    const items = ['Новая игра', 'Уровень: ' + level, walls ? 'Стены: да' : 'Стены: нет', 'Обнулить'];
    if (game && game.paused) items.unshift('Продолжить');
    return items;
  }
  function snakeSelect() {
    const item = snakeItems()[snakeIndex];
    if (item === 'Продолжить') go('game');
    else if (item === 'Новая игра') newGame();
    else if (item.indexOf('Уровень') === 0) { level = level % 9 + 1; save('level', level); }
    else if (item.indexOf('Стены') === 0) { walls = !walls; save('walls', walls); game = null; snakeIndex = 2; }
    else ask(['Обнулить', 'рекорд?'], 'smenu', function () { best = 0; save('best', 0); toast(['Рекорд', 'обнулён'], 'smenu'); });
  }

  /* ---------- SMS ---------- */
  const SETS = {
    ru: ['', '.,?!1-():', 'абвг2', 'деёжз3', 'ийкл4', 'мноп5', 'рсту6', 'фхцч7', 'шщъы8', 'ьэюя9'],
    en: ['', '.,?!1-():', 'abc2', 'def3', 'ghi4', 'jkl5', 'mno6', 'pqrs7', 'tuv8', 'wxyz9']
  };
  function modeName() {
    const names = sms.lang === 'ru' ? ['Абв', 'абв', 'АБВ'] : ['Abc', 'abc', 'ABC'];
    return sms.mode === 3 ? '123' : names[sms.mode];
  }
  function cased(ch, pos) {
    if (sms.mode === 2) return ch.toUpperCase();
    if (sms.mode === 0) {
      const before = sms.text.slice(0, pos).trim();
      if (!before || '.!?'.indexOf(before.slice(-1)) >= 0) return ch.toUpperCase();
    }
    return ch;
  }
  function insert(ch) {
    if (sms.text.length >= 160) return false;
    sms.text = sms.text.slice(0, sms.cur) + ch + sms.text.slice(sms.cur);
    sms.cur++;
    return true;
  }
  function multiTap(key) {
    const now = performance.now();
    if (sms.mode === 3) { insert(key); return; }
    const set = key === '0' ? ' 0' : SETS[sms.lang][Number(key)];
    const t = sms.tap;
    if (t && t.key === key && now - t.time < 1100) {
      t.idx = (t.idx + 1) % set.length;
      t.time = now;
      sms.text = sms.text.slice(0, t.pos) + cased(set[t.idx], t.pos) + sms.text.slice(t.pos + 1);
    } else {
      sms.tap = null;
      if (insert(cased(set[0], sms.cur))) sms.tap = { key: key, idx: 0, pos: sms.cur - 1, time: now, set: set };
    }
  }
  function wrap(str) {
    const lines = [];
    let start = 0;
    do {
      let end = start, space = -1;
      while (end < str.length && ctx.measureText(str.slice(start, end + 1)).width <= 91) {
        if (str[end] === ' ') space = end;
        end++;
      }
      if (end < str.length && space >= start && str[end] !== ' ') end = space + 1;
      if (end === start && end < str.length) end++;
      lines.push([start, end]);
      start = end;
    } while (start < str.length);
    return lines;
  }

  /* ---------- input ---------- */
  const MENU = ['Змейка', 'Написать', 'Архив SMS', 'Рингтон', 'Сигналы'];
  function openItem() {
    if (menuIndex === 0) { snakeIndex = 0; go('smenu'); }
    else if (menuIndex === 1) go('compose');
    else if (menuIndex === 2) { archiveIndex = 0; archiveScroll = 0; go('archive'); }
    else if (menuIndex === 3) go('tune');
    else { beeps = !beeps; save('beeps', beeps); toast(['Сигналы', beeps ? 'включены' : 'выключены'], 'menu', 1100); }
  }
  function home() {
    if (screen === 'off') return;
    if (screen === 'game') game.paused = true;
    if (screen === 'tune') stopTune();
    go(screen === 'menu' ? 'idle' : 'menu');
  }

  function press(k, long) {
    if (k === 'power') {
      if (screen === 'off') { audio(); go('boot'); }
      else { stopTune(); if (game) game.paused = true; go('off'); }
      return;
    }
    if (screen === 'off' || screen === 'boot') return;
    audio();
    if (ac && beeps && screen !== 'tune' && screen !== 'game') tone(1050, 0.035, 0.025);
    if (k === 'home') return home();
    const digit = k.length === 1 && k >= '0' && k <= '9';
    const vertical = k === 'up' || k === 'left' ? -1 : (k === 'down' || k === 'right' ? 1 : 0);

    switch (screen) {
      case 'idle':
        if (k === 'navi') go('menu');
        break;
      case 'menu':
        if (vertical) menuIndex = (menuIndex + vertical + MENU.length) % MENU.length;
        else if (k === 'navi') openItem();
        else if (k === 'c') go('idle');
        else if (digit && k >= '1' && Number(k) <= MENU.length) { menuIndex = Number(k) - 1; openItem(); }
        break;
      case 'smenu': {
        const len = snakeItems().length;
        if (k === 'up' || k === '2') snakeIndex = (snakeIndex + len - 1) % len;
        else if (k === 'down' || k === '8') snakeIndex = (snakeIndex + 1) % len;
        else if ((vertical || k === '4' || k === '6') && snakeItems()[snakeIndex].indexOf('Уровень') === 0) {
          level = Math.min(9, Math.max(1, level + (k === 'left' || k === '4' ? -1 : 1)));
          save('level', level);
        } else if (k === 'navi') snakeSelect();
        else if (k === 'c') go('menu');
        break;
      }
      case 'game': {
        const d = { '2': 'up', '8': 'down', '4': 'left', '6': 'right', up: 'up', down: 'down', left: 'left', right: 'right' }[k];
        if (d) turn(d);
        else if (k === 'navi' || k === '5') game.paused = !game.paused;
        else if (k === 'c') {
          if (game.paused) { snakeIndex = 0; go('smenu'); } else game.paused = true;
        }
        break;
      }
      case 'over':
        if (k === 'c') { game = null; snakeIndex = 0; go('smenu'); }
        else if ((k === 'navi' || k === '5') && performance.now() - since > 600) newGame();
        break;
      case 'compose':
        if (digit) {
          if (long) { sms.tap = null; insert(k); } else multiTap(k);
          break;
        }
        sms.tap = null;
        if (k === '*') sms.lang = sms.lang === 'ru' ? 'en' : 'ru';
        else if (k === '#') sms.mode = (sms.mode + 1) % 4;
        else if (vertical) sms.cur = Math.min(sms.text.length, Math.max(0, sms.cur + vertical));
        else if (k === 'navi') {
          if (sms.text.trim()) go('number'); else toast(['Сначала', 'наберите', 'текст'], 'compose');
        } else if (k === 'c') {
          if (long && sms.text) ask(['Стереть', 'весь текст?'], 'compose', function () { sms.text = ''; sms.cur = 0; go('compose'); });
          else if (sms.cur > 0) { sms.text = sms.text.slice(0, sms.cur - 1) + sms.text.slice(sms.cur); sms.cur--; }
          else if (!sms.text) go('menu');
        }
        break;
      case 'number':
        if ((digit || k === '*' || k === '#') && number.length < 14) number += k === '*' ? '+' : k;
        else if (k === 'c') {
          if (!number) go('compose'); else number = long ? '' : number.slice(0, -1);
        } else if (k === 'navi') {
          if (number.length >= 3) go('sending'); else toast(['Введите', 'номер'], 'number');
        }
        break;
      case 'sending':
        if (k === 'c') toast(['Отправка', 'отменена'], 'compose');
        break;
      case 'toast':
        go(toastData.then);
        break;
      case 'confirm':
        if (k === 'navi') confirmData.yes();
        else if (k === 'c') go(confirmData.back);
        break;
      case 'archive': {
        if (k === 'c') { go('menu'); break; }
        if (!archive.length) { if (k === 'navi') go('menu'); break; }
        const count = archive.length;
        if (vertical) {
          const lines = wrap(archive[archiveIndex].text).length;
          const next = archiveScroll + vertical;
          if (next >= 0 && next <= lines - 3) archiveScroll = next;
          else { archiveIndex = (archiveIndex + vertical + count) % count; archiveScroll = 0; }
        } else if (k === 'navi') {
          ask(['Удалить', 'это SMS?'], 'archive', function () {
            archive.splice(archiveIndex, 1);
            save('archive', archive);
            archiveIndex = 0;
            archiveScroll = 0;
            toast(['SMS', 'удалено'], 'archive', 1000);
          });
        }
        break;
      }
      case 'tune':
        if (k === 'navi' || k === '5') {
          if (tune.playing) pauseTune(); else tune.playing = true;
        } else if (vertical) tune.view = (tune.view + vertical + 3) % 3;
        else if (k === '*') tune.loop = !tune.loop;
        else if (k === 'c') {
          if (!long && (tune.playing || tune.pos > 0)) stopTune(); else { stopTune(); go('menu'); }
        }
        break;
    }
  }

  /* ---------- drawing ---------- */
  function rect(x, y, w, h) { ctx.fillRect(x, y, w, h); }
  function frame(x, y, w, h) { rect(x, y, w, 1); rect(x, y + h - 1, w, 1); rect(x, y, 1, h); rect(x + w - 1, y, 1, h); }
  function text(str, x, y, align, inverse) {
    ctx.textAlign = align || 'left';
    ctx.globalCompositeOperation = inverse ? 'destination-out' : 'source-over';
    ctx.fillText(str, x, y);
    ctx.globalCompositeOperation = 'source-over';
  }
  function center(str, y) { text(str, 48, y, 'center'); }
  function soft(str) { center(str, 61); }
  function line(x0, y0, x1, y1) {
    const n = Math.max(Math.abs(x1 - x0), Math.abs(y1 - y0)) || 1;
    for (let i = 0; i <= n; i++) rect(Math.round(x0 + (x1 - x0) * i / n), Math.round(y0 + (y1 - y0) * i / n), 1, 1);
  }
  function envelope(x, y, w, h) {
    frame(x, y, w, h);
    const mx = x + Math.floor(w / 2), my = y + Math.floor(h / 2);
    line(x, y, mx, my);
    line(mx, my, x + w - 1, y);
  }
  function icon(i) {
    if (i === 0) {
      [[28,38,22,5],[45,27,5,14],[45,27,20,5],[60,18,5,14],[60,18,12,7]].forEach(function (r) { rect(r[0], r[1], r[2], r[3]); });
      ctx.clearRect(68, 20, 2, 2);
      rect(75, 21, 3, 1);
      rect(28, 22, 3, 7);
      rect(26, 24, 7, 3);
    } else if (i === 1) {
      envelope(30, 19, 36, 25);
      line(30, 43, 42, 31);
      line(65, 43, 53, 31);
    } else if (i === 2) {
      envelope(36, 16, 30, 19);
      ctx.clearRect(29, 23, 32, 23);
      envelope(30, 24, 30, 20);
    } else if (i === 3) {
      rect(40, 19, 2, 22);
      rect(58, 16, 2, 22);
      line(40, 19, 59, 16);
      line(40, 20, 59, 17);
      line(40, 21, 59, 18);
      rect(34, 39, 8, 5);
      rect(35, 38, 6, 7);
      rect(52, 36, 8, 5);
      rect(53, 35, 6, 7);
    } else {
      rect(32, 26, 8, 10);
      for (let x = 0; x < 10; x++) rect(40 + x, 26 - x, 1, 10 + x * 2);
      if (beeps) { line(55, 25, 58, 31); line(58, 31, 55, 37); line(61, 20, 66, 31); line(66, 31, 61, 42); }
      else { line(55, 26, 66, 37); line(66, 26, 55, 37); }
    }
  }
  function fit(str, width) {
    while (str && ctx.measureText(str).width > width) str = str.slice(1);
    return str;
  }

  function drawGame(now) {
    text('Счёт ' + game.score, 1, 10);
    text(String(best), 95, 10, 'right');
    if (walls) frame(0, 12, 96, 52);
    else for (let i = 0; i < 96; i += 4) {
      rect(i, 12, 2, 1);
      rect(i, 63, 2, 1);
      if (i < 52) { rect(0, 12 + i, 1, 2); rect(95, 12 + i, 1, 2); }
    }
    game.body.forEach(function (s, i) {
      const x = 2 + s[0] * 4, y = 14 + s[1] * 4;
      rect(x, y, 3, 3);
      const p = game.body[i - 1];
      if (p) {
        const dx = p[0] - s[0], dy = p[1] - s[1];
        if (Math.abs(dx) + Math.abs(dy) === 1) rect(x + (dx === 1 ? 3 : dx === -1 ? -1 : 0), y + (dy === 1 ? 3 : dy === -1 ? -1 : 0), dx ? 1 : 3, dy ? 1 : 3);
      } else ctx.clearRect(x + 1, y + 1, 1, 1);
    });
    if (game.food) {
      const fx = 2 + game.food[0] * 4, fy = 14 + game.food[1] * 4;
      rect(fx + 1, fy, 1, 3);
      rect(fx, fy + 1, 3, 1);
      ctx.clearRect(fx + 1, fy + 1, 1, 1);
    }
    if (game.paused) {
      ctx.clearRect(20, 24, 56, 28);
      frame(20, 24, 56, 28);
      center('Пауза', 36);
      center('— далее', 48);
    }
  }

  function drawTune(now) {
    const current = NOTES[tune.idx];
    text(current ? 'Нота ' + NAMES[current.midi] : 'Nokia Tune', 1, 10);
    if (tune.loop) text('∞', 95, 10, 'right');
    const u = tune.pos / UNIT;
    if (tune.view === 0) {
      NOTES.forEach(function (n, i) {
        const x = 4 + n.start * 4, y = 46 - (n.midi - 61) * 2, w = n.dur * 4 - 1;
        if (i === tune.idx) rect(x, y - 2, w, 6);
        else if (tune.pos > 0 && n.start < u) rect(x, y, w, 2);
        else frame(x, y - 1, w, 4);
      });
      if (tune.pos > 0 && u < total) for (let y = 13; y < 50; y += 3) rect(4 + Math.floor(u * 4), y, 1, 1);
    } else if (tune.view === 1) {
      const data = new Uint8Array(128);
      if (analyser && tune.playing) analyser.getByteFrequencyData(data);
      for (let i = 0; i < 16; i++) {
        let v = Math.max(data[i * 2 + 1], data[i * 2 + 2]) / 255;
        if (!ac && current) v = Math.abs(Math.sin(now / 90 + i * current.midi)) * 0.8;
        const h = 1 + Math.round(v * 35);
        for (let y = 0; y < h; y += 3) rect(1 + i * 6, 48 - y, 4, 2);
      }
    } else {
      const wave = new Uint8Array(256).fill(128);
      if (analyser && tune.playing) analyser.getByteTimeDomainData(wave);
      let prev = 31;
      for (let x = 0; x < 96; x++) {
        let v = (wave[x * 2] - 128) * 1.8;
        if (!ac && current) v = Math.sin(x * current.freq / 1800 + now / 60) * 14;
        const y = Math.round(31 - Math.max(-17, Math.min(17, v)));
        line(Math.max(0, x - 1), prev, x, y);
        prev = y;
      }
    }
    soft(tune.playing ? 'Пауза' : 'Играть');
  }

  function render(now) {
    ctx.clearRect(0, 0, W, H);
    ctx.fillStyle = '#000';
    const blink = Math.floor(now / 450) % 2 === 0;
    if (screen === 'boot') {
      center('NOKIA', 30);
      const p = Math.min(1, (now - since) / 1300);
      frame(18, 40, 60, 5);
      rect(19, 41, Math.round(58 * p), 3);
    } else if (screen === 'idle') {
      for (let i = 0; i < 4; i++) {
        rect(0, 46 - i * 8, 2 + i, 6);
        rect(94 - i, 46 - i * 8, 2 + i, 6);
      }
      line(0, 2, 3, 6);
      line(6, 2, 3, 6);
      rect(3, 2, 1, 10);
      frame(88, 5, 7, 6);
      rect(95, 7, 1, 2);
      const d = new Date();
      center('NOKIA', 22);
      center(String(d.getHours()).padStart(2, '0') + ':' + String(d.getMinutes()).padStart(2, '0'), 38);
      soft('Меню');
    } else if (screen === 'menu') {
      text(MENU[menuIndex], 1, 10);
      text(String(menuIndex + 1), 95, 10, 'right');
      icon(menuIndex);
      rect(94, 14, 1, 34);
      rect(93, 14 + menuIndex * 7, 3, 6);
      soft('Выбрать');
    } else if (screen === 'smenu') {
      const items = snakeItems();
      center('Змейка', 10);
      const top = Math.min(Math.max(0, snakeIndex - 1), items.length - 3);
      for (let i = 0; i < 3; i++) {
        const sel = top + i === snakeIndex;
        if (sel) rect(0, 13 + i * 12, 96, 12);
        text(items[top + i], 3, 22 + i * 12, 'left', sel);
      }
      soft('Выбрать');
    } else if (screen === 'game') {
      drawGame(now);
    } else if (screen === 'over') {
      center('Конец игры', 11);
      center('Счёт: ' + game.score, 25);
      center(game.record ? 'Новый рекорд!' : 'Рекорд: ' + best, 39);
      soft('Ещё раз');
    } else if (screen === 'compose') {
      const t = sms.tap;
      if (t) {
        let x = 1;
        t.set.split('').forEach(function (ch, i) {
          const label = ch === ' ' ? '_' : ch;
          const w = Math.ceil(ctx.measureText(label).width) + 1;
          if (i === t.idx) rect(x, 0, w, 12);
          text(label, x, 10, 'left', i === t.idx);
          x += w;
        });
      } else {
        text(modeName(), 1, 10);
        text(String(160 - sms.text.length), 95, 10, 'right');
      }
      rect(0, 12, 96, 1);
      const lines = wrap(sms.text);
      let at = lines.findIndex(function (l) { return sms.cur >= l[0] && sms.cur < l[1]; });
      if (at < 0) at = lines.length - 1;
      const first = Math.max(0, at - 2);
      lines.slice(first, first + 3).forEach(function (l, i) {
        const y = 23 + i * 12;
        text(sms.text.slice(l[0], l[1]), 1, y);
        if (first + i === at) {
          const x = 1 + Math.round(ctx.measureText(sms.text.slice(l[0], sms.cur)).width);
          if (t) {
            const start = 1 + Math.round(ctx.measureText(sms.text.slice(l[0], t.pos)).width);
            rect(start, y + 2, Math.max(3, x - start), 1);
          } else if (blink) rect(Math.min(x, 95), y - 9, 1, 11);
        }
      });
      soft('Отправить');
    } else if (screen === 'number') {
      center('Номер:', 12);
      frame(1, 20, 94, 18);
      const shown = fit(number, 86);
      text(shown, 4, 33);
      if (blink) rect(5 + Math.round(ctx.measureText(shown).width), 24, 1, 11);
      soft('ОК');
    } else if (screen === 'sending') {
      center('Отправка...', 12);
      const p = Math.min(1, (now - since) / 2200);
      const x = Math.round(-24 + p * 120);
      envelope(x, 22, 24, 16);
      for (let i = 0; i < 3; i++) rect(x - 10 - i * 3, 25 + i * 5, 8, 1);
      frame(10, 46, 76, 6);
      rect(11, 47, Math.round(74 * p), 4);
    } else if (screen === 'toast') {
      frame(0, 0, 96, 64);
      const y = 36 - (toastData.lines.length - 1) * 7;
      toastData.lines.forEach(function (l, i) { center(l, y + i * 14); });
    } else if (screen === 'confirm') {
      confirmData.lines.forEach(function (l, i) { center(l, 14 + i * 13); });
      center('C — нет', 44);
      rect(30, 51, 36, 13);
      text('Да', 48, 61, 'center', true);
    } else if (screen === 'archive') {
      if (!archive.length) {
        center('Архив', 22);
        center('пуст', 36);
        soft('Назад');
      } else {
        const m = archive[archiveIndex];
        const head = (archiveIndex + 1) + '/' + archive.length;
        text(head, 1, 10);
        text(fit(m.to, 90 - ctx.measureText(head).width), 95, 10, 'right');
        rect(0, 12, 96, 1);
        wrap(m.text).slice(archiveScroll, archiveScroll + 3).forEach(function (l, i) { text(m.text.slice(l[0], l[1]), 1, 23 + i * 12); });
        soft('Удалить');
      }
    } else if (screen === 'tune') {
      drawTune(now);
    }

    const img = ctx.getImageData(0, 0, W, H), d = img.data;
    for (let i = 0; i < d.length; i += 4) {
      const c = d[i + 3] > 110 ? INK : BG;
      d[i] = c[0];
      d[i + 1] = c[1];
      d[i + 2] = c[2];
      d[i + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
  }

  function describe() {
    switch (screen) {
      case 'off': return 'Телефон выключен';
      case 'boot': return 'Включение';
      case 'idle': return 'Главный экран. Средняя клавиша открывает меню';
      case 'menu': return 'Меню: ' + MENU[menuIndex];
      case 'smenu': return 'Змейка: ' + snakeItems()[snakeIndex];
      case 'game': return (game.paused ? 'Пауза. ' : 'Игра. ') + 'Счёт ' + game.score;
      case 'over': return 'Конец игры. Счёт ' + game.score + ', рекорд ' + best;
      case 'compose': return 'SMS, режим ' + modeName() + ': ' + (sms.text || 'пусто');
      case 'number': return 'Номер получателя: ' + (number || 'пусто');
      case 'sending': return 'Отправка сообщения';
      case 'toast': return toastData.lines.join(' ');
      case 'confirm': return confirmData.lines.join(' ') + ' Средняя клавиша — да, C — нет';
      case 'archive': return archive.length ? 'SMS ' + (archiveIndex + 1) + ' из ' + archive.length + ' для ' + archive[archiveIndex].to + ': ' + archive[archiveIndex].text : 'Архив пуст';
      default: return 'Рингтон Nokia Tune, ' + (tune.playing ? 'играет' : 'остановлен') + ', вид: ' + ['ноты', 'эквалайзер', 'волна'][tune.view];
    }
  }

  let last = performance.now(), spoken = '';
  function loop(now) {
    const dt = Math.min(0.1, Math.max(0, (now - last) / 1000));
    last = now;
    const age = performance.now() - since;
    if (screen === 'boot' && age > 1300) go('idle');
    if (screen === 'toast' && age > toastData.ms) go(toastData.then);
    if (screen === 'sending' && age > 2200) {
      archive.unshift({ to: number, text: sms.text });
      archive = archive.slice(0, 20);
      save('archive', archive);
      sms.text = '';
      sms.cur = 0;
      number = '';
      toast(['Сообщение', 'отправлено!'], 'menu', 1800);
    }
    if (sms.tap && performance.now() - sms.tap.time >= 1100) sms.tap = null;
    if (screen === 'game' && !game.paused) {
      game.acc += dt;
      const interval = (330 - level * 29) / 1000;
      if (game.acc >= interval) { game.acc = 0; step(); }
    }
    updateTune(dt);
    phone.classList.toggle('ringing', tune.playing);
    render(now);
    const say = describe();
    if (say !== spoken) { spoken = say; statusEl.textContent = say; }
    requestAnimationFrame(loop);
  }

  document.querySelectorAll('button[data-key]').forEach(function (button) {
    const key = button.dataset.key;
    let timer = 0, held = false;
    button.addEventListener('mousedown', function (e) { e.preventDefault(); });
    button.addEventListener('pointerdown', function () {
      held = false;
      clearTimeout(timer);
      timer = setTimeout(function () { held = true; press(key, true); }, 600);
    });
    ['pointerup', 'pointerleave', 'pointercancel'].forEach(function (type) {
      button.addEventListener(type, function () { clearTimeout(timer); });
    });
    button.addEventListener('click', function (e) {
      if (!(held && e.detail !== 0)) press(key, false);
      held = false;
    });
  });
  phone.addEventListener('contextmenu', function (e) { e.preventDefault(); });

  function flash(key) {
    const b = document.querySelector('button[data-key="' + key + '"]');
    if (!b) return;
    b.classList.add('pressed');
    setTimeout(function () { b.classList.remove('pressed'); }, 120);
  }
  const KEYMAP = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'navi', Backspace: 'c', Delete: 'c', Escape: 'home', ' ': 'navi' };
  document.addEventListener('keydown', function (e) {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if ((e.key === 'Enter' || e.key === ' ') && e.target.closest && e.target.closest('button')) return;
    if (e.repeat && e.key.indexOf('Arrow') !== 0 && e.key !== 'Backspace') { if (KEYMAP[e.key]) e.preventDefault(); return; }
    const isKey = e.key.length === 1 && '0123456789*#'.indexOf(e.key) >= 0;
    if (screen === 'compose' && e.key.length === 1 && !isKey) {
      e.preventDefault();
      sms.tap = null;
      insert(e.key);
      return;
    }
    const k = isKey ? e.key : KEYMAP[e.key];
    if (!k) return;
    e.preventDefault();
    flash(k === 'left' ? 'up' : k === 'right' ? 'down' : k);
    press(k, false);
  });

  document.addEventListener('visibilitychange', function () {
    if (!document.hidden) return;
    if (game && screen === 'game') game.paused = true;
    pauseTune();
  });

  function resize() {
    const vw = document.documentElement.clientWidth, vh = window.innerHeight;
    let scale;
    if (vw > 760) scale = Math.min(vh * 0.9 / 648, (vw - 32) / 284);
    else {
      const chrome = document.querySelector('.title').offsetHeight + document.querySelector('.hint').offsetHeight;
      scale = Math.min((vw - 16) / 284, (vh - chrome - 10) / 648);
    }
    scale = Math.max(0.4, scale);
    if (Math.abs(scale - 1) < 0.02) scale = 1;
    const stage = document.getElementById('stage');
    stage.style.width = 284 * scale + 'px';
    stage.style.height = 648 * scale + 'px';
    document.getElementById('scaler').style.transform = 'scale(' + scale + ')';
  }
  window.addEventListener('resize', resize);
  resize();
  requestAnimationFrame(loop);
})();
