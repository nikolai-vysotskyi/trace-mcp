/* «Полоз» — змейка, которая умеет сбрасывать кожу.
   Сброс укорачивает полоза и приносит очки, но кожа какое-то время лежит на поле как стена. */
(function (root) {
  const COLS = 21, ROWS = 10, KEEP = 4, SHED_MIN = 8, GEM_EVERY = 5, GEM_LIFE = 34;
  const FIELDS = [
    { name: 'Пустырь', start: [2, 4], map: [] },
    { name: 'Двор', start: [2, 4], map: [
      '########.....########', '#...................#', '#...................#', '#...................#',
      '.....................', '.....................', '#...................#', '#...................#',
      '#...................#', '########.....########'] },
    { name: 'Печь', start: [2, 7], map: [
      '.....................', '...###.........###...', '.....................', '.......###.###.......',
      '.......#.....#.......', '.......#.....#.......', '.......###.###.......', '.....................',
      '...###.........###...', '.....................'] },
    { name: 'Подвал', start: [6, 4], map: [
      '..........#..........', '..........#..........', '....#.....#.....#....', '....#...........#....',
      '....#...........#....', '....#...........#....', '....#...........#....', '....#.....#.....#....',
      '..........#..........', '..........#..........'] },
  ];
  const DIRS = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };

  class Poloz {
    constructor(field = 0, speed = 4, rng = Math.random) {
      this.rng = rng; this.speed = speed;
      this.walls = new Set();
      const f = FIELDS[field];
      f.map.forEach((r, y) => [...r].forEach((c, x) => c === '#' && this.walls.add(this.id(x, y))));
      const [sx, sy] = f.start;
      this.body = [0, 1, 2, 3].map((i) => this.id(sx + 3 - i, sy)); // голова первая
      this.dir = 'right'; this.queue = []; this.grow = 0;
      this.skin = new Map(); this.gem = null; this.eaten = 0; this.score = 0; this.over = false;
      this.food = this.free();
    }
    id(x, y) { return y * COLS + x; }
    xy(id) { return [id % COLS, Math.floor(id / COLS)]; }
    get interval() { return Math.max(55, 262 - this.speed * 22 - Math.min(30, this.eaten)); }
    get canShed() { return !this.over && this.body.length >= SHED_MIN; }

    free() {
      const busy = new Set([...this.walls, ...this.body, ...this.skin.keys()]);
      if (this.food != null) busy.add(this.food);
      if (this.gem) busy.add(this.gem.at);
      const list = [];
      for (let i = 0; i < COLS * ROWS; i++) if (!busy.has(i)) list.push(i);
      return list.length ? list[Math.floor(this.rng() * list.length)] : null;
    }
    turn(d) {
      const last = this.queue[this.queue.length - 1] || this.dir;
      const [a, b] = [DIRS[last], DIRS[d]];
      if (last === d || a[0] + b[0] === 0 && a[1] + b[1] === 0 || this.queue.length >= 2) return;
      this.queue.push(d);
    }
    shed() {
      if (!this.canShed) return 0;
      const old = this.body.splice(KEEP);
      old.forEach((c, i) => this.skin.set(c, 34 + (old.length - i) * 2));
      this.grow = 0;
      this.score += old.length * this.speed;
      return old.length;
    }
    /* Один ход. Возвращает событие: 'move' | 'eat' | 'gem' | 'dead' */
    step() {
      if (this.over) return 'dead';
      if (this.queue.length) this.dir = this.queue.shift();
      for (const [c, t] of this.skin) t <= 1 ? this.skin.delete(c) : this.skin.set(c, t - 1);
      const [x, y] = this.xy(this.body[0]), [dx, dy] = DIRS[this.dir];
      const next = this.id((x + dx + COLS) % COLS, (y + dy + ROWS) % ROWS);
      const solid = this.grow ? this.body : this.body.slice(0, -1); // хвост успеет уползти
      if (this.walls.has(next) || this.skin.has(next) || solid.includes(next)) { this.over = true; return 'dead'; }
      this.body.unshift(next);
      if (this.grow) this.grow--; else this.body.pop();
      if (this.gem && --this.gem.life <= 0) this.gem = null;
      if (this.gem && this.gem.at === next) {
        this.score += 5 * this.speed; this.gem = null;
        return 'gem';
      }
      if (next === this.food) {
        this.eaten++; this.grow++; this.score += this.speed;
        this.food = null;
        this.food = this.free();
        if (this.eaten % GEM_EVERY === 0) { const at = this.free(); if (at != null) this.gem = { at, life: GEM_LIFE }; }
        return 'eat';
      }
      return 'move';
    }
  }
  Object.assign(root, { Poloz, POLOZ: { COLS, ROWS, KEEP, SHED_MIN, GEM_LIFE, FIELDS } });
})(typeof window === 'undefined' ? globalThis : window);
