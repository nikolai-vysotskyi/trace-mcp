'use strict';

const lcd = document.querySelector('#lcd');
const output = lcd.getContext('2d', { alpha: false });
const mask = document.createElement('canvas');
const W = mask.width = lcd.width;
const H = mask.height = lcd.height;
const ink = mask.getContext('2d', { willReadFrequently: true });
const pixels = output.createImageData(W, H);
const paper = [186, 201, 134];
const pigment = [32, 49, 35];
const announcements = document.querySelector('#announcements');
const powerButton = document.querySelector('[data-key="power"]');
const menu = ['Змейка', 'SMS', 'Рингтон'];
const pages = ['snake', 'sms', 'ring'];
const smsMenu = ['Продолжить', 'Сохранить', 'Очистить', 'В меню'];
const maxSms = 160;
const letters = {
  '1': '.,!?1', '2': 'абвг2', '3': 'деёжз3', '4': 'ийкл4', '5': 'мноп5',
  '6': 'рсту6', '7': 'фхцч7', '8': 'шщъы8', '9': 'ьэюя9', '0': ' 0', '*': '+-:;()@*'
};
const directions = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };
const keypadDirections = { '2': 'up', '4': 'left', '6': 'right', '8': 'down' };
const cols = 26;
const rows = 13;

let powered = true;
let page = 'menu';
let menuIndex = 0;
let smsIndex = 0;
let dialog = null;
let draft = load('draft').slice(0, maxSms);
let caret = draft.length;
let capitals = true;
let pending = null;
let record = Number(load('record')) || 0;
let game = newGame();

// An original monophonic pattern. The same timings drive the display and the oscillator.
let noteTime = 0;
const notes = [
  [67, .19], [74, .26], [71, .16], [76, .35], [null, .14],
  [69, .18], [72, .18], [76, .24], [74, .32], [null, .18],
  [67, .18], [74, .26], [71, .16], [79, .34], [null, .14],
  [76, .19], [71, .19], [74, .27], [67, .54]
].map(([pitch, length]) => {
  const start = noteTime;
  noteTime += length;
  return { pitch, start, length };
});
const ring = { mode: 'idle', offset: 0, start: 0, version: 0, muted: false };
let audioContext;
let voices = [];

function load(key) {
  try { return memoryStore.getItem(`nokia3310.${key}`) || ''; }
  catch { return ''; }
}

function store(key, value) {
  try { memoryStore.setItem(`nokia3310.${key}`, value); return true; }
  catch { return false; }
}

function announce(text) {
  if (announcements.textContent !== text) announcements.textContent = text;
}

function rect(x, y, width, height) {
  ink.fillRect(x, y, width, height);
}

function label(text, x, y, { size = 12, align = 'left', reverse = false } = {}) {
  ink.font = `bold ${size}px Arial, sans-serif`;
  ink.textAlign = align;
  if (reverse) ink.globalCompositeOperation = 'destination-out';
  ink.fillText(text, x, y);
  ink.globalCompositeOperation = 'source-over';
}

function outline(x, y, width, height) {
  rect(x, y, width, 1);
  rect(x, y + height - 1, width, 1);
  rect(x, y + 1, 1, height - 2);
  rect(x + width - 1, y + 1, 1, height - 2);
}

function footer(left, right = '') {
  rect(4, 95, 160, 1);
  label(left, 5, 108, { size: 11 });
  label(right, 163, 108, { size: 11, align: 'right' });
}

function choices(items, value, firstY, spacing) {
  items.forEach((item, index) => {
    const y = firstY + index * spacing;
    const selected = index === value;
    if (selected) rect(4, y, 160, spacing - 2);
    label(item, 11, y + 12, { reverse: selected });
    if (selected) {
      ink.clearRect(150, y + 4, 2, 7);
      ink.clearRect(152, y + 5, 2, 5);
      ink.clearRect(154, y + 6, 2, 3);
    }
  });
}

function drawMenu() {
  for (let i = 0; i < 4; i++) rect(5 + i * 4, 13 - i * 2, 3, 2 + i * 2);
  outline(148, 6, 13, 9);
  rect(161, 8, 2, 5);
  rect(150, 8, 9, 5);
  label('Меню', 84, 14, { align: 'center', size: 13 });
  choices(menu, menuIndex, 22, 22);
  footer('Выбрать', `${menuIndex + 1} / ${menu.length}`);
  return `Меню. Выбрано: ${menu[menuIndex]}.`;
}

function newGame() {
  return {
    body: [[8, 6], [7, 6], [6, 6], [5, 6]], food: [16, 6], direction: [1, 0],
    turns: [], score: 0, mode: 'ready', next: 0
  };
}

function setGameMode(mode) {
  game.mode = mode;
  game.next = performance.now() + 175;
  const messages = {
    running: 'Змейка в движении.', paused: 'Змейка на паузе.',
    over: `Игра окончена. Счёт ${game.score}. Рекорд ${record}.`,
    won: `Поле заполнено. Счёт ${game.score}.`
  };
  if (messages[mode]) announce(messages[mode]);
}

function steer(key) {
  if (game.mode !== 'running' || game.turns.length >= 2) return;
  const next = directions[key];
  const previous = game.turns.at(-1) || game.direction;
  if (next[0] * previous[0] + next[1] * previous[1] === 0) game.turns.push(next);
}

function stepGame(time) {
  game.direction = game.turns.shift() || game.direction;
  const [x, y] = game.body[0].map((value, axis) => value + game.direction[axis]);
  const eating = x === game.food[0] && y === game.food[1];
  const body = eating ? game.body : game.body.slice(0, -1);
  if (x < 0 || y < 0 || x >= cols || y >= rows || body.some(([bx, by]) => bx === x && by === y)) {
    setGameMode('over');
    return;
  }
  game.body.unshift([x, y]);
  if (eating) {
    game.score++;
    if (game.score > record) {
      record = game.score;
      store('record', String(record));
    }
    const occupied = new Set(game.body.map(([bx, by]) => by * cols + bx));
    const free = Array.from({ length: cols * rows }, (_, index) => index).filter(index => !occupied.has(index));
    if (!free.length) {
      game.food = null;
      setGameMode('won');
      return;
    }
    const position = free[Math.floor(Math.random() * free.length)];
    game.food = [position % cols, Math.floor(position / cols)];
    announce(`Счёт ${game.score}. Рекорд ${record}.`);
  } else {
    game.body.pop();
  }
  game.next = time + Math.max(73, 175 - game.score * 5);
}

function drawSnake() {
  label(`Счёт ${game.score}`, 5, 11, { size: 11 });
  label(`Рек. ${record}`, 163, 11, { size: 11, align: 'right' });
  outline(5, 14, 158, 80);
  game.body.forEach(([x, y], index) => {
    const left = 6 + x * 6;
    const top = 15 + y * 6;
    rect(left, top, 6, 6);
    if (!index) {
      const [dx, dy] = game.direction;
      if (dx) {
        ink.clearRect(left + (dx > 0 ? 4 : 1), top + 1, 1, 1);
        ink.clearRect(left + (dx > 0 ? 4 : 1), top + 4, 1, 1);
      } else {
        ink.clearRect(left + 1, top + (dy > 0 ? 4 : 1), 1, 1);
        ink.clearRect(left + 4, top + (dy > 0 ? 4 : 1), 1, 1);
      }
    }
  });
  if (game.food) {
    const [x, y] = game.food;
    rect(8 + x * 6, 15 + y * 6, 2, 6);
    rect(6 + x * 6, 17 + y * 6, 6, 2);
  }
  const banners = { paused: 'Пауза', over: 'Конец игры', won: 'Победа!' };
  if (banners[game.mode]) {
    ink.clearRect(29, 41, 110, 24);
    outline(29, 41, 110, 24);
    label(banners[game.mode], 84, 57, { align: 'center', size: 13 });
  }
  const actions = { ready: 'Старт', running: 'Пауза', paused: 'Продолжить', over: 'Заново', won: 'Заново' };
  footer(actions[game.mode], game.mode === 'ready' ? '2 4 6 8' : '# Сброс');
  return `Змейка. ${banners[game.mode] || actions[game.mode]}. Счёт ${game.score}. Рекорд ${record}.`;
}

function insert(text) {
  if (draft.length + text.length > maxSms) {
    announce('Достигнут предел в 160 символов.');
    return false;
  }
  draft = draft.slice(0, caret) + text + draft.slice(caret);
  caret += text.length;
  return true;
}

function tapLetter(key) {
  const group = letters[key];
  const now = performance.now();
  const repeat = pending && pending.key === key && now - pending.time < 900;
  const index = repeat ? (pending.index + 1) % group.length : 0;
  let character = group[index];
  if (capitals) character = character.toUpperCase();
  if (repeat) draft = draft.slice(0, caret - 1) + character + draft.slice(caret);
  else if (!insert(character)) return;
  pending = { key, index, time: now };
  announce(character === ' ' ? 'Пробел' : character);
}

function smsLines() {
  ink.font = 'bold 13px Arial, sans-serif';
  const lines = [{ text: '', start: 0 }];
  for (let index = 0; index < draft.length; index++) {
    const line = lines[lines.length - 1];
    const character = draft[index];
    if (character === '\n') lines.push({ text: '', start: index + 1 });
    else if (ink.measureText(line.text + character).width > 151) lines.push({ text: character, start: index });
    else line.text += character;
  }
  return lines;
}

function caretRow(lines) {
  return lines.findLastIndex(line => line.start <= caret);
}

function moveCaret(key) {
  pending = null;
  if (key === 'left' || key === 'right') {
    caret = Math.max(0, Math.min(draft.length, caret + (key === 'left' ? -1 : 1)));
    return;
  }
  const lines = smsLines();
  const row = caretRow(lines);
  const target = lines[row + (key === 'up' ? -1 : 1)];
  if (target) caret = target.start + Math.min(target.text.length, caret - lines[row].start);
}

function drawSms() {
  label(`SMS  ${capitals ? 'АБВ' : 'абв'}`, 5, 13);
  label(`${draft.length}/${maxSms}`, 163, 13, { align: 'right', size: 11 });
  rect(4, 17, 160, 1);
  const lines = smsLines();
  const row = caretRow(lines);
  const start = Math.max(0, Math.min(row - 3, lines.length - 4));
  lines.slice(start, start + 4).forEach((line, index) => {
    const y = 34 + index * 18;
    label(line.text, 6, y, { size: 13 });
    if (index + start === row) {
      const x = 6 + Math.round(ink.measureText(line.text.slice(0, caret - line.start)).width);
      rect(x, y - 11, 1, 13);
    }
  });
  footer('Опции', draft ? 'C Стереть' : '# Регистр');
  return `Редактор SMS. ${draft.length} из ${maxSms} символов. ${draft || 'Пустой черновик.'}`;
}

function drawSmsMenu() {
  label('Опции SMS', 84, 13, { align: 'center', size: 13 });
  choices(smsMenu, smsIndex, 18, 19);
  footer('Выбрать', 'C Назад');
  return `Опции SMS. Выбрано: ${smsMenu[smsIndex]}.`;
}

function haltVoices() {
  ring.version++;
  const now = audioContext?.currentTime || 0;
  voices.forEach(({ oscillator, volume }) => {
    volume.gain.cancelScheduledValues(now);
    volume.gain.setTargetAtTime(0, now, .004);
    oscillator.stop(now + .018);
  });
  voices = [];
}

function ringPosition() {
  return ring.mode === 'playing' ? Math.min(noteTime, ring.offset + (performance.now() - ring.start) / 1000) : ring.offset;
}

async function playSound(version) {
  try {
    const Audio = window.AudioContext || window.webkitAudioContext;
    if (!Audio) throw new Error();
    audioContext ||= new Audio();
    await audioContext.resume();
    if (ring.mode !== 'playing' || ring.version !== version) return;
    const base = audioContext.currentTime + .012;
    const offset = ringPosition() + .012;
    notes.forEach(({ pitch, start, length }) => {
      const end = start + length - .042;
      if (pitch === null || end <= offset + .012) return;
      const begin = base + Math.max(0, start - offset);
      const finish = base + end - offset;
      const oscillator = audioContext.createOscillator();
      const volume = audioContext.createGain();
      oscillator.type = 'square';
      oscillator.frequency.value = 440 * 2 ** ((pitch - 69) / 12);
      volume.gain.setValueAtTime(0, begin);
      volume.gain.linearRampToValueAtTime(.06, begin + .008);
      volume.gain.setValueAtTime(.06, Math.max(begin + .009, finish - .016));
      volume.gain.linearRampToValueAtTime(0, finish);
      oscillator.connect(volume).connect(audioContext.destination);
      const voice = { oscillator, volume };
      voices.push(voice);
      oscillator.onended = () => {
        oscillator.disconnect();
        volume.disconnect();
        voices = voices.filter(item => item !== voice);
      };
      oscillator.start(begin);
      oscillator.stop(finish);
    });
  } catch {
    if (ring.version === version) {
      ring.muted = true;
      announce('Визуализация звонка без звука.');
    }
  }
}

function startRing(offset = 0) {
  haltVoices();
  ring.offset = offset;
  ring.start = performance.now();
  ring.mode = 'playing';
  ring.muted = false;
  announce('Рингтон воспроизводится.');
  void playSound(ring.version);
}

function stopRing(mode = 'idle', offset = 0) {
  haltVoices();
  ring.mode = mode;
  ring.offset = offset;
}

function drawRing() {
  const position = ringPosition();
  const labels = { idle: 'Звонок', playing: ring.muted ? 'Без звука' : 'Играет', paused: 'Пауза', done: 'Завершён' };
  label('Рингтон', 5, 13, { size: 13 });
  label(labels[ring.mode], 163, 13, { align: 'right', size: 11 });
  outline(5, 21, 158, 57);
  for (let x = 9; x < 160; x += 5) {
    rect(x, 37, 1, 1);
    rect(x, 52, 1, 1);
    rect(x, 67, 1, 1);
  }
  notes.forEach(({ pitch, start, length }) => {
    if (pitch === null) return;
    const x = 9 + Math.floor(start / noteTime * 150);
    const y = 69 - (pitch - 67) * 3;
    const width = Math.max(3, Math.floor(length / noteTime * 150) - 1);
    if (position >= start && position < start + length) rect(x, y - 2, width, 7);
    else rect(x, y, width, 2);
  });
  outline(5, 83, 158, 7);
  rect(7, 85, Math.floor(154 * position / noteTime), 3);
  const actions = { idle: 'Пуск', playing: 'Пауза', paused: 'Продолжить', done: 'Пуск' };
  footer(actions[ring.mode], ring.mode === 'playing' ? 'C Стоп' : '# Сначала');
  return `Рингтон. ${labels[ring.mode]}. ${actions[ring.mode]}.`; 
}

function showDialog(title, detail, accept) {
  dialog = { title, detail, accept, yes: false };
  announce(detail ? `${title} ${detail}.` : title);
}

function drawDialog() {
  ink.clearRect(0, 0, W, H);
  const { title, detail, accept, yes } = dialog;
  outline(6, 16, 156, 77);
  label(title, 84, detail ? 42 : 48, { size: 14, align: 'center' });
  if (detail) label(detail, 84, 60, { align: 'center' });
  if (accept) {
    rect(yes ? 18 : 88, 69, 62, 17);
    label('Да', 49, 81, { align: 'center', reverse: yes });
    label('Нет', 119, 81, { align: 'center', reverse: !yes });
  } else {
    rect(54, 69, 60, 17);
    label('ОК', 84, 81, { align: 'center', reverse: true });
  }
  return `${title} ${detail || ''} ${accept ? `Выбрано: ${yes ? 'Да' : 'Нет'}.` : 'ОК.'}`;
}

function render() {
  ink.clearRect(0, 0, W, H);
  let description = 'Телефон выключен.';
  if (powered) {
    if (dialog) description = drawDialog();
    else if (page === 'menu') description = drawMenu();
    else if (page === 'snake') description = drawSnake();
    else if (page === 'sms') description = drawSms();
    else if (page === 'sms-menu') description = drawSmsMenu();
    else if (page === 'ring') description = drawRing();
  }
  const alpha = ink.getImageData(0, 0, W, H).data;
  for (let i = 0; i < alpha.length; i += 4) {
    const color = alpha[i + 3] >= 112 ? pigment : paper;
    pixels.data[i] = color[0];
    pixels.data[i + 1] = color[1];
    pixels.data[i + 2] = color[2];
    pixels.data[i + 3] = 255;
  }
  output.putImageData(pixels, 0, 0);
  if (lcd.getAttribute('aria-label') !== description) lcd.setAttribute('aria-label', description);
}

function changeChoice(index, length, key) {
  const backwards = key === 'up' || key === 'left';
  return (index + (backwards ? length - 1 : 1)) % length;
}

function wipeSms() {
  if (!draft && !load('draft')) return;
  showDialog('Очистить SMS?', null, () => {
    draft = '';
    caret = 0;
    pending = null;
    store('draft', '');
    page = 'sms';
    announce('Черновик очищен.');
  });
}

function handleDialog(key) {
  if (key === 'clear' || key === 'escape') dialog = null;
  else if (key === 'select') {
    const { accept, yes } = dialog;
    dialog = null;
    if (yes) accept?.();
  } else if (dialog.accept && directions[key]) {
    dialog.yes = key === 'left' || key === 'up';
    announce(dialog.yes ? 'Да' : 'Нет');
  }
}

function handleSms(key) {
  if (letters[key]) {
    tapLetter(key);
    return;
  }
  pending = null;
  if (key === 'select') {
    page = 'sms-menu';
    smsIndex = 0;
    announce('Опции SMS. Продолжить.');
  } else if (key === 'escape' || (key === 'clear' && !draft)) {
    page = 'menu';
  } else if (key === 'clear' && caret > 0) {
    draft = draft.slice(0, caret - 1) + draft.slice(caret);
    caret--;
    announce(`Осталось ${draft.length} символов.`);
  } else if (key === 'delete') {
    wipeSms();
  } else if (directions[key]) {
    moveCaret(key);
  } else if (key === '#') {
    capitals = !capitals;
    announce(capitals ? 'Прописные буквы.' : 'Строчные буквы.');
  }
}

function act(rawKey) {
  if (rawKey === 'power') {
    powered = !powered;
    dialog = null;
    pending = null;
    if (!powered && game.mode === 'running') setGameMode('paused');
    if (!powered) stopRing();
    powerButton.setAttribute('aria-pressed', String(powered));
    powerButton.setAttribute('aria-label', powered ? 'Выключить телефон' : 'Включить телефон');
    announce(powered ? 'Телефон включён.' : 'Телефон выключен.');
    render();
    return;
  }
  if (!powered) return;
  const smsTyping = page === 'sms' && !dialog;
  const key = smsTyping ? rawKey : keypadDirections[rawKey] || (rawKey === '5' ? 'select' : rawKey);
  const back = key === 'clear' || key === 'escape';
  if (dialog) handleDialog(key);
  else if (page === 'menu') {
    if (directions[key]) {
      menuIndex = changeChoice(menuIndex, menu.length, key);
      announce(menu[menuIndex]);
    } else if (key === 'select') {
      page = pages[menuIndex];
      announce(page === 'snake' ? 'Змейка. Выбор — старт или пауза. Для движения используйте стрелки или цифры 2, 4, 6, 8.' : menu[menuIndex]);
    }
  } else if (page === 'snake') {
    if (back) {
      if (game.mode === 'running') setGameMode('paused');
      page = 'menu';
    } else if (directions[key]) steer(key);
    else if (key === 'select') {
      if (game.mode === 'over' || game.mode === 'won') game = newGame();
      setGameMode(game.mode === 'running' ? 'paused' : 'running');
    } else if (key === '#') {
      if (game.mode === 'running') setGameMode('paused');
      showDialog('Начать заново?', null, () => {
        game = newGame();
        setGameMode('running');
      });
    }
  } else if (page === 'sms') handleSms(key);
  else if (page === 'sms-menu') {
    if (back) page = 'sms';
    else if (directions[key]) {
      smsIndex = changeChoice(smsIndex, smsMenu.length, key);
      announce(smsMenu[smsIndex]);
    } else if (key === 'select') {
      page = 'sms';
      if (smsIndex === 1) {
        const saved = store('draft', draft);
        showDialog('Черновик', saved ? 'сохранён' : 'в памяти телефона');
      } else if (smsIndex === 2) wipeSms();
      else if (smsIndex === 3) page = 'menu';
    }
  } else if (page === 'ring') {
    if (back) {
      if (ring.mode === 'playing' || ring.mode === 'paused') {
        stopRing();
        announce('Рингтон остановлен.');
      } else page = 'menu';
    } else if (key === 'select') {
      if (ring.mode === 'playing') {
        stopRing('paused', ringPosition());
        announce('Рингтон на паузе.');
      } else startRing(ring.mode === 'paused' ? ring.offset : 0);
    } else if (key === '#') startRing();
  }
  render();
}

const shortcuts = {
  ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
  Enter: 'select', Escape: 'escape', Backspace: 'clear', Delete: 'delete', F2: 'power'
};

document.querySelector('.phone').addEventListener('click', event => {
  const button = event.target.closest('button[data-key]');
  if (!button) return;
  if (event.detail > 0) button.blur();
  act(button.dataset.key);
});

document.addEventListener('keydown', event => {
  if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
  if (event.target instanceof HTMLButtonElement && (event.key === 'Enter' || event.key === ' ')) {
    if (event.key === 'Enter' && event.repeat) event.preventDefault();
    return;
  }
  const typing = powered && page === 'sms' && !dialog;
  if (typing && ((event.key === 'Enter' && event.shiftKey) || /^[a-zа-яё .,!?+\-:;()@]$/iu.test(event.key))) {
    event.preventDefault();
    pending = null;
    const character = event.key === 'Enter' ? '\n' : event.key;
    if (insert(character)) announce(character === '\n' ? 'Новая строка' : character === ' ' ? 'Пробел' : character);
    render();
    return;
  }
  const key = shortcuts[event.key] || (/^[0-9*#]$/.test(event.key) ? event.key : null);
  if (!key) return;
  event.preventDefault();
  if (event.repeat && !directions[key] && key !== 'clear') return;
  act(key);
});

let ringFrame = 0;
function frame(time) {
  if (powered && page === 'snake' && !dialog && game.mode === 'running' && time >= game.next) {
    stepGame(time);
    render();
  }
  if (powered && page === 'ring' && ring.mode === 'playing' && time - ringFrame >= 32) {
    ringFrame = time;
    if (ringPosition() >= noteTime) {
      stopRing('done', noteTime);
      announce('Рингтон завершён.');
    }
    render();
  }
  requestAnimationFrame(frame);
}

render();
requestAnimationFrame(frame);
