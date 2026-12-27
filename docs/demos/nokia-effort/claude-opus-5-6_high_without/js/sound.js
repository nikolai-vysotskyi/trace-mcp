/* Одноголосый «пищащий» синтезатор, мелодии и анализатор для визуализатора.
   Запись ноты: [длительность][нота][#][октава][.], p — пауза. */
(function (root) {
  /* «Кладка» и «Мастерок» сочинены для этого телефона; остальные — классика в общественном достоянии. */
  const TUNES = [
    { name: 'Кладка', by: 'мелодия телефона', bpm: 152,
      src: '8d5 8f5 8a5 8d6 4c6 8a5 8f5 8g5 8a#5 8a5 8g5 4a5 4p 8d5 8f5 8a5 8d6 4e6 8d6 8a5 8c6 8a5 8g5 8e5 2d5' },
    { name: 'Мастерок', by: 'мелодия телефона', bpm: 126,
      src: '16g5 16b5 16d6 16g6 8p 8e6 16g5 16b5 16d6 16f#6 8p 8d6 16e5 16g5 16b5 16e6 8p 8c6 16d6 16c6 16b5 16a5 4g5 8p' },
    { name: 'К Элизе', by: 'Бетховен', bpm: 100,
      src: '16e6 16d#6 16e6 16d#6 16e6 16b5 16d6 16c6 8a5 16p 16c5 16e5 16a5 8b5 16p 16e5 16g#5 16b5 8c6 16p 16e5 16e6 16d#6 16e6 16d#6 16e6 16b5 16d6 16c6 8a5 16p 16c5 16e5 16a5 8b5 16p 16e5 16c6 16b5 4a5' },
    { name: 'Ода к радости', by: 'Бетховен', bpm: 168,
      src: '4e5 4e5 4f5 4g5 4g5 4f5 4e5 4d5 4c5 4c5 4d5 4e5 4e5. 8d5 2d5 4e5 4e5 4f5 4g5 4g5 4f5 4e5 4d5 4c5 4c5 4d5 4e5 4d5. 8c5 2c5' },
    { name: 'Менуэт соль', by: 'Петцольд', bpm: 144,
      src: '4d6 8g5 8a5 8b5 8c6 4d6 4g5 4g5 4e6 8c6 8d6 8e6 8f#6 4g6 4g5 4g5 4c6 8d6 8c6 8b5 8a5 4b5 8c6 8b5 8a5 8g5 4a5 8b5 8a5 8g5 8f#5 2g5.' },
    { name: 'Горный король', by: 'Григ', bpm: 138,
      src: '8a4 8b4 8c5 8d5 8e5 8c5 4e5 8d#5 8b4 4d#5 8d5 8a#4 4d5 8a4 8b4 8c5 8d5 8e5 8c5 8e5 8a5 8g5 8e5 8c5 8e5 2g5' },
  ];
  const STEP = { c: 0, 'c#': 1, d: 2, 'd#': 3, e: 4, f: 5, 'f#': 6, g: 7, 'g#': 8, a: 9, 'a#': 10, b: 11 };
  const RU = ['До', 'До#', 'Ре', 'Ре#', 'Ми', 'Фа', 'Фа#', 'Соль', 'Соль#', 'Ля', 'Ля#', 'Си'];

  function parse(tune) {
    let t = 0;
    const notes = [];
    for (const tok of tune.src.split(/\s+/)) {
      const m = /^(\d+)([a-g]#?|p)(\d)?(\.)?$/.exec(tok);
      if (!m) throw new Error('Плохая нота: ' + tok);
      const dur = ((60 / tune.bpm) * 4) / +m[1] * (m[4] ? 1.5 : 1);
      if (m[2] !== 'p') {
        const midi = 12 * (+m[3] + 1) + STEP[m[2]];
        notes.push({ t, dur, midi, freq: 440 * 2 ** ((midi - 69) / 12), label: RU[midi % 12] });
      }
      t += dur;
    }
    const midis = notes.map((n) => n.midi);
    return { ...tune, notes, total: t, lo: Math.min(...midis), hi: Math.max(...midis) };
  }

  const LOOKAHEAD = 0.08, LOOP_GAP = 0.6;
  const Sound = {
    tunes: TUNES.map(parse), ctx: null, an: null, vol: 3, muted: false, now: null,

    unlock() {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return;
      if (!this.ctx) {
        const c = (this.ctx = new AC());
        this.master = c.createGain();
        this.master.connect(c.destination);
        this.an = c.createAnalyser();
        this.an.fftSize = 2048;
        this.an.smoothingTimeConstant = 0.55;
        this.lp = c.createBiquadFilter();
        this.lp.type = 'lowpass'; this.lp.frequency.value = 4200;
        this.lp.connect(this.an); this.an.connect(this.master);
        this.level();
      }
      if (this.ctx.state !== 'running') this.ctx.resume().catch(() => {});
    },
    level() { if (this.master) this.master.gain.value = this.muted ? 0 : [0, 0.02, 0.05, 0.1, 0.18, 0.3][this.vol]; },
    beep(freq, dur = 0.05, delay = 0, type = 'square') {
      if (!this.ctx) return;
      const c = this.ctx, o = c.createOscillator(), g = c.createGain(), t = c.currentTime + delay;
      o.type = type; o.frequency.value = freq;
      g.gain.setValueAtTime(0, t);
      g.gain.linearRampToValueAtTime(0.7, t + 0.004);
      g.gain.setValueAtTime(0.7, t + dur - 0.01);
      g.gain.linearRampToValueAtTime(0, t + dur);
      o.connect(g); g.connect(this.master);
      o.start(t); o.stop(t + dur + 0.02);
    },
    play(tune) {
      this.stop();
      const p = (this.now = { tune, wall: performance.now() / 1000 + LOOKAHEAD, t0: 0, useWall: !this.ctx });
      if (!this.ctx) return;
      const c = this.ctx, o = c.createOscillator(), g = c.createGain();
      p.t0 = c.currentTime + LOOKAHEAD;
      o.type = 'square';
      g.gain.setValueAtTime(0, c.currentTime);
      for (const n of tune.notes) {
        const a = p.t0 + n.t, b = a + n.dur * 0.92;
        o.frequency.setValueAtTime(n.freq, a);
        g.gain.setValueAtTime(0, a);
        g.gain.linearRampToValueAtTime(1, a + 0.005);
        g.gain.setValueAtTime(1, b - 0.012);
        g.gain.linearRampToValueAtTime(0, b);
      }
      o.connect(g); g.connect(this.lp);
      o.start(p.t0); o.stop(p.t0 + tune.total + 0.05);
      p.osc = o; p.gain = g;
    },
    stop() {
      const p = this.now;
      this.now = null;
      if (p && p.osc) { try { p.osc.stop(); } catch (e) { /* уже остановлен */ } p.gain.disconnect(); }
    },
    /* Позиция в секундах. Если аудиочасы так и не пошли, считаем по системным. */
    pos() {
      const p = this.now;
      if (!p) return 0;
      const wall = performance.now() / 1000 - p.wall;
      if (p.useWall) return wall;
      const audio = this.ctx.currentTime - p.t0;
      if (audio <= -LOOKAHEAD && wall > 0.5) p.useWall = true;
      return audio;
    },
    /* Перезапускает мелодию по кругу, возвращает звучащую ноту или null */
    tick() {
      const p = this.now;
      if (!p) return null;
      let t = this.pos();
      if (t > p.tune.total + LOOP_GAP) { this.play(p.tune); t = 0; }
      return p.tune.notes.find((n) => t >= n.t && t < n.t + n.dur * 0.92) || null;
    },
  };
  root.Sound = Sound;
  root.parseTune = parse;
})(typeof window === 'undefined' ? globalThis : window);
