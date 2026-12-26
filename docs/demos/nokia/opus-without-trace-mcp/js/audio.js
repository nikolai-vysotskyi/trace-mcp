// Однотональный «пищалка»-синтезатор и мелодии (все — общественное достояние либо написаны для «Сойки»).
const TUNES = [
  { name: 'Большой вальс', by: 'Ф. Таррега, 1902', bpm: 190,
    n: '8e6 8d6 4f#5 4g#5 8c#6 8b5 4d5 4e5 8b5 8a5 4c#5 4e5 2a5 4p' },
  { name: 'К Элизе', by: 'Л. Бетховен', bpm: 76,
    n: '16e6 16d#6 16e6 16d#6 16e6 16b5 16d6 16c6 8a5 16p 16c5 16e5 16a5 8b5 16p 16e5 16g#5 16b5 8c6 16p 16e5 16e6 16d#6 16e6 16d#6 16e6 16b5 16d6 16c6 8a5 16p 16c5 16e5 16a5 8b5 16p 16e5 16c6 16b5 4a5' },
  { name: 'Турецкий марш', by: 'В. А. Моцарт', bpm: 126,
    n: '16b5 16a5 16g#5 16a5 8c6 8p 16d6 16c6 16b5 16c6 8e6 8p 16f6 16e6 16d#6 16e6 16b6 16a6 16g#6 16a6 16b6 16a6 16g#6 16a6 4c7 8a6 8c7 8b6 8a6 8g6 8a6 8b6 8a6 8g6 8a6 8b6 8a6 8g6 8f#6 4e6' },
  { name: 'Ода к радости', by: 'Л. Бетховен', bpm: 150,
    n: '4e5 4e5 4f5 4g5 4g5 4f5 4e5 4d5 4c5 4c5 4d5 4e5 4e5 8p 8d5 2d5 4e5 4e5 4f5 4g5 4g5 4f5 4e5 4d5 4c5 4c5 4d5 4e5 4d5 8p 8c5 2c5' },
  { name: 'Сойка', by: 'Мелодия С-12', bpm: 168,
    n: '16f#6 16a6 8f#6 16p 16c#6 8d6 8f#6 8b5 8p 16f#6 16a6 8b6 8a6 8f#6 4e6 16d6 16e6 8d6 8b5 8a5 8c#6 4d6 4p' },
];
const NOTE_IX = { c: 0, 'c#': 1, d: 2, 'd#': 3, e: 4, f: 5, 'f#': 6, g: 7, 'g#': 8, a: 9, 'a#': 10, b: 11 };
const NOTE_RU = ['До', 'До#', 'Ре', 'Ре#', 'Ми', 'Фа', 'Фа#', 'Соль', 'Соль#', 'Ля', 'Ля#', 'Си'];
for (const t of TUNES) {
  let at = 0;
  t.notes = [];
  for (const tok of t.n.split(' ')) {
    const [, len, nm, oct] = tok.match(/^(\d+)([a-g]#?|p)(\d)?$/);
    const d = (4 / +len) * 60 / t.bpm;
    if (nm !== 'p') t.notes.push({ t: at, d, pc: NOTE_IX[nm], midi: 12 * (+oct + 1) + NOTE_IX[nm] });
    at += d;
  }
  t.len = at;
  t.lo = Math.min(...t.notes.map(n => n.midi));
  t.hi = Math.max(...t.notes.map(n => n.midi));
}
const hz = m => 440 * 2 ** ((m - 69) / 12);

const Sound = {
  ctx: null, vol: 3, cur: null,
  init() { // вызывать из обработчика жеста
    if (!this.ctx) {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return;
      try { this.ctx = new AC(); } catch { return; }
      const c = this.ctx;
      this.master = c.createGain();
      const hp = c.createBiquadFilter(); hp.type = 'highpass'; hp.frequency.value = 350;
      const lp = c.createBiquadFilter(); lp.type = 'lowpass'; lp.frequency.value = 6500;
      this.an = c.createAnalyser(); this.an.fftSize = 2048; this.an.smoothingTimeConstant = 0.55;
      this.an.minDecibels = -80; this.an.maxDecibels = -8;
      this.bus = c.createGain(); // анализатор стоит до громкости: экран живёт и в тихом режиме
      this.bus.connect(hp).connect(lp).connect(this.an);
      this.an.connect(this.master).connect(c.destination);
      this.setVol(this.vol);
    }
    if (this.ctx.state !== 'running') this.ctx.resume().catch(() => {});
  },
  setVol(v) { this.vol = v; if (this.ctx) this.master.gain.value = [0, .025, .06, .12, .2, .32][v]; },
  now() { return this.ctx ? this.ctx.currentTime : performance.now() / 1000; },
  voice(list, start) { // list: [{f, t, d}]
    if (!this.ctx) return null;
    const o = this.ctx.createOscillator(), g = this.ctx.createGain();
    o.type = 'square'; g.gain.value = 0;
    for (const n of list) {
      const a = start + n.t, b = a + n.d * 0.88;
      o.frequency.setValueAtTime(n.f, a);
      g.gain.setValueAtTime(0, a);
      g.gain.linearRampToValueAtTime(0.8, a + 0.004);
      g.gain.setValueAtTime(0.8, Math.max(a + 0.005, b - 0.006));
      g.gain.linearRampToValueAtTime(0, b);
    }
    o.connect(g).connect(this.bus);
    o.start(start);
    const z = list[list.length - 1]; o.stop(start + z.t + z.d + 0.05);
    return { stop: () => { try { o.stop(); } catch {} g.disconnect(); } };
  },
  beep(f, d = 0.05, t = 0) { return this.voice([{ f, t: 0, d }], this.now() + t); },
  click() { if (!this.cur) this.beep(1760, 0.035); },
  sms() { this.voice([[1568, 0], [1568, .16], [2093, .32], [2093, .62], [1568, .78]].map(([f, t]) => ({ f, t, d: .12 })), this.now() + .05); },
  play(tune, from = 0) {
    this.stop();
    const start = this.now() + 0.08 - from;
    const list = tune.notes.filter(n => n.t >= from - 0.001).map(n => ({ f: hz(n.midi), t: n.t, d: n.d }));
    this.cur = { tune, start, voice: list.length ? this.voice(list, start) : null };
  },
  stop() { if (this.cur) { this.cur.voice?.stop(); this.cur = null; } },
  pos() { return this.cur ? this.now() - this.cur.start : 0; },
  note() { // звучащая сейчас нота
    if (!this.cur) return null;
    const p = this.pos();
    return this.cur.tune.notes.find(n => p >= n.t && p < n.t + n.d * 0.9) || null;
  },
};
