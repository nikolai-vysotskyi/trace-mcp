export const NOTE_FREQUENCIES = {
  A4: 440.0,
  B4: 493.88,
  C5: 523.25,
  D5: 587.33,
  E5: 659.25,
  F5: 698.46,
  G5: 783.99,
  'G#4': 415.3,
  'D#5': 622.25,
  'F#5': 739.99,
};

/**
 * Классический рингтон Nokia и простой запасной сигнал.
 * notes: [нота, длительность в долях такта]
 */
export const RINGTONES = {
  classic: {
    title: 'Nokia Tune',
    bpm: 180,
    notes: [
      ['E5', 8],
      ['D#5', 8],
      ['F#5', 4],
      ['G#4', 4],
      ['D5', 8],
      ['E5', 8],
      ['C5', 4],
      ['D5', 4],
      ['B4', 8],
      ['D5', 8],
      ['A4', 8],
      ['A4', 4],
    ],
  },
  beep: {
    title: 'Simple Beep',
    bpm: 120,
    notes: [
      ['A4', 4],
      ['A4', 4],
      ['A4', 4],
      ['A4', 8],
    ],
  },
};

function createWebAudioContext() {
  const Ctor = globalThis.AudioContext || globalThis.webkitAudioContext;
  return Ctor ? new Ctor() : null;
}

/**
 * Проигрывает рингтон через WebAudio и сообщает визуализатору индекс/ноту.
 * createContext можно подменить в тестах или окружении без WebAudio.
 */
export class RingtonePlayer {
  constructor({ createContext = createWebAudioContext, onStep = () => {}, onEnd = () => {} } = {}) {
    this.createContext = createContext;
    this.onStep = onStep;
    this.onEnd = onEnd;
    this.context = null;
    this.timer = null;
    this.playing = false;
    this.current = null;
  }

  getRingtones() {
    return Object.entries(RINGTONES).map(([id, ringtone]) => ({ id, ...ringtone }));
  }

  play(name = 'classic') {
    this.stop();
    const ringtone = RINGTONES[name] || RINGTONES.classic;
    const beatMs = 60000 / ringtone.bpm / 2;
    let index = 0;
    this.playing = true;
    this.current = { name: RINGTONES[name] ? name : 'classic', title: ringtone.title, index: 0 };
    this.context = this.createContext();

    const playNext = () => {
      if (!this.playing || index >= ringtone.notes.length) {
        this.#finish();
        return;
      }
      const [note, beats] = ringtone.notes[index];
      const frequency = NOTE_FREQUENCIES[note] ?? 440;
      const durationMs = Math.max(120, beats * beatMs);
      this.current.index = index;
      this.onStep({
        index,
        note,
        frequency,
        durationMs,
        total: ringtone.notes.length,
        ringtone: this.current,
      });
      this.#tone(frequency, durationMs * 0.85);
      index += 1;
      this.timer = setTimeout(playNext, durationMs);
    };

    playNext();
  }

  stop() {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.playing) {
      this.playing = false;
      this.#closeContext();
      this.onEnd();
    }
  }

  #tone(frequency, durationMs) {
    if (!this.context) return;
    const now = this.context.currentTime;
    const oscillator = this.context.createOscillator();
    const gain = this.context.createGain();
    oscillator.type = 'square';
    oscillator.frequency.value = frequency;
    gain.gain.setValueAtTime(0.001, now);
    gain.gain.exponentialRampToValueAtTime(0.18, now + 0.02);
    gain.gain.exponentialRampToValueAtTime(0.001, now + durationMs / 1000);
    oscillator.connect(gain);
    gain.connect(this.context.destination);
    oscillator.start(now);
    oscillator.stop(now + durationMs / 1000 + 0.02);
  }

  #finish() {
    this.playing = false;
    this.timer = null;
    this.#closeContext();
    this.onEnd();
  }

  #closeContext() {
    if (!this.context) return;
    const context = this.context;
    this.context = null;
    if (typeof context.close === 'function') {
      context.close().catch(() => {});
    }
  }
}

export function describeRingtone(name) {
  const ringtone = RINGTONES[name] || RINGTONES.classic;
  return `${ringtone.title}: ${ringtone.notes.length} нот, ${ringtone.bpm} BPM`;
}
