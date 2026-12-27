/* Набор текста кнопками и подсчёт длины SMS. */
(function (root) {
  const RU = { 1: '.,!?-:;()"\'@/', 2: 'абвг', 3: 'дежзё', 4: 'ийкл', 5: 'мноп', 6: 'рсту', 7: 'фхцч', 8: 'шщъы', 9: 'ьэюя', 0: ' ', '*': '☺☹♥♪*+=%№' };
  const EN = { ...RU, 2: 'abc', 3: 'def', 4: 'ghi', 5: 'jkl', 6: 'mno', 7: 'pqrs', 8: 'tuv', 9: 'wxyz' };
  const MODES = [
    { name: 'Абв', map: RU, auto: true }, { name: 'абв', map: RU }, { name: 'АБВ', map: RU, up: true },
    { name: 'Abc', map: EN, auto: true }, { name: '123' },
  ];
  const TAP = 900; // мс, в течение которых повторное нажатие меняет букву
  const MAX_PARTS = 3;

  /* Латиница уходит по 160 знаков (153 в составном), всё остальное — по 70 (67) */
  function measure(text) {
    const gsm = /^[\x20-\x7e]*$/.test(text), n = text.length;
    const one = gsm ? 160 : 70, many = gsm ? 153 : 67;
    const parts = n <= one ? 1 : Math.ceil(n / many);
    return { parts, left: (parts === 1 ? one : parts * many) - n };
  }

  class Editor {
    constructor(text = '') { this.text = text; this.cur = text.length; this.mode = 0; this.tap = null; }
    get modeName() { return MODES[this.mode].name; }
    nextMode() { this.tap = null; this.mode = (this.mode + 1) % MODES.length; }
    put(ch, replace = false) {
      const from = replace ? this.cur - 1 : this.cur;
      const next = this.text.slice(0, from) + ch + this.text.slice(this.cur);
      if (measure(next).parts > MAX_PARTS) return false;
      this.text = next; this.cur = from + ch.length;
      return true;
    }
    press(k, now) {
      const m = MODES[this.mode];
      if (!m.map) { this.tap = null; return this.put(k); }
      const set = m.map[k];
      const same = this.tap && this.tap.k === k && now - this.tap.at < TAP && set.length > 1;
      const i = same ? (this.tap.i + 1) % set.length : 0;
      const before = this.text.slice(0, same ? this.cur - 1 : this.cur).trimEnd();
      const upper = m.up || (m.auto && (before === '' || /[.!?]$/.test(before) && /\s$/.test(this.text.slice(0, same ? this.cur - 1 : this.cur))));
      const ok = this.put(upper ? set[i].toUpperCase() : set[i], same);
      this.tap = ok && set.length > 1 ? { k, i, at: now } : null;
      return ok;
    }
    /* Удержание: вместо буквы — сама цифра */
    hold(k) { if (this.tap && this.tap.k === k) { this.put(k, true); this.tap = null; } else if (k === '0') this.put('0', this.text[this.cur - 1] === ' '); }
    type(ch) { this.tap = null; return this.put(ch); }
    erase() { this.tap = null; if (!this.cur) return; this.text = this.text.slice(0, this.cur - 1) + this.text.slice(this.cur); this.cur--; }
    move(d) { this.tap = null; this.cur = Math.max(0, Math.min(this.text.length, this.cur + d)); }
    settle(now) { if (this.tap && now - this.tap.at >= TAP) this.tap = null; }
  }

  const CONTACTS = [
    { name: 'Мама', num: '1001', replies: ['Шапку не забудь! Позвони вечером.', 'Прочитала. Суп в холодильнике ♥', 'Хорошо. Только не поздно!'] },
    { name: 'Прораб', num: '2002', replies: ['Принято. Кирпич завезли, раствор стынет.', 'Понял. Завтра в семь, без опозданий.', 'Добро. Каску не забудь.'] },
    { name: 'Катя', num: '3003', replies: ['Ха ☺ А какой у тебя рекорд в Полозе?', 'Давай! Я уже выхожу.', 'Ого. Расскажешь при встрече?'] },
    { name: 'Сосед', num: '4004', replies: ['Это ты мелодии гоняешь? Сделай погромче.', 'Дрель верну в воскресенье. Честно.', 'Ок'] },
  ];
  Object.assign(root, { Editor, measure, CONTACTS });
})(typeof window === 'undefined' ? globalThis : window);
