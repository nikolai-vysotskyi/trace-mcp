// Однобитный экран 96×64 с инерцией жидких кристаллов.
const W = 96, H = 64;
class LCD {
  constructor(canvas, host) {
    this.canvas = canvas; this.host = host;
    this.ctx = canvas.getContext('2d');
    this.fb = new Uint8Array(W * H);
    this.lv = new Float32Array(W * H);
    this.theme = { bg: '#a4a98f', ink: '30,34,26' };
    this.dirty = true;
    new ResizeObserver(() => this.resize()).observe(host);
    this.resize();
  }
  resize() {
    const dpr = window.devicePixelRatio || 1;
    const room = this.host.clientWidth * dpr / W;
    this.cell = Math.max(1, Math.floor(room));
    // Если целый пиксель оставляет широкие поля, рисуем крупнее и сглаживаем уменьшением
    const fit = this.cell / room < 0.88 ? room * 0.97 : this.cell;
    if (fit !== this.cell) this.cell = Math.ceil(room) * 2;
    this.canvas.width = this.cell * W; this.canvas.height = this.cell * H;
    this.canvas.style.width = fit * W / dpr + 'px';
    this.canvas.style.height = fit * H / dpr + 'px';
    this.dirty = true;
  }
  setTheme(t) { this.theme = t; this.dirty = true; }
  clear() { this.fb.fill(0); }
  px(x, y, v = 1) {
    x |= 0; y |= 0;
    if (x >= 0 && y >= 0 && x < W && y < H) this.fb[y * W + x] = v;
  }
  rect(x, y, w, h, v = 1) { for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) this.px(x + i, y + j, v); }
  frame(x, y, w, h, v = 1) {
    this.rect(x, y, w, 1, v); this.rect(x, y + h - 1, w, 1, v);
    this.rect(x, y, 1, h, v); this.rect(x + w - 1, y, 1, h, v);
  }
  dots(y, x0 = 0, x1 = W, v = 1) { for (let x = x0; x < x1; x += 2) this.px(x, y, v); }
  line(x0, y0, x1, y1, v = 1) {
    const n = Math.max(Math.abs(x1 - x0), Math.abs(y1 - y0)) || 1;
    for (let i = 0; i <= n; i++) this.px(Math.round(x0 + (x1 - x0) * i / n), Math.round(y0 + (y1 - y0) * i / n), v);
  }
  static width(s, k = 1) {
    let w = 0;
    for (const c of s) w += (GLYPHS[c] || GLYPHS['?']).w + 1;
    return Math.max(0, w - 1) * k;
  }
  // o: {k: масштаб, v: цвет, align, min, max: границы обрезки по x}
  text(s, x, y, o = {}) {
    const k = o.k || 1, v = o.v ?? 1, min = o.min ?? 0, max = o.max ?? W;
    if (o.align === 'c') x = Math.round(x - LCD.width(s, k) / 2);
    if (o.align === 'r') x -= LCD.width(s, k);
    for (const c of s) {
      const g = GLYPHS[c] || GLYPHS['?'];
      g.rows.forEach((r, j) => {
        for (let i = 0; i < r.length; i++) if (r[i] === '#')
          for (let a = 0; a < k; a++) for (let b = 0; b < k; b++) {
            const X = x + i * k + a;
            if (X >= min && X < max) this.px(X, y + (j + g.off) * k + b, v);
          }
      });
      x += (g.w + 1) * k;
    }
    return x;
  }
  sprite(rows, x, y, v = 1) {
    rows.forEach((r, j) => { for (let i = 0; i < r.length; i++) if (r[i] === '#') this.px(x + i, y + j, v); });
  }
  present(dt) {
    const { fb, lv, cell: c, ctx } = this;
    const on = 1 - Math.exp(-dt / 0.022), off = 1 - Math.exp(-dt / 0.05);
    let moved = this.dirty;
    for (let i = 0; i < fb.length; i++) {
      const d = fb[i] - lv[i];
      if (d === 0) continue;
      moved = true;
      lv[i] = Math.abs(d) < 0.03 ? fb[i] : lv[i] + d * (d > 0 ? on : off);
    }
    if (!moved) return;
    this.dirty = false;
    ctx.fillStyle = this.theme.bg;
    ctx.fillRect(0, 0, this.canvas.width, this.canvas.height);
    const gap = c >= 3 ? Math.max(1, Math.round(c * 0.13)) : 0, s = c - gap, sh = Math.round(c * 0.4);
    // тень от кристаллов на подложке
    ctx.fillStyle = `rgba(${this.theme.ink},.13)`;
    for (let i = 0; i < lv.length; i++) if (lv[i] > 0.5) ctx.fillRect((i % W) * c + sh, ((i / W) | 0) * c + sh, s, s);
    for (let q = 0; q <= 10; q++) {
      ctx.fillStyle = `rgba(${this.theme.ink},${q ? 0.035 + q * 0.088 : 0.035})`;
      for (let i = 0; i < lv.length; i++)
        if (Math.round(lv[i] * 10) === q) ctx.fillRect((i % W) * c, ((i / W) | 0) * c, s, s);
    }
  }
}
