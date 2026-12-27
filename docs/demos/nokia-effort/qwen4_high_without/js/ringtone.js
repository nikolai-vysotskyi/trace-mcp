/*
 * ringtone.js — визуализатор фирменной мелодии Nokia (Grande Valse).
 * Столбцы = ноты мелодии; высота зависит от частоты, активная нота "прыгает".
 */

class RingtoneApp {
  constructor() {
    this.state = 'idle'; // idle | playing
    this.player = null;
    this.time = 0;
    this.gap = 0.35; // пауза перед повтором (сек)
  }

  enter() {
    this.state = 'idle';
    this.player = null;
  }

  exit() {
    this.stopPlayback();
  }

  startPlayback() {
    this.stopPlayback();
    this.player = AudioEngine.playNokiaTune();
    if (this.player) this.state = 'playing';
  }

  stopPlayback() {
    if (this.player) { this.player.stop(); this.player = null; }
    this.state = 'idle';
  }

  onKey(key) {
    if (this.state === 'idle') {
      if (key === 'ok' || key === 'softL') { AudioEngine.ensure(); this.startPlayback(); AudioEngine.select(); }
      else if (key === 'softR') { AudioEngine.back(); return 'exit'; }
      return;
    }
    if (this.state === 'playing') {
      if (key === 'ok') { this.startPlayback(); } // перезапуск
      else if (key === 'softR') { AudioEngine.back(); return 'exit'; }
      return;
    }
  }

  update(dt) {
    this.time += dt / 1000;
    if (this.state === 'playing' && this.player) {
      const elapsed = this.elapsed();
      if (elapsed > this.player.total + this.gap) {
        // зацикливаем мелодию
        this.startPlayback();
      }
    }
  }

  elapsed() {
    if (!this.player || !AudioEngine.ctx) return 0;
    return AudioEngine.ctx.currentTime - this.player.start;
  }

  activeNoteIndex() {
    if (!this.player) return -1;
    const e = this.elapsed();
    const notes = this.player.notes;
    for (let i = 0; i < notes.length; i++) {
      if (e >= notes[i].time && e < notes[i].time + notes[i].dur) return i;
    }
    return -1;
  }

  freqToH(freq) {
    const minF = 293.66, maxF = 659.25;
    const t = Math.max(0, Math.min(1, (freq - minF) / (maxF - minF)));
    return Math.round(6 + t * 20); // 6..26 px
  }

  render(ctx) {
    ctx.fillStyle = LCD_BG;
    ctx.fillRect(0, 0, LCD_W, LCD_H);

    if (this.state === 'idle') this.renderIdle(ctx);
    else this.renderPlaying(ctx);

    this.renderSoftKeys(ctx);
  }

  renderSoftKeys(ctx) {
    ctx.fillStyle = LCD_FG;
    ctx.fillRect(0, 40, LCD_W, 1);
    const left = this.state === 'idle' ? 'Play' : 'Restart';
    const right = 'Back';
    drawText(ctx, left, 1, 41);
    drawText(ctx, right, LCD_W - measureText(right) - 1, 41);
  }

  renderIdle(ctx) {
    drawTextCentered(ctx, 'Nokia Tune', 6);
    // иконка musical note
    this.drawMusicNote(ctx, Math.floor(LCD_W / 2) - 3, 18);
    drawTextCentered(ctx, 'OK: play', 32);
  }

  drawMusicNote(ctx, x, y) {
    // восьмая нота: головка + ножка + флажок
    const bob = Math.floor(this.time * 2) % 2; // лёгкое покачивание
    ctx.fillRect(x, y + 6 + bob, 3, 2);      // головка
    ctx.fillRect(x + 2, y + bob, 1, 7);      // ножка
    ctx.fillRect(x + 3, y + bob, 2, 1);      // флажок
    ctx.fillRect(x + 4, y + 1 + bob, 1, 2);
  }

  renderPlaying(ctx) {
    const e = this.elapsed();
    const activeIdx = this.activeNoteIndex();

    // название активной ноты сверху
    if (activeIdx >= 0) {
      const name = this.player.notes[activeIdx].name;
      drawTextCentered(ctx, name, 0);
    } else {
      drawTextCentered(ctx, 'Nokia Tune', 0);
    }

    // визуализатор: 13 столбцов
    const notes = this.player.notes;
    const barW = 5, gapPx = 1;
    const totalW = notes.length * (barW + gapPx) - gapPx; // 78
    const startX = Math.floor((LCD_W - totalW) / 2);      // 3
    const baseline = 38;

    // линия основания
    ctx.fillRect(startX - 1, baseline, totalW + 2, 1);

    for (let i = 0; i < notes.length; i++) {
      const n = notes[i];
      const x = startX + i * (barW + gapPx);
      let h;
      if (e >= n.time + n.dur) {
        // уже прозвучала — сплошной столбец по высоте частоты
        h = this.freqToH(n.freq);
      } else if (i === activeIdx) {
        // активная — прыгает
        const base = this.freqToH(n.freq);
        const bounce = Math.round(3 + 3 * Math.abs(Math.sin(this.time * 12 + i)));
        h = Math.min(26, base + bounce);
      } else {
        // ещё не звучит — короткий "пенёк"
        h = 3;
      }
      ctx.fillRect(x, baseline - h, barW, h);
    }
  }
}