// «Полоз» — змейка с желудями, грибами и норами.
const GW = 24, GH = 13, C = 4, TOP = 12;
const cellsOf = (...boxes) => {
  const s = new Set();
  for (const [x, y, w, h] of boxes) for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) s.add((y + j) * GW + x + i);
  return s;
};
const FOREST = [
  { name: 'Поляна', roots: cellsOf() },
  { name: 'Две тропы', roots: cellsOf([5, 3, 14, 1], [5, 9, 14, 1]) },
  { name: 'Овраг', roots: cellsOf([2, 1, 5, 1], [2, 2, 1, 2], [17, 1, 5, 1], [21, 2, 1, 2], [2, 11, 5, 1], [2, 9, 1, 2], [17, 11, 5, 1], [21, 9, 1, 2]) },
  { name: 'Бурелом', roots: cellsOf([12, 0, 1, 5], [12, 8, 1, 5], [3, 3, 6, 1], [16, 3, 6, 1], [3, 9, 6, 1], [16, 9, 6, 1]) },
  { name: 'Дубрава', roots: cellsOf(...[1, 4, 8, 11].flatMap(y => [3, 8, 13, 18].map(x => [x + (y === 4 || y === 8 ? 2 : 0), y, 1, 1]))) },
];
const NEED = 6;

class SnakeTitle {
  constructor() { this.title = 'Полоз, змейка'; }
  draw(g, t) {
    g.text('ПОЛОЗ', 48, 3, { k: 2, align: 'c' });
    for (let i = 0; i < 40; i++) {
      const x = ((t * 22 + i * 1.0) % 130) - 17;
      const y = 23 + Math.round(Math.sin(x / 7) * 2.4);
      g.rect(x, y, 1, i % 8 < 5 || i > 34 ? 3 : 2);
      if (i === 37) g.px(x, y + 1, 0);
    }
    g.text('Рекорд', 3, 33); g.text(String(store.best), 93, 33, { align: 'r' });
    g.text('Скорость', 3, 43);
    for (let i = 1; i <= 5; i++) {
      const h = 2 + i, x = 58 + i * 6;
      i <= store.speed ? g.rect(x, 50 - h, 4, h) : g.rect(x, 49, 4, 1);
    }
    softkeys(g, 'Играть', 'Назад');
  }
  key(k) {
    if (k === 'L' || k === 'OK') os.replace(new SnakeGame());
    else if (k === 'R') os.pop();
    else if (k === 'left' || k === 'down') { store.speed = Math.max(1, store.speed - 1); save(); }
    else if (k === 'right' || k === 'up') { store.speed = Math.min(5, store.speed + 1); save(); }
  }
}

class SnakeGame {
  constructor() { this.busy = true; this.score = 0; this.level = 0; this.load(); }
  get title() { return `Полоз, уровень ${this.level + 1}, счёт ${this.score}`; }
  load() {
    this.map = FOREST[this.level % FOREST.length];
    this.body = [5, 4, 3, 2].map(x => ({ x, y: 6 }));
    this.dir = { x: 1, y: 0 }; this.queue = [];
    this.eaten = 0; this.grow = 0; this.acc = 0; this.hole = null; this.shroom = null;
    this.state = 'intro'; this.timer = 1.4;
    this.nut = this.free();
  }
  step() { return Math.max(0.06, 0.21 - store.speed * 0.024 - Math.floor(this.level / FOREST.length) * 0.015); }
  free() {
    const open = [];
    for (let i = 0; i < GW * GH; i++) {
      const x = i % GW, y = (i / GW) | 0;
      if (this.map.roots.has(i) || this.body.some(b => b.x === x && b.y === y)) continue;
      if ([this.nut, this.hole, this.shroom].some(o => o && o.x === x && o.y === y)) continue;
      open.push({ x, y });
    }
    return open[Math.random() * open.length | 0] || null;
  }
  turn(x, y) {
    const last = this.queue[this.queue.length - 1] || this.dir;
    if ((last.x === x && last.y === y) || (last.x === -x && last.y === -y) || this.queue.length > 2) return;
    this.queue.push({ x, y });
  }
  key(k) {
    const d = { up: [0, -1], 2: [0, -1], down: [0, 1], 8: [0, 1], left: [-1, 0], 4: [-1, 0], right: [1, 0], 6: [1, 0] }[k];
    if (this.state === 'over') {
      if (this.timer > 0) return;
      if (k === 'L' || k === 'OK') os.replace(new SnakeGame()); else if (k === 'R') os.replace(new SnakeTitle());
    } else if (this.state === 'pause') {
      if (k === 'R') this.finish(true); else { this.state = 'run'; if (d) this.turn(...d); }
    } else if (d) { if (this.state === 'intro') this.state = 'run'; this.turn(...d); }
    else if (k === 'L' || k === 'OK' || k === 'R') this.state = 'pause';
  }
  blur() { if (this.state === 'run' || this.state === 'intro') this.state = 'pause'; }
  finish(quit) {
    this.record = this.score > store.best;
    if (this.record) { store.best = this.score; save(); }
    if (quit) os.replace(new SnakeTitle()); else { this.state = 'over'; this.timer = 0.4; }
  }
  update(dt) {
    if (this.state === 'intro' && (this.timer -= dt) <= 0) this.state = 'run';
    if (this.state === 'over') this.timer -= dt;
    if (this.state === 'dying' && (this.timer -= dt) <= 0) this.finish();
    if (this.state !== 'run') return;
    if (this.shroom && (this.shroom.left -= dt) <= 0) this.shroom = null;
    this.acc += dt;
    while (this.acc >= this.step() && this.state === 'run') { this.acc -= this.step(); this.advance(); }
  }
  advance() {
    if (this.queue.length) this.dir = this.queue.shift();
    const h = this.body[0];
    const n = { x: (h.x + this.dir.x + GW) % GW, y: (h.y + this.dir.y + GH) % GH };
    const at = o => o && o.x === n.x && o.y === n.y;
    if (at(this.hole)) {
      this.score += 10 * (this.level + 1); this.level++;
      [1047, 1319, 1568, 2093].forEach((f, i) => Sound.beep(f, .08, i * .09));
      this.load(); return;
    }
    const tail = this.grow > 0 ? this.body : this.body.slice(0, -1);
    if (this.map.roots.has(n.y * GW + n.x) || tail.some(at)) {
      this.state = 'dying'; this.timer = 0.9; os.buzz(250);
      Sound.beep(330, .12); Sound.beep(220, .25, .13); return;
    }
    this.body.unshift(n);
    if (this.grow > 0) this.grow--; else this.body.pop();
    if (at(this.nut)) {
      this.score += store.speed + this.level; this.eaten++; this.grow += 2; n.fat = true;
      Sound.beep(1319, .05); Sound.beep(1760, .05, .05);
      this.nut = null;
      if (this.eaten >= NEED && !this.hole) this.hole = this.free();
      this.nut = this.free();
      if (this.eaten % 4 === 0) { const s = this.free(); if (s) this.shroom = { ...s, left: 6 }; }
    } else if (at(this.shroom)) { // гриб укорачивает полоза
      this.score += Math.ceil(this.shroom.left) * 2; this.shroom = null; this.grow = 0;
      this.body.splice(Math.max(4, this.body.length - 4));
      Sound.beep(988, .05); Sound.beep(784, .05, .05); Sound.beep(988, .08, .1);
    }
  }
  draw(g, t) {
    g.text(String(this.score), 1, 1);
    if (this.shroom) { const w = Math.ceil(this.shroom.left / 6 * 20); g.rect(38, 4, w, 2); }
    // жёлуди до норы
    for (let i = 0; i < NEED; i++) i < this.eaten ? g.rect(67 + i * 5, 3, 3, 4) : g.rect(67 + i * 5, 5, 3, 1);
    g.rect(0, 10, W, 1);
    for (const i of this.map.roots) {
      const x = (i % GW) * C, y = TOP + ((i / GW) | 0) * C;
      g.rect(x, y, C, C); g.px(x + 1, y + 1, 0); g.px(x + 2, y + 2, 0);
    }
    const P = (o, rows) => o && g.sprite(rows, o.x * C, TOP + o.y * C);
    P(this.nut, ['.#..', '###.', '#.#.', '.#..']);
    if (this.shroom && (this.shroom.left > 2 || t % .3 < .18)) P(this.shroom, ['.##.', '####', '.##.', '.##.']);
    if (this.hole) P(this.hole, t % .6 < .3 ? ['####', '#..#', '#..#', '####'] : ['.##.', '####', '####', '.##.']);
    if (this.state !== 'dying' || t % .24 < .14) this.body.forEach((b, i) => {
      const x = b.x * C, y = TOP + b.y * C, p = this.body[i - 1];
      g.rect(x, y, 3, 3);
      if (p) { // перемычка к предыдущему звену, с учётом перехода через край
        let dx = p.x - b.x, dy = p.y - b.y;
        if (Math.abs(dx) > 1) dx = -Math.sign(dx); if (Math.abs(dy) > 1) dy = -Math.sign(dy);
        if (dx === 1) g.rect(x + 3, y, 1, 3); if (dx === -1) g.rect(x - 1, y, 1, 3);
        if (dy === 1) g.rect(x, y + 3, 3, 1); if (dy === -1) g.rect(x, y - 1, 3, 1);
        if (b.fat) g.frame(x - 1, y - 1, 5, 5); else if (i % 2) g.px(x + 1, y + 1, 0);
      } else g.px(x + 1, y + 1, 0);
    });
    const box = (h, ...lines) => {
      const y = 36 - (h >> 1);
      g.rect(8, y, 80, h, 0); g.frame(9, y + 1, 78, h - 2);
      lines.forEach((s, i) => g.text(s, 48, y + 5 + i * 10, { align: 'c' }));
    };
    if (this.state === 'intro') box(27, `Уровень ${this.level + 1}`, this.map.name);
    if (this.state === 'pause') box(37, 'Пауза', 'OK — дальше', 'С — выйти');
    if (this.state === 'over') box(47, this.record ? 'Новый рекорд!' : 'Конец пути', `Счёт ${this.score}`, 'OK — ещё раз', 'С — выйти');
  }
}
