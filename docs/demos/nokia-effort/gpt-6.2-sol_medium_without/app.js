const canvas = document.querySelector('#pixels');
const pixel = canvas.getContext('2d');
const title = document.querySelector('#lcd-title');
const action = document.querySelector('#lcd-action');
const hint = document.querySelector('#hint');
const announcement = document.querySelector('#announcement');
const smsScreen = document.querySelector('#sms-screen');
const smsText = document.querySelector('#sms-text');
const smsCount = document.querySelector('#sms-count');

const hints = {
  snake: 'Стрелки или 2, 4, 6, 8 для движения · Enter для старта',
  sms: '2–9 для набора · ▲/▼ для смены языка · C для удаления · Enter для сохранения',
  tone: 'Enter или центральная кнопка для воспроизведения'
};
const letters = [' ', '.,?!', 'ABC', 'DEF', 'GHI', 'JKL', 'MNO', 'PQRS', 'TUV', 'WXYZ'];
const russianLetters = [' ', '.,?!', 'АБВГ', 'ДЕЁЖЗ', 'ИЙКЛ', 'МНОП', 'РСТУ', 'ФХЦЧ', 'ШЩЪЫ', 'ЬЭЮЯ'];
const directions = {
  UP: [0,-1], DOWN: [0,1], LEFT: [-1,0], RIGHT: [1,0],
  2: [0,-1], 8: [0,1], 4: [-1,0], 6: [1,0]
};
const columns = 20;
const rows = 7;
let mode = 'snake';
let snake, direction, nextDirection, food, score, gameState;
let gameTimer;
let draft = '';
let best = 0;
try {
  draft = [...(memoryStore.getItem('3310-draft') || '')].slice(0,160).join('');
  best = Number(memoryStore.getItem('3310-best')) || 0;
} catch {}
let tap = null;
let uppercase = true;
let russian = false;
let audioContext;
let toneSession;
let toneFrame;
let toneRequest = 0;

function persist(key, value) {
  try {
    memoryStore.setItem(key, value);
    return true;
  } catch {
    return false;
  }
}

function say(message) {
  announcement.textContent = message;
}

function fill(x,y,w,h,color = '#2b431f') {
  pixel.fillStyle = color;
  pixel.fillRect(x,y,w,h);
}

function clearPixels() {
  pixel.clearRect(0,0,canvas.width,canvas.height);
}

function resetSnake() {
  snake = [[9,3],[8,3],[7,3],[6,3],[5,3],[5,4],[5,5],[4,5],[3,5]];
  food = [15,2];
  direction = [1,0];
  nextDirection = direction;
  score = 0;
  gameState = 'ready';
}

function drawSnake() {
  clearPixels();
  fill(1,1,82,30,'#95b658');
  fill(2,2,80,28,'#bbd776');
  for (let x=0; x<columns; x++) {
    for (let y=0; y<rows; y++) fill(3+x*4,3+y*4,1,1,'#a9c467');
  }
  for (const [x,y] of snake) fill(2+x*4,2+y*4,4,4);
  const [headX,headY] = snake[0];
  fill(3+headX*4+(direction[0]>0),3+headY*4+(direction[1]>0),1,1,'#cde781');
  if (food) {
    const [x,y] = food;
    fill(3+x*4,2+y*4,2,4);
    fill(2+x*4,3+y*4,4,2);
  }
  title.textContent = gameState === 'ready' ? 'ЗМЕЙКА' : 'СЧЁТ ' + score + ' / ' + best;
  action.textContent = {ready:'СТАРТ', playing:'ПАУЗА', paused:'ПРОДОЛЖИТЬ', over:'СНОВА?', won:'ПОБЕДА!'}[gameState];
}

function step() {
  direction = nextDirection;
  const head = [snake[0][0]+direction[0],snake[0][1]+direction[1]];
  const [x,y] = head;
  const eats = food && x === food[0] && y === food[1];
  const body = eats ? snake : snake.slice(0,-1);
  if (x < 0 || y < 0 || x >= columns || y >= rows || body.some(([bx,by]) => x === bx && y === by)) {
    finishSnake('over', 'Игра окончена');
    return;
  }
  snake.unshift(head);
  if (eats) {
    score++;
    if (score > best) {
      best = score;
      persist('3310-best', best);
    }
    const empty = [];
    for (let row=0; row<rows; row++) {
      for (let col=0; col<columns; col++) {
        if (!snake.some(([sx,sy]) => sx === col && sy === row)) empty.push([col,row]);
      }
    }
    food = empty[Math.floor(Math.random()*empty.length)];
    if (!food) {
      finishSnake('won', 'Победа');
      return;
    }
  } else {
    snake.pop();
  }
  drawSnake();
}

function finishSnake(state, message) {
  clearInterval(gameTimer);
  gameState = state;
  drawSnake();
  say(message + '. Счёт ' + score);
}

function snakeKey(key) {
  if (key === 'C') {
    clearInterval(gameTimer);
    resetSnake();
  } else if (key === 'OK') {
    if (gameState === 'playing') {
      clearInterval(gameTimer);
      gameState = 'paused';
    } else {
      if (gameState !== 'paused') resetSnake();
      gameState = 'playing';
      gameTimer = setInterval(step, 185);
    }
  } else if (gameState === 'playing' && directions[key]) {
    const target = directions[key];
    if (direction[0] !== -target[0] || direction[1] !== -target[1]) nextDirection = target;
  }
  drawSnake();
}

function drawSms() {
  title.textContent = russian ? 'SMS / РУС' : 'SMS / LAT';
  action.textContent = 'СОХРАНИТЬ';
  smsText.textContent = draft ? draft + '▮' : 'Введите сообщение…';
  smsText.scrollTop = smsText.scrollHeight;
  smsCount.textContent = [...draft].length + '/160';
}

function smsKey(key) {
  if (key === 'OK') {
    tap = null;
    const saved = persist('3310-draft', draft);
    action.textContent = saved ? 'СОХРАНЕНО' : 'В ЭТОМ СЕАНСЕ';
    say(saved ? 'Черновик SMS сохранён' : 'Черновик доступен в текущем сеансе');
    return;
  }
  if (key === 'C') {
    draft = [...draft].slice(0,-1).join('');
    tap = null;
  } else if (key === 'UP' || key === 'DOWN') {
    russian = !russian;
    tap = null;
  } else if (key === '#') {
    uppercase = !uppercase;
    tap = null;
  } else if (/^[0-9*]$/.test(key)) {
    const alphabet = russian ? russianLetters : letters;
    const options = key === '*' ? '+-@' : alphabet[Number(key)];
    const time = performance.now();
    const repeat = tap?.key === key && time - tap.time < 850 && options.length > 1;
    const index = repeat ? (tap.index+1) % options.length : 0;
    const letter = uppercase ? options[index] : options[index].toLowerCase();
    if (repeat || [...draft].length < 160) {
      if (repeat) draft = [...draft].slice(0,-1).join('');
      draft += letter;
      tap = {key,index,time};
    }
  } else {
    return;
  }
  drawSms();
}

// Original monophonic cue. The visualizer uses the same note timings as playback.
const notes = [[659,0.16],[0,0.07],[523,0.13],[784,0.23],[0,0.08],[698,0.12],
  [440,0.19],[0,0.10],[587,0.12],[523,0.15],[784,0.38]];
const barHeights = [3,5,8,12,17,23,18,12,8,15,25,30,23,14,8,12,17,11,7,4];

function drawTone(index = -1, frequency = 0, phase = 0) {
  clearPixels();
  for (let i=0; i<barHeights.length; i++) {
    const wave = frequency ? .65 + .35*Math.sin(i*.73 + index*.9 + phase*8) : 0;
    const height = index < 0 ? barHeights[i] : Math.max(2,Math.round(barHeights[i]*wave));
    fill(3+i*4,Math.floor(16-height/2),2,height,index < 0 ? '#48602e' : '#263d1b');
  }
}

function stopTone() {
  toneRequest++;
  cancelAnimationFrame(toneFrame);
  if (toneSession) {
    toneSession.oscillators.forEach(oscillator => oscillator.stop());
    toneSession = null;
  }
  if (mode === 'tone') {
    title.textContent = 'РИНГТОН';
    action.textContent = 'ИГРАТЬ';
    drawTone();
  }
}

async function playTone() {
  const request = ++toneRequest;
  action.textContent = 'СТОП';
  try {
    audioContext ||= new AudioContext();
    await audioContext.resume();
    if (request !== toneRequest || mode !== 'tone') return;

    const start = audioContext.currentTime + .035;
    let offset = 0;
    const oscillators = [];
    const timeline = notes.map(([frequency, duration]) => {
      const entry = {frequency, start:offset, end:offset+duration};
      if (frequency) {
        const oscillator = audioContext.createOscillator();
        const gain = audioContext.createGain();
        const time = start+offset;
        oscillator.type = 'square';
        oscillator.frequency.value = frequency;
        gain.gain.setValueAtTime(0,time);
        gain.gain.linearRampToValueAtTime(.05,time+.012);
        gain.gain.setValueAtTime(.05,time+duration-.035);
        gain.gain.linearRampToValueAtTime(0,time+duration-.01);
        oscillator.connect(gain).connect(audioContext.destination);
        oscillator.onended = () => { oscillator.disconnect(); gain.disconnect(); };
        oscillator.start(time);
        oscillator.stop(time+duration);
        oscillators.push(oscillator);
      }
      offset += duration;
      return entry;
    });
    toneSession = {oscillators};
    title.textContent = 'МОНО / PLAY';
    say('Воспроизведение рингтона');

    function animate() {
      const elapsed = audioContext.currentTime-start;
      if (elapsed >= offset) {
        toneSession = null;
        stopTone();
        return;
      }
      const index = timeline.findIndex(note => elapsed < note.end);
      const note = timeline[index];
      drawTone(index,note.frequency,elapsed-note.start);
      toneFrame = requestAnimationFrame(animate);
    }
    animate();
  } catch {
    if (request !== toneRequest) return;
    stopTone();
    action.textContent = 'ПОВТОРИТЬ';
    say('Не удалось включить звук');
  }
}

function chooseMode(next) {
  if (gameState === 'playing') {
    clearInterval(gameTimer);
    gameState = 'paused';
  }
  stopTone();
  tap = null;
  mode = next;
  for (const button of document.querySelectorAll('[data-mode]')) {
    const selected = button.dataset.mode === mode;
    button.classList.toggle('active',selected);
    button.setAttribute('aria-pressed',selected);
  }
  canvas.hidden = mode === 'sms';
  smsScreen.hidden = mode !== 'sms';
  canvas.setAttribute('aria-label',mode === 'tone' ? 'Визуализатор рингтона' : 'Поле Змейки');
  hint.textContent = hints[mode];
  if (mode === 'snake') drawSnake();
  if (mode === 'sms') drawSms();
  if (mode === 'tone') stopTone();
}

function handleKey(key) {
  if (mode === 'snake') snakeKey(key);
  if (mode === 'sms') smsKey(key);
  if (mode === 'tone') {
    if (key === 'C') stopTone();
    if (key === 'OK') {
      if (action.textContent === 'СТОП') stopTone();
      else playTone();
    }
  }
}

document.querySelectorAll('[data-mode]').forEach(button => {
  button.addEventListener('click', () => {
    if (button.dataset.mode !== mode) chooseMode(button.dataset.mode);
    if (matchMedia('(max-width: 760px)').matches) {
      document.querySelector('.stage').scrollIntoView({block:'start', behavior:matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth'});
    }
  });
});
document.querySelectorAll('[data-key]').forEach(button => {
  button.addEventListener('click', event => {
    handleKey(button.dataset.key);
    if (event.detail) button.blur();
  });
});

const keyMap = {Enter:'OK', Backspace:'C', Escape:'C', ArrowUp:'UP', ArrowDown:'DOWN', ArrowLeft:'LEFT', ArrowRight:'RIGHT'};
document.addEventListener('keydown', event => {
  if (event.ctrlKey || event.altKey || event.metaKey || event.isComposing) return;
  if (event.key === 'Enter' && event.target.closest('button:not(.feature.active),a')) {
    if (event.repeat) event.preventDefault();
    return;
  }
  const key = keyMap[event.key] || event.key;
  if (Object.hasOwn(directions,key) || Object.values(keyMap).includes(key) || /^[0-9*#]$/.test(key)) {
    if (event.key.startsWith('Arrow') && mode !== 'snake' &&
        !(mode === 'sms' && (key === 'UP' || key === 'DOWN'))) return;
    event.preventDefault();
    if (!event.repeat || key === 'C') handleKey(key);
    const button = Array.from(document.querySelectorAll('[data-key]')).find(item => item.dataset.key === key);
    if (button) {
      button.classList.add('pressed');
      setTimeout(() => button.classList.remove('pressed'), 120);
    }
  } else if (mode === 'sms' && /^[\p{L}\p{P} ]$/u.test(event.key) && event.key !== ' ') {
    tap = null;
    if ([...draft].length < 160) draft += event.key;
    drawSms();
  } else if (mode === 'sms' && event.key === ' ' && !event.target.closest('button,a')) {
    event.preventDefault();
    smsKey('0');
  }
});

resetSnake();
chooseMode('snake');
