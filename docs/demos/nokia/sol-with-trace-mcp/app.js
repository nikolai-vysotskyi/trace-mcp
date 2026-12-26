'use strict';

const get = id => document.getElementById(id);
const modeButtons = [...document.querySelectorAll('[data-mode]')];
const primary = get('primary');
const secondary = get('secondary');
const readout = get('readout');
const draft = get('draft');
const prompt = get('prompt');
const board = get('board').getContext('2d');
const gameMessage = get('game-message');
const directions = { ArrowUp: [0, -1], ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowDown: [0, 1] };
const directionKeys = { 2: 'ArrowUp', 4: 'ArrowLeft', 6: 'ArrowRight', 8: 'ArrowDown' };
const letters = { 1: '.,?!1', 2: 'абвг2', 3: 'деёжз3', 4: 'ийкл4', 5: 'мноп5', 6: 'рсту6', 7: 'фхцч7', 8: 'шщъы8', 9: 'ьэюя9' };
const modes = {
  snake: ['ЗМЕЙКА', 'Стрелки или 2 / 4 / 6 / 8 — движение. <kbd>Enter</kbd> — старт или пауза.'],
  sms: ['SMS', 'Печатайте или нажимайте цифру несколько раз. * — удалить, # — регистр.'],
  ring: ['РИНГТОН', '<kbd>Enter</kbd> — пуск или пауза. Правая кнопка под экраном — стоп.']
};
let mode = 'snake';
let snake, food, direction, pending, turned, score, gameState, gameTimer;
let best = 0;
try { best = Number(localStorage.getItem('3310-best')) || 0; } catch {}
let tap = null;
let upper = false;
let confirmation = '';
let smsNotice = '';

// An original monophonic tune. Each entry contains a pitch and a beat count.
const tune = [[64,1],[67,1],[62,2],[61,1],[64,1],[57,2],[null,1],[62,1],[66,1],[69,2],[67,1],[64,1],[62,3],[null,2]];
const bars = tune.map(([pitch]) => {
  const bar = document.createElement('span');
  bar.className = 'bar';
  bar.style.setProperty('--level', `${pitch === null ? 8 : 23 + (pitch - 57) * 5}%`);
  get('bars').append(bar);
  return bar;
});
let audioContext, note, ringTimer;
let ringState = 'idle';
let ringIndex = 0;

function soft(left, right, leftName = left, rightName = right) {
  get('primary-label').textContent = left;
  get('secondary-label').textContent = right;
  primary.setAttribute('aria-label', leftName);
  secondary.setAttribute('aria-label', rightName);
}

function status(text) {
  if (readout.textContent !== text) readout.textContent = text;
}

function render() {
  if (mode === 'snake') {
    const messages = { ready: 'ГОТОВЫ?', paused: 'ПАУЗА', lost: 'ИГРА ОКОНЧЕНА', won: 'ПОБЕДА!' };
    gameMessage.hidden = gameState === 'playing';
    gameMessage.textContent = messages[gameState] || '';
    const label = { ready: 'Старт', playing: 'Пауза', paused: 'Продолжить', lost: 'Старт', won: 'Старт' }[gameState];
    soft(label, 'Заново', `${label} — Змейка`, 'Перезапустить игру');
    const result = { paused: 'Пауза · ', lost: 'Конец игры · ', won: 'Победа · ' }[gameState] || '';
    status(`${result}Счёт ${String(score).padStart(2, '0')} · Рекорд ${String(best).padStart(2, '0')}`);
  } else if (mode === 'sms') {
    prompt.hidden = !confirmation;
    draft.disabled = Boolean(confirmation);
    if (confirmation) {
      prompt.textContent = confirmation === 'send' ? 'Отправить SMS в симуляторе?' : 'Очистить черновик SMS?';
      status(prompt.textContent);
      soft('Да', 'Отмена', confirmation === 'send' ? 'Подтвердить отправку SMS' : 'Подтвердить очистку SMS', 'Отменить действие');
    } else {
      soft('Отправить', 'Очистить', 'Отправить SMS', 'Очистить SMS');
      status(smsNotice || `${draft.value.length}/160 · ${upper ? 'АБВ' : 'абв'}`);
    }
  } else {
    const labels = { idle: 'Пуск', playing: 'Пауза', paused: 'Продолжить', ended: 'Повтор' };
    const states = { idle: 'Готов к воспроизведению', playing: 'Воспроизведение', paused: 'Пауза', ended: 'Сигнал завершён' };
    soft(labels[ringState], 'Стоп', `${labels[ringState]} — рингтон`, 'Остановить рингтон');
    status(states[ringState]);
  }
}

function chooseMode(next) {
  if (mode === next) return;
  if (gameState === 'playing') pauseGame();
  if (ringState === 'playing') stopRing('paused');
  tap = null;
  confirmation = '';
  mode = next;
  for (const button of modeButtons) {
    const selected = button.dataset.mode === mode;
    button.setAttribute('aria-pressed', String(selected));
    get(button.dataset.mode).hidden = !selected;
  }
  get('lcd-title').textContent = modes[mode][0];
  get('legend').innerHTML = modes[mode][1];
  render();
}

const sameCell = (first, second) => first[0] === second[0] && first[1] === second[1];

function placeFood() {
  const free = [];
  for (let y = 0; y < 9; y++) {
    for (let x = 0; x < 20; x++) {
      const cell = [x, y];
      if (!snake.some(segment => sameCell(segment, cell))) free.push(cell);
    }
  }
  return free[Math.floor(Math.random() * free.length)];
}

function drawGame() {
  board.clearRect(0, 0, 120, 54);
  board.fillStyle = '#53643c';
  for (let y = 0; y < 54; y += 6) {
    for (let x = 0; x < 120; x += 6) board.fillRect(x + 2, y + 2, 1, 1);
  }
  if (food) {
    board.fillRect(food[0] * 6 + 2, food[1] * 6, 2, 6);
    board.fillRect(food[0] * 6, food[1] * 6 + 2, 6, 2);
  }
  board.fillStyle = '#27371e';
  snake.forEach(([x, y], index) => board.fillRect(x * 6, y * 6, index ? 5 : 6, index ? 5 : 6));
}

function resetGame(start) {
  clearInterval(gameTimer);
  snake = [[6, 4], [5, 4], [4, 4]];
  direction = directions.ArrowRight;
  pending = direction;
  turned = false;
  score = 0;
  food = placeFood();
  gameState = 'ready';
  drawGame();
  if (start) playGame();
  else render();
}

function tick() {
  direction = pending;
  turned = false;
  const head = [snake[0][0] + direction[0], snake[0][1] + direction[1]];
  const eating = sameCell(head, food);
  const occupied = eating ? snake : snake.slice(0, -1);
  if (head[0] < 0 || head[0] >= 20 || head[1] < 0 || head[1] >= 9 || occupied.some(segment => sameCell(segment, head))) {
    finishGame('lost');
    return;
  }
  snake.unshift(head);
  if (eating) {
    score++;
    if (score > best) {
      best = score;
      try { localStorage.setItem('3310-best', String(best)); } catch {}
    }
    food = placeFood();
    if (!food) finishGame('won');
    else render();
  } else snake.pop();
  drawGame();
}

function finishGame(state) {
  clearInterval(gameTimer);
  gameState = state;
  render();
}

function pauseGame() { finishGame('paused'); }

function playGame() {
  gameState = 'playing';
  gameTimer = setInterval(tick, 150);
  render();
}

function steer(key) {
  const next = directions[key];
  if (gameState !== 'playing' || turned || next === direction || next[0] + direction[0] === 0 && next[1] + direction[1] === 0) return;
  pending = next;
  turned = true;
}

function write(text, start, end) {
  if (draft.value.length - (end - start) + text.length > draft.maxLength) return false;
  draft.setRangeText(text, start, end, 'end');
  smsNotice = '';
  render();
  return true;
}

function smsKey(key) {
  if (confirmation) return;
  const start = draft.selectionStart;
  const end = draft.selectionEnd;
  const now = performance.now();
  if (Object.hasOwn(letters, key)) {
    const cycling = tap?.key === key && now - tap.time < 800 && start === tap.start + 1 && end === start;
    const index = cycling ? (tap.index + 1) % letters[key].length : 0;
    const char = letters[key][index];
    const position = cycling ? tap.start : start;
    if (write(upper ? char.toUpperCase() : char, position, end)) tap = { key, start: position, index, time: now };
    return;
  }
  tap = null;
  if (key === '*') write('', start === end ? Math.max(0, start - 1) : start, end);
  if (key === '0') write(' ', start, end);
  if (key === '#') {
    upper = !upper;
    smsNotice = '';
    render();
  }
}

function smsAction(action) {
  tap = null;
  if (confirmation) {
    if (action === 'send') {
      draft.value = '';
      smsNotice = confirmation === 'send' ? 'SMS отправлено в симуляторе' : 'Черновик очищен';
    } else smsNotice = 'Действие отменено';
    confirmation = '';
    render();
    draft.focus();
    return;
  }
  if (action === 'send' ? draft.value.trim() : draft.value) confirmation = action;
  else smsNotice = action === 'send' ? 'Введите текст сообщения' : 'Черновик уже пуст';
  render();
}

function clearNote() {
  if (!note) return;
  try { note.stop(); } catch {}
  note.disconnect();
  note = null;
}

function stopRing(state) {
  clearTimeout(ringTimer);
  clearNote();
  bars.forEach(bar => bar.classList.remove('active'));
  if (state !== 'paused') ringIndex = 0;
  ringState = state;
  render();
}

function ringStep() {
  clearNote();
  const [pitch, beats] = tune[ringIndex];
  const duration = beats * 145;
  bars.forEach((bar, index) => bar.classList.toggle('active', index === ringIndex));
  if (pitch !== null && audioContext?.state === 'running') {
    const time = audioContext.currentTime;
    const gain = audioContext.createGain();
    note = audioContext.createOscillator();
    note.type = 'square';
    note.frequency.value = 440 * 2 ** ((pitch - 69) / 12);
    gain.gain.setValueAtTime(0, time);
    gain.gain.linearRampToValueAtTime(0.035, time + 0.008);
    gain.gain.setTargetAtTime(0, time + duration * 0.00072, 0.011);
    note.connect(gain).connect(audioContext.destination);
    note.addEventListener('ended', () => gain.disconnect(), { once: true });
    note.start(time);
    note.stop(time + duration * 0.001);
  }
  ringTimer = setTimeout(() => {
    ringIndex++;
    if (ringIndex === tune.length) stopRing('ended');
    else ringStep();
  }, duration);
}

function toggleRing() {
  if (ringState === 'playing') {
    stopRing('paused');
    return;
  }
  try {
    if (window.AudioContext) {
      audioContext ??= new AudioContext();
      audioContext.resume().catch(() => {});
    }
  } catch {}
  ringState = 'playing';
  render();
  ringStep();
}

primary.addEventListener('click', () => {
  if (mode === 'sms') smsAction('send');
  else if (mode === 'ring') toggleRing();
  else if (gameState === 'playing') pauseGame();
  else if (gameState === 'paused') playGame();
  else resetGame(true);
});
secondary.addEventListener('click', () => {
  if (mode === 'sms') smsAction('clear');
  else if (mode === 'ring') stopRing('idle');
  else resetGame(true);
});
modeButtons.forEach(button => button.addEventListener('click', () => chooseMode(button.dataset.mode)));
document.querySelectorAll('[data-key]').forEach(button => {
  button.addEventListener('pointerdown', event => {
    if (mode === 'sms' && document.activeElement === draft) event.preventDefault();
  });
  button.addEventListener('click', () => keypad(button.dataset.key));
});

function keypad(key) {
  if (mode === 'sms') smsKey(key);
  if (mode === 'snake' && directionKeys[key]) steer(directionKeys[key]);
}

draft.addEventListener('input', () => {
  tap = null;
  smsNotice = '';
  render();
});
draft.addEventListener('pointerdown', () => { tap = null; });
draft.addEventListener('keydown', () => { tap = null; });

document.addEventListener('keydown', event => {
  if (event.ctrlKey || event.altKey || event.metaKey || event.isComposing) return;
  if (event.key === 'Escape') {
    if (mode === 'sms' && confirmation) smsAction('clear');
    if (mode === 'snake' && gameState === 'playing') pauseGame();
    if (mode === 'ring') stopRing('idle');
    return;
  }
  if (event.target === draft) return;
  if (mode === 'snake' && Object.hasOwn(directions, event.key)) {
    event.preventDefault();
    steer(event.key);
    return;
  }
  if (event.key === 'Enter' && !(event.target instanceof HTMLButtonElement)) {
    event.preventDefault();
    if (!event.repeat) primary.click();
  }
  if (!event.repeat && /^[0-9*#]$/.test(event.key)) keypad(event.key);
});

document.addEventListener('visibilitychange', () => {
  if (!document.hidden) return;
  if (gameState === 'playing') pauseGame();
  if (ringState === 'playing') stopRing('paused');
});
resetGame(false);
