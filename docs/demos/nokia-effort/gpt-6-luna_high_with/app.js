(() => {
  const canvas = document.getElementById('pixel-screen');
  const ctx = canvas.getContext('2d', { willReadFrequently: true });
  const W = canvas.width, H = canvas.height, BG = '#a4b37a', FG = '#1d2919';
  const live = document.getElementById('live-status');
  const leftLabel = document.getElementById('left-label'), rightLabel = document.getElementById('right-label');
  let mode = 'home', menuIndex = 0, snake = [], food = {}, direction = {x:1,y:0}, nextDir = direction, score = 0, timer = null, paused = true, message = '', toneTimer = null, phase = 0;
  const menus = ['Змейка','Сообщения','Рингтон'];
  function pixelText(text,x,y,size=10,align='left'){ctx.font=`bold ${size}px Arial`;ctx.textAlign=align;ctx.textBaseline='top';ctx.fillStyle=FG;ctx.fillText(text,x,y)}
  function pixelRect(x,y,w,h){ctx.fillStyle=FG;ctx.fillRect(x,y,w,h)}
  function draw(){
    ctx.fillStyle=BG;ctx.fillRect(0,0,W,H);
    if(mode==='home'){pixelText('NOKIA',80,13,15,'center');pixelText('ЧЕМ ПОМОЧЬ?',80,39,10,'center');menus.forEach((m,i)=>{if(i===menuIndex)pixelRect(22,58+i*14,116,12);ctx.fillStyle=i===menuIndex?BG:FG;pixelText(`${i+1}. ${m}`,29,59+i*14,9)});}
    if(mode==='snake'){pixelText('ЗМЕЙКА',5,2,10);pixelText(`СЧЁТ ${score}`,155,3,9,'right');pixelRect(4,16,152,1);for(const p of snake)pixelRect(p.x*6+5,p.y*6+19,5,5);pixelRect(food.x*6+5,food.y*6+19,5,5);if(paused){pixelRect(28,47,104,24);ctx.fillStyle=BG;pixelText(message||'ПАУЗА',80,50,10,'center');pixelText('OK — играть',80,62,8,'center');}}
    if(mode==='sms'){pixelText('НОВОЕ SMS',5,4,10);pixelRect(4,19,152,1);wrapText(message||'Введите текст…',6,25,148,10);pixelText(`${message.length}/160`,155,91,9,'right');pixelText('КЛАВИАТУРА: ТЕКСТ',5,101,7);}
    if(mode==='ring'){pixelText('РИНГТОН NOKIA',5,4,10);pixelText(toneTimer?'ЗВУК ВКЛЮЧЁН':'ВИЗУАЛИЗАТОР',5,18,8);for(let i=0;i<16;i++){let height=toneTimer?3+Math.abs(Math.sin(phase+i*.55))*42:3;pixelRect(8+i*9,86-height,5,height)}pixelText('Нокия • классика',80,93,9,'center');pixelText(toneTimer?'OK — стоп':'OK — слушать',80,104,8,'center');}
    // Threshold the complete canvas so the LCD always contains exactly two colours.
    const image=ctx.getImageData(0,0,W,H), data=image.data;
    for(let i=0;i<data.length;i+=4){const dark=data[i]<100&&data[i+1]<125&&data[i+2]<100;data[i]=dark?29:164;data[i+1]=dark?41:179;data[i+2]=dark?25:122;data[i+3]=255;}ctx.putImageData(image,0,0);
    leftLabel.textContent=mode==='home'?'Меню':mode==='sms'?'Отправить':'Выбрать';rightLabel.textContent=mode==='home'?'Выход':'Назад';
  }
  function wrapText(text,x,y,maxWidth,lineHeight){ctx.font='bold 10px Arial';ctx.fillStyle=FG;let line='',yy=y;for(const word of (text||'').split(' ')){const test=line?line+' '+word:word;if(ctx.measureText(test).width>maxWidth&&line){ctx.fillText(line,x,yy);line=word;yy+=lineHeight;}else line=test;}if(line)ctx.fillText(line,x,yy);}
  function announce(s){live.textContent=s;}
  function enter(){if(mode==='home'){if(menuIndex===0)startSnake();else if(menuIndex===1){mode='sms';message='';draw();announce('Редактор нового SMS');}else{mode='ring';draw();announce('Визуализатор рингтона');}}else if(mode==='snake'){if(!snake.length)startSnake();else{paused=!paused;message=paused?'ПАУЗА':'';draw();}}else if(mode==='ring'){if(toneTimer){clearInterval(toneTimer);toneTimer=null;}else{phase=0;toneTimer=setInterval(()=>{phase+=.8;draw();},100);try{const Audio=window.AudioContext||window.webkitAudioContext;if(Audio){const a=new Audio(),o=a.createOscillator(),g=a.createGain();o.type='square';o.frequency.value=880;g.gain.value=.035;o.connect(g);g.connect(a.destination);o.start();toneTimer.audio={o,a};}}catch{} }draw();announce(toneTimer?'Рингтон включён':'Рингтон остановлен');}else if(mode==='sms'){announce('SMS готово к отправке');message=message.slice(0,160);draw();}}
  function stopTone(){if(toneTimer){clearInterval(toneTimer);if(toneTimer.audio){toneTimer.audio.o.stop();toneTimer.audio.a.close();}toneTimer=null;}}
  function startSnake(){stopTone();mode='snake';snake=[{x:8,y:7},{x:7,y:7},{x:6,y:7}];direction={x:1,y:0};nextDir=direction;score=0;paused=false;message='';placeFood();clearInterval(timer);timer=setInterval(tick,145);draw();announce('Змейка запущена. Стрелки для управления.');}
  function placeFood(){food={x:Math.floor(Math.random()*24),y:Math.floor(Math.random()*13)}}
  function tick(){if(paused)return;direction=nextDir;const head={x:(snake[0].x+direction.x+24)%24,y:(snake[0].y+direction.y+13)%13};if(snake.some(p=>p.x===head.x&&p.y===head.y)){paused=true;message='ИГРА ОКОНЧЕНА';announce(`Игра окончена. Счёт ${score}`);draw();return;}snake.unshift(head);if(head.x===food.x&&head.y===food.y){score++;placeFood()}else snake.pop();draw();}
  function steer(x,y){if(mode==='snake'&&!paused&&!(x===-direction.x&&y===-direction.y))nextDir={x,y};}
  function back(){stopTone();if(mode==='snake'){clearInterval(timer);timer=null;}mode='home';draw();announce('Главное меню');}
  function pressKey(key){if(mode==='sms'){if(key==='0')message+=' ';else if(key==='*')message=message.slice(0,-1);else if(/[1-9]/.test(key))message+=key;message=message.slice(0,160);draw();return;}if(key==='2')steer(0,-1);if(key==='8')steer(0,1);if(key==='4')steer(-1,0);if(key==='6')steer(1,0);}
  document.getElementById('nav-up').onclick=()=>mode==='home'?(menuIndex=(menuIndex+menus.length-1)%menus.length,draw()):steer(0,-1);
  document.getElementById('nav-down').onclick=()=>mode==='home'?(menuIndex=(menuIndex+1)%menus.length,draw()):steer(0,1);
  document.getElementById('nav-left').onclick=()=>steer(-1,0);document.getElementById('nav-right').onclick=()=>steer(1,0);document.getElementById('nav-ok').onclick=enter;
  document.getElementById('soft-left').onclick=enter;document.getElementById('soft-right').onclick=back;
  document.querySelectorAll('[data-key]').forEach(b=>b.addEventListener('click',()=>pressKey(b.dataset.key)));
  document.addEventListener('keydown',e=>{if(['ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Enter','Escape','Backspace'].includes(e.key))e.preventDefault();if(e.key==='ArrowUp')document.getElementById('nav-up').click();else if(e.key==='ArrowDown')document.getElementById('nav-down').click();else if(e.key==='ArrowLeft')mode==='home'?null:steer(-1,0);else if(e.key==='ArrowRight')mode==='home'?null:steer(1,0);else if(e.key==='Enter')enter();else if(e.key==='Escape')back();else if(e.key==='Backspace')pressKey('*');else if(/^[0-9*#]$/.test(e.key))pressKey(e.key);});
  const clock=()=>document.getElementById('screen-clock').textContent=new Intl.DateTimeFormat('ru-RU',{hour:'2-digit',minute:'2-digit'}).format(new Date());clock();setInterval(clock,30000);draw();
})();