(() => {
  const canvas = document.getElementById('game');
  const ctx = canvas.getContext('2d');
  const size = 12, cols = 20, rows = 13;
  let snake, food, direction, queued, score, timer, running = false, over = false;
  const status = document.getElementById('game-status');
  function reset() { clearInterval(timer); running = false; over = false; score = 0; direction = {x:1,y:0}; queued = direction; snake = [{x:7,y:6},{x:6,y:6},{x:5,y:6}]; food = {x:14,y:6}; draw(); status.textContent = 'Счёт: 0 · Нажмите «Старт»'; }
  function draw() { ctx.fillStyle='#a9bb89'; ctx.fillRect(0,0,canvas.width,canvas.height); ctx.fillStyle='#263622'; ctx.fillRect(food.x*size,food.y*size,size-2,size-2); snake.forEach((p,i)=>{ctx.fillStyle=i?'#52683e':'#243222';ctx.fillRect(p.x*size,p.y*size,size-1,size-1)}); }
  function tick() { direction = queued; const head={x:snake[0].x+direction.x,y:snake[0].y+direction.y}; if(head.x<0||head.x>=cols||head.y<0||head.y>=rows||snake.some(p=>p.x===head.x&&p.y===head.y)){clearInterval(timer);running=false;over=true;status.textContent=`Игра окончена · Счёт: ${score} · Нажмите «Заново»`;return} snake.unshift(head); if(head.x===food.x&&head.y===food.y){score++;let x,y;do{x=Math.floor(Math.random()*cols);y=Math.floor(Math.random()*rows)}while(snake.some(p=>p.x===x&&p.y===y));food={x,y}}else snake.pop();draw();status.textContent=`Счёт: ${score}`; }
  function start(){if(running)return;if(over)reset();running=true;status.textContent=`Счёт: ${score} · Игра идёт`;timer=setInterval(tick,145)}
  function pause(){if(!running)return;clearInterval(timer);running=false;status.textContent=`Пауза · Счёт: ${score}`}
  function setDirection(x,y){if(x!==-direction.x||y!==-direction.y)queued={x,y};}
  document.getElementById('start-game').onclick=start; document.getElementById('pause-game').onclick=pause; document.getElementById('restart-game').onclick=reset;
  const dirs={ArrowUp:[0,-1],w:[0,-1],ArrowDown:[0,1],s:[0,1],ArrowLeft:[-1,0],a:[-1,0],ArrowRight:[1,0],d:[1,0]};
  document.addEventListener('keydown',e=>{if(dirs[e.key]&&document.getElementById('snake-panel').classList.contains('active')){e.preventDefault();setDirection(...dirs[e.key])}else if(e.key===' '&&document.getElementById('snake-panel').classList.contains('active')){e.preventDefault();running?pause():start()}else if(e.key==='Enter'&&document.activeElement===document.body)start()});
  document.querySelectorAll('.softkeys button').forEach(b=>b.onclick=()=>{document.querySelectorAll('.app-panel').forEach(p=>{p.hidden=p.id!==b.dataset.panel;p.classList.toggle('active',p.id===b.dataset.panel)});});
  [['nav-up',0,-1],['nav-down',0,1],['nav-left',-1,0],['nav-right',1,0]].forEach(([id,x,y])=>document.getElementById(id).onclick=()=>setDirection(x,y)); document.getElementById('nav-select').onclick=start;
  const sms=document.getElementById('sms-text'), phone=document.getElementById('phone-number'); sms.addEventListener('input',()=>document.getElementById('char-count').textContent=`${sms.value.length} / 160`);
  document.getElementById('clear-sms').onclick=()=>{if((sms.value||phone.value)&&!confirm('Очистить номер и сообщение?'))return;sms.value='';phone.value='';document.getElementById('char-count').textContent='0 / 160';document.getElementById('sms-status').textContent='Поля очищены'};
  document.getElementById('send-sms').onclick=()=>{const out=document.getElementById('sms-status');if(!phone.value.trim()||!sms.value.trim()){out.textContent='Введите номер и текст сообщения';return}out.textContent=`SMS готово · ${sms.value.length} символов · ${phone.value.trim()}`};
  let audio=null, oscillators=[]; const ringButton=document.getElementById('ring-toggle'), visual=document.getElementById('visualizer'), ringStatus=document.getElementById('ring-status');
  const notes=[659,587,370,415,554,494,294,330,494,440,277,330,440,370,247,294,370];
  function stopRing(){oscillators.forEach(o=>{try{o.stop()}catch{}});oscillators=[];if(audio){audio.close();audio=null}visual.classList.remove('playing');ringButton.textContent='▶ Слушать';ringButton.setAttribute('aria-label','Воспроизвести классический рингтон');ringStatus.textContent='Воспроизведение остановлено'}
  ringButton.onclick=async()=>{if(audio){stopRing();return}audio=new(window.AudioContext||window.webkitAudioContext)();await audio.resume();visual.classList.add('playing');ringButton.textContent='■ Стоп';ringButton.setAttribute('aria-label','Остановить рингтон');ringStatus.textContent='Рингтон звучит';let t=audio.currentTime;notes.forEach((f,i)=>{const o=audio.createOscillator(),g=audio.createGain();o.type='square';o.frequency.value=f;g.gain.setValueAtTime(.0001,t+i*.19);g.gain.exponentialRampToValueAtTime(.08,t+i*.19+.015);g.gain.exponentialRampToValueAtTime(.0001,t+i*.19+.16);o.connect(g);g.connect(audio.destination);o.start(t+i*.19);o.stop(t+i*.19+.17);oscillators.push(o)});setTimeout(()=>{if(audio)stopRing()},notes.length*190+200)};
  reset();
})();
