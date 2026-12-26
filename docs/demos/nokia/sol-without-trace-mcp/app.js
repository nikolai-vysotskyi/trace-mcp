const byId = (id) => document.getElementById(id);
const canvas = byId('pixels');
const ctx = canvas.getContext('2d');
const ink = '#2e4228';
const modeButtons = [...document.querySelectorAll('.mode')];
const directions = {
  up: { x: 0, y: -1 },
  down: { x: 0, y: 1 },
  left: { x: -1, y: 0 },
  right: { x: 1, y: 0 }
};
const numberDirections = { 2: 'up', 4: 'left', 6: 'right', 8: 'down' };
const keys = [
  ['1', '.,!?'], ['2', 'АБВГ'], ['3', 'ДЕЁЖЗ'],
  ['4', 'ИЙКЛ'], ['5', 'МНОП'], ['6', 'РСТУ'],
  ['7', 'ФХЦЧ'], ['8', 'ШЩЪЫ'], ['9', 'ЬЭЮЯ'],
  ['*', '+'], ['0', '␣'], ['#', 'Аа']
];

let mode = 'snake';
let gameState = 'ready';
let snake, heading, turns, food, score, gameTimer;
let best = 0;
try { best = Number(localStorage.getItem('3310-record')) || 0; } catch {}
let tap = null;
let uppercase = true;
let copied = false;
let audioContext, voice, nextNote = 0, ringStarted, frame;
let playing = false;
const melody = [
  [76, 1], [72, 1], [74, 2], [67, 1], [69, 1], [72, 2],
  [76, 1], [79, 1], [77, 2], [74, 1], [72, 1], [69, 2],
  [67, 1], [72, 1], [74, 1], [76, 1], [72, 3], [null, 3]
];
const beat = 0.155;
const sequence = melody.map(([pitch, length], index) => ({
  pitch, length, start: melody.slice(0, index).reduce((sum, note) => sum + note[1], 0)
}));
const duration = sequence.at(-1).start + sequence.at(-1).length;

function drawIcon() {
  const icon = byId('snake-icon').getContext('2d');
  icon.fillStyle = ink;
  for (const [x, y] of [[1, 5], [1, 4], [1, 3], [2, 3], [3, 3], [3, 2], [3, 1], [4, 1], [6, 4]]) {
    icon.fillRect(1 + x * 3, 1 + y * 3, 3, 3);
  }
}
drawIcon();

function resetSnake() {
  snake = [[11, 7], [10, 7], [9, 7], [8, 7], [8, 6], [8, 5],
    [7, 5], [6, 5], [5, 5], [5, 6], [5, 7], [5, 8], [5, 9], [4, 9], [3, 9]];
  heading = directions.right;
  turns = [];
  food = [19, 5];
  score = 0;
}
resetSnake();

function drawSnake() {
  ctx.clearRect(0, 0, 112, 60);
  ctx.fillStyle = '#334a2824';
  for (let x = 2; x < 112; x += 5) {
    for (let y = 3; y < 60; y += 5) ctx.fillRect(x, y, 1, 1);
  }
  ctx.fillStyle = ink;
  snake.forEach(([x, y]) => ctx.fillRect(x * 5 + 1, y * 5 + 1, 5, 5));
  const [headX, headY] = snake[0];
  ctx.fillStyle = '#c4dc91';
  ctx.fillRect(headX * 5 + (heading.x < 0 ? 1 : 4), headY * 5 + (heading.y > 0 ? 4 : 2), 1, 1);
  if (food) {
    const [x, y] = food;
    ctx.fillStyle = ink;
    ctx.fillRect(x * 5 + 1, y * 5 + 3, 5, 1);
    ctx.fillRect(x * 5 + 3, y * 5 + 1, 1, 5);
  }
  byId('lcd-left').textContent = 'СЧЁТ ' + String(score).padStart(3, '0');
  byId('lcd-right').textContent = 'РЕК ' + String(best).padStart(3, '0');
}

function setGameState(state) {
  clearInterval(gameTimer);
  gameState = state;
  const captions = { ready: 'Начать игру', running: 'Пауза', paused: 'Продолжить', lost: 'Играть снова', won: 'Играть снова' };
  const titles = { paused: 'ПАУЗА', lost: 'КОНЕЦ ИГРЫ', won: 'ПОБЕДА' };
  byId('play').innerHTML = captions[state] + ' <span aria-hidden="true">→</span>';
  if (mode === 'snake') byId('lcd-title').textContent = titles[state] || 'ЗМЕЙКА';
  if (state === 'running') gameTimer = setInterval(step, 155);
}

function step() {
  heading = turns.shift() || heading;
  const x = snake[0][0] + heading.x;
  const y = snake[0][1] + heading.y;
  const eating = food && x === food[0] && y === food[1];
  const body = eating ? snake : snake.slice(0, -1);
  if (x < 0 || x >= 22 || y < 0 || y >= 12 || body.some(([a, b]) => x === a && y === b)) {
    setGameState('lost');
    return;
  }
  snake.unshift([x, y]);
  if (!eating) snake.pop();
  else {
    score += 10;
    if (score > best) {
      best = score;
      try { localStorage.setItem('3310-record', String(best)); } catch {}
    }
    const empty = [];
    for (let row = 0; row < 12; row++) {
      for (let column = 0; column < 22; column++) {
        if (!snake.some(([a, b]) => a === column && b === row)) empty.push([column, row]);
      }
    }
    food = empty.length ? empty[Math.floor(Math.random() * empty.length)] : null;
    if (!food) setGameState('won');
  }
  drawSnake();
}

function toggleGame() {
  if (gameState === 'running') {
    setGameState('paused');
    return;
  }
  if (gameState !== 'paused') resetSnake();
  setGameState('running');
  drawSnake();
}

function turn(direction) {
  if (gameState !== 'running' || turns.length >= 2) return;
  const next = directions[direction];
  const previous = turns.at(-1) || heading;
  if (next.x * previous.x + next.y * previous.y === 0) turns.push(next);
}

const sms = byId('sms');
function updateSms() {
  const lcd = byId('lcd-message');
  lcd.textContent = sms.value || 'Новое сообщение';
  const caret = sms.selectionStart;
  if (caret === sms.value.length) lcd.scrollTop = lcd.scrollHeight;
  if (caret === 0) lcd.scrollTop = 0;
  byId('lcd-left').textContent = uppercase ? 'АБВ' : 'абв';
  byId('lcd-right').textContent = sms.value.length + '/160';
  byId('sms-status').textContent = copied ? 'Скопировано' : sms.value.length + ' / 160';
}

function smsKey(key, letters) {
  copied = false;
  const start = sms.selectionStart;
  const end = sms.selectionEnd;
  if (key === '#') {
    uppercase = !uppercase;
    tap = null;
  } else if (key === '0' || key === '*') {
    insertSms(key === '0' ? ' ' : '+', start, end);
    tap = null;
  } else {
    const now = performance.now();
    const cycle = tap && tap.key === key && now - tap.time < 850 && start === end && start === tap.position + 1;
    const position = cycle ? tap.position : start;
    const charset = uppercase ? letters + key : letters.toLowerCase() + key;
    const index = cycle ? (tap.index + 1) % charset.length : 0;
    if (insertSms(charset[index], position, end)) tap = { key, position, time: now, index };
  }
  updateSms();
}

function insertSms(value, start, end) {
  if (sms.value.length - (end - start) + value.length > sms.maxLength) return false;
  sms.setRangeText(value, start, end, 'end');
  return true;
}

async function copySms() {
  if (!sms.value) {
    sms.focus();
    return;
  }
  const value = sms.value;
  try {
    if (!navigator.clipboard?.writeText) throw new Error('Clipboard unavailable');
    await navigator.clipboard.writeText(value);
  } catch {
    sms.focus();
    sms.select();
    if (!document.execCommand('copy')) {
      byId('sms-status').textContent = 'Текст выделен для копирования';
      return;
    }
  }
  copied = sms.value === value;
  updateSms();
}

function drawRing(time = 0, active = false) {
  ctx.clearRect(0, 0, 112, 60);
  const levels = [2, 5, 4, 8, 11, 6, 13, 17, 9, 16, 21, 12, 18, 24, 15, 9, 17, 12, 8, 10, 5, 3];
  for (let i = 0; i < levels.length; i++) {
    const variation = active ? 0.65 + 0.48 * Math.sin(time * 13 - i * 0.68) : 0.68;
    const height = Math.max(2, Math.round(levels[i] * variation));
    ctx.fillStyle = active && i <= Math.floor(time / (duration * beat) * levels.length) ? ink : '#354c2a88';
    ctx.fillRect(2 + i * 5, 29 - height, 3, height * 2 + 1);
  }
  byId('lcd-left').textContent = active ? '▶ МОНО' : 'МОНО';
  byId('lcd-right').textContent = Math.floor(time / (duration * beat) * 100) + '%';
}

function stopRing() {
  playing = false;
  cancelAnimationFrame(frame);
  if (voice) {
    try { voice.stop(); } catch {}
    voice = null;
  }
  byId('ring-play').innerHTML = 'Воспроизвести <span aria-hidden="true">▶</span>';
  byId('ring-status').textContent = 'МОНОФОНИЯ';
  if (mode === 'ring') drawRing();
}

function playNote(note) {
  if (!audioContext || audioContext.state !== 'running' || note.pitch === null) return;
  if (voice) {
    try { voice.stop(); } catch {}
  }
  voice = audioContext.createOscillator();
  const gain = audioContext.createGain();
  const now = audioContext.currentTime;
  voice.type = 'triangle';
  voice.frequency.value = 440 * 2 ** ((note.pitch - 69) / 12);
  gain.gain.setValueAtTime(0.0001, now);
  gain.gain.exponentialRampToValueAtTime(0.14, now + 0.012);
  gain.gain.exponentialRampToValueAtTime(0.0001, now + note.length * beat - 0.025);
  voice.connect(gain).connect(audioContext.destination);
  voice.start(now);
  voice.stop(now + note.length * beat);
}

function animateRing(now) {
  if (!playing) return;
  if (ringStarted === null) ringStarted = now;
  const seconds = (now - ringStarted) / 1000;
  const elapsed = seconds / beat;
  if (elapsed >= duration) {
    stopRing();
    return;
  }
  while (nextNote < sequence.length && elapsed >= sequence[nextNote].start) {
    const note = sequence[nextNote++];
    if (elapsed < note.start + note.length) playNote(note);
  }
  drawRing(seconds, true);
  frame = requestAnimationFrame(animateRing);
}

function toggleRing() {
  if (playing) {
    stopRing();
    return;
  }
  try {
    const Audio = window.AudioContext || window.webkitAudioContext;
    if (Audio) {
      audioContext ||= new Audio();
      audioContext.resume().catch(() => {});
    }
  } catch {}
  playing = true;
  ringStarted = null;
  nextNote = 0;
  byId('ring-play').innerHTML = 'Остановить <span aria-hidden="true">■</span>';
  byId('ring-status').textContent = 'ВОСПРОИЗВЕДЕНИЕ';
  frame = requestAnimationFrame(animateRing);
}

function selectMode(next) {
  if (next === mode) return;
  if (gameState === 'running') setGameState('paused');
  if (playing) stopRing();
  tap = null;
  mode = next;
  modeButtons.forEach((button) => {
    const active = button.dataset.mode === mode;
    button.setAttribute('aria-pressed', String(active));
    byId(button.dataset.mode + '-panel').hidden = !active;
  });
  canvas.hidden = mode === 'sms';
  byId('lcd-message').hidden = mode !== 'sms';
  canvas.setAttribute('aria-label', mode === 'ring' ? 'Визуализация рингтона' : 'Игровое поле');
  if (mode === 'snake') {
    setGameState(gameState);
    drawSnake();
  } else if (mode === 'sms') {
    byId('lcd-title').textContent = 'SMS';
    updateSms();
  } else {
    byId('lcd-title').textContent = 'РИНГТОН';
    drawRing();
  }
}

function clear() {
  if (mode === 'sms') {
    tap = null;
    copied = false;
    const start = sms.selectionStart;
    const end = sms.selectionEnd;
    insertSms('', start === end ? Math.max(0, start - 1) : start, end);
    updateSms();
  } else if (mode === 'snake') {
    resetSnake();
    setGameState('ready');
    drawSnake();
  } else stopRing();
}

function useKey(key, letters) {
  if (mode === 'snake' && numberDirections[key]) turn(numberDirections[key]);
  if (mode === 'sms') smsKey(key, letters);
}

keys.forEach(([key, letters]) => {
  const button = document.createElement('button');
  button.innerHTML = '<span>' + key + '</span><small>' + letters + '</small>';
  button.addEventListener('click', () => useKey(key, letters));
  byId('keypad').append(button);
});
modeButtons.forEach((button) => button.addEventListener('click', () => selectMode(button.dataset.mode)));
document.querySelectorAll('.rocker').forEach((button) => {
  button.addEventListener('click', () => {
    if (mode === 'snake') turn(button.dataset.dir);
    if (mode === 'sms') byId('lcd-message').scrollTop += button.dataset.dir === 'up' ? -15 : 15;
  });
});
byId('play').addEventListener('click', () => {
  toggleGame();
  if (gameState === 'running' && matchMedia('(max-width: 760px)').matches) {
    document.querySelector('.stage').scrollIntoView({ block: 'center' });
  }
});
byId('ring-play').addEventListener('click', toggleRing);
byId('copy').addEventListener('click', copySms);
byId('clear').addEventListener('click', clear);
byId('confirm').addEventListener('click', () => {
  if (mode === 'snake') toggleGame();
  else if (mode === 'sms') copySms();
  else toggleRing();
});
sms.addEventListener('input', () => {
  tap = null;
  copied = false;
  updateSms();
});
document.addEventListener('keydown', (event) => {
  if (event.target === sms || event.ctrlKey || event.metaKey || event.altKey) return;
  const direction = event.key.startsWith('Arrow') ? event.key.slice(5).toLowerCase() : numberDirections[event.key];
  if (mode === 'snake' && direction && gameState === 'running') {
    event.preventDefault();
    turn(direction);
  } else if (mode === 'sms') {
    const key = keys.find(([symbol]) => event.key === symbol);
    if (!key && event.key !== 'Backspace') return;
    event.preventDefault();
    if (key) useKey(...key);
    else clear();
  }
});
drawSnake();
