/*
 * main.js — оболочка Nokia 3310: экраны, конечный автомат, ввод, цикл.
 */

(function () {
  const canvas = document.getElementById('screen');
  const ctx = canvas.getContext('2d');
  ctx.imageSmoothingEnabled = false;

  // --- создание приложений ---
  const snakeGame = new SnakeGame();
  const messagesApp = new MessagesApp();
  const ringtoneApp = new RingtoneApp();

  // ---------------- Boot ----------------
  const bootScreen = {
    t: 0,
    enter() { this.t = 0; },
    exit() {},
    onKey() { return 'skip'; },
    update(dt) {
      this.t += dt;
      if (this.t > 1900) setScreen('standby');
    },
    render(ctx) {
      ctx.fillStyle = LCD_BG;
      ctx.fillRect(0, 0, LCD_W, LCD_H);
      // "NOKIA" появляется с лёгким мерцанием
      const on = this.t > 250;
      if (on) drawTextCentered(ctx, 'NOKIA', 20, LCD_FG, 2);
      if (this.t > 900) drawTextCentered(ctx, 'Connecting...', 38);
    },
  };

  // ---------------- Standby ----------------
  const standbyScreen = {
    enter() {},
    exit() {},
    onKey(key) {
      if (key === 'softL' || key === 'ok') { AudioEngine.select(); return 'goto:menu'; }
      if (key === 'softR') { AudioEngine.select(); return 'goto:messages'; }
      return null;
    },
    update() {},
    render(ctx) {
      ctx.fillStyle = LCD_BG;
      ctx.fillRect(0, 0, LCD_W, LCD_H);

      drawSignal(ctx, 1, 1);
      drawBattery(ctx, LCD_W - 15, 1);

      // часы
      const now = new Date();
      const hh = String(now.getHours()).padStart(2, '0');
      const mm = String(now.getMinutes()).padStart(2, '0');
      drawTextCentered(ctx, hh + ':' + mm, 14, LCD_FG, 2);

      // дата
      const dd = String(now.getDate()).padStart(2, '0');
      const mo = String(now.getMonth() + 1).padStart(2, '0');
      drawTextCentered(ctx, dd + '.' + mo + '.' + now.getFullYear(), 32);

      this.renderSoftKeys(ctx, 'Menu', 'Msgs');
    },
    renderSoftKeys(ctx, left, right) {
      ctx.fillStyle = LCD_FG;
      ctx.fillRect(0, 40, LCD_W, 1);
      drawText(ctx, left, 1, 41);
      drawText(ctx, right, LCD_W - measureText(right) - 1, 41);
    },
  };

  // ---------------- Menu ----------------
  const menuScreen = {
    items: [
      { label: 'Snake II', app: 'snake' },
      { label: 'Messages', app: 'messages' },
      { label: 'Ring tone', app: 'ringtone' },
    ],
    index: 0,
    enter() { this.index = 0; },
    exit() {},
    onKey(key) {
      if (key === 'up') { this.index = (this.index + this.items.length - 1) % this.items.length; AudioEngine.keyBeep(); }
      else if (key === 'down') { this.index = (this.index + 1) % this.items.length; AudioEngine.keyBeep(); }
      else if (key === 'ok' || key === 'softL') { AudioEngine.select(); return 'goto:' + this.items[this.index].app; }
      else if (key === 'softR') { AudioEngine.back(); return 'exit'; }
      return null;
    },
    update() {},
    render(ctx) {
      ctx.fillStyle = LCD_BG;
      ctx.fillRect(0, 0, LCD_W, LCD_H);
      drawTextCentered(ctx, 'Menu', 1);
      ctx.fillRect(0, 9, LCD_W, 1);
      this.items.forEach((it, i) => {
        const y = 12 + i * 9;
        if (i === this.index) {
          ctx.fillStyle = LCD_FG;
          ctx.fillRect(0, y - 1, LCD_W, 9);
          drawMenuIcon(ctx, i, 2, y, LCD_BG);
          drawText(ctx, it.label, 12, y, LCD_BG);
        } else {
          drawMenuIcon(ctx, i, 2, y, LCD_FG);
          drawText(ctx, it.label, 12, y);
        }
      });
      standbyScreen.renderSoftKeys(ctx, 'Select', 'Back');
    },
  };

  function drawMenuIcon(ctx, index, x, y, color) {
    ctx.fillStyle = color;
    if (index === 0) {
      // змейка
      ctx.fillRect(x, y + 3, 2, 1);
      ctx.fillRect(x + 2, y + 2, 2, 1);
      ctx.fillRect(x + 4, y + 3, 2, 1);
      ctx.fillRect(x + 5, y + 1, 2, 2);
    } else if (index === 1) {
      // конверт
      ctx.fillRect(x, y + 1, 7, 1);
      ctx.fillRect(x, y + 5, 7, 1);
      ctx.fillRect(x, y + 1, 1, 5);
      ctx.fillRect(x + 6, y + 1, 1, 5);
      ctx.fillRect(x + 2, y + 2, 1, 1);
      ctx.fillRect(x + 3, y + 3, 1, 1);
      ctx.fillRect(x + 4, y + 2, 1, 1);
    } else {
      // нота
      ctx.fillRect(x + 1, y + 4, 3, 2);
      ctx.fillRect(x + 3, y, 1, 5);
      ctx.fillRect(x + 4, y, 2, 1);
      ctx.fillRect(x + 5, y + 1, 1, 2);
    }
  }

  function drawSignal(ctx, x, y) {
    ctx.fillStyle = LCD_FG;
    const heights = [2, 3, 5, 6, 8];
    heights.forEach((h, i) => {
      ctx.fillRect(x + i * 2, y + (8 - h), 1, h);
    });
  }

  function drawBattery(ctx, x, y) {
    ctx.fillStyle = LCD_FG;
    // корпус
    ctx.fillRect(x, y, 12, 7);
    // клемма
    ctx.fillRect(x + 12, y + 2, 2, 3);
    // вырез внутрь
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(x + 1, y + 1, 10, 5);
    // уровень заряда
    ctx.fillStyle = LCD_FG;
    ctx.fillRect(x + 1, y + 1, 8, 5);
  }

  // ---------------- Конечный автомат ----------------
  const screens = {
    boot: bootScreen,
    standby: standbyScreen,
    menu: menuScreen,
    snake: snakeGame,
    messages: messagesApp,
    ringtone: ringtoneApp,
  };
  const parents = {
    boot: null,
    standby: null,
    menu: 'standby',
    snake: 'menu',
    messages: 'menu',
    ringtone: 'menu',
  };

  let screenName = 'boot';
  let current = screens.boot;

  function setScreen(name) {
    if (current && current.exit) current.exit();
    screenName = name;
    current = screens[name];
    if (current.enter) current.enter();
  }

  function handleResult(result) {
    if (!result) return;
    if (result === 'exit') {
      const p = parents[screenName];
      if (p) setScreen(p);
      return;
    }
    if (result.startsWith('goto:')) {
      setScreen(result.slice(5));
      return;
    }
    if (result === 'skip') {
      setScreen('standby');
    }
  }

  function handleKey(key) {
    if (screenName === 'boot') { setScreen('standby'); return; }
    const result = current.onKey(key);
    handleResult(result);
  }

  // ---------------- Ввод: клавиатура ----------------
  document.addEventListener('keydown', (e) => {
    AudioEngine.ensure();
    const k = e.key;
    let key = null;
    if (k === 'ArrowUp') key = 'up';
    else if (k === 'ArrowDown') key = 'down';
    else if (k === 'ArrowLeft') key = 'left';
    else if (k === 'ArrowRight') key = 'right';
    else if (k === 'Enter') key = 'ok';
    else if (k === 'Backspace' || k === 'Escape') key = 'softR';
    else if (k >= '0' && k <= '9') key = k;
    else if (k === '*') key = '*';
    else if (k === '#') key = '#';

    if (key) {
      e.preventDefault();
      handleKey(key);
      return;
    }

    // буквы и пробел — прямой ввод в редакторе SMS
    if (screenName === 'messages' && messagesApp.state === 'write') {
      if (/^[a-zA-Z]$/.test(k)) { e.preventDefault(); messagesApp.typeLetter(k); return; }
      if (k === ' ') { e.preventDefault(); messagesApp.typeLetter(' '); return; }
    }
  });

  // ---------------- Ввод: экранные кнопки ----------------
  document.querySelectorAll('[data-key]').forEach((btn) => {
    const fire = (e) => {
      e.preventDefault();
      AudioEngine.ensure();
      btn.classList.add('pressed');
      setTimeout(() => btn.classList.remove('pressed'), 120);
      handleKey(btn.dataset.key);
    };
    btn.addEventListener('pointerdown', fire);
  });

  // ---------------- Переключатель звука ----------------
  const soundToggle = document.getElementById('soundToggle');
  let soundOn = true;
  soundToggle.addEventListener('click', () => {
    soundOn = !soundOn;
    AudioEngine.setEnabled(soundOn);
    soundToggle.textContent = soundOn ? '🔊 Звук: вкл' : '🔇 Звук: выкл';
    soundToggle.classList.toggle('off', !soundOn);
  });

  // ---------------- Главный цикл ----------------
  let last = performance.now();
  function loop(now) {
    let dt = now - last;
    last = now;
    if (dt > 100) dt = 100; // защита от "скачков" при неактивной вкладке

    if (current.update) current.update(dt);

    ctx.imageSmoothingEnabled = false;
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(0, 0, LCD_W, LCD_H);
    if (current.render) current.render(ctx);

    requestAnimationFrame(loop);
  }

  setScreen('boot');
  requestAnimationFrame(loop);
})();