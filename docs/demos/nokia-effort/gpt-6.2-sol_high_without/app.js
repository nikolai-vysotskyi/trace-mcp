'use strict';

const $ = (selector) => document.querySelector(selector);
const canvas = $('#lcd');
const lcd = canvas.getContext('2d');
const tabs = [...document.querySelectorAll('.tab')];
const phoneKeys = [...document.querySelectorAll('[data-phone]')];
const message = $('#message');

const pixels = {
  '0': '75557', '1': '26227', '2': '71747', '3': '71717', '4': '55711',
  '5': '74717', '6': '74757', '7': '71122', '8': '75757', '9': '75717',
  A: '25755', B: '65656', C: '34443', D: '65556', E: '74647', F: '74644',
  G: '34553', H: '55755', I: '72227', J: '11152', K: '55655', L: '44447',
  M: '57755', N: '57775', O: '25552', P: '65644', Q: '75573', R: '65655',
  S: '34216', T: '72222', U: '55557', V: '55552', W: '55775', X: '55255',
  Y: '55222', Z: '71247',
  А: '25755', Б: '74657', В: '65656', Г: '74444', Д: '25577', Е: '74647',
  Ё: '50747', Ж: '52725', З: '61716', И: '55775', Й: '50775', К: '55655',
  Л: '35555', М: '57755', Н: '55755', О: '25552', П: '75555', Р: '65644',
  С: '34443', Т: '72222', У: '55716', Ф: '27772', Х: '55255', Ц: '55571',
  Ч: '55711', Ш: '55557', Щ: '55573', Ъ: '46232', Ы: '55775', Ь: '44656',
  Э: '31213', Ю: '57775', Я: '35355',
  '.': '00002', ',': '00024', '!': '22202', '?': '61202', ':': '02020',
  '-': '00700', '/': '11244', '+': '02720', '*': '52725', '#': '57575',
  ' ': '00000',
};

const board = { width: 24, height: 10, x: 6, y: 10, step: 3 };
const directions = {
  left: { x: -1, y: 0 }, up: { x: 0, y: -1 },
  down: { x: 0, y: 1 }, right: { x: 1, y: 0 },
};
const phoneDirections = { 2: 'up', 4: 'left', 6: 'right', 8: 'down', up: 'up', down: 'down' };
const keyAlphabets = {
  ru: { 1: '.,?!1', 2: 'абвг2', 3: 'деёжз3', 4: 'ийкл4', 5: 'мноп5', 6: 'рсту6', 7: 'фхцч7', 8: 'шщъы8', 9: 'ьэюя9' },
  en: { 1: '.,?!1', 2: 'abc2', 3: 'def3', 4: 'ghi4', 5: 'jkl5', 6: 'mno6', 7: 'pqrs7', 8: 'tuv8', 9: 'wxyz9' },
};
const melody = [
  [69, 1], [72, 1], [76, 2], [74, 1], [72, 1], [71, 2],
  [67, 1], [71, 1], [74, 2], [76, 1], [74, 1], [71, 2],
  [65, 1], [69, 1], [72, 2], [74, 1], [72, 1], [69, 2],
  [67, 1], [71, 1], [74, 1], [71, 1], [69, 3],
];
const beat = .215;
let toneLength = 0;
const notes = melody.map(([pitch, beats]) => {
  const note = { pitch, start: toneLength, end: toneLength + beats * beat };
  toneLength = note.end;
  return note;
});
const barHeights = Array.from({ length: 30 }, (_, index) => {
  const position = (index + .5) * toneLength / 30;
  const note = notes.find(({ end }) => position < end);
  const phase = (position - note.start) / (note.end - note.start);
  return Math.round((12 + (note.pitch - 65) * 2.1) * (phase < .82 ? 1 : .45));
});
const toneBars = barHeights.map((height) => {
  const bar = document.createElement('i');
  bar.style.setProperty('--height', height + 'px');
  $('#tone-bars').append(bar);
  return bar;
});

function getStored(key) {
  try {
    return memoryStore.getItem('nokia3310-' + key);
  } catch {
    return null;
  }
}

function setStored(key, value) {
  try {
    memoryStore.setItem('nokia3310-' + key, value);
    return true;
  } catch {
    return false;
  }
}

let mode = 'snake';
let sound = true;
let audioContext;
let masterGain;
let alphabet = 'ru';
let uppercase = false;
let multiTap;
let smsSaved = false;
let tone;
let toneFrame;
let toneRequest = 0;
let gameState = 'ready';
let score = 0;
let best = Number(getStored('best')) || 0;
let gameTimer;
let snake = [];
let food;
let direction = directions.right;
let nextDirection = direction;

function pixelText(value, x, y, scale = 1) {
  for (const [index, character] of [...String(value).toUpperCase()].entries()) {
    const pattern = pixels[character] || pixels['?'];
    for (let row = 0; row < 5; row++) {
      const mask = Number(pattern[row]);
      for (let column = 0; column < 3; column++) {
        if (mask & (4 >> column)) {
          lcd.fillRect(x + (index * 4 + column) * scale, y + row * scale, scale, scale);
        }
      }
    }
  }
}

function centered(value, y, scale = 1) {
  pixelText(value, Math.floor((84 - (value.length * 4 - 1) * scale) / 2), y, scale);
}

function lcdStatus(value) {
  for (let bar = 0; bar < 4; bar++) {
    lcd.fillRect(2 + bar * 2, 6 - bar, 1, bar + 1);
  }
  lcd.strokeRect(72.5, 1.5, 8, 5);
  lcd.fillRect(81, 3, 1, 2);
  lcd.fillRect(74, 3, 5, 2);
  centered(value, 1);
}

function filledCell(point) {
  return { x: board.x + point.x * board.step, y: board.y + point.y * board.step };
}

function paintSnake() {
  lcdStatus(String(score).padStart(2, '0'));
  lcd.globalAlpha = .48;
  lcd.strokeRect(4.5, 8.5, 74, 32);
  lcd.globalAlpha = 1;

  if (gameState === 'ready') {
    centered('ЗМЕЙКА', 12, 2);
    lcd.fillRect(23, 33, 19, 3);
    lcd.fillRect(39, 28, 3, 7);
    lcd.fillRect(41, 28, 11, 3);
    lcd.clearRect(49, 28, 1, 1);
    lcd.fillRect(60, 29, 1, 5);
    lcd.fillRect(58, 31, 5, 1);
    centered('ИГРА', 43);
    return;
  }

  for (const [index, segment] of snake.entries()) {
    const cell = filledCell(segment);
    lcd.fillRect(cell.x, cell.y, index ? 2 : 3, index ? 2 : 3);
    if (!index) lcd.clearRect(cell.x + 1, cell.y + 1, 1, 1);
  }

  if (food) {
    const cell = filledCell(food);
    lcd.fillRect(cell.x + 1, cell.y, 1, 3);
    lcd.fillRect(cell.x, cell.y + 1, 3, 1);
  }

  if (gameState === 'paused' || gameState === 'over' || gameState === 'won') {
    lcd.clearRect(16, 17, 52, 16);
    lcd.strokeRect(16.5, 17.5, 51, 15);
    const titles = { paused: 'ПАУЗА', over: 'КОНЕЦ', won: 'ПОБЕДА' };
    centered(titles[gameState], 23);
  }
  centered(gameState === 'playing' ? 'ПАУЗА' : 'ИГРА', 43);
}

function wrapSMS(value) {
  return value.split('\n').flatMap((paragraph) => paragraph.match(/.{1,18}/gu) || ['']).slice(-4);
}

function paintSMS() {
  lcdStatus('SMS');
  lcd.globalAlpha = .38;
  lcd.fillRect(4, 8, 76, 1);
  lcd.globalAlpha = 1;
  const lines = wrapSMS(message.value);
  lines.forEach((line, index) => pixelText(line, 5, 13 + index * 7));
  if (!message.value) pixelText('-', 5, 13);
  pixelText(smsSaved ? 'СОХРАНЕНО' : 'ТЕКСТ', 5, 43);
  const count = String(message.value.length) + '/160';
  pixelText(count, 79 - count.length * 4, 43);
}

function paintTone(progress, activeNote) {
  lcdStatus('ЗВУК');
  centered('РИНГТОН', 11);
  barHeights.forEach((height, index) => {
    const isCurrent = Math.abs(index - progress * barHeights.length) < 1.5;
    const amplitude = activeNote < 0 ? .43 : isCurrent ? .78 + (activeNote % 3) * .1 : .45;
    const pixelsHigh = Math.max(2, Math.round(height * amplitude / 2.1));
    lcd.globalAlpha = isCurrent && activeNote >= 0 ? 1 : .66;
    lcd.fillRect(12 + index * 2, 28 - Math.floor(pixelsHigh / 2), 1, pixelsHigh);
  });
  lcd.globalAlpha = .45;
  lcd.strokeRect(5.5, 39.5, 73, 3);
  lcd.globalAlpha = 1;
  lcd.fillRect(7, 41, Math.floor(progress * 70), 1);
}

function renderLCD(progress = 0, activeNote = -1) {
  lcd.clearRect(0, 0, 84, 48);
  lcd.fillStyle = '#283f25';
  if (mode === 'snake') paintSnake();
  if (mode === 'sms') paintSMS();
  if (mode === 'tone') paintTone(progress, activeNote);
}

function updateGame() {
  $('#score').textContent = String(score).padStart(2, '0');
  $('#best').textContent = String(best).padStart(2, '0');
  const labels = {
    ready: 'Начать игру', playing: 'Пауза', paused: 'Продолжить',
    over: 'Играть снова', won: 'Играть снова',
  };
  $('#snake-action-label').textContent = labels[gameState];
  $('#snake-action-icon').setAttribute('href', gameState === 'playing' ? '#icon-pause' : '#icon-play');
  renderLCD();
}

function notifyGame(status) {
  $('#snake-status').textContent = status;
}

function sameCell(first, second) {
  return first.x === second.x && first.y === second.y;
}

function placeFood() {
  const freeCells = [];
  for (let y = 0; y < board.height; y++) {
    for (let x = 0; x < board.width; x++) {
      const cell = { x, y };
      if (!snake.some((part) => sameCell(part, cell))) freeCells.push(cell);
    }
  }
  return freeCells[Math.floor(Math.random() * freeCells.length)];
}

function setupGame() {
  score = 0;
  snake = [{ x: 8, y: 4 }, { x: 7, y: 4 }, { x: 6, y: 4 }, { x: 5, y: 4 }];
  direction = directions.right;
  nextDirection = direction;
  food = { x: 15, y: 4 };
}

function queueTick() {
  gameTimer = setTimeout(gameTick, Math.max(85, 235 - score * 5));
}

function gameTick() {
  direction = nextDirection;
  const head = { x: snake[0].x + direction.x, y: snake[0].y + direction.y };
  const outside = head.x < 0 || head.y < 0 || head.x >= board.width || head.y >= board.height;
  const eats = food && sameCell(head, food);
  const body = eats ? snake : snake.slice(0, -1);
  if (outside || body.some((part) => sameCell(part, head))) {
    gameState = 'over';
    notifyGame('Игра окончена. Счёт: ' + score);
    beep(165, .17);
    updateGame();
    return;
  }

  snake.unshift(head);
  if (eats) {
    score++;
    if (score > best) {
      best = score;
      setStored('best', best);
    }
    beep(740, .09);
    food = placeFood();
    if (!food) {
      gameState = 'won';
      notifyGame('Поле заполнено. Победа!');
    }
  } else {
    snake.pop();
  }

  updateGame();
  if (gameState === 'playing') queueTick();
}

function pauseGame() {
  clearTimeout(gameTimer);
  gameState = 'paused';
  notifyGame('Игра на паузе.');
  updateGame();
}

function gameAction() {
  if (gameState === 'playing') {
    pauseGame();
    return;
  }
  if (gameState !== 'paused') setupGame();
  gameState = 'playing';
  notifyGame('Игра запущена.');
  updateGame();
  queueTick();
}

function changeDirection(name) {
  if (gameState !== 'playing' && gameState !== 'paused') gameAction();
  if (nextDirection !== direction) return;
  const next = directions[name];
  if (next.x + direction.x || next.y + direction.y) nextDirection = next;
}

function updateSMS() {
  $('#message-count').textContent = message.value.length + ' / 160';
  $('#sms-save').disabled = !message.value.trim();
  $('#sms-alphabet').textContent = alphabet === 'ru' ? (uppercase ? 'РУС ↑' : 'РУС') : (uppercase ? 'ABC ↑' : 'ABC');
  renderLCD();
}

function smsEdited() {
  smsSaved = false;
  $('#sms-status').textContent = 'Повторное нажатие выбирает следующую букву.';
  updateSMS();
}

function saveSMS() {
  if (!message.value.trim()) return;
  smsSaved = setStored('sms', message.value);
  $('#sms-status').textContent = smsSaved ? 'SMS сохранено на этом устройстве.' : 'Локальное хранилище недоступно.';
  multiTap = undefined;
  updateSMS();
}

function replaceMessage(start, end, character) {
  if (message.value.length - (end - start) + character.length > message.maxLength) return false;
  message.setRangeText(character, start, end, 'end');
  smsEdited();
  return true;
}

function phoneSMS(key) {
  const start = message.selectionStart;
  const end = message.selectionEnd;
  if (key === 'select') {
    saveSMS();
  } else if (key === 'clear') {
    multiTap = undefined;
    replaceMessage(start === end ? Math.max(0, start - 1) : start, end, '');
  } else if (key === '#') {
    uppercase = !uppercase;
    multiTap = undefined;
    updateSMS();
  } else if (key === '*' || key === '0') {
    multiTap = undefined;
    replaceMessage(start, end, key === '0' ? ' ' : '*');
  } else if (keyAlphabets[alphabet][key]) {
    const letters = keyAlphabets[alphabet][key];
    const now = performance.now();
    const repeat = multiTap && key === multiTap.key && start === multiTap.end && start === end && now - multiTap.time < 850;
    const index = repeat ? (multiTap.index + 1) % letters.length : 0;
    const letter = uppercase ? letters[index].toUpperCase() : letters[index];
    if (replaceMessage(repeat ? start - 1 : start, end, letter)) {
      multiTap = { key, index, time: now, end: message.selectionEnd };
    }
  }
}

function initAudio() {
  if (audioContext) return audioContext;
  const Audio = window.AudioContext || window.webkitAudioContext;
  if (!Audio) return undefined;
  audioContext = new Audio();
  masterGain = audioContext.createGain();
  masterGain.gain.value = sound ? .19 : 0;
  masterGain.connect(audioContext.destination);
  return audioContext;
}

function playNote(frequency, start, length, volume, type) {
  const oscillator = audioContext.createOscillator();
  const envelope = audioContext.createGain();
  oscillator.type = type;
  oscillator.frequency.value = frequency;
  envelope.gain.setValueAtTime(.001, start);
  envelope.gain.exponentialRampToValueAtTime(volume, start + .012);
  envelope.gain.setValueAtTime(volume, start + length - .025);
  envelope.gain.exponentialRampToValueAtTime(.001, start + length);
  oscillator.connect(envelope);
  envelope.connect(masterGain);
  oscillator.onended = () => {
    oscillator.disconnect();
    envelope.disconnect();
  };
  oscillator.start(start);
  oscillator.stop(start + length + .005);
  return oscillator;
}

function beep(frequency, length) {
  if (!sound) return;
  try {
    const context = initAudio();
    if (!context) return;
    if (context.state === 'suspended') context.resume().catch(() => {});
    playNote(frequency, context.currentTime, length, .18, 'triangle');
  } catch {
    // The controls remain usable if audio is unavailable.
  }
}

function formatTime(seconds) {
  return '0:' + String(Math.floor(seconds)).padStart(2, '0');
}

function updateTone(position, activeNote) {
  const progress = Math.min(position / toneLength, 1);
  const currentBar = Math.floor(progress * toneBars.length);
  for (const [index, bar] of toneBars.entries()) {
    bar.classList.toggle('played', index < currentBar);
    bar.classList.toggle('current', Boolean(tone) && index === currentBar);
  }
  $('#tone-position').textContent = formatTime(position);
  renderLCD(progress, activeNote);
}

function stopTone(position = 0) {
  toneRequest++;
  cancelAnimationFrame(toneFrame);
  if (tone) {
    for (const oscillator of tone.oscillators) oscillator.stop();
  }
  tone = undefined;
  $('#tone-action-label').textContent = 'Воспроизвести';
  $('#tone-action-icon').setAttribute('href', '#icon-play');
  $('#tone-status').textContent = 'Визуализатор повторяет ритм мелодии.';
  if (mode === 'tone') updateTone(position, -1);
}

function animateTone() {
  if (!tone) return;
  const position = Math.max(0, (performance.now() - tone.start) / 1000);
  if (position >= toneLength) {
    stopTone(toneLength);
    return;
  }
  const note = notes.findIndex(({ end }) => position < end);
  updateTone(position, note);
  toneFrame = requestAnimationFrame(animateTone);
}

async function toneAction() {
  if (tone) {
    stopTone();
    return;
  }

  const request = ++toneRequest;
  let context;
  try {
    context = initAudio();
    if (context?.state === 'suspended') await context.resume();
  } catch {
    context = undefined;
  }

  if (mode !== 'tone' || request !== toneRequest) return;
  const oscillators = [];
  if (context?.state === 'running') {
    const start = context.currentTime + .025;
    for (const note of notes) {
      const frequency = 440 * 2 ** ((note.pitch - 69) / 12);
      oscillators.push(playNote(frequency, start + note.start, (note.end - note.start) * .82, .42, 'square'));
    }
  }
  tone = { start: performance.now() + 25, oscillators };

  $('#tone-action-label').textContent = 'Остановить';
  $('#tone-action-icon').setAttribute('href', '#icon-pause');
  $('#tone-status').textContent = oscillators.length ? 'Рингтон воспроизводится.' : 'Визуализатор работает без звука.';
  animateTone();
}

function setMode(nextMode) {
  if (mode === nextMode) return;
  if (gameState === 'playing') pauseGame();
  if (mode === 'tone') stopTone();
  mode = nextMode;
  multiTap = undefined;
  for (const tab of tabs) {
    const selected = tab.dataset.mode === mode;
    tab.classList.toggle('active', selected);
    tab.setAttribute('aria-selected', String(selected));
    tab.tabIndex = selected ? 0 : -1;
    document.getElementById(tab.getAttribute('aria-controls')).hidden = !selected;
  }
  renderLCD();
}

function phoneAction(key) {
  if (mode === 'snake') {
    if (key === 'select') gameAction();
    if (key === 'clear') {
      clearTimeout(gameTimer);
      gameState = 'ready';
      score = 0;
      notifyGame('Игра сброшена.');
      updateGame();
    }
    if (phoneDirections[key]) changeDirection(phoneDirections[key]);
  } else if (mode === 'sms') {
    phoneSMS(key);
  } else if (key === 'select' || key === '5') {
    toneAction();
  } else if (key === 'clear') {
    stopTone();
  }
}

for (const [index, tab] of tabs.entries()) {
  tab.addEventListener('click', () => setMode(tab.dataset.mode));
  tab.addEventListener('keydown', (event) => {
    const targets = {
      ArrowLeft: (index + tabs.length - 1) % tabs.length,
      ArrowRight: (index + 1) % tabs.length,
      Home: 0,
      End: tabs.length - 1,
    };
    if (!(event.key in targets)) return;
    event.preventDefault();
    event.stopPropagation();
    const target = tabs[targets[event.key]];
    setMode(target.dataset.mode);
    target.focus();
  });
}

for (const button of phoneKeys) {
  button.addEventListener('click', () => {
    beep(455, .05);
    phoneAction(button.dataset.phone);
  });
}

for (const button of document.querySelectorAll('[data-direction]')) {
  button.addEventListener('click', () => changeDirection(button.dataset.direction));
}

$('#snake-action').addEventListener('click', gameAction);
$('#sms-save').addEventListener('click', saveSMS);
$('#tone-action').addEventListener('click', toneAction);
$('#sms-alphabet').addEventListener('click', () => {
  alphabet = alphabet === 'ru' ? 'en' : 'ru';
  multiTap = undefined;
  updateSMS();
});

$('#sound-toggle').addEventListener('click', (event) => {
  sound = !sound;
  event.currentTarget.setAttribute('aria-pressed', String(sound));
  $('#sound-icon').setAttribute('href', sound ? '#icon-volume' : '#icon-muted');
  $('#sound-label').textContent = sound ? 'Звук включён' : 'Звук выключен';
  if (masterGain) masterGain.gain.setTargetAtTime(sound ? .19 : 0, audioContext.currentTime, .02);
});

message.addEventListener('input', () => {
  multiTap = undefined;
  smsEdited();
});

document.addEventListener('keydown', (event) => {
  if (event.target.matches('textarea, input, [contenteditable]') || event.ctrlKey || event.metaKey || event.altKey) return;
  const arrow = { ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up', ArrowDown: 'down' }[event.key];
  if (mode === 'snake' && arrow) {
    event.preventDefault();
    changeDirection(arrow);
    return;
  }
  if (event.key === ' ' && !event.target.closest('button')) {
    if (mode === 'sms') return;
    event.preventDefault();
    if (!event.repeat) phoneAction('select');
    return;
  }

  const key = event.key === 'Escape' ? 'clear' : event.key;
  const button = phoneKeys.find((item) => item.dataset.phone === key);
  if (!button) return;
  event.preventDefault();
  button.classList.add('pressed');
  clearTimeout(button.pressTimer);
  button.pressTimer = setTimeout(() => button.classList.remove('pressed'), 120);
  phoneAction(key);
});

message.value = getStored('sms') || '';
if (message.value) {
  smsSaved = true;
  $('#sms-status').textContent = 'SMS сохранено на этом устройстве.';
}
$('#tone-duration').textContent = formatTime(toneLength);
updateSMS();
updateGame();
