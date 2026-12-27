const screen = document.querySelector('#screen');
const soft = document.querySelector('#soft');
const keys = document.querySelector('#keys');
const labels = ['', 'АБВГ','ДЕЁЖЗ','ИЙКЛ','МНОП','РСТУ','ФХЦЧ','ШЩЪЫ','ЬЭЮЯ'];
let mode, timer, audio, playing = false, voices = [], draft = '', tap = null;
let snake, food, direction, nextDirection, score, canvas;
const vectors = {ArrowUp:[0,-1],ArrowDown:[0,1],ArrowLeft:[-1,0],ArrowRight:[1,0]};
for (const key of '123456789*0#') {
  const button = document.createElement('button');
  button.dataset.key = key;
  button.innerHTML = key + '<small>' + (labels[Number(key)-1] || '') + '</small>';
  keys.append(button);
}
function stop() {
  clearInterval(timer);
  timer = null;
  voices.forEach(voice => voice.stop());
  voices = [];
  playing = false;
}
function openMode(value) {
  stop();
  mode = value;
  tap = null;
  document.querySelector('#mode').textContent = {snake:'SNAKE',sms:'MESSAGES',tone:'RINGTONE'}[mode];
  document.querySelectorAll('[data-mode]').forEach(button => {
    const active = button.dataset.mode === mode;
    button.classList.toggle('active', active);
    button.setAttribute('aria-pressed', active);
  });
  if (mode === 'snake') snakeTitle();
  if (mode === 'sms') {
    screen.innerHTML = '<textarea class="sms" maxlength="160" aria-label="Текст SMS" placeholder="Введите сообщение"></textarea><div class="pixel-sub" id="count"></div>';
    const field = screen.querySelector('textarea');
    field.value = draft;
    field.oninput = () => { draft = field.value; tap = null; count(); };
    count();
    soft.textContent = 'ГОТОВО';
  }
  if (mode === 'tone') toneScreen();
}
function count() {
  const counter = document.querySelector('#count');
  if (counter) counter.textContent = draft.length + ' / 160';
}
function snakeTitle(result) {
  screen.innerHTML = '<div class="pixel-title">' + (result ? 'ФИНИШ' : 'SNAKE') + '</div><div class="pixel-sub">' + (result ? 'СЧЁТ: '+score : '▰ ▰ ▰ ▪') + '</div>';
  soft.textContent = result ? '↵ СНОВА' : '↵ ИГРАТЬ';
}
function startSnake() {
  snake = [[6,5],[5,5],[4,5]];
  direction = nextDirection = vectors.ArrowRight;
  score = 0;
  screen.innerHTML = '<canvas width="160" height="90" aria-label="Поле Змейки"></canvas>';
  canvas = screen.querySelector('canvas');
  food = [12,5];
  draw();
  timer = setInterval(step, 165);
}
function draw() {
  const ctx = canvas.getContext('2d');
  ctx.clearRect(0,0,160,90);
  ctx.fillStyle = '#293c1a';
  snake.forEach(([x,y]) => ctx.fillRect(x*10+1,y*10+1,8,8));
  if (food) ctx.fillRect(food[0]*10+3,food[1]*10+3,4,4);
  soft.textContent = 'СЧЁТ ' + score + ' · ПАУЗА';
}
function step() {
  direction = nextDirection;
  const x = snake[0][0]+direction[0], y = snake[0][1]+direction[1];
  const eating = x === food[0] && y === food[1];
  if (x<0 || x>=16 || y<0 || y>=9 || snake.slice(0,eating ? snake.length : -1).some(([a,b]) => a===x && b===y)) {
    stop();
    canvas = null;
    snakeTitle(true);
    return;
  }
  snake.unshift([x,y]);
  if (!eating) snake.pop();
  else {
    score++;
    const free = Array.from({length:144},(_,i)=>[i%16,Math.floor(i/16)]).filter(([a,b]) => !snake.some(([c,d])=>a===c && b===d));
    if (!free.length) {
      stop();
      canvas = null;
      snakeTitle(true);
      return;
    }
    food = free[Math.floor(Math.random()*free.length)];
  }
  draw();
}
function toneScreen() {
  screen.innerHTML = '<div class="bars' + (playing ? ' playing' : '') + '">' + [16,25,17,33,39,24,46,34,23,43,32,19,27,12].map((height,i)=>'<i style="height:'+height+'px;animation-delay:-'+i*71+'ms"></i>').join('') + '</div><div class="pixel-sub">MONO · 8 BIT</div>';
  soft.textContent = playing ? '■ СТОП' : '▶ СЛУШАТЬ';
}
function playTone() {
  audio ||= new AudioContext();
  audio.resume();
  const notes = [76,72,79,74,69,73,76,81,77,72,74,69];
  let time = audio.currentTime;
  const length = [1,1,2,1,2,1,1,2,1,1,2,3];
  notes.forEach((note,i)=>{
    const oscillator = audio.createOscillator(), gain = audio.createGain();
    oscillator.type = 'square';
    oscillator.frequency.value = 440 * 2**((note-69)/12);
    gain.gain.setValueAtTime(.045,time);
    gain.gain.exponentialRampToValueAtTime(.001,time+length[i]*.12);
    oscillator.connect(gain).connect(audio.destination);
    oscillator.start(time);
    oscillator.stop(time+length[i]*.12);
    voices.push(oscillator);
    time += length[i]*.14;
  });
  playing = true;
  toneScreen();
  timer = setTimeout(()=>{stop();toneScreen();}, (time-audio.currentTime)*1000);
}
function select() {
  if (mode === 'snake') {
    if (timer) {
      stop();
      soft.textContent = '↵ ПРОДОЛЖИТЬ';
    } else if (canvas && canvas.isConnected) {
      draw();
      timer = setInterval(step,165);
    } else startSnake();
  } else if (mode === 'tone') {
    if (playing) { stop(); toneScreen(); }
    else playTone();
  } else {
    tap = null;
    screen.querySelector('textarea').blur();
    document.querySelector('#count').textContent = draft.length ? 'Черновик сохранён' : '0 / 160';
  }
}
function back() {
  if (mode === 'sms') {
    const field = screen.querySelector('textarea');
    draft = draft.slice(0,-1);
    field.value = draft;
    tap = null;
    count();
  } else openMode(mode);
}
function input(key) {
  if (mode === 'snake') {
    const vector = vectors[key] || vectors[{2:'ArrowUp',4:'ArrowLeft',6:'ArrowRight',8:'ArrowDown'}[key]];
    if (vector && !(vector[0] === -direction?.[0] && vector[1] === -direction?.[1])) nextDirection = vector;
  } else if (mode === 'sms') {
    const chars = labels[Number(key)-1] || {0:' ',1:'.?!1','*':'*','#':'#'}[key];
    if (!chars) return;
    const now = Date.now();
    const repeat = tap?.key === key && now-tap.time < 800;
    if (!repeat && draft.length >=160) return;
    const index = repeat ? (tap.index+1)%chars.length : 0;
    draft = (repeat ? draft.slice(0,-1) : draft) + chars[index];
    tap = {key,time:now,index};
    screen.querySelector('textarea').value = draft;
    count();
  }
}
document.querySelectorAll('[data-mode]').forEach(button => button.onclick = () => openMode(button.dataset.mode));
document.querySelectorAll('[data-key]').forEach(button => button.onclick = () => input(button.dataset.key));
soft.onclick = document.querySelector('#select').onclick = select;
document.querySelector('#back').onclick = back;
document.addEventListener('keydown', event => {
  if (event.key === 'Enter') {
    if (event.target.matches('button')) return;
    event.preventDefault();
    select();
  } else if (event.target.matches('textarea')) return;
  else if (event.key === 'Escape' || event.key === 'Backspace') {
    event.preventDefault();
    back();
  } else if (vectors[event.key] || /^[0-9*#]$/.test(event.key)) {
    event.preventDefault();
    input(event.key);
  }
});
openMode('snake');
