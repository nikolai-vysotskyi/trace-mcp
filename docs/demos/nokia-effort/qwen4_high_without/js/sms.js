/*
 * sms.js — приложение "Messages" для Nokia 3310.
 * Ввод в стиле мультитап: нажатие клавиши 2..9 repeatedly перебирает буквы.
 * Режимы: abc (строчные), ABC (заглавные), 123 (цифры).
 */

class MessagesApp {
  constructor() {
    this.T9 = {
      '2': ['A', 'B', 'C'],
      '3': ['D', 'E', 'F'],
      '4': ['G', 'H', 'I'],
      '5': ['J', 'K', 'L'],
      '6': ['M', 'N', 'O'],
      '7': ['P', 'Q', 'R', 'S'],
      '8': ['T', 'U', 'V'],
      '9': ['W', 'X', 'Y', 'Z'],
      '1': ['.', ',', '!', '?', '-', '@', "'", '"', '/', ':', '(', ')'],
    };
    this.MODES = ['abc', 'ABC', '123'];
    this.inbox = [];      // сохранённые сообщения
    this.state = 'menu';  // menu | write | inbox | view | sent
    this.menuIndex = 0;
    this.menuItems = ['Write message', 'Inbox'];
    this.resetEditor();
    this.inboxIndex = 0;
    this.viewText = '';
    this.viewLine = 0;
    this.sentTimer = 0;
    this.cursorBlink = 0;
  }

  resetEditor() {
    this.text = '';
    this.mode = 'abc';
    this.pendingKey = null;
    this.pendingIndex = 0;
    this.pendingTimer = 0;
  }

  enter() {
    this.state = 'menu';
    this.menuIndex = 0;
  }

  exit() {}

  // --- ввод мультитап ---
  confirmPending() {
    if (this.pendingKey && this.mode !== '123') {
      const list = this.T9[this.pendingKey];
      let ch = list[this.pendingIndex % list.length];
      if (this.mode === 'ABC') ch = ch.toUpperCase();
      this.text += ch;
    }
    this.pendingKey = null;
    this.pendingIndex = 0;
    this.pendingTimer = 0;
  }

  pressCharKey(key) {
    if (this.mode === '123') {
      if (key >= '0' && key <= '9') {
        this.confirmPending();
        this.text += key;
        AudioEngine.keyBeep();
      }
      return;
    }
    if (key === '0') {
      this.confirmPending();
      this.text += ' ';
      AudioEngine.keyBeep();
      return;
    }
    const list = this.T9[key];
    if (!list) return;
    if (this.pendingKey === key) {
      // та же клавиша — перебираем следующий вариант
      this.pendingIndex = (this.pendingIndex + 1) % list.length;
      this.pendingTimer = 0;
    } else {
      // новая клавиша — подтверждаем предыдущую
      this.confirmPending();
      this.pendingKey = key;
      this.pendingIndex = 0;
      this.pendingTimer = 0;
    }
    AudioEngine.keyBeep();
  }

  deleteChar() {
    if (this.pendingKey) {
      // отменяем неподтверждённого кандидата
      this.pendingKey = null;
      this.pendingIndex = 0;
      this.pendingTimer = 0;
    } else if (this.text.length) {
      this.text = this.text.slice(0, -1);
    }
    AudioEngine.keyBeep();
  }

  cycleMode() {
    this.confirmPending();
    const i = this.MODES.indexOf(this.mode);
    this.mode = this.MODES[(i + 1) % this.MODES.length];
    AudioEngine.keyBeep();
  }

  /** Прямой ввод буквы/пробела с клавиатуры (учитывает режим регистра). */
  typeLetter(ch) {
    this.confirmPending();
    if (this.mode === '123') return; // в цифровом режиме буквы игнорируем
    if (ch === ' ') { this.text += ' '; AudioEngine.keyBeep(); return; }
    if (this.mode === 'ABC') ch = ch.toUpperCase();
    else ch = ch.toLowerCase();
    this.text += ch;
    AudioEngine.keyBeep();
  }

  send() {
    this.confirmPending();
    if (!this.text.length) { AudioEngine.back(); return; }
    this.inbox.push(this.text);
    AudioEngine.sent();
    this.state = 'sent';
    this.sentTimer = 0;
  }

  onKey(key) {
    if (this.state === 'menu') {
      if (key === 'up') { this.menuIndex = (this.menuIndex + this.menuItems.length - 1) % this.menuItems.length; AudioEngine.keyBeep(); }
      else if (key === 'down') { this.menuIndex = (this.menuIndex + 1) % this.menuItems.length; AudioEngine.keyBeep(); }
      else if (key === 'ok' || key === 'softL') {
        AudioEngine.select();
        if (this.menuIndex === 0) { this.resetEditor(); this.state = 'write'; }
        else { this.inboxIndex = 0; this.state = 'inbox'; }
      } else if (key === 'softR') { AudioEngine.back(); return 'exit'; }
      return;
    }

    if (this.state === 'write') {
      if (key === 'softL' || key === 'ok') { this.send(); return; }
      if (key === 'softR') { this.confirmPending(); AudioEngine.back(); return 'exit'; }
      if (key === '*') { this.cycleMode(); return; }
      if (key === '#') { this.deleteChar(); return; }
      if (this.T9[key] || key === '0') { this.pressCharKey(key); return; }
      return;
    }

    if (this.state === 'inbox') {
      if (!this.inbox.length) {
        if (key === 'softR' || key === 'ok') { AudioEngine.back(); return 'exit'; }
        return;
      }
      if (key === 'up') { this.inboxIndex = (this.inboxIndex + this.inbox.length - 1) % this.inbox.length; AudioEngine.keyBeep(); }
      else if (key === 'down') { this.inboxIndex = (this.inboxIndex + 1) % this.inbox.length; AudioEngine.keyBeep(); }
      else if (key === 'ok' || key === 'softL') {
        AudioEngine.select();
        this.viewText = this.inbox[this.inboxIndex];
        this.viewLine = 0;
        this.state = 'view';
      } else if (key === 'softR') { AudioEngine.back(); return 'exit'; }
      return;
    }

    if (this.state === 'view') {
      const lines = this.wrap(this.viewText);
      if (key === 'up') { this.viewLine = Math.max(0, this.viewLine - 1); AudioEngine.keyBeep(); }
      else if (key === 'down') { this.viewLine = Math.min(lines.length - 4, this.viewLine + 1); AudioEngine.keyBeep(); }
      else if (key === 'softR' || key === 'ok') { AudioEngine.back(); this.state = 'inbox'; }
      return;
    }

    if (this.state === 'sent') {
      // подтверждение; любая клавиша — назад
      if (key) { this.state = 'menu'; this.resetEditor(); }
      return;
    }
  }

  update(dt) {
    this.cursorBlink += dt;
    if (this.state === 'write' && this.pendingKey) {
      this.pendingTimer += dt;
      if (this.pendingTimer > 900) this.confirmPending();
    }
    if (this.state === 'sent') {
      this.sentTimer += dt;
      if (this.sentTimer > 1400) { this.state = 'menu'; this.resetEditor(); }
    }
  }

  wrap(str, maxChars = 13) {
    const words = String(str).split(' ');
    const lines = [];
    let cur = '';
    for (const w of words) {
      if (!cur.length) cur = w;
      else if ((cur + ' ' + w).length <= maxChars) cur += ' ' + w;
      else { lines.push(cur); cur = w; }
      while (cur.length > maxChars) { lines.push(cur.slice(0, maxChars)); cur = cur.slice(maxChars); }
    }
    if (cur.length || !lines.length) lines.push(cur);
    return lines;
  }

  render(ctx) {
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(0, 0, LCD_W, LCD_H);

    if (this.state === 'menu') this.renderMenu(ctx);
    else if (this.state === 'write') this.renderWrite(ctx);
    else if (this.state === 'inbox') this.renderInbox(ctx);
    else if (this.state === 'view') this.renderView(ctx);
    else if (this.state === 'sent') this.renderSent(ctx);

    this.renderSoftKeys(ctx);
  }

  renderSoftKeys(ctx) {
    // разделитель и подписи экранных клавиш (soft keys)
    ctx.fillStyle = LCD_FG;
    ctx.fillRect(0, 40, LCD_W, 1);
    let left = '', right = '';
    if (this.state === 'menu') { left = 'Select'; right = 'Back'; }
    else if (this.state === 'write') { left = 'Send'; right = 'Back'; }
    else if (this.state === 'inbox') { left = 'Open'; right = 'Back'; }
    else if (this.state === 'view') { left = ''; right = 'Back'; }
    if (left) drawText(ctx, left, 1, 41);
    if (right) drawText(ctx, right, LCD_W - measureText(right) - 1, 41);
  }

  renderMenu(ctx) {
    drawText(ctx, 'Messages', 1, 1);
    ctx.fillRect(0, 9, LCD_W, 1);
    this.menuItems.forEach((item, i) => {
      const y = 12 + i * 9;
      if (i === this.menuIndex) {
        ctx.fillStyle = LCD_FG;
        ctx.fillRect(0, y - 1, LCD_W, 9);
        drawText(ctx, item, 2, y, LCD_BG);
      } else {
        drawText(ctx, item, 2, y);
      }
    });
  }

  renderWrite(ctx) {
    // шапка: счётчик слева, режим справа
    drawText(ctx, this.text.length + '/160', 1, 0);
    drawText(ctx, this.mode, LCD_W - measureText(this.mode) - 1, 0);
    ctx.fillRect(0, 8, LCD_W, 1);

    // текст сообщения с учётом переноса и прокрутки к концу
    let display = this.text;
    if (this.pendingKey && this.mode !== '123') {
      const list = this.T9[this.pendingKey];
      let ch = list[this.pendingIndex % list.length];
      if (this.mode === 'ABC') ch = ch.toUpperCase();
      display += ch;
    }
    const lines = this.wrap(display);
    const visible = lines.slice(-4);
    const startY = 9;
    visible.forEach((ln, i) => {
      drawText(ctx, ln, 1, startY + i * 7);
    });

    // курсор-подчёркивание у последнего символа
    if (Math.floor(this.cursorBlink / 400) % 2 === 0) {
      const lastLine = visible[visible.length - 1] || '';
      const cx = 1 + lastLine.length * 6;
      const cy = startY + (visible.length - 1) * 7 + 7;
      ctx.fillRect(cx, cy, 4, 1);
    }
    // подчёркивание неподтверждённого кандидата
    if (this.pendingKey && this.mode !== '123') {
      const list = this.T9[this.pendingKey];
      const ch = this.mode === 'ABC'
        ? list[this.pendingIndex % list.length].toUpperCase()
        : list[this.pendingIndex % list.length];
      const lastLine = visible[visible.length - 1] || '';
      const cx = 1 + (lastLine.length - 1) * 6;
      const cy = startY + (visible.length - 1) * 7 + 7;
      ctx.fillRect(cx, cy, 5, 1);
    }
  }

  renderInbox(ctx) {
    drawText(ctx, 'Inbox (' + this.inbox.length + ')', 1, 1);
    ctx.fillRect(0, 9, LCD_W, 1);
    if (!this.inbox.length) {
      drawTextCentered(ctx, 'Inbox empty', 22);
      return;
    }
    const start = Math.max(0, Math.min(this.inboxIndex - 1, this.inbox.length - 3));
    for (let i = 0; i < 3 && start + i < this.inbox.length; i++) {
      const idx = start + i;
      const y = 12 + i * 9;
      const label = (idx + 1) + '. ' + this.inbox[idx].slice(0, 11);
      if (idx === this.inboxIndex) {
        ctx.fillStyle = LCD_FG;
        ctx.fillRect(0, y - 1, LCD_W, 9);
        drawText(ctx, label, 2, y, LCD_BG);
      } else {
        drawText(ctx, label, 2, y);
      }
    }
  }

  renderView(ctx) {
    const lines = this.wrap(this.viewText);
    const maxLine = Math.max(0, lines.length - 4);
    if (this.viewLine > maxLine) this.viewLine = maxLine;
    const visible = lines.slice(this.viewLine, this.viewLine + 4);
    visible.forEach((ln, i) => drawText(ctx, ln, 1, 9 + i * 7));
    if (lines.length > 4) {
      drawText(ctx, (this.viewLine + 1) + '/' + lines.length, LCD_W - measureText((this.viewLine + 1) + '/' + lines.length) - 1, 1);
    }
  }

  renderSent(ctx) {
    ctx.fillStyle = LCD_FG;
    ctx.fillRect(8, 16, LCD_W - 16, 16);
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(9, 17, LCD_W - 18, 14);
    drawTextCentered(ctx, 'Message sent!', 21);
  }
}