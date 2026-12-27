/*
 * audio.js — звуковой движок на Web Audio API.
 * Фирменная мелодия Nokia (фрагмент "Grande Valse" Ф. Тарреги)
 * планируется по часам AudioContext, чтобы визуализатор был точным.
 */

const AudioEngine = {
  ctx: null,
  master: null,
  enabled: true,

  // Частоты нот фирменной мелодии Nokia
  // E5 D5 F#4 G#4 C#5 B4 D4 E4 B4 A4 C#5 E4 A4
  NOKIA_TUNE: [
    { name: 'E5', freq: 659.25, dur: 0.15 },
    { name: 'D5', freq: 587.33, dur: 0.15 },
    { name: 'F#4', freq: 369.99, dur: 0.15 },
    { name: 'G#4', freq: 415.30, dur: 0.15 },
    { name: 'C#5', freq: 554.37, dur: 0.15 },
    { name: 'B4', freq: 493.88, dur: 0.15 },
    { name: 'D4', freq: 293.66, dur: 0.15 },
    { name: 'E4', freq: 329.63, dur: 0.15 },
    { name: 'B4', freq: 493.88, dur: 0.15 },
    { name: 'A4', freq: 440.00, dur: 0.15 },
    { name: 'C#5', freq: 554.37, dur: 0.15 },
    { name: 'E4', freq: 329.63, dur: 0.15 },
    { name: 'A4', freq: 440.00, dur: 0.55 },
  ],

  /** Ленивая инициализация контекста (требует жеста пользователя). */
  ensure() {
    if (!this.ctx) {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return false;
      this.ctx = new AC();
      this.master = this.ctx.createGain();
      this.master.gain.value = this.enabled ? 1 : 0;
      this.master.connect(this.ctx.destination);
    }
    if (this.ctx.state === 'suspended') this.ctx.resume();
    return true;
  },

  setEnabled(on) {
    this.enabled = on;
    if (this.master) {
      this.master.gain.setTargetAtTime(on ? 1 : 0, this.ctx.currentTime, 0.01);
    }
  },

  /** Один тон с огибающей. start — смещение в секундах от текущего момента. */
  tone(freq, start, dur, type = 'square', vol = 0.14) {
    if (!this.ensure()) return null;
    const t = this.ctx.currentTime + start;
    const osc = this.ctx.createOscillator();
    const gain = this.ctx.createGain();
    osc.type = type;
    osc.frequency.setValueAtTime(freq, t);
    gain.gain.setValueAtTime(0.0001, t);
    gain.gain.linearRampToValueAtTime(vol, t + 0.012);
    gain.gain.setValueAtTime(vol, Math.max(t + 0.012, t + dur - 0.04));
    gain.gain.linearRampToValueAtTime(0.0001, t + dur);
    osc.connect(gain);
    gain.connect(this.master);
    osc.start(t);
    osc.stop(t + dur + 0.03);
    osc._gain = gain;
    return osc;
  },

  /** Короткий "клик" нажатия клавиши. */
  keyBeep() {
    this.tone(1046.5, 0, 0.035, 'triangle', 0.06);
  },

  /** Звук выбора/подтверждения. */
  select() {
    this.tone(880, 0, 0.06, 'square', 0.08);
    this.tone(1318.5, 0.06, 0.08, 'square', 0.08);
  },

  /** Звук "назад"/отмены. */
  back() {
    this.tone(660, 0, 0.06, 'square', 0.07);
    this.tone(440, 0.06, 0.09, 'square', 0.07);
  },

  /** Еда съедена змейкой — восходящий "блип". */
  snakeEat() {
    this.tone(784, 0, 0.05, 'square', 0.1);
    this.tone(1174.7, 0.05, 0.07, 'square', 0.1);
  },

  /** Проигрыш — нисходящая гамма. */
  snakeDie() {
    const notes = [523.25, 440, 349.23, 293.66, 220];
    notes.forEach((f, i) => this.tone(f, i * 0.09, 0.1, 'square', 0.1));
  },

  /** Загрузочный перезвон. */
  bootChime() {
    const notes = [523.25, 659.25, 783.99, 1046.5];
    notes.forEach((f, i) => this.tone(f, i * 0.11, 0.14, 'triangle', 0.12));
  },

  /** Отправка сообщения. */
  sent() {
    this.tone(987.77, 0, 0.07, 'square', 0.09);
    this.tone(1318.5, 0.07, 0.12, 'square', 0.09);
  },

  /**
   * Играет мелодию Nokia и возвращает объект-плеер для синхронизации
   * визуализатора: { start, notes:[{freq,time,dur,name}], total, stop() }.
   */
  playNokiaTune() {
    if (!this.ensure()) return null;
    const t0 = this.ctx.currentTime + 0.05;
    let acc = 0;
    const nodes = [];
    const notes = this.NOKIA_TUNE.map((n) => {
      const note = { name: n.name, freq: n.freq, time: acc, dur: n.dur };
      const osc = this.tone(n.freq, acc, n.dur * 0.92, 'square', 0.13);
      if (osc) nodes.push(osc);
      acc += n.dur;
      return note;
    });
    const total = acc;
    return {
      start: t0,
      notes,
      total,
      stopped: false,
      stop() {
        this.stopped = true;
        nodes.forEach((osc) => {
          try { osc.stop(); } catch (e) { /* уже остановлен */ }
        });
      },
    };
  },
};