// Чистая логика без DOM: мультитап, перенос строк, подсчёт SMS, змейка.
(function (root) {
  'use strict';

  const LAYOUTS = {
    'АБВ': { 2: 'АБВГ2', 3: 'ДЕЁЖЗ3', 4: 'ИЙКЛ4', 5: 'МНОП5', 6: 'РСТУ6', 7: 'ФХЦЧ7', 8: 'ШЩЪЫ8', 9: 'ЬЭЮЯ9' },
    'ABC': { 2: 'ABC2', 3: 'DEF3', 4: 'GHI4', 5: 'JKL5', 6: 'MNO6', 7: 'PQRS7', 8: 'TUV8', 9: 'WXYZ9' },
    '123': {},
  };
  const MODES = ['АБВ', 'ABC', '123']; // порядок ключей объекта не годится: '123' встал бы первым
  const COMMON = { 0: ' 0', 1: '.,?!1-()@/:', '*': '+-*=_;\'"#%&<>' };
  const TAP_TIMEOUT = 1000;
  const MAX_LENGTH = 459;

  class Editor {
    constructor() {
      this.text = '';
      this.cursor = 0;
      this.mode = MODES[0];
      this.pending = null; // { key, index, time }
    }
    insert(ch) {
      if (this.text.length >= MAX_LENGTH) return false;
      this.text = this.text.slice(0, this.cursor) + ch + this.text.slice(this.cursor);
      this.cursor++;
      return true;
    }
    replacePrevious(ch) {
      this.text = this.text.slice(0, this.cursor - 1) + ch + this.text.slice(this.cursor);
    }
    tap(key, now) {
      if (this.mode === '123' && key !== '*') {
        this.commit();
        this.insert(key);
        return;
      }
      const chars = COMMON[key] || LAYOUTS[this.mode][key];
      if (!chars) return;
      const p = this.pending;
      if (p && p.key === key && now - p.time < TAP_TIMEOUT) {
        p.index = (p.index + 1) % chars.length;
        p.time = now;
        this.replacePrevious(chars[p.index]);
      } else {
        this.commit();
        if (this.insert(chars[0])) this.pending = { key, index: 0, time: now };
      }
    }
    // Долгое нажатие: буква, набранная этим же нажатием, превращается в цифру.
    hold(key) {
      if (!/^[0-9]$/.test(key) || this.cursor === 0) return;
      this.replacePrevious(key);
      this.commit();
    }
    commit() { this.pending = null; }
    expire(now) {
      if (this.pending && now - this.pending.time >= TAP_TIMEOUT) this.commit();
    }
    backspace() {
      this.commit();
      if (this.cursor === 0) return;
      this.text = this.text.slice(0, this.cursor - 1) + this.text.slice(this.cursor);
      this.cursor--;
    }
    clear() { this.commit(); this.text = ''; this.cursor = 0; }
    move(delta) {
      this.commit();
      this.cursor = Math.max(0, Math.min(this.text.length, this.cursor + delta));
    }
    nextMode() {
      this.commit();
      this.mode = MODES[(MODES.indexOf(this.mode) + 1) % MODES.length];
    }
  }

  // Латиница и знаки из базовой таблицы GSM 7-bit: 160 символов, иначе UCS-2: 70.
  function smsInfo(text) {
    const gsm = /^[A-Za-z0-9 .,?!\-()@\/:+*=_;'"#%&<>\n]*$/.test(text);
    const single = gsm ? 160 : 70;
    const multi = gsm ? 153 : 67;
    const parts = text.length <= single ? 1 : Math.ceil(text.length / multi);
    const left = (parts === 1 ? single : parts * multi) - text.length;
    return { parts, left };
  }

  // Перенос по словам с сохранением индексов, чтобы курсор не «уезжал».
  function wrap(text, width) {
    const lines = [];
    let start = 0;
    while (text.length - start >= width) {
      const space = text.lastIndexOf(' ', start + width - 1);
      const end = space >= start ? space + 1 : start + width;
      lines.push({ start, text: text.slice(start, end) });
      start = end;
    }
    lines.push({ start, text: text.slice(start) });
    return lines;
  }

  const DIRS = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };

  class Snake {
    constructor(cols, rows, level, random = Math.random) {
      this.cols = cols;
      this.rows = rows;
      this.level = level;
      this.random = random;
      const y = Math.floor(rows / 2);
      this.body = [[5, y], [4, y], [3, y], [2, y]]; // голова первая
      this.dir = 'right';
      this.queue = [];
      this.score = 0;
      this.eaten = 0;
      this.over = false;
      this.won = false;
      this.bonus = null;
      this.food = this.freeCell();
    }
    get interval() { return 340 - this.level * 30; }
    occupied(x, y) { return this.body.some(([a, b]) => a === x && b === y); }
    freeCell() {
      const free = [];
      for (let y = 0; y < this.rows; y++) {
        for (let x = 0; x < this.cols; x++) {
          const taken = this.occupied(x, y) ||
            (this.food && this.food[0] === x && this.food[1] === y) ||
            (this.bonus && this.bonus.x === x && this.bonus.y === y);
          if (!taken) free.push([x, y]);
        }
      }
      return free.length ? free[Math.floor(this.random() * free.length)] : null;
    }
    turn(dir) {
      const last = this.queue.length ? this.queue[this.queue.length - 1] : this.dir;
      const [dx, dy] = DIRS[dir];
      const [lx, ly] = DIRS[last];
      const useless = (dx === lx && dy === ly) || (dx === -lx && dy === -ly);
      if (!useless && this.queue.length < 2) this.queue.push(dir);
    }
    // Возвращает 'move' | 'eat' | 'bonus' | 'dead'.
    step() {
      if (this.over) return 'dead';
      if (this.queue.length) this.dir = this.queue.shift();
      const [dx, dy] = DIRS[this.dir];
      const x = this.body[0][0] + dx;
      const y = this.body[0][1] + dy;
      const eats = this.food && x === this.food[0] && y === this.food[1];
      // Хвост освобождает клетку в этот же ход, если змейка не растёт.
      const solid = eats ? this.body : this.body.slice(0, -1);
      if (x < 0 || y < 0 || x >= this.cols || y >= this.rows || solid.some(([a, b]) => a === x && b === y)) {
        this.over = true;
        return 'dead';
      }
      this.body.unshift([x, y]);
      let result = 'move';
      if (this.bonus && x === this.bonus.x && y === this.bonus.y) {
        this.score += this.level * 5;
        this.bonus = null;
        result = 'bonus';
      }
      if (this.bonus && --this.bonus.ttl <= 0) this.bonus = null;
      if (eats) {
        this.score += this.level;
        this.eaten++;
        this.food = null;
        this.food = this.freeCell();
        if (!this.food) { this.over = true; this.won = true; }
        if (this.eaten % 5 === 0 && !this.bonus) {
          const cell = this.freeCell();
          if (cell) this.bonus = { x: cell[0], y: cell[1], ttl: 30 };
        }
        return 'eat';
      }
      this.body.pop();
      return result;
    }
  }

  const api = { Editor, Snake, smsInfo, wrap, TAP_TIMEOUT, MAX_LENGTH };
  if (typeof module !== 'undefined') module.exports = api;
  else root.Logic = api;
})(this);
