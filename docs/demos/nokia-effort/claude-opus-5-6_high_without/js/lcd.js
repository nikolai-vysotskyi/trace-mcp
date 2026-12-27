/* Экран 84×48: кадровый буфер с примитивами рисования и вывод на canvas
   с медленным откликом пикселей, тенью и подсветкой. */
(function (root) {
  const W = 84, H = 48, M = 2; // M — пустые поля стекла вокруг матрицы, в пикселях

  class Frame {
    constructor() { this.b = new Uint8Array(W * H); }
    clear() { this.b.fill(0); }
    px(x, y, v = 1) { if (x >= 0 && y >= 0 && x < W && y < H) this.b[y * W + x] = v; }
    fill(x, y, w, h, v = 1) { for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) this.px(x + i, y + j, v); }
    rect(x, y, w, h) { this.fill(x, y, w, 1); this.fill(x, y + h - 1, w, 1); this.fill(x, y, 1, h); this.fill(x + w - 1, y, 1, h); }
    dots(y, x0 = 0, x1 = W) { for (let x = x0; x < x1; x += 2) this.px(x, y); }
    invert(x, y, w, h) {
      for (let j = Math.max(0, y); j < Math.min(H, y + h); j++)
        for (let i = Math.max(0, x); i < Math.min(W, x + w); i++) this.b[j * W + i] ^= 1;
    }
    bitmap(rows, x, y, v = 1) {
      rows.forEach((r, j) => { for (let i = 0; i < r.length; i++) if (r[i] === '#') this.px(x + i, y + j, v); });
    }
    text(s, x, y, v = 1) {
      for (const c of String(s)) {
        const g = Font.glyphs[c] || Font.glyphs['?'];
        this.bitmap(g.rows, x, y, v);
        x += g.w + 1;
      }
      return x;
    }
    center(s, y, v = 1) { this.text(s, Math.round((W - width(s)) / 2), y, v); }
    right(s, x, y, v = 1) { this.text(s, x - width(s), y, v); }
    /* Крупный текст: удвоение со сглаживанием углов (EPX), цифры — в ячейках равной ширины */
    big(s, x, y) {
      for (const c of String(s)) {
        const g = Font.glyphs[c], cell = c >= '0' && c <= '9' ? 4 : g.w, off = cell - g.w;
        const at = (i, j) => (g.rows[j] || '')[i] === '#';
        g.rows.forEach((r, j) => {
          for (let i = 0; i < g.w; i++) {
            const p = at(i, j), a = at(i, j - 1), b = at(i + 1, j), l = at(i - 1, j), d = at(i, j + 1);
            const q = [p, p, p, p];
            if (l === a && l !== d && a !== b) q[0] = a;
            if (a === b && a !== l && b !== d) q[1] = b;
            if (d === l && d !== b && l !== a) q[2] = l;
            if (b === d && b !== a && d !== l) q[3] = d;
            q.forEach((on, k) => on && this.px(x + (off + i) * 2 + (k & 1), y + j * 2 + (k >> 1)));
          }
        });
        x += cell * 2 + 2;
      }
      return x;
    }
  }

  function width(s) {
    let w = 0;
    for (const c of String(s)) w += (Font.glyphs[c] || Font.glyphs['?']).w + 1;
    return Math.max(0, w - 1);
  }

  /* Обрезает строку под ширину, добавляя многоточие */
  function clip(s, max) {
    if (width(s) <= max) return s;
    while (s && width(s + '…') > max) s = s.slice(0, -1);
    return s + '…';
  }

  /* Перенос по словам. Возвращает [{from,to}] — полуинтервалы исходной строки, покрывающие её целиком. */
  function wrap(s, max) {
    const lines = [];
    let from = 0;
    while (from < s.length) {
      let to = from, w = 0, lastSpace = -1;
      while (to < s.length) {
        if (s[to] === '\n') { lastSpace = -1; to++; break; }
        const cw = (Font.glyphs[s[to]] || Font.glyphs['?']).w + 1;
        if (s[to] !== ' ' && w + cw - 1 > max) { if (lastSpace >= from) to = lastSpace + 1; break; }
        if (s[to] === ' ') lastSpace = to;
        w += cw;
        to++;
      }
      if (to === from) to++;
      lines.push({ from, to });
      from = to;
    }
    if (!lines.length || s[s.length - 1] === '\n') lines.push({ from: s.length, to: s.length });
    return lines;
  }

  class Panel {
    constructor(canvas) {
      this.c = canvas;
      this.g = canvas.getContext('2d');
      this.lvl = new Float32Array(W * H);
      this.light = 0; this.lightTo = 1; this.dirty = true;
    }
    resize(cssWidth) {
      const dpr = window.devicePixelRatio || 1;
      const fit = (cssWidth * dpr) / (W + M * 2), whole = Math.max(2, Math.floor(fit));
      /* Целый масштаб даёт чёткие точки; если из-за него экран заметно меньше рамки,
         рисуем с запасом и даём браузеру сгладить до полной ширины. */
      const exact = whole / fit > 0.94;
      this.s = exact ? whole : Math.ceil(fit) * 2;
      const css = exact ? (whole * (W + M * 2)) / dpr : cssWidth;
      this.c.width = (W + M * 2) * this.s; this.c.height = (H + M * 2) * this.s;
      this.c.style.width = css + 'px';
      this.c.style.height = (css * (H + M * 2)) / (W + M * 2) + 'px';
      this.dirty = true;
    }
    render(frame, dt) {
      const k = 1 - Math.exp(-dt / 22);
      for (let i = 0; i < this.lvl.length; i++) {
        const d = frame.b[i] - this.lvl[i];
        if (d === 0) continue;
        this.lvl[i] = Math.abs(d) < 0.02 ? frame.b[i] : this.lvl[i] + d * k;
        this.dirty = true;
      }
      const ld = this.lightTo - this.light;
      if (ld) { this.light = Math.abs(ld) < 0.01 ? this.lightTo : this.light + ld * (1 - Math.exp(-dt / 120)); this.dirty = true; }
      if (!this.dirty) return;
      this.dirty = false;
      const { g, s, lvl } = this, mix = (a, b) => Math.round(a + (b - a) * this.light);
      const sky = g.createLinearGradient(0, 0, this.c.width, this.c.height);
      sky.addColorStop(0, `rgb(${mix(142, 176)},${mix(156, 240)},${mix(146, 219)})`);
      sky.addColorStop(1, `rgb(${mix(122, 132)},${mix(137, 216)},${mix(128, 194)})`);
      g.setTransform(1, 0, 0, 1, 0, 0);
      g.globalAlpha = 1;
      g.fillStyle = sky;
      g.fillRect(0, 0, this.c.width, this.c.height);
      g.translate(M * s, M * s);
      g.fillStyle = '#0d2520';
      const off = Math.max(1, Math.round(s * 0.4)), gap = s >= 9 ? 2 : 1, d = s - gap;
      for (let pass = 0; pass < 2; pass++) {
        for (let y = 0, i = 0; y < H; y++) for (let x = 0; x < W; x++, i++) {
          const a = lvl[i];
          if (pass === 0) {
            if (a > 0.05) { g.globalAlpha = a * 0.17; g.fillRect(x * s + off, y * s + off, s, s); }
          } else {
            if (a > 0.05) { g.globalAlpha = a * 0.55; g.fillRect(x * s, y * s, s, s); }
            g.globalAlpha = 0.028 + a * 0.86;
            g.fillRect(x * s, y * s, d, d);
          }
        }
      }
    }
  }
  root.LCD = { W, H, Frame, Panel, width, clip, wrap };
})(typeof window === 'undefined' ? globalThis : window);
