import { Lcd } from './lcd.js';
import { SnakeGame } from './snake.js';
import { SmsComposer } from './sms.js';
import { RingtonePlayer, describeRingtone } from './audio.js';
import { bindInput } from './input.js';

const canvas = document.getElementById('lcd');
const panel = document.getElementById('panel');
const hint = document.getElementById('hint');
const smsInput = document.getElementById('sms-input');
const modeButtons = [...document.querySelectorAll('[data-mode]')];

const lcd = new Lcd(canvas);
const sms = new SmsComposer();
const snake = new SnakeGame({
  onScore: (score) => setHint(`Змейка: счёт ${score}`),
  onGameOver: (score) => setHint(`Игра окончена. Счёт: ${score}. Нажмите OK для рестарта`),
});
let ringtoneNote = null;
let ringtonePlaying = false;
const player = new RingtonePlayer({
  onStep: (step) => {
    ringtoneNote = step;
  },
  onEnd: () => {
    ringtonePlaying = false;
    ringtoneNote = null;
  },
});

let mode = 'snake';
let snakeTimer = null;
const playfield = { x: 2, y: 8, cell: 4, cols: snake.cols, rows: snake.rows };

function setHint(message) {
  hint.textContent = message;
}

function stopSnakeLoop() {
  if (snakeTimer) {
    clearInterval(snakeTimer);
    snakeTimer = null;
  }
}

function ensureSnakeLoop() {
  stopSnakeLoop();
  if (mode !== 'snake' || !snake.running) return;
  snakeTimer = setInterval(() => snake.step(), 140);
}

function drawSnake() {
  lcd.clear();
  lcd.text(`SNAKE ${String(snake.score).padStart(3, '0')}`, 2, 1);
  lcd.border(
    playfield.x - 1,
    playfield.y - 1,
    playfield.cols * playfield.cell + 2,
    playfield.rows * playfield.cell + 2,
  );
  lcd.rect(
    playfield.x + snake.food.x * playfield.cell + 1,
    playfield.y + snake.food.y * playfield.cell + 1,
    playfield.cell - 2,
    playfield.cell - 2,
  );
  snake.snake.forEach((part, index) => {
    lcd.rect(
      playfield.x + part.x * playfield.cell,
      playfield.y + part.y * playfield.cell,
      playfield.cell - (index === 0 ? 0 : 1),
      playfield.cell - (index === 0 ? 0 : 1),
    );
  });
  if (snake.over) lcd.text('GAME OVER', 24, 22);
  else if (!snake.running) lcd.text('PRESS OK', 27, 22);
}

function drawSms() {
  lcd.clear();
  lcd.text('SMS', 2, 2);
  lcd.border(0, 0, 84, 48);
  lcd.line(0, 12, 83, 12);
  const lines = sms.text.match(/.{1,11}/g) || ['(пусто)'];
  lines.slice(-3).forEach((line, index) => lcd.text(line, 3, 15 + index * 9));
  lcd.text(`${sms.count}/${sms.maxLength}`, 45, 39);
}

function drawRingtone() {
  lcd.clear();
  lcd.border(0, 0, 84, 48);
  lcd.text('RINGTONE', 18, 3);
  const ringtone = describeRingtone(ringtonePlaying ? 'classic' : 'classic');
  lcd.text(ringtone.slice(0, 19), 3, 14);
  if (ringtoneNote) {
    lcd.text(`NOTE ${ringtoneNote.note}`, 3, 25);
    lcd.text(`${ringtoneNote.index + 1}/${ringtoneNote.total}`, 3, 36);
    const height = 4 + Math.round(((ringtoneNote.frequency - 400) / 400) * 12);
    for (let i = 0; i < 8; i += 1) {
      lcd.rect(
        42 + i * 4,
        38 - (i === ringtoneNote.index % 8 ? height : 5),
        3,
        i === ringtoneNote.index % 8 ? height : 5,
      );
    }
  } else {
    lcd.text(ringtonePlaying ? 'PLAYING' : 'STOPPED', 30, 28);
  }
}

function renderPanel() {
  if (mode === 'snake') {
    panel.innerHTML = `
      <div class="row">
        <strong>Змейка</strong>
        <button type="button" data-action="start">Старт / OK</button>
        <button type="button" data-action="pause">Пауза</button>
        <button type="button" data-action="reset">Сброс</button>
      </div>
      <div class="row">Счёт: <span class="counter">${snake.score}</span></div>`;
  } else if (mode === 'sms') {
    panel.innerHTML = `
      <div class="row">
        <strong>SMS</strong>
        <button type="button" data-action="send">Отправить (Enter)</button>
        <button type="button" data-action="clear">Очистить</button>
      </div>
      <div class="row">Символов: <span class="counter">${sms.count}/${sms.maxLength}</span></div>`;
    smsInput.hidden = false;
    smsInput.value = sms.text;
  } else {
    panel.innerHTML = `
      <div class="row">
        <strong>${describeRingtone('classic')}</strong>
        <button type="button" data-action="play">Play</button>
        <button type="button" data-action="stop">Stop</button>
      </div>
      <div class="row">Второй рингтон: ${Object.keys({ classic: 1, beep: 1 }).length} шт. в RINGTONES</div>`;
    smsInput.hidden = true;
  }

  panel.querySelectorAll('[data-action]').forEach((button) => {
    button.addEventListener('click', () => handleAction(button.dataset.action));
  });
}

function draw() {
  if (mode === 'snake') drawSnake();
  else if (mode === 'sms') drawSms();
  else drawRingtone();
}

function setMode(nextMode) {
  mode = nextMode;
  stopSnakeLoop();
  if (mode === 'snake') {
    smsInput.hidden = true;
    snake.reset();
  } else if (mode === 'sms') {
    smsInput.hidden = false;
    smsInput.focus();
  } else {
    smsInput.hidden = true;
  }
  modeButtons.forEach((button) => button.classList.toggle('active', button.dataset.mode === mode));
  renderPanel();
  draw();
}

function handleAction(action) {
  if (action === 'start') {
    snake.start();
    ensureSnakeLoop();
  } else if (action === 'pause') {
    snake.pause();
    stopSnakeLoop();
  } else if (action === 'reset') {
    stopSnakeLoop();
    snake.reset();
  } else if (action === 'send') {
    const result = sms.send();
    smsInput.value = sms.text;
    setHint(result.ok ? 'SMS отправлено (локально)' : result.reason);
  } else if (action === 'clear') {
    sms.clear();
    smsInput.value = '';
  } else if (action === 'play') {
    ringtonePlaying = true;
    player.play('classic');
    setHint('Играет классический рингтон Nokia');
  } else if (action === 'stop') {
    ringtonePlaying = false;
    player.stop();
    setHint('Рингтон остановлен');
  }
  renderPanel();
  draw();
}

function handleKey(key) {
  if (key === '1') return setMode('snake');
  if (key === '2') return setMode('sms');
  if (key === '3') return setMode('ringtone');
  if (mode === 'snake') {
    if (key === 'ArrowUp') snake.turn('up');
    else if (key === 'ArrowDown') snake.turn('down');
    else if (key === 'ArrowLeft') snake.turn('left');
    else if (key === 'ArrowRight') snake.turn('right');
    else if (key === 'Space') {
      if (snake.running) handleAction('pause');
      else handleAction('start');
    }
    draw();
    return;
  }
  if (mode === 'sms') {
    if (key === 'Enter') handleAction('send');
    else if (key === 'Backspace') {
      sms.backspace();
      smsInput.value = sms.text;
      renderPanel();
      draw();
    }
    return;
  }
  if (mode === 'ringtone') {
    if (key === 'Space' || key === 'Enter') handleAction(ringtonePlaying ? 'stop' : 'play');
  }
}

smsInput.addEventListener('input', () => {
  sms.clear();
  sms.append(smsInput.value);
  renderPanel();
  draw();
});

modeButtons.forEach((button) => {
  button.addEventListener('click', () => setMode(button.dataset.mode));
});

bindInput(document.body, (key, event) => {
  if (event && event.target === smsInput) return;
  if (event && (event.key === 'ArrowUp' || event.key === 'ArrowDown' || event.key === ' ')) {
    event.preventDefault();
  }
  handleKey(key);
});

snake.reset();
setMode('snake');

function frame() {
  draw();
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);
