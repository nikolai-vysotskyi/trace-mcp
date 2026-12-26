(() => {
  'use strict';

  const W = 84;
  const H = 48;
  const INK = [29, 43, 18];
  const PAPER = [157, 184, 106];
  const TOP = 8;
  const COLS = 42;
  const ROWS = 20;
  const SMS_MAX = 160;
  const SMS_LINE = 18;
  const KEY_HI = 'nokia3310.snakeHi';
  const KEY_SMS = 'nokia3310.sms';

  const canvas = document.getElementById('screen');
  const ctx = canvas.getContext('2d', { willReadFrequently: true });
  const announcer = document.getElementById('announce');
  ctx.font = '7px monospace';
  ctx.textBaseline = 'top';

  const store = {
    load(key, fallback) {
      try {
        const raw = localStorage.getItem(key);
        return raw === null ? fallback : JSON.parse(raw);
      } catch (err) {
        return fallback;
      }
    },
    save(key, value) {
      try {
        localStorage.setItem(key, JSON.stringify(value));
      } catch (err) {
        /* хранилище недоступно: работаем в памяти */
      }
    }
  };

  const rnd = n => Math.floor(Math.random() * n);

  const MENU = [
    { label: 'ЗМЕЙКА', id: 'snake' },
    { label: 'SMS', id: 'sms' },
    { label: 'РИНГТОН', id: 'ring' }
  ];

  const state = { screen: 'menu', menuSel: 0, confirm: null, flash: null };

  function announce(text) {
    announcer.textContent = text;
  }

  function flash(text) {
    state.flash = { text, until: performance.now() + 1500 };
    announce(text);
  }

  function askConfirm(text, yes) {
    state.confirm = { text, yes };
  }

  function goMenu() {
    state.screen = 'menu';
    state.confirm = null;
    announce('Меню');
  }

  function openScreen(id) {
    state.screen = id;
    state.confirm = null;
    const item = MENU.find(m => m.id === id);
    announce(item ? item.label : '');
  }

  /* ---------- рисование ---------- */

  function header(text) {
    ctx.fillStyle = '#000';
    ctx.fillRect(0, 0, W, 8);
    ctx.fillStyle = '#fff';
    ctx.textAlign = 'left';
    ctx.fillText(text, 2, 1);
    ctx.fillStyle = '#000';
  }

  function footer(text) {
    const active = state.flash && performance.now() < state.flash.until;
    ctx.fillStyle = '#000';
    ctx.textAlign = 'left';
    ctx.fillText(active ? state.flash.text : text, 2, 41);
  }

  function row(text, y, selected) {
    if (selected) {
      ctx.fillStyle = '#000';
      ctx.fillRect(1, y - 1, W - 2, 9);
      ctx.fillStyle = '#fff';
    } else {
      ctx.fillStyle = '#000';
    }
    ctx.textAlign = 'left';
    ctx.fillText(text, 3, y);
    ctx.fillStyle = '#000';
  }

  function box(lines, y) {
    const h = lines.length * 8 + 6;
    ctx.fillStyle = '#000';
    ctx.fillRect(4, y, W - 8, h);
    ctx.fillStyle = '#fff';
    ctx.textAlign = 'center';
    lines.forEach((t, i) => ctx.fillText(t, W / 2, y + 3 + i * 8));
    ctx.textAlign = 'left';
    ctx.fillStyle = '#000';
  }

  function threshold() {
    const img = ctx.getImageData(0, 0, W, H);
    const d = img.data;
    for (let i = 0; i < d.length; i += 4) {
      const c = d[i] < 140 ? INK : PAPER;
      d[i] = c[0];
      d[i + 1] = c[1];
      d[i + 2] = c[2];
      d[i + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
  }

  /* ---------- змейка ---------- */

  const VEC = { U: [0, -1], D: [0, 1], L: [-1, 0], R: [1, 0] };
  const OPPOSITE = { U: 'D', D: 'U', L: 'R', R: 'L' };

  const snake = {
    body: [],
    dir: 'R',
    queue: [],
    food: { x: 0, y: 0 },
    score: 0,
    hi: store.load(KEY_HI, 0),
    status: 'idle',
    acc: 0,

    prepare() {
      this.body = [{ x: 10, y: 10 }, { x: 9, y: 10 }, { x: 8, y: 10 }];
      this.dir = 'R';
      this.queue = [];
      this.score = 0;
      this.acc = 0;
      this.food = this.spawnFood();
      this.status = 'idle';
    },

    start() {
      this.prepare();
      this.status = 'play';
    },

    spawnFood() {
      let p;
      do {
        p = { x: rnd(COLS), y: rnd(ROWS) };
      } while (this.body.some(b => b.x === p.x && b.y === p.y));
      return p;
    },

    turn(d) {
      const last = this.queue.length ? this.queue[this.queue.length - 1] : this.dir;
      if (d !== last && d !== OPPOSITE[last] && this.queue.length < 3) {
        this.queue.push(d);
      }
    },

    interval() {
      return Math.max(50, 140 - this.score * 6);
    },

    updateHi() {
      if (this.score > this.hi) {
        this.hi = this.score;
        store.save(KEY_HI, this.hi);
      }
    },

    end() {
      this.status = 'over';
      this.updateHi();
    },

    step() {
      if (this.queue.length) this.dir = this.queue.shift();
      const v = VEC[this.dir];
      const nx = this.body[0].x + v[0];
      const ny = this.body[0].y + v[1];
      const eat = nx === this.food.x && ny === this.food.y;
      const outside = nx < 0 || ny < 0 || nx >= COLS || ny >= ROWS;
      const count = eat ? this.body.length : this.body.length - 1;
      const bitten = this.body.slice(0, count).some(b => b.x === nx && b.y === ny);
      if (outside || bitten) {
        this.end();
        return;
      }
      this.body.unshift({ x: nx, y: ny });
      if (eat) {
        this.score += 1;
        this.food = this.spawnFood();
        this.updateHi();
      } else {
        this.body.pop();
      }
    },

    update(dt) {
      if (this.status !== 'play') return;
      this.acc += dt;
      while (this.acc >= this.interval() && this.status === 'play') {
        this.acc -= this.interval();
        this.step();
      }
    },

    draw(now) {
      header(`СЧЁТ ${this.score}  РЕК ${this.hi}`);
      ctx.fillStyle = '#000';
      this.body.forEach(b => ctx.fillRect(b.x * 2, TOP + b.y * 2, 2, 2));
      if (Math.floor(now / 250) % 2 === 0) {
        ctx.fillRect(this.food.x * 2, TOP + this.food.y * 2, 2, 2);
      }
      if (this.status === 'idle') box(['ЗМЕЙКА', 'OK - СТАРТ'], 16);
      else if (this.status === 'pause') box(['ПАУЗА', 'OK - ДАЛЕЕ'], 16);
      else if (this.status === 'over') box(['КОНЕЦ ИГРЫ', 'R - ЗАНОВО'], 16);
    }
  };

  snake.prepare();

  function snakeAct(a) {
    switch (a) {
      case 'U':
      case 'D':
      case 'L':
      case 'R':
        snake.turn(a);
        break;
      case 'OK':
        if (snake.status === 'play') snake.status = 'pause';
        else if (snake.status === 'pause') snake.status = 'play';
        else snake.start();
        break;
      case 'RESTART':
        snake.start();
        break;
      case 'DEL':
        if (snake.status !== 'play' && snake.hi > 0) {
          askConfirm('СБРОСИТЬ РЕКОРД?', () => {
            snake.hi = 0;
            store.save(KEY_HI, 0);
            flash('РЕКОРД СБРОШЕН');
          });
        }
        break;
      case 'BACK':
        if (snake.status === 'play') snake.status = 'pause';
        goMenu();
        break;
      default:
        break;
    }
  }

  /* ---------- SMS ---------- */

  const MT = {
    '0': ' 0', '1': '.,?!1', '2': 'ABC2', '3': 'DEF3', '4': 'GHI4',
    '5': 'JKL5', '6': 'MNO6', '7': 'PQRS7', '8': 'TUV8', '9': 'WXYZ9'
  };

  const sms = {
    view: 'compose',
    draft: '',
    outbox: store.load(KEY_SMS, []),
    sel: 0,
    mt: null,

    typeChar(ch) {
      if (this.draft.length >= SMS_MAX) {
        flash('ЛИМИТ 160');
        return;
      }
      this.draft += ch;
      this.mt = null;
    },

    multiTap(d) {
      const seq = MT[d];
      const now = performance.now();
      const m = this.mt;
      if (m && m.key === d && now - m.time < 900) {
        m.idx = (m.idx + 1) % seq.length;
        this.draft = this.draft.slice(0, -1) + seq[m.idx];
        m.time = now;
      } else {
        if (this.draft.length >= SMS_MAX) {
          flash('ЛИМИТ 160');
          return;
        }
        this.draft += seq[0];
        this.mt = { key: d, idx: 0, time: now };
      }
    },

    deleteChar() {
      this.draft = this.draft.slice(0, -1);
      this.mt = null;
    },

    send() {
      const text = this.draft.trim();
      if (!text) {
        flash('ПУСТОЕ SMS');
        return;
      }
      this.outbox.unshift({ text });
      store.save(KEY_SMS, this.outbox);
      this.draft = '';
      this.mt = null;
      this.sel = 0;
      flash('ОТПРАВЛЕНО');
    },

    removeSelected() {
      this.outbox.splice(this.sel, 1);
      this.sel = Math.max(0, Math.min(this.sel, this.outbox.length - 1));
      store.save(KEY_SMS, this.outbox);
      flash('SMS УДАЛЕНО');
    },

    draw(now) {
      if (this.view === 'compose') {
        header('НОВОЕ SMS');
        const lines = this.draft.match(new RegExp('.{1,' + SMS_LINE + '}', 'g')) || [''];
        const shown = lines.slice(-4);
        const caret = Math.floor(now / 400) % 2 === 0 ? '_' : '';
        ctx.fillStyle = '#000';
        ctx.textAlign = 'left';
        shown.forEach((t, i) => {
          const isLast = i === shown.length - 1;
          ctx.fillText(isLast ? t + caret : t, 2, 10 + i * 8);
        });
        footer(`${this.draft.length}/${SMS_MAX}`);
      } else {
        header(`ОТПРАВЛЕНО ${this.outbox.length}`);
        if (!this.outbox.length) {
          row('НЕТ SMS', 14, false);
        } else {
          const start = Math.max(0, Math.min(this.sel - 1, this.outbox.length - 4));
          for (let i = 0; i < 4; i++) {
            const idx = start + i;
            if (idx >= this.outbox.length) break;
            const selected = idx === this.sel;
            row((selected ? '>' : ' ') + this.outbox[idx].text.slice(0, 16), 11 + i * 8, selected);
          }
        }
        footer(this.outbox.length ? `${this.sel + 1}/${this.outbox.length}` : '');
      }
    }
  };

  function smsAct(a) {
    if (a === 'BACK') {
      goMenu();
      return;
    }
    if (a === 'TAB') {
      sms.view = sms.view === 'compose' ? 'outbox' : 'compose';
      sms.sel = Math.min(sms.sel, Math.max(0, sms.outbox.length - 1));
      sms.mt = null;
      announce(sms.view === 'compose' ? 'Новое SMS' : 'Отправленные');
      return;
    }
    if (sms.view === 'compose') {
      if (a === 'OK') sms.send();
      else if (a === 'DEL') sms.deleteChar();
      else if (a === 'RESTART' && sms.draft) {
        askConfirm('ОЧИСТИТЬ ТЕКСТ?', () => {
          sms.draft = '';
          sms.mt = null;
          flash('ТЕКСТ СТЁРТ');
        });
      }
      return;
    }
    const item = sms.outbox[sms.sel];
    if (a === 'U' && sms.sel > 0) {
      sms.sel -= 1;
    } else if (a === 'D' && sms.sel < sms.outbox.length - 1) {
      sms.sel += 1;
    } else if (a === 'OK' && item) {
      sms.draft = item.text.slice(0, SMS_MAX);
      sms.view = 'compose';
      sms.mt = null;
      flash('В ЧЕРНОВИК');
    } else if (a === 'DEL' && item) {
      askConfirm('УДАЛИТЬ SMS?', () => sms.removeSelected());
    }
  }

  /* ---------- рингтон ---------- */

  const BEAT = 0.3;
  const NOTE_DATA = [
    ['E5', 8], ['D5', 8], ['F#4', 4], ['G#4', 4], ['C#5', 8], ['B4', 8], ['D4', 4],
    ['E4', 4], ['B4', 8], ['A4', 8], ['C#4', 4], ['E4', 4], ['A4', 2]
  ];
  const SEMI = { C: 0, D: 2, E: 4, F: 5, G: 7, A: 9, B: 11 };

  function noteFreq(name) {
    const m = /^([A-G])(#?)(\d)$/.exec(name);
    const midi = (Number(m[3]) + 1) * 12 + SEMI[m[1]] + (m[2] ? 1 : 0);
    return 440 * Math.pow(2, (midi - 69) / 12);
  }

  const NOTES = [];
  let total = 0;
  NOTE_DATA.forEach(([name, value]) => {
    const dur = (4 / value) * BEAT;
    NOTES.push({ name, freq: noteFreq(name), start: total, dur });
    total += dur;
  });
  const TOTAL = total;

  const ring = {
    audio: null,
    analyser: null,
    data: null,
    nodes: [],
    t0: 0,
    status: 'idle',

    ensureAudio() {
      if (this.audio) return true;
      const Ctor = window.AudioContext || window.webkitAudioContext;
      if (!Ctor) return false;
      this.audio = new Ctor();
      this.analyser = this.audio.createAnalyser();
      this.analyser.fftSize = 256;
      this.analyser.smoothingTimeConstant = 0.6;
      this.analyser.connect(this.audio.destination);
      this.data = new Uint8Array(this.analyser.frequencyBinCount);
      return true;
    },

    clearNodes() {
      this.nodes.forEach(n => {
        try {
          if (typeof n.stop === 'function') n.stop();
        } catch (err) {
          /* нода уже остановлена */
        }
        n.disconnect();
      });
      this.nodes = [];
    },

    build() {
      const c = this.audio;
      this.clearNodes();
      this.t0 = c.currentTime + 0.05;
      NOTES.forEach(note => {
        const osc = c.createOscillator();
        const gain = c.createGain();
        osc.type = 'square';
        osc.frequency.value = note.freq;
        osc.connect(gain);
        gain.connect(this.analyser);
        const s = this.t0 + note.start;
        const e = s + note.dur;
        gain.gain.setValueAtTime(0, s);
        gain.gain.linearRampToValueAtTime(0.1, s + 0.01);
        gain.gain.setValueAtTime(0.1, e - 0.02);
        gain.gain.linearRampToValueAtTime(0, e);
        osc.start(s);
        osc.stop(e + 0.01);
        this.nodes.push(osc, gain);
      });
    },

    elapsed() {
      if (!this.audio || this.status === 'idle') return 0;
      return Math.max(0, this.audio.currentTime - this.t0);
    },

    currentNote() {
      if (this.status !== 'play' && this.status !== 'pause') return -1;
      const t = this.elapsed();
      return NOTES.findIndex(n => t >= n.start && t < n.start + n.dur);
    },

    toggle() {
      if (!this.ensureAudio()) {
        flash('НЕТ ЗВУКА');
        return;
      }
      if (this.status === 'play') {
        this.audio.suspend();
        this.status = 'pause';
      } else if (this.status === 'pause') {
        this.audio.resume();
        this.status = 'play';
      } else {
        this.build();
        this.audio.resume();
        this.status = 'play';
      }
    },

    restart() {
      if (!this.ensureAudio()) {
        flash('НЕТ ЗВУКА');
        return;
      }
      this.build();
      this.audio.resume();
      this.status = 'play';
    },

    stop() {
      this.clearNodes();
      if (this.audio && this.status !== 'idle') this.audio.suspend();
      this.status = 'idle';
    },

    update() {
      if (this.status === 'play' && this.elapsed() >= TOTAL) {
        this.status = 'done';
        this.clearNodes();
        this.audio.suspend();
      }
    },

    draw() {
      const labels = { idle: 'СТОП', play: 'ИГРАЕТ', pause: 'ПАУЗА', done: 'КОНЕЦ' };
      header(`РИНГТОН: ${labels[this.status]}`);
      const idx = this.currentNote();
      row(idx >= 0 ? `НОТА ${idx + 1}/${NOTES.length} ${NOTES[idx].name}` : 'NOKIA TUNE', 10, false);
      const live = this.analyser && (this.status === 'play' || this.status === 'pause');
      if (live) this.analyser.getByteFrequencyData(this.data);
      else if (this.data) this.data.fill(0);
      ctx.fillStyle = '#000';
      for (let i = 0; i < 21; i++) {
        const v = this.data ? this.data[1 + i * 2] / 255 : 0;
        const h = Math.max(1, Math.round(v * 18));
        ctx.fillRect(i * 4, 38 - h, 3, h);
      }
      footer(this.status === 'play' ? 'OK-ПАУЗА  #-ЗАНОВО' : 'OK-СТАРТ  #-ЗАНОВО');
    }
  };

  function ringAct(a) {
    if (a === 'OK') ring.toggle();
    else if (a === 'RESTART') ring.restart();
    else if (a === 'BACK') {
      ring.stop();
      goMenu();
    }
  }

  /* ---------- меню и маршрутизация ---------- */

  function menuAct(a) {
    if (a === 'U') state.menuSel = (state.menuSel + MENU.length - 1) % MENU.length;
    else if (a === 'D') state.menuSel = (state.menuSel + 1) % MENU.length;
    else if (a === 'OK') openScreen(MENU[state.menuSel].id);
  }

  function drawMenu() {
    header('МЕНЮ');
    MENU.forEach((item, i) => row(item.label, 12 + i * 9, i === state.menuSel));
    footer('OK - ВЫБОР');
  }

  function act(a) {
    if (state.confirm) {
      if (a === 'OK') {
        const c = state.confirm;
        state.confirm = null;
        c.yes();
      } else if (a === 'BACK') {
        state.confirm = null;
        announce('Отменено');
      }
      return;
    }
    if (state.screen === 'menu') menuAct(a);
    else if (state.screen === 'snake') snakeAct(a);
    else if (state.screen === 'sms') smsAct(a);
    else if (state.screen === 'ring') ringAct(a);
  }

  const PAD_MAP = {
    '2': 'U', '8': 'D', '4': 'L', '6': 'R', '5': 'OK', '#': 'RESTART', '*': 'TAB',
    U: 'U', D: 'D', L: 'L', R: 'R', OK: 'OK', softL: 'OK', softR: 'BACK', clr: 'DEL'
  };
  const KEY_MAP = {
    ArrowUp: 'U', ArrowDown: 'D', ArrowLeft: 'L', ArrowRight: 'R',
    Enter: 'OK', Escape: 'BACK', Backspace: 'DEL', Delete: 'DEL', F2: 'TAB'
  };
  const LETTER_MAP = { w: 'U', s: 'D', a: 'L', d: 'R', p: 'OK', r: 'RESTART' };

  function input(key, src) {
    if (state.screen === 'sms' && sms.view === 'compose' && !state.confirm) {
      if (src === 'pad' && /^[0-9]$/.test(key)) {
        sms.multiTap(key);
        return true;
      }
      if (src === 'kbd' && key.length === 1) {
        sms.typeChar(key);
        return true;
      }
    }
    const action = src === 'pad'
      ? PAD_MAP[key]
      : (KEY_MAP[key] || LETTER_MAP[key.toLowerCase()] || PAD_MAP[key]);
    if (!action) return false;
    act(action);
    return true;
  }

  document.addEventListener('keydown', e => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.target instanceof HTMLButtonElement && (e.key === 'Enter' || e.key === ' ')) return;
    if (input(e.key, 'kbd')) e.preventDefault();
  });

  document.querySelectorAll('[data-key]').forEach(btn => {
    btn.addEventListener('click', () => input(btn.dataset.key, 'pad'));
  });

  /* ---------- цикл кадров ---------- */

  function draw(now) {
    if (state.screen === 'menu') drawMenu();
    else if (state.screen === 'snake') snake.draw(now);
    else if (state.screen === 'sms') sms.draw(now);
    else if (state.screen === 'ring') ring.draw();
    if (state.confirm) box([state.confirm.text, 'OK-ДА  BACK-НЕТ'], 16);
  }

  let lastTime = performance.now();

  function frame(now) {
    const dt = Math.min(100, now - lastTime);
    lastTime = now;
    if (state.screen === 'snake') snake.update(dt);
    ring.update();
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, W, H);
    draw(now);
    threshold();
    requestAnimationFrame(frame);
  }

  requestAnimationFrame(frame);
})();
