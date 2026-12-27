'use strict';

const lcd = document.querySelector('#lcd');
const ctx = lcd.getContext('2d', { willReadFrequently: true });
const status = document.querySelector('#status');
const buttons = new Map([...document.querySelectorAll('[data-key]')].map(button => [button.dataset.key, button]));
const ink = '#222d1c';
const paper = '#bdcb84';
const menu = ['Змейка', 'Сообщения', 'Рингтон'];
const pad = [' ', '.,?!-1', 'абвг2', 'деёжз3', 'ийкл4', 'мноп5', 'рсту6', 'фхцч7', 'шщъы8', 'ьэюя9'];
const steps = ['АБВ', 'абв', '123'];
const draftLimit = 70;
let screen = 'home';
let selection = 0;
let confirmIndex = 0;
let draft = '';
let inputMode = 0;
let pending = null;
let pendingTimer;
let best = 0;
try {
  draft = (localStorage.getItem('n3310-draft') || '').slice(0, draftLimit);
  best = Number(localStorage.getItem('n3310-best')) || 0;
} catch {}

function save(key, value) {
  try { localStorage.setItem(key, value); } catch {}
}

function announce(message) { status.textContent = message; }
function rect(x, y, w, h, color = ink) {
  ctx.fillStyle = color;
  ctx.fillRect(x, y, w, h);
}
function text(value, x, y, size = 11, align = 'left', color = ink) {
  ctx.font = `bold ${size}px Arial, sans-serif`;
  ctx.textAlign = align;
  ctx.textBaseline = 'top';
  ctx.fillStyle = color;
  ctx.fillText(value, x, y);
}
function title(value, info = '') {
  text(value, 5, 4, 13);
  text(info, 179, 5, 11, 'right');
  rect(5, 20, 174, 1);
}
function footer(left, right = '') {
  rect(5, 89, 174, 1);
  text(left, 5, 94);
  text(right, 179, 94, 11, 'right');
}
function row(label, y, active) {
  if (active) rect(5, y, 174, 17);
  text(label, 10, y + 2, 12, 'left', active ? paper : ink);
}
function threshold() {
  const frame = ctx.getImageData(0, 0, 184, 108);
  const pixels = frame.data;
  for (let i = 0; i < pixels.length; i += 4) {
    const dark = pixels[i + 1] < 125;
    pixels[i] = dark ? 34 : 189;
    pixels[i + 1] = dark ? 45 : 203;
    pixels[i + 2] = dark ? 28 : 132;
  }
  ctx.putImageData(frame, 0, 0);
}
function drawHome() {
  for (let i = 0; i < 4; i++) rect(7 + i * 4, 17 - i * 3, 3, 3 + i * 3);
  rect(157, 8, 17, 10);
  rect(174, 11, 2, 4);
  rect(158, 9, 15, 8, paper);
  rect(160, 11, 11, 4);
  text(new Intl.DateTimeFormat('ru-RU', { hour: '2-digit', minute: '2-digit' }).format(new Date()), 92, 29, 31, 'center');
  text('NOKIA 3310', 92, 66, 11, 'center');
  footer('Меню');
}

const columns = 27;
const rows = 10;
const directions = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };
const movement = { '2': 'up', '4': 'left', '6': 'right', '8': 'down' };
let snake;
let heading;
let turn;
let food;
let score = 0;
let gameState = 'ready';
let loop;

function placeFood() {
  const free = [];
  for (let y = 0; y < rows; y++) {
    for (let x = 0; x < columns; x++) {
      if (!snake.some(cell => cell.x === x && cell.y === y)) free.push({ x, y });
    }
  }
  food = free.length ? free[Math.floor(Math.random() * free.length)] : null;
}
function resetGame() {
  clearTimeout(loop);
  snake = [{ x: 8, y: 5 }, { x: 7, y: 5 }, { x: 6, y: 5 }];
  heading = directions.right;
  turn = null;
  score = 0;
  gameState = 'ready';
  placeFood();
}
function startGame() {
  if (gameState === 'over' || gameState === 'won') resetGame();
  gameState = 'playing';
  announce('Змейка. Управление стрелками или клавишами 2, 4, 6 и 8.');
  scheduleTick();
}
function scheduleTick() {
  clearTimeout(loop);
  loop = setTimeout(tick, Math.max(75, 185 - score * 6));
}
function tick() {
  if (gameState !== 'playing' || screen !== 'snake') return;
  if (turn) heading = turn;
  turn = null;
  const head = { x: snake[0].x + heading[0], y: snake[0].y + heading[1] };
  const eats = head.x === food.x && head.y === food.y;
  const occupied = eats ? snake : snake.slice(0, -1);
  if (head.x < 0 || head.x >= columns || head.y < 0 || head.y >= rows || occupied.some(cell => cell.x === head.x && cell.y === head.y)) {
    gameState = 'over';
    announce(`Игра окончена. Счёт ${score}, рекорд ${best}.`);
    draw();
    return;
  }
  snake.unshift(head);
  if (eats) {
    score++;
    if (score > best) {
      best = score;
      save('n3310-best', best);
    }
    placeFood();
    if (!food) gameState = 'won';
    announce(gameState === 'won' ? `Победа. Счёт ${score}.` : `Счёт ${score}.`);
  } else snake.pop();
  draw();
  if (gameState === 'playing') scheduleTick();
}
function drawSnake() {
  title('Змейка', `${score} / ${best}`);
  rect(9, 23, 166, 64);
  rect(10, 24, 164, 62, paper);
  snake.forEach(({ x, y }, index) => {
    const px = 11 + x * 6;
    const py = 25 + y * 6;
    rect(px, py, 5, 5);
    if (index === 0) rect(px + 2, py + 2, 1, 1, paper);
  });
  if (food) {
    rect(12 + food.x * 6, 27 + food.y * 6, 3, 1);
    rect(13 + food.x * 6, 26 + food.y * 6, 1, 3);
  }
  const overlays = { ready: 'Стрелки или 2 4 6 8', paused: 'Пауза', over: 'Игра окончена', won: 'Победа!' };
  if (gameState !== 'playing') {
    rect(26, 41, 132, 26);
    rect(27, 42, 130, 24, paper);
    text(overlays[gameState], 92, 48, 11, 'center');
  }
  const action = { ready: 'Старт', playing: 'Пауза', paused: 'Продолжить', over: 'Заново', won: 'Заново' };
  footer(action[gameState], '# Заново');
}

function commitInput() {
  clearTimeout(pendingTimer);
  pending = null;
  save('n3310-draft', draft);
}
function enterNumber(key) {
  if (pending?.key === key) {
    pending.index = (pending.index + 1) % pending.letters.length;
    draft = draft.slice(0, -1) + pending.letters[pending.index];
  } else {
    commitInput();
    if (draft.length >= draftLimit) {
      announce('Достигнут предел SMS — 70 символов.');
      return;
    }
    if (inputMode === 2 || key === '0') {
      draft += inputMode === 2 ? key : ' ';
      commitInput();
      return;
    }
    const letters = inputMode === 0 ? pad[Number(key)].toUpperCase() : pad[Number(key)];
    pending = { key, letters, index: 0 };
    draft += letters[0];
  }
  clearTimeout(pendingTimer);
  pendingTimer = setTimeout(() => { commitInput(); draw(); }, 850);
}
function drawSms() {
  title('SMS', `${draft.length}/${draftLimit} ${steps[inputMode]}`);
  ctx.font = 'bold 12px Arial, sans-serif';
  const lines = [''];
  for (const char of draft) {
    const last = lines.length - 1;
    if (ctx.measureText(lines[last] + char).width > 165) lines.push(char);
    else lines[last] += char;
  }
  if (!draft) {
    text('Наберите сообщение', 5, 27, 12);
    text('Повторяйте нажатия 2–9', 5, 45, 11);
    text('0 — пробел, * — режим', 5, 63, 11);
  } else {
    const visible = lines.slice(-4);
    visible.forEach((line, i) => text(line, 5, 26 + i * 14, 12));
    const last = visible.at(-1);
    const width = ctx.measureText(last).width;
    const y = 26 + (visible.length - 1) * 14;
    if (pending) rect(Math.round(5 + width - ctx.measureText(last.at(-1)).width), y + 12, Math.max(2, Math.round(ctx.measureText(last.at(-1)).width)), 1);
    else rect(Math.round(6 + width), y + 1, 1, 11);
  }
  footer('Готово', '# Очистить');
}

// An original monophonic ringtone voiced with a soft square-wave oscillator.
const motif = [[69,.20],[76,.20],[72,.32],[74,.20],[69,.38],[0,.13],[67,.20],[74,.20],[71,.32],[64,.20],[69,.48],[0,.25]];
const offsets = [];
const duration = motif.reduce((sum, note) => { offsets.push(sum); return sum + note[1]; }, 0);
let audioContext;
let voice;
let volume;
let started = 0;
let animation = 0;
let soundError = false;
let playRequest = 0;
function stopTone() {
  playRequest++;
  cancelAnimationFrame(animation);
  if (voice) {
    voice.stop();
    voice.disconnect();
    volume.disconnect();
    voice = null;
  }
}
async function startTone() {
  const request = ++playRequest;
  try {
    const AudioEngine = window.AudioContext || window.webkitAudioContext;
    audioContext ||= new AudioEngine();
    await audioContext.resume();
    if (screen !== 'tone' || request !== playRequest) return;
    soundError = false;
    volume = audioContext.createGain();
    const filter = audioContext.createBiquadFilter();
    filter.type = 'lowpass';
    filter.frequency.value = 2200;
    voice = audioContext.createOscillator();
    voice.type = 'square';
    voice.connect(volume);
    volume.connect(filter);
    filter.connect(audioContext.destination);
    voice.onended = () => filter.disconnect();
    started = audioContext.currentTime + .025;
    volume.gain.value = 0;
    motif.forEach(([note, length], i) => {
      if (!note) return;
      const time = started + offsets[i];
      voice.frequency.setValueAtTime(440 * 2 ** ((note - 69) / 12), time);
      volume.gain.setValueAtTime(0, time);
      volume.gain.linearRampToValueAtTime(.055, time + .012);
      volume.gain.setValueAtTime(.042, time + length * .68);
      volume.gain.linearRampToValueAtTime(0, time + length * .92);
    });
    voice.start(started);
    announce('Ретромелодия играет.');
    animateTone();
  } catch {
    if (request !== playRequest) return;
    soundError = true;
    announce('Звук недоступен.');
    draw();
  }
}
function animateTone() {
  if (audioContext.currentTime - started >= duration) {
    stopTone();
    announce('Ретромелодия закончилась.');
    draw();
    return;
  }
  draw();
  animation = requestAnimationFrame(animateTone);
}
function drawTone() {
  title('Рингтон', voice ? '♪' : '');
  text(soundError ? 'Звук недоступен' : 'Ретромелодия', 5, 25, 12);
  rect(5, 75, 174, 1);
  const elapsed = voice ? Math.max(0, audioContext.currentTime - started) : -1;
  let active = -1;
  motif.forEach(([note, length], i) => {
    if (elapsed >= offsets[i] && elapsed < offsets[i] + length) active = i;
    if (!note) return;
    const height = 8 + (note - 64) * 2;
    const x = 7 + Math.round(offsets[i] / duration * 170);
    const width = Math.max(3, Math.round(length / duration * 170) - 3);
    if (active === i) rect(x, 74 - height, width, height);
    else {
      rect(x, 74 - height, width, height);
      rect(x + 1, 75 - height, width - 2, height - 2, paper);
    }
  });
  if (voice) rect(5, 80, Math.round(174 * elapsed / duration), 3);
  footer(voice ? 'Стоп' : 'Играть', voice ? 'Звучит' : 'Готово');
}

function draw() {
  rect(0, 0, 184, 108, paper);
  switch (screen) {
    case 'home': drawHome(); break;
    case 'menu':
      title('Меню', `${selection + 1}/3`);
      menu.forEach((item, i) => row(item, 25 + i * 19, i === selection));
      footer('Выбрать', '▲ ▼');
      break;
    case 'snake': drawSnake(); break;
    case 'sms': drawSms(); break;
    case 'confirm':
      title('Сообщения');
      text('Очистить SMS?', 5, 25, 13);
      row('Отмена', 44, confirmIndex === 0);
      row('Очистить', 63, confirmIndex === 1);
      footer('Подтвердить', '▲ ▼');
      break;
    case 'tone': drawTone(); break;
  }
  threshold();
}

function go(next, message) {
  screen = next;
  announce(message);
}
function handle(key) {
  if (key === 'power') {
    stopTone();
    clearTimeout(loop);
    commitInput();
    if (screen === 'off') go('home', 'Телефон включён. Меню открывается синей клавишей.');
    else go('off', 'Телефон выключен.');
  } else if (screen === 'home' && key === 'enter') {
    go('menu', `Меню. ${menu[selection]}.`);
  } else if (screen === 'menu') {
    if (key === 'back') go('home', 'Главный экран.');
    if (key === 'up' || key === 'down') {
      selection = (selection + (key === 'up' ? 2 : 1)) % 3;
      announce(menu[selection]);
    }
    if (key === 'enter') {
      if (selection === 0) resetGame();
      if (selection === 2) soundError = false;
      go(['snake', 'sms', 'tone'][selection], [
        'Змейка. Нажмите синюю клавишу для старта.',
        'Сообщения. Набирайте SMS цифровыми клавишами. C стирает символ, решётка очищает сообщение.',
        'Рингтон. Нажмите синюю клавишу, чтобы включить мелодию.'
      ][selection]);
    }
  } else if (screen === 'snake') {
    if (key === 'back') {
      clearTimeout(loop);
      go('menu', 'Меню. Змейка.');
    } else if (key === '#') {
      resetGame();
      startGame();
    } else if (key === 'enter' || key === '5') {
      if (gameState === 'playing') {
        clearTimeout(loop);
        gameState = 'paused';
        announce(`Пауза. Счёт ${score}.`);
      } else startGame();
    } else {
      const direction = directions[movement[key] || key];
      if (gameState === 'playing' && direction && !turn && direction[0] + heading[0] + direction[1] + heading[1] !== 0) turn = direction;
    }
  } else if (screen === 'sms') {
    if (/^[0-9]$/.test(key)) enterNumber(key);
    if (key === '*') {
      commitInput();
      inputMode = (inputMode + 1) % steps.length;
      announce(['Прописные буквы.', 'Строчные буквы.', 'Цифры.'][inputMode]);
    }
    if (key === 'right') commitInput();
    if (key === 'back') {
      if (draft) {
        draft = draft.slice(0, -1);
        commitInput();
        announce(`Символ удалён. Осталось ${draft.length}.`);
      } else go('menu', 'Меню. Сообщения.');
    }
    if (key === 'enter') {
      commitInput();
      go('menu', draft ? `SMS сохранено в черновике. Символов: ${draft.length}.` : 'Меню. Сообщения.');
    }
    if (key === '#' && draft) {
      commitInput();
      confirmIndex = 0;
      go('confirm', 'Очистить SMS? Выбрана отмена.');
    }
  } else if (screen === 'confirm') {
    if (key === 'up' || key === 'down') {
      confirmIndex = 1 - confirmIndex;
      announce(confirmIndex ? 'Очистить SMS.' : 'Отмена.');
    }
    if (key === 'back') go('sms', 'Очистка отменена.');
    if (key === 'enter') {
      if (confirmIndex) {
        draft = '';
        commitInput();
      }
      go('sms', confirmIndex ? 'SMS очищено.' : 'Очистка отменена.');
    }
  } else if (screen === 'tone') {
    if (key === 'back') {
      stopTone();
      go('menu', 'Меню. Рингтон.');
    }
    if (key === 'enter') {
      if (voice) {
        stopTone();
        announce('Ретромелодия остановлена.');
      } else startTone();
    }
  }
  draw();
}

const flashTimers = new WeakMap();
for (const [key, button] of buttons) button.addEventListener('click', () => handle(key));
const keyboard = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Enter: 'enter', Escape: 'back', Backspace: 'back', Delete: '#', p: 'power', P: 'power', 'з': 'power', 'З': 'power' };
document.addEventListener('keydown', event => {
  if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return;
  if (event.key === 'Enter' && event.target instanceof HTMLButtonElement) return;
  const key = keyboard[event.key] || (/^[0-9*#]$/.test(event.key) ? event.key : null);
  if (!key) return;
  event.preventDefault();
  if (event.repeat && key !== 'back') return;
  const button = buttons.get(key);
  if (button) {
    clearTimeout(flashTimers.get(button));
    button.classList.add('pressed');
    flashTimers.set(button, setTimeout(() => button.classList.remove('pressed'), 115));
  }
  handle(key);
});
document.addEventListener('visibilitychange', () => {
  if (document.hidden && screen === 'snake' && gameState === 'playing') handle('enter');
  if (document.hidden && screen === 'tone') {
    stopTone();
    draw();
  }
  if (document.hidden && pending) commitInput();
});
setInterval(() => { if (screen === 'home') draw(); }, 10000);
draw();
