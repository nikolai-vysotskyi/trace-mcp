'use strict';

const lcd = document.querySelector('#lcd');
const ctx = lcd.getContext('2d', { willReadFrequently: true });
const announcement = document.querySelector('#announcement');
const keys = new Map([...document.querySelectorAll('[data-key]')].map(button => [button.dataset.key, button]));
const ink = '#253725';
const paper = '#b5c98b';
const menu = ['Змейка', 'Сообщения', 'Рингтон'];
const keypad = {
  '1': '.,!?-:1', '2': 'АБВГ2', '3': 'ДЕЁЖЗ3', '4': 'ИЙКЛ4', '5': 'МНОП5',
  '6': 'РСТУ6', '7': 'ФХЦЧ7', '8': 'ШЩЪЫ8', '9': 'ЬЭЮЯ9', '0': ' 0',
};
const directions = {
  up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0],
};
const numberDirection = { '2': 'up', '4': 'left', '6': 'right', '8': 'down' };
const columns = 24;
const rows = 8;
const cell = 8;
const tickLength = 145;
const limit = 160;
const tapDelay = 850;
// Original monophonic phrase, stored as MIDI note numbers and durations in milliseconds.
const phrase = [[74, 140], [69, 130], [72, 250], [0, 80], [76, 130], [71, 130], [74, 250], [0, 80], [77, 150], [74, 150], [69, 180], [72, 150], [67, 420], [0, 450]];

function read(key) {
  try { return memoryStore.getItem(key) || ''; } catch { return ''; }
}
function store(key, value) {
  try { memoryStore.setItem(key, value); } catch { /* Keep the current session usable. */ }
}

let view = 'menu';
let selected = 0;
let powered = true;
let dirty = true;
let draft = read('3310-draft').slice(0, limit);
let best = Number(read('3310-best')) || 0;
let cursor = draft.length;
let tap = null;
let upper = true;
let smsPanel = 'edit';
let smsChoice = 0;
let smsNotice = '';
let confirmYes = false;
let snake, food, direction, nextDirection, score, game, nextTick;
let ring = 'ready';
let soundContext, voice;
let noteIndex = 0;
let noteEnd = 0;
let remaining = phrase[0][1];
let audioFailed = false;
let lastRingDraw = 0;

function announce(message) {
  if (announcement.textContent !== message) announcement.textContent = message;
}
function pixels(x, y, w, h, color = ink) {
  ctx.fillStyle = color;
  ctx.fillRect(x, y, w, h);
}
function label(value, x, y, size = 12, color = ink, alignment = 'left') {
  ctx.font = `bold ${size}px Arial, sans-serif`;
  ctx.textAlign = alignment;
  ctx.textBaseline = 'top';
  ctx.fillStyle = color;
  ctx.fillText(value, x, y);
}
function heading(title, status) {
  label(title, 8, 5, 13);
  label(status, 208, 6, 11, ink, 'right');
  pixels(8, 22, 200, 1);
}
function footer(left, middle, right) {
  pixels(8, 89, 200, 1);
  label(left, 8, 94, 11);
  label(middle, 108, 94, 11, ink, 'center');
  label(right, 208, 94, 11, ink, 'right');
}
function list(items, index, x, start, width) {
  items.forEach((item, i) => {
    const y = start + i * 20;
    if (index === i) pixels(x, y, width, 18);
    label(item, x + 7, y + 2, 13, index === i ? paper : ink);
  });
}
function icon(which, x, y) {
  if (which === 0) {
    pixels(x + 4, y + 5, 31, 5); pixels(x + 4, y + 10, 5, 17);
    pixels(x + 4, y + 26, 31, 5); pixels(x + 30, y + 26, 5, 11);
    pixels(x + 29, y + 32, 8, 7); pixels(x + 34, y + 34, 2, 2, paper);
    pixels(x + 43, y + 34, 4, 4);
  } else if (which === 1) {
    pixels(x + 2, y + 7, 45, 28); pixels(x + 5, y + 10, 39, 22, paper);
    for (let step = 0; step < 10; step++) {
      pixels(x + 5 + step * 2, y + 10 + step, 3, 2);
      pixels(x + 41 - step * 2, y + 10 + step, 3, 2);
    }
  } else {
    pixels(x + 20, y + 5, 5, 27); pixels(x + 22, y + 5, 16, 5);
    pixels(x + 33, y + 10, 5, 7); pixels(x + 12, y + 28, 13, 7);
    pixels(x + 8, y + 30, 14, 8); pixels(x + 3, y + 12, 3, 9);
    pixels(x + 43, y + 20, 3, 9);
  }
}
function paintMenu() {
  heading('Главное меню', `0${selected + 1}/03`);
  icon(selected, 15, 35);
  list(menu, selected, 74, 26, 134);
  footer('↑↓ Выбор', 'Открыть', '');
  return `Главное меню. Выбрано: ${menu[selected]}.`;
}

function resetSnake(start) {
  snake = [[8, 4], [7, 4], [6, 4], [5, 4]];
  direction = directions.right;
  nextDirection = direction;
  score = 0;
  game = start ? 'running' : 'ready';
  spawnFood();
  nextTick = performance.now() + tickLength;
}
function spawnFood() {
  const free = [];
  for (let y = 0; y < rows; y++) {
    for (let x = 0; x < columns; x++) {
      if (!snake.some(part => part[0] === x && part[1] === y)) free.push([x, y]);
    }
  }
  food = free.length ? free[Math.floor(Math.random() * free.length)] : null;
}
function stepSnake() {
  direction = nextDirection;
  const head = [snake[0][0] + direction[0], snake[0][1] + direction[1]];
  const [x, y] = head;
  const eating = food?.[0] === x && food?.[1] === y;
  const body = eating ? snake : snake.slice(0, -1);
  if (x < 0 || x >= columns || y < 0 || y >= rows || body.some(part => part[0] === x && part[1] === y)) {
    game = 'over';
    announce(`Игра окончена. Счёт ${score}. Рекорд ${best}.`);
    return;
  }
  snake.unshift(head);
  if (!eating) {
    snake.pop();
    return;
  }
  score += 1;
  if (score > best) {
    best = score;
    store('3310-best', String(best));
  }
  spawnFood();
  if (!food) game = 'won';
  announce(game === 'won' ? `Победа! Счёт ${score}.` : `Счёт ${score}.`);
}
function paintSnake() {
  label('Змейка', 8, 3, 12);
  label(`${score} · рек. ${best}`, 208, 3, 11, ink, 'right');
  pixels(11, 21, 194, 66);
  pixels(12, 22, 192, 64, paper);
  const point = ([x, y]) => [12 + x * cell, 22 + y * cell];
  if (food) {
    const [x, y] = point(food);
    pixels(x + 3, y + 1, 2, 6);
    pixels(x + 1, y + 3, 6, 2);
  }
  snake.forEach((part, i) => {
    const [x, y] = point(part);
    pixels(x, y, 8, 8);
    if (i === 0) pixels(x + 2 + Math.max(direction[0], 0) * 3, y + 2 + Math.max(direction[1], 0) * 3, 2, 2, paper);
  });
  const overlay = { ready: ['Старт', 'Стрелки или 2 4 6 8'], paused: ['Пауза', 'Enter · продолжить'], over: ['Игра окончена', 'Enter · сыграть ещё'], won: ['Победа!', 'Enter · сыграть ещё'] }[game];
  if (overlay) {
    pixels(42, 32, 132, 41);
    pixels(44, 34, 128, 37, paper);
    label(overlay[0], 108, 38, 14, ink, 'center');
    label(overlay[1], 108, 55, 11, ink, 'center');
  }
  footer('C Назад', game === 'running' ? 'Пауза' : game === 'paused' ? 'Дальше' : 'Старт', '# Заново');
  return `Змейка. ${overlay?.join('. ') || 'Игра идёт'}. Счёт ${score}. Рекорд ${best}.`;
}
function snakeInput(key) {
  if (key === 'back') return openMenu();
  if (key === '#') return resetSnake(true);
  if (key === 'ok') {
    if (game === 'running') game = 'paused';
    else if (game === 'paused') {
      game = 'running';
      nextTick = performance.now() + tickLength;
    } else resetSnake(true);
    announce(game === 'paused' ? 'Пауза.' : `Игра идёт. Счёт ${score}.`);
    return;
  }
  const turn = directions[numberDirection[key] || key];
  if (game === 'running' && turn && direction[0] * turn[0] + direction[1] * turn[1] >= 0) nextDirection = turn;
}

function saveDraft() { store('3310-draft', draft); }
function commitTap() {
  if (tap) {
    tap = null;
    saveDraft();
  }
}
function replaceText(start, end, text) {
  draft = draft.slice(0, start) + text + draft.slice(end);
  cursor = start + text.length;
}
function insertCharacter(value) {
  if (draft.length >= limit) {
    smsNotice = 'Лимит SMS';
    announce('Достигнут лимит в 160 символов.');
    return false;
  }
  smsNotice = '';
  replaceText(cursor, cursor, value);
  return true;
}
function tapKey(key) {
  const now = performance.now();
  const letters = upper ? keypad[key] : keypad[key].toLowerCase();
  if (tap?.key === key && now < tap.expires) {
    tap.index = (tap.index + 1) % letters.length;
    tap.expires = now + tapDelay;
    replaceText(tap.position, tap.position + 1, letters[tap.index]);
    return;
  }
  commitTap();
  const position = cursor;
  if (insertCharacter(letters[0])) tap = { key, index: 0, expires: now + tapDelay, position, letters };
}
function smsLines() {
  ctx.font = 'bold 13px Arial, sans-serif';
  const lines = [{ start: 0, text: '' }];
  for (let i = 0; i < draft.length; i++) {
    const line = lines.at(-1);
    if (ctx.measureText(line.text + draft[i]).width > 190) lines.push({ start: i, text: draft[i] });
    else line.text += draft[i];
  }
  return lines;
}
function paintSms() {
  heading('Черновик SMS', `${draft.length}/${limit}`);
  if (smsPanel === 'actions') {
    const actions = ['Продолжить набор', 'Очистить черновик', 'В главное меню'];
    list(actions, smsChoice, 8, 26, 200);
    footer('C Назад', 'Выбрать', '↑↓');
    return `Действия с SMS. Выбрано: ${actions[smsChoice]}.`;
  }
  if (smsPanel === 'confirm') {
    label('Удалить весь текст?', 108, 32, 14, ink, 'center');
    pixels(confirmYes ? 115 : 31, 56, 70, 20);
    label('Нет', 66, 59, 13, confirmYes ? ink : paper, 'center');
    label('Да', 150, 59, 13, confirmYes ? paper : ink, 'center');
    footer('C Отмена', 'Выбрать', '←→');
    return `Удалить весь текст? Выбрано: ${confirmYes ? 'Да' : 'Нет'}.`;
  }
  const lines = smsLines();
  const active = lines.findLastIndex(line => line.start <= cursor);
  const first = Math.max(0, active - 2);
  if (!draft) {
    label('2–9 — буквы, 0 — пробел', 12, 31, 12);
    label('Можно печатать с клавиатуры', 12, 48, 11);
  } else {
    lines.slice(first, first + 3).forEach((line, row) => {
      const y = 27 + row * 15;
      label(line.text, 12, y, 13);
      if (first + row === active) {
        const x = 12 + Math.round(ctx.measureText(line.text.slice(0, cursor - line.start)).width);
        pixels(x, y + 1, 1, 12);
      }
    });
  }
  if (!draft) pixels(10, 29, 1, 12);
  if (tap || smsNotice) {
    const details = tap ? tap.letters.split('').join('  ') : smsNotice;
    label(details, 12, 75, 11);
  }
  footer('C Стереть', 'Действия', upper ? '* АБВ' : '* абв');
  return `Черновик SMS, ${draft.length} из ${limit} символов. ${draft || 'Пусто.'}`;
}
function smsInput(key) {
  if (smsPanel === 'actions') {
    if (key === 'back') smsPanel = 'edit';
    if (key === 'up' || key === 'down') smsChoice = (smsChoice + (key === 'up' ? 2 : 1)) % 3;
    if (key === 'ok') {
      if (smsChoice === 2) return openMenu();
      if (smsChoice === 1 && draft) {
        smsPanel = 'confirm';
        confirmYes = false;
      } else smsPanel = 'edit';
    }
    return;
  }
  if (smsPanel === 'confirm') {
    if (key === 'back') smsPanel = 'edit';
    if (key in directions) confirmYes = !confirmYes;
    if (key === 'ok') {
      if (confirmYes) {
        draft = '';
        cursor = 0;
        saveDraft();
        smsNotice = 'Черновик очищен';
      }
      smsPanel = 'edit';
    }
    return;
  }
  if (Object.hasOwn(keypad, key)) return tapKey(key);
  commitTap();
  smsNotice = '';
  if (key === 'ok') {
    smsPanel = 'actions';
    smsChoice = 0;
  } else if (key === 'back' || key === 'delete') {
    if (!draft && key === 'back') return openMenu();
    if (key === 'back' && cursor > 0) replaceText(cursor - 1, cursor, '');
    if (key === 'delete' && cursor < draft.length) replaceText(cursor, cursor + 1, '');
    saveDraft();
  } else if (key === '*') upper = !upper;
  else if (key === 'left') cursor = Math.max(0, cursor - 1);
  else if (key === 'right' || key === '#') cursor = Math.min(draft.length, cursor + 1);
  else if (key === 'up' || key === 'down') {
    const lines = smsLines();
    const index = lines.findLastIndex(line => line.start <= cursor);
    const next = lines[index + (key === 'up' ? -1 : 1)];
    if (next) cursor = next.start + Math.min(next.text.length, cursor - lines[index].start);
  } else if (key.startsWith('type:')) {
    if (insertCharacter(key.slice(5))) saveDraft();
  }
}

function silence() {
  if (!voice) return;
  const now = soundContext.currentTime;
  voice.gain.gain.cancelScheduledValues(now);
  voice.gain.gain.setTargetAtTime(0, now, .005);
  try { voice.oscillator.stop(now + .02); } catch { /* The note has already ended. */ }
  voice = null;
}
function playNote(note, duration) {
  silence();
  if (!note || soundContext?.state !== 'running' || duration <= 0) return;
  const oscillator = soundContext.createOscillator();
  const gain = soundContext.createGain();
  const at = soundContext.currentTime;
  const end = at + duration / 1000;
  oscillator.type = 'square';
  oscillator.frequency.value = 440 * 2 ** ((note - 69) / 12);
  gain.gain.setValueAtTime(0, at);
  gain.gain.linearRampToValueAtTime(.037, at + Math.min(.008, duration / 4000));
  gain.gain.setTargetAtTime(0, Math.max(at + duration / 4000, end - .026), .008);
  oscillator.connect(gain).connect(soundContext.destination);
  oscillator.onended = () => { oscillator.disconnect(); gain.disconnect(); };
  oscillator.start(at);
  oscillator.stop(end + .01);
  voice = { oscillator, gain };
}
function stopRing() {
  silence();
  ring = 'ready';
  noteIndex = 0;
  remaining = phrase[0][1];
}
function ringInput(key) {
  if (key === 'back') return openMenu();
  if (key === '#') {
    stopRing();
    announce('Рингтон остановлен.');
    return;
  }
  if (key !== 'ok') return;
  if (ring === 'playing') {
    remaining = Math.max(0, noteEnd - performance.now());
    ring = 'paused';
    silence();
    announce('Рингтон на паузе.');
    return;
  }
  audioFailed = false;
  ring = 'playing';
  noteEnd = performance.now() + remaining;
  try {
    soundContext ??= new AudioContext();
    if (soundContext.state === 'running') playNote(phrase[noteIndex][0], remaining);
    else soundContext.resume().then(() => {
      if (powered && view === 'ring' && ring === 'playing') playNote(phrase[noteIndex][0], noteEnd - performance.now());
    }).catch(() => { audioFailed = true; dirty = true; });
  } catch {
    audioFailed = true;
  }
  announce('Рингтон играет.');
}
function paintRing(now) {
  const status = { ready: 'Готов', playing: 'Играет', paused: 'Пауза' }[ring];
  heading('Рингтон', status);
  label(audioFailed ? 'Звук недоступен' : 'Монофония', 108, 28, 12, ink, 'center');
  pixels(12, 81, 192, 1);
  const note = phrase[noteIndex][0];
  const elapsed = phrase[noteIndex][1] - (ring === 'paused' ? remaining : Math.max(0, noteEnd - now));
  for (let bar = 0; bar < 24; bar++) {
    const peak = 6 + (note * 7) % 12;
    const response = Math.max(0, 1 - Math.abs(bar - peak) / 12);
    const pulse = .68 + .32 * Math.sin(bar * 1.9 + elapsed / 37);
    const height = ring === 'ready' || !note ? 1 + bar % 3 : 2 + Math.round(32 * response * pulse);
    pixels(13 + 8 * bar, 80 - height, 5, height);
  }
  footer('C Назад', ring === 'playing' ? 'Пауза' : ring === 'paused' ? 'Дальше' : 'Старт', '# Стоп');
  return `Рингтон. ${status}.${audioFailed ? ' Звук недоступен.' : ''}`;
}

function openMenu() {
  commitTap();
  stopRing();
  view = 'menu';
  announce(`Главное меню. ${menu[selected]}.`);
}
function menuInput(key) {
  if (key === 'up' || key === 'left') selected = (selected + 2) % menu.length;
  if (key === 'down' || key === 'right') selected = (selected + 1) % menu.length;
  if (key === '1' || key === '2' || key === '3') selected = Number(key) - 1;
  if (key !== 'ok') return announce(menu[selected]);
  view = ['snake', 'sms', 'ring'][selected];
  if (view === 'snake') resetSnake(false);
  if (view === 'sms') {
    smsPanel = 'edit';
    smsNotice = '';
    cursor = draft.length;
  }
  if (view === 'ring') audioFailed = false;
  announce(menu[selected]);
}
function handle(key) {
  if (key === 'power') {
    powered = !powered;
    openMenu();
    announce(powered ? `Телефон включён. ${menu[selected]}.` : 'Телефон выключен.');
  } else if (powered) {
    if (view === 'menu') menuInput(key);
    else if (view === 'snake') snakeInput(key);
    else if (view === 'sms') smsInput(key);
    else ringInput(key);
    if (view === 'sms' && smsPanel !== 'edit') {
      if (smsPanel === 'confirm') announce(`Удалить весь текст? ${confirmYes ? 'Да' : 'Нет'}.`);
      else announce(['Продолжить набор', 'Очистить черновик', 'В главное меню'][smsChoice]);
    } else if (view === 'sms' && smsNotice) announce(smsNotice);
  }
  dirty = true;
}
function paint(now) {
  pixels(0, 0, lcd.width, lcd.height, paper);
  let description = 'Телефон выключен.';
  if (powered) {
    if (view === 'menu') description = paintMenu();
    else if (view === 'snake') description = paintSnake();
    else if (view === 'sms') description = paintSms();
    else description = paintRing(now);
  }
  const frame = ctx.getImageData(0, 0, lcd.width, lcd.height);
  for (let i = 0; i < frame.data.length; i += 4) {
    const dark = frame.data[i] < 109;
    frame.data[i] = dark ? 37 : 181;
    frame.data[i + 1] = dark ? 55 : 201;
    frame.data[i + 2] = dark ? 37 : 139;
    frame.data[i + 3] = 255;
  }
  ctx.putImageData(frame, 0, 0);
  if (lcd.getAttribute('aria-label') !== description) lcd.setAttribute('aria-label', description);
}
function frame(now) {
  if (tap && now >= tap.expires) {
    commitTap();
    dirty = true;
  }
  if (powered && view === 'snake' && game === 'running' && now >= nextTick) {
    stepSnake();
    nextTick = now + tickLength;
    dirty = true;
  }
  if (powered && view === 'ring' && ring === 'playing') {
    if (now >= noteEnd) {
      noteIndex = (noteIndex + 1) % phrase.length;
      const [note, duration] = phrase[noteIndex];
      noteEnd = now + duration;
      playNote(note, duration);
    }
    if (now - lastRingDraw >= 45) {
      lastRingDraw = now;
      dirty = true;
    }
  }
  if (dirty) {
    paint(now);
    dirty = false;
  }
  requestAnimationFrame(frame);
}

keys.forEach((button, key) => button.addEventListener('click', () => handle(key)));
const bindings = {
  ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
  Enter: 'ok', Escape: 'back', Backspace: 'back', Delete: 'delete', F2: 'power',
};
const flashes = new Map();
document.addEventListener('keydown', event => {
  if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
  const nativeButton = event.target instanceof HTMLButtonElement && event.target.matches(':focus-visible');
  if (nativeButton && (event.key === 'Enter' || event.key === ' ')) return;
  const editing = powered && view === 'sms' && smsPanel === 'edit';
  let key = Object.hasOwn(bindings, event.key) ? bindings[event.key] : null;
  if (/^[0-9*#]$/.test(event.key)) key = event.key;
  else if (editing && /^[а-яёa-z .,!?\-:;()«»]$/i.test(event.key)) key = `type:${event.key}`;
  else if (event.key === ' ') key = 'ok';
  if (!key) return;
  event.preventDefault();
  if (event.repeat && (key === 'ok' || key === 'power' || key === '#' || /^[0-9*]$/.test(key))) return;
  const button = keys.get(key);
  if (button) {
    clearTimeout(flashes.get(key));
    button.classList.add('pressed');
    flashes.set(key, setTimeout(() => button.classList.remove('pressed'), 105));
  }
  handle(key);
});
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) return;
  commitTap();
  if (view === 'snake' && game === 'running') snakeInput('ok');
  if (view === 'ring' && ring === 'playing') ringInput('ok');
  dirty = true;
});
window.addEventListener('pagehide', commitTap);
requestAnimationFrame(frame);
