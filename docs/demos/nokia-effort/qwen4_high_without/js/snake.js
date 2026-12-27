/*
 * snake.js — игра "Snake II" в духе Nokia 3310.
 * Игровое поле 84x48 px, ячейка 4x4 px => сетка 21x12.
 */

class SnakeGame {
  constructor() {
    this.CELL = 4;
    this.COLS = Math.floor(LCD_W / this.CELL); // 21
    this.ROWS = Math.floor(LCD_H / this.CELL); // 12
    this.state = 'ready'; // ready | playing | paused | gameover
    this.reset();
  }

  reset() {
    const cx = Math.floor(this.COLS / 2);
    const cy = Math.floor(this.ROWS / 2);
    this.snake = [
      { x: cx, y: cy },
      { x: cx - 1, y: cy },
      { x: cx - 2, y: cy },
    ];
    this.dir = { x: 1, y: 0 };
    this.nextDir = { x: 1, y: 0 };
    this.score = 0;
    this.acc = 0;
    this.food = null;
    this.spawnFood();
    this.blink = 0;
  }

  interval() {
    return Math.max(70, 150 - this.score * 3);
  }

  spawnFood() {
    const free = [];
    for (let y = 0; y < this.ROWS; y++) {
      for (let x = 0; x < this.COLS; x++) {
        if (!this.snake.some((s) => s.x === x && s.y === y)) free.push({ x, y });
      }
    }
    this.food = free.length ? free[(Math.random() * free.length) | 0] : null;
  }

  enter() {
    this.state = 'ready';
    this.reset();
  }

  exit() {}

  onKey(key) {
    if (this.state === 'ready') {
      if (key === 'ok') { this.state = 'playing'; AudioEngine.select(); }
      else if (key === 'softR') { AudioEngine.back(); return 'exit'; }
      return;
    }
    if (this.state === 'playing') {
      const d = { up: { x: 0, y: -1 }, down: { x: 0, y: 1 }, left: { x: -1, y: 0 }, right: { x: 1, y: 0 } }[key];
      if (d) {
        // запрет разворота на 180°
        if (d.x !== -this.dir.x || d.y !== -this.dir.y) this.nextDir = d;
        return;
      }
      if (key === 'softR') { this.state = 'paused'; AudioEngine.back(); return; }
      return;
    }
    if (this.state === 'paused') {
      if (key === 'ok') { this.state = 'playing'; AudioEngine.select(); }
      else if (key === 'softR') { AudioEngine.back(); return 'exit'; }
      return;
    }
    if (this.state === 'gameover') {
      if (key === 'ok') { this.reset(); this.state = 'ready'; AudioEngine.select(); }
      else if (key === 'softR') { AudioEngine.back(); return 'exit'; }
      return;
    }
  }

  update(dt) {
    this.blink += dt;
    if (this.state !== 'playing') return;
    this.acc += dt;
    const step = this.interval();
    while (this.acc >= step) {
      this.acc -= step;
      this.tick();
      if (this.state !== 'playing') break;
    }
  }

  tick() {
    this.dir = this.nextDir;
    const head = this.snake[0];
    const nx = head.x + this.dir.x;
    const ny = head.y + this.dir.y;

    // столкновение со стеной
    if (nx < 0 || ny < 0 || nx >= this.COLS || ny >= this.ROWS) {
      this.die();
      return;
    }
    // столкновение с собой (хвост уходит, поэтому проверяем без последнего сегмента,
    // если еды не съели — но проще проверить по всему телу до роста)
    const ate = this.food && nx === this.food.x && ny === this.food.y;
    const body = ate ? this.snake : this.snake.slice(0, -1);
    if (body.some((s) => s.x === nx && s.y === ny)) {
      this.die();
      return;
    }

    this.snake.unshift({ x: nx, y: ny });
    if (ate) {
      this.score++;
      AudioEngine.snakeEat();
      this.spawnFood();
    } else {
      this.snake.pop();
    }
  }

  die() {
    this.state = 'gameover';
    AudioEngine.snakeDie();
  }

  render(ctx) {
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(0, 0, LCD_W, LCD_H);
    ctx.fillStyle = LCD_FG;

    // еда — яблоко
    if (this.food) {
      const fx = this.food.x * this.CELL;
      const fy = this.food.y * this.CELL;
      const on = Math.floor(this.blink / 300) % 2 === 0;
      if (on) {
        // стебель
        ctx.fillRect(fx + 2, fy, 1, 1);
        // плод
        ctx.fillRect(fx + 1, fy + 1, 3, 1);
        ctx.fillRect(fx, fy + 2, 4, 2);
        ctx.fillRect(fx + 1, fy + 4 - 1, 2, 1);
      }
    }

    // змейка
    const n = this.snake.length;
    for (let i = 0; i < n; i++) {
      const s = this.snake[i];
      const px = s.x * this.CELL;
      const py = s.y * this.CELL;
      ctx.fillRect(px, py, this.CELL, this.CELL);
      if (i === 0) {
        // глаза на голове
        ctx.fillStyle = LCD_BG;
        const ex = this.dir.x >= 0 ? px + 2 : px + 1;
        ctx.fillRect(ex, py + 1, 1, 1);
        ctx.fillRect(ex, py + 2, 1, 1);
        ctx.fillStyle = LCD_FG;
      }
    }

    // счёт
    drawText(ctx, String(this.score), 1, 1);

    if (this.state === 'ready') this.renderOverlay(ctx, ['Snake II', 'OK: start']);
    else if (this.state === 'paused') this.renderOverlay(ctx, ['Paused', 'OK: resume']);
    else if (this.state === 'gameover') this.renderOverlay(ctx, ['Game over!', 'Score: ' + this.score, 'OK: again']);
  }

  renderOverlay(ctx, lines) {
    // полупрозрачная рамка через инверсию центральной области
    const h = lines.length * 9 + 4;
    const y = Math.floor((LCD_H - h) / 2);
    ctx.fillStyle = LCD_FG;
    ctx.fillRect(4, y, LCD_W - 8, h);
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(5, y + 1, LCD_W - 10, h - 2);
    lines.forEach((ln, i) => {
      drawTextCentered(ctx, ln, y + 3 + i * 9, LCD_FG);
    });
  }
}