(function () {
  'use strict';
  const { Editor, Snake, smsInfo, wrap } = Logic;

  // ---------- Пиксельный экран 84×48 ----------
  const W = 84, H = 48, SCALE = 6;
  const canvas = document.getElementById('lcd');
  const ctx = canvas.getContext('2d');
  canvas.width = W * SCALE;
  canvas.height = H * SCALE;
  const fb = new Uint8Array(W * H);

  function px(x, y, v = 1) {
    if (x >= 0 && y >= 0 && x < W && y < H) fb[y * W + x] = v;
  }
  function rect(x, y, w, h, v = 1) {
    for (let j = y; j < y + h; j++) for (let i = x; i < x + w; i++) px(i, j, v);
  }
  function frame(x, y, w, h) {
    rect(x, y, w, 1); rect(x, y + h - 1, w, 1);
    rect(x, y, 1, h); rect(x + w - 1, y, 1, h);
  }
  function text(str, x, y, v = 1) {
    for (const ch of String(str).toUpperCase()) {
      const glyph = FONT[ch] || FONT['?'];
      for (let row = 0; row < 7; row++) {
        const bits = parseInt(glyph[row], 32);
        for (let col = 0; col < 5; col++) if (bits & (16 >> col)) px(x + col, y + row, v);
      }
      x += 6;
    }
  }
  const textWidth = (s) => s.length * 6 - 1;
  const center = (s, y, v) => text(s, Math.floor((W - textWidth(s)) / 2), y, v);
  const soft = (label) => center(label, 41);

  function flush() {
    ctx.fillStyle = '#a6bd6a';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    for (let y = 0; y < H; y++) {
      for (let x = 0; x < W; x++) {
        ctx.fillStyle = fb[y * W + x] ? '#1f2a14' : '#a0b764';
        ctx.fillRect(x * SCALE, y * SCALE, SCALE - 1, SCALE - 1);
      }
    }
  }

  // ---------- Хранилище ----------
  const store = {
    get(key, fallback) {
      try { return JSON.parse(memoryStore.getItem('n3310.' + key)) ?? fallback; } catch { return fallback; }
    },
    set(key, value) {
      try { memoryStore.setItem('n3310.' + key, JSON.stringify(value)); } catch { /* приватный режим */ }
    },
  };

  // ---------- Звук ----------
  let audio = null, analyser = null;
  function getAudio() {
    const AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) return null;
    if (!audio) {
      audio = new AC();
      analyser = audio.createAnalyser();
      analyser.fftSize = 1024;
      analyser.smoothingTimeConstant = 0.5;
      analyser.connect(audio.destination);
    }
    if (audio.state === 'suspended') audio.resume();
    return audio;
  }
  function tone(freq, start, duration, volume) {
    const osc = audio.createOscillator();
    const gain = audio.createGain();
    osc.type = 'square';
    osc.frequency.value = freq;
    gain.gain.setValueAtTime(0, start);
    gain.gain.linearRampToValueAtTime(volume, start + 0.005);
    gain.gain.setValueAtTime(volume, start + duration * 0.85);
    gain.gain.linearRampToValueAtTime(0, start + duration);
    osc.connect(gain).connect(analyser);
    osc.start(start);
    osc.stop(start + duration);
    return osc;
  }
  function beep(freq = 1400, duration = 0.035) {
    if (getAudio()) tone(freq, audio.currentTime, duration, 0.03);
  }

  // ---------- Навигация ----------
  const stack = [];
  const top = () => stack[stack.length - 1];
  function push(screen) { stack.push(screen); }
  function pop() {
    const screen = stack.pop();
    if (screen && screen.leave) screen.leave();
  }
  function replace(screen) { pop(); push(screen); }

  const isPrev = (k) => k === 'up' || k === 'left';
  const isNext = (k) => k === 'down' || k === 'right';

  // Сообщение на весь экран; закрывается само или любой клавишей.
  function notice(lines, ms, then) {
    let until = performance.now() + ms;
    const done = () => { pop(); if (then) then(); };
    return {
      draw() { lines.forEach((l, i) => center(l, 24 - lines.length * 5 + i * 10)); },
      tick(now) { if (now >= until) done(); },
      key: done,
    };
  }

  function list(title, items, start = 0) {
    let sel = start;
    return {
      draw() {
        const entries = typeof items === 'function' ? items() : items;
        center(title, 0);
        rect(0, 8, W, 1);
        const first = Math.max(0, Math.min(sel - 1, entries.length - 3));
        entries.slice(first, first + 3).forEach((item, i) => {
          const y = 10 + i * 10;
          const on = first + i === sel;
          if (on) rect(0, y, W, 9);
          text(item.label.slice(0, 14), 1, y + 1, on ? 0 : 1);
        });
        soft('Выбрать');
      },
      key(k) {
        const entries = typeof items === 'function' ? items() : items;
        const n = entries.length;
        if (isPrev(k)) sel = (sel + n - 1) % n;
        else if (isNext(k)) sel = (sel + 1) % n;
        else if (k === 'navi' || k === '5') entries[sel].run();
        else if (k === 'c') pop();
      },
    };
  }

  // ---------- Главный экран и меню ----------
  const idle = {
    draw() {
      for (let i = 0; i < 4; i++) { rect(0, 30 - i * 9, i + 2, 7); rect(80 - i + 2, 30 - i * 9, i + 2, 7); }
      const d = new Date();
      const time = String(d.getHours()).padStart(2, '0') + ':' + String(d.getMinutes()).padStart(2, '0');
      text(time, 48, 0);
      center('СВЯЗЬ', 17);
      soft('Меню');
    },
    key(k) { if (k === 'navi') push(mainMenu()); },
  };

  const ICONS = [
    ['................', '.#########......', '.#.......#......', '.#..######......', '.#..#...........', '.#..########....',
      '.#.........#....', '.##########.#...', '...........###..', '............#...'],
    ['................', '##############..', '##..........##..', '#.##......##.#..', '#...##..##...#..', '#.....##.....#..',
      '#............#..', '#............#..', '##############..', '................'],
    ['......########..', '......########..', '......#......#..', '......#......#..', '......#......#..', '......#......#..',
      '...####...####..', '..#####..#####..', '..#####..#####..', '...###....###...'],
  ];

  function mainMenu() {
    const entries = [
      { name: 'Змейка', open: snakeMenu },
      { name: 'Сообщения', open: smsMenu },
      { name: 'Рингтон', open: ringtone },
    ];
    let sel = 0;
    return {
      draw() {
        text(String(sel + 1), 78, 0);
        center(entries[sel].name, 9);
        ICONS[sel].forEach((row, y) => [...row].forEach((c, x) => { if (c === '#') rect(27 + x * 2, 19 + y * 2, 2, 2); }));
        soft('Выбрать');
      },
      key(k) {
        if (isPrev(k)) sel = (sel + entries.length - 1) % entries.length;
        else if (isNext(k)) sel = (sel + 1) % entries.length;
        else if (k >= '1' && k <= String(entries.length)) { sel = Number(k) - 1; push(entries[sel].open()); }
        else if (k === 'navi') push(entries[sel].open());
        else if (k === 'c') pop();
      },
    };
  }

  // ---------- Змейка ----------
  function snakeMenu() {
    return list('Змейка', () => [
      { label: 'Новая игра', run: () => push(snakeGame()) },
      { label: 'Уровень: ' + store.get('level', 4), run: () => push(levelPicker()) },
      { label: 'Рекорд', run: () => push(notice(['Рекорд', String(store.get('best', 0))], 4000)) },
    ]);
  }

  function levelPicker() {
    let level = store.get('level', 4);
    return {
      draw() {
        center('Уровень ' + level, 3);
        for (let i = 0; i < 9; i++) {
          const h = 4 + i * 2;
          const x = 6 + i * 8;
          if (i < level) rect(x, 36 - h, 6, h); else frame(x, 36 - h, 6, h);
        }
        soft('OK');
      },
      key(k) {
        if (k === 'up' || k === 'right') level = Math.min(9, level + 1);
        else if (k === 'down' || k === 'left') level = Math.max(1, level - 1);
        else if (k >= '1' && k <= '9') level = Number(k);
        else if (k === 'navi') { store.set('level', level); pop(); }
        else if (k === 'c') pop();
      },
    };
  }

  function snakeGame() {
    const game = new Snake(20, 9, store.get('level', 4));
    let paused = false;
    let last = performance.now();
    const cell = (x, y) => [2 + x * 4, 10 + y * 4];

    function finish() {
      const best = store.get('best', 0);
      const record = game.score > best;
      if (record) store.set('best', game.score);
      beep(220, 0.4);
      replace(notice([game.won ? 'Победа!' : 'Конец игры', 'Счёт: ' + game.score, record ? 'Рекорд!' : 'Рекорд: ' + best], 5000));
    }

    return {
      game: true,
      draw(now) {
        text(String(game.score).padStart(4, '0'), 0, 0);
        if (game.bonus) text(String(game.bonus.ttl).padStart(2, '0'), 72, 0);
        frame(0, 8, W, 40);
        game.body.forEach(([x, y], i) => {
          const [a, b] = cell(x, y);
          rect(a, b, 3, 3);
          if (i === 0) px(a + 1, b + 1, 0);
          // Перемычка к предыдущему сегменту, чтобы тело было сплошным.
          if (i > 0) {
            const [p, q] = game.body[i - 1];
            if (p !== x) rect(p > x ? a + 3 : a - 1, b, 1, 3);
            else rect(a, q > y ? b + 3 : b - 1, 3, 1);
          }
        });
        if (game.food) {
          const [a, b] = cell(...game.food);
          px(a + 1, b); px(a, b + 1); px(a + 2, b + 1); px(a + 1, b + 2);
        }
        if (game.bonus && Math.floor(now / 200) % 2) {
          const [a, b] = cell(game.bonus.x, game.bonus.y);
          frame(a, b, 4, 4);
        }
        if (paused) { rect(21, 22, 41, 11, 0); frame(21, 22, 41, 11); center('ПАУЗА', 24); }
      },
      tick(now) {
        if (paused) { last = now; return; }
        if (now - last < game.interval) return;
        last = now;
        const result = game.step();
        if (result === 'eat') beep(1800, 0.05);
        if (result === 'bonus') beep(2400, 0.12);
        if (game.over) finish();
      },
      key(k) {
        const dir = { 2: 'up', 8: 'down', 4: 'left', 6: 'right', up: 'up', down: 'down', left: 'left', right: 'right' }[k];
        if (k === 'c') pop();
        else if (k === 'navi' || k === '5') paused = !paused;
        else if (dir && !paused) game.turn(dir);
      },
      pause() { paused = true; },
    };
  }

  // ---------- SMS ----------
  const draft = new Editor();

  function smsMenu() {
    return list('Сообщения', () => [
      { label: 'Написать', run: () => push(composer()) },
      { label: 'Отправленные', run: () => push(sentList()) },
    ]);
  }

  // Поле ввода: возвращает видимые строки и мигающий курсор.
  function textArea(value, cursor, pending, y, rows, now) {
    const lines = wrap(value, 14);
    let current = lines.length - 1;
    while (current > 0 && lines[current].start > cursor) current--;
    const first = Math.max(0, current - rows + 1);
    lines.slice(first, first + rows).forEach((line, i) => text(line.text, 0, y + i * 8));
    const cx = (cursor - lines[current].start) * 6;
    const cy = y + (current - first) * 8;
    if (pending) {
      rect(cx - 6, cy, 6, 8);
      text(value[cursor - 1], cx - 6, cy, 0);
    } else if (Math.floor(now / 500) % 2 === 0) {
      rect(Math.min(cx, W - 1), cy, 1, 7);
    }
  }

  function composer() {
    draft.commit();
    return {
      draw(now) {
        const info = smsInfo(draft.text);
        text(draft.mode, 0, 0);
        const counter = info.left + '/' + info.parts;
        text(counter, W - textWidth(counter), 0);
        textArea(draft.text, draft.cursor, draft.pending, 8, 4, now);
        soft('Отправить');
      },
      tick(now) { draft.expire(now); },
      key(k) {
        if (/^[0-9*]$/.test(k)) draft.tap(k, performance.now());
        else if (k === '#') draft.nextMode();
        else if (isPrev(k)) draft.move(-1);
        else if (isNext(k)) draft.move(1);
        else if (k === 'c') { if (draft.text) draft.backspace(); else pop(); }
        else if (k === 'navi') {
          draft.commit();
          push(draft.text.trim() ? numberEntry() : notice(['Сообщение', 'пустое'], 1500));
        }
      },
      hold(k) {
        if (k === 'c') draft.clear();
        else draft.hold(k);
      },
    };
  }

  function numberEntry() {
    let number = '';
    return {
      draw() {
        text('Номер:', 0, 0);
        text(number.slice(-14), 0, 12);
        soft('OK');
      },
      key(k) {
        if (/^[0-9*#]$/.test(k)) { if (number.length < 16) number += k; }
        else if (k === 'c') { if (number) number = number.slice(0, -1); else pop(); }
        else if (k === 'navi' && number) replace(sending(number));
      },
      hold(k) { if (k === '0') number = number.slice(0, -1) + '+'; },
    };
  }

  // Настоящие SMS не отправляются: это имитация, сообщение сохраняется локально.
  function sending(number) {
    const started = performance.now();
    return {
      draw(now) {
        center('Отправка', 6);
        const step = Math.floor((now - started) / 150);
        const x = 4 + (step * 8) % 64;
        frame(x, 20, 15, 11);
        for (let i = 0; i < 7; i++) { px(x + i, 20 + Math.min(i, 5)); px(x + 14 - i, 20 + Math.min(i, 5)); }
      },
      tick(now) {
        if (now - started < 2000) return;
        store.set('sent', [{ number, text: draft.text }, ...store.get('sent', [])].slice(0, 20));
        draft.clear();
        pop(); // отправка
        pop(); // редактор
        push(notice(['Сообщение', 'отправлено'], 2000));
        beep(1600, 0.15);
      },
      key(k) { if (k === 'c') pop(); },
    };
  }

  function sentList() {
    const sent = store.get('sent', []);
    if (!sent.length) return notice(['Нет', 'сообщений'], 2000);
    return list('Отправленные', sent.map((m) => ({ label: m.text, run: () => push(reader(m)) })));
  }

  function reader(message) {
    const lines = wrap(message.text, 14);
    let scroll = 0;
    return {
      draw() {
        text(message.number.slice(-14), 0, 0);
        rect(0, 8, W, 1);
        lines.slice(scroll, scroll + 4).forEach((l, i) => text(l.text, 0, 10 + i * 8));
        soft('Назад');
      },
      key(k) {
        if (isPrev(k)) scroll = Math.max(0, scroll - 1);
        else if (isNext(k)) scroll = Math.min(Math.max(0, lines.length - 4), scroll + 1);
        else if (k === 'c' || k === 'navi') pop();
      },
    };
  }

  // ---------- Рингтон и визуализатор ----------
  // «Nokia tune» — фраза из Gran Vals Франсиско Тарреги (1902). [нота, MIDI, длительность в восьмых]
  const TUNE = [
    ['E6', 88, 1], ['D6', 86, 1], ['F#5', 78, 2], ['G#5', 80, 2],
    ['C#6', 85, 1], ['B5', 83, 1], ['D5', 74, 2], ['E5', 76, 2],
    ['B5', 83, 1], ['A5', 81, 1], ['C#5', 73, 2], ['E5', 76, 2],
    ['A5', 81, 4],
  ];
  const EIGHTH = 60 / 180 / 2; // 180 четвертей в минуту
  const TOTAL = TUNE.reduce((sum, n) => sum + n[2], 0);
  const VIEWS = ['Ноты', 'Волна', 'Спектр'];

  function ringtone() {
    let view = 0, playing = false, startAt = 0, oscillators = [];
    const wave = new Uint8Array(1024);
    const spectrum = new Uint8Array(512);

    function stop() {
      oscillators.forEach((o) => { try { o.stop(); } catch { /* уже остановлен */ } });
      oscillators = [];
      playing = false;
    }
    function play() {
      stop();
      if (!getAudio()) return;
      startAt = audio.currentTime + 0.08;
      let t = startAt;
      for (const [, midi, len] of TUNE) {
        oscillators.push(tone(440 * 2 ** ((midi - 69) / 12), t, len * EIGHTH, 0.08));
        t += len * EIGHTH;
      }
      playing = true;
    }
    // Позиция в восьмых и текущая нота.
    function position() {
      if (!playing) return { at: 0, index: -1 };
      const at = Math.max(0, (audio.currentTime - startAt) / EIGHTH);
      let sum = 0;
      const index = TUNE.findIndex((n) => (sum += n[2]) > at);
      return { at, index };
    }

    const views = [
      (at, index) => { // пианоролл
        let x = 3;
        TUNE.forEach(([, midi, len], i) => {
          const y = 30 - (midi - 73);
          const w = len * 4 - 1;
          if (i === index) rect(x, y - 1, w, 4); else frame(x, y, w, 2);
          x += len * 4;
        });
        if (playing) rect(3 + Math.floor(Math.min(TOTAL, at) * 4), 10, 1, 26);
      },
      () => { // осциллограмма
        if (analyser) analyser.getByteTimeDomainData(wave); else wave.fill(128);
        let from = 0; // синхронизация по восходящему фронту
        for (let i = 1; i < 400; i++) if (wave[i - 1] < 128 && wave[i] >= 128) { from = i; break; }
        let prev = null;
        for (let x = 0; x < W; x++) {
          const y = Math.max(10, Math.min(36, Math.round(23 - (wave[from + x * 2] - 128) * 1.1)));
          if (prev !== null) rect(x, Math.min(prev, y), 1, Math.abs(prev - y) + 1);
          prev = y;
        }
      },
      () => { // спектр: 21 полоса, примерно 500 Гц – 8 кГц
        if (analyser) analyser.getByteFrequencyData(spectrum); else spectrum.fill(0);
        const rate = audio ? audio.sampleRate : 44100;
        for (let band = 0; band < 21; band++) {
          const bin = (f) => Math.round(f * 1024 / rate);
          const lo = bin(500 * 16 ** (band / 21));
          const hi = Math.max(lo + 1, bin(500 * 16 ** ((band + 1) / 21)));
          let peak = 0;
          for (let i = lo; i < hi; i++) peak = Math.max(peak, spectrum[i]);
          const h = Math.max(1, Math.round(Math.max(0, peak - 90) / 165 * 27));
          for (let y = 0; y < h; y += 2) rect(band * 4, 36 - y, 3, 1);
        }
      },
    ];

    play();
    return {
      draw() {
        const { at, index } = position();
        text(VIEWS[view], 0, 0);
        if (index >= 0) text(TUNE[index][0], W - textWidth(TUNE[index][0]), 0);
        views[view](at, index);
        soft(playing ? 'Стоп' : 'Играть');
      },
      tick() { if (playing && position().at >= TOTAL + 2) play(); }, // звоним по кругу
      key(k) {
        if (k === 'c') pop();
        else if (k === 'navi' || k === '5') { if (playing) stop(); else play(); }
        else if (isPrev(k)) view = (view + VIEWS.length - 1) % VIEWS.length;
        else if (isNext(k)) view = (view + 1) % VIEWS.length;
      },
      leave: stop,
      pause: stop,
    };
  }

  // ---------- Ввод ----------
  const holdTimers = new Map();
  function down(key, source) {
    if (holdTimers.has(source)) return;
    const screen = top();
    const button = document.querySelector(`[data-key="${key}"]`) ||
      document.querySelector(`[data-key="${{ left: 'up', right: 'down' }[key]}"]`);
    if (button) button.classList.add('pressed');
    if (!screen.game) beep();
    screen.key(key);
    const timer = setTimeout(() => { if (top() === screen && screen.hold) screen.hold(key); }, 600);
    holdTimers.set(source, { timer, button });
  }
  function release(source) {
    const held = holdTimers.get(source);
    if (!held) return;
    clearTimeout(held.timer);
    if (held.button) held.button.classList.remove('pressed');
    holdTimers.delete(source);
  }

  for (const button of document.querySelectorAll('[data-key]')) {
    button.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      button.setPointerCapture(e.pointerId);
      down(button.dataset.key, 'p' + e.pointerId);
    });
    for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) {
      button.addEventListener(type, (e) => release('p' + e.pointerId));
    }
    // Активация с клавиатуры через Tab и скринридеры.
    button.addEventListener('click', (e) => {
      if (e.detail === 0) { down(button.dataset.key, 'click'); release('click'); }
    });
  }

  const KEYS = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'navi', Backspace: 'c', Escape: 'c' };
  window.addEventListener('keydown', (e) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const key = /^[0-9*#]$/.test(e.key) ? e.key : KEYS[e.key];
    if (!key) return;
    e.preventDefault();
    if (!e.repeat) down(key, e.code);
  });
  window.addEventListener('keyup', (e) => release(e.code));
  window.addEventListener('blur', () => [...holdTimers.keys()].forEach(release));
  document.addEventListener('visibilitychange', () => {
    if (document.hidden && top().pause) top().pause();
  });

  // ---------- Главный цикл ----------
  push(idle);
  function loop() {
    const now = performance.now();
    if (top().tick) top().tick(now);
    fb.fill(0);
    top().draw(now);
    flush();
    requestAnimationFrame(loop);
  }
  loop();
})();
