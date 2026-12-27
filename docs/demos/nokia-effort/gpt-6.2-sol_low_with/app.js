'use strict';
const lcd = document.querySelector('#lcd');
const ctx = lcd.getContext('2d', { willReadFrequently: true, alpha: false });
const status = document.querySelector('#status');
const ink = '#26351f';
const paper = '#b6c77b';
const menu = ['Змейка', 'Сообщения', 'Рингтон'];
const letters = {1: '.,?!1', 2: 'АБВГ2', 3: 'ДЕЁЖЗ3', 4: 'ИЙКЛ4', 5: 'МНОП5', 6: 'РСТУ6', 7: 'ФХЦЧ7', 8: 'ШЩЪЫ8', 9: 'ЬЭЮЯ9', 0: ' 0'};
let page = 'menu', selected = 0, running = false, lost = false, won = false;
let snake, food, heading, nextHeading, turned, score = 0, best = 0;
let message = '', pending = null, uppercase = true, clearPrompt = false, cursor = 0;
let audio, voice, toneTimer, playing = false, noteIndex = 0, audioRequest = 0, toneError = false;
const motif = [[587,160],[740,110],[880,190],[0,75],[784,130],[659,125],[523,220],[0,110],[659,125],[587,280],[0,220]];
const announce = text => { status.textContent = text; };
function box(x,y,w,h,color=ink) { ctx.fillStyle=color; ctx.fillRect(x,y,w,h); }
function label(text,x,y,size=12,color=ink) {
  ctx.font=`bold ${size}px Arial, sans-serif`;
  ctx.fillStyle=color;
  ctx.fillText(text,x,y);
}
function frame(title, footer) {
  label(title,7,14,13);
  box(166,5,18,8); box(184,7,2,4); box(168,7,14,4,paper); box(169,8,10,2);
  box(6,19,180,1); box(6,107,180,1);
  label(footer,7,121,11);
}
function wrap(text) {
  ctx.font='bold 13px Arial, sans-serif';
  const lines=[];
  let line='';
  for (const char of text) {
    if (ctx.measureText(line+char).width>174) { lines.push(line); line=''; }
    line+=char;
  }
  lines.push(line);
  return lines;
}
function render() {
  box(0,0,192,126,paper);
  if (page==='menu') {
    frame('Меню','Выбрать');
    menu.forEach((item,i)=>{
      const y=26+i*26;
      if (i===selected) box(6,y,180,22);
      label(`${i+1}. ${item}`,12,y+15,13,i===selected?paper:ink);
    });
  }
  if (page==='snake') {
    frame(`Счёт ${score}   Рекорд ${best}`,`${running?'Пауза':lost||won?'Заново':'Старт'}       # Новая игра`);
    ctx.strokeStyle=ink;
    ctx.strokeRect(6.5,23.5,179,79);
    if (food) box(8+food.x*8+2,24+food.y*7+1,4,4);
    snake.forEach(({x,y},i)=>{
      box(8+x*8,24+y*7,7,6);
      if (!i) box(10+x*8,25+y*7,2,2,paper);
    });
    if (!running) {
      box(28,48,136,34); box(30,50,132,30,paper);
      label(won?'Победа!':lost?'Игра окончена':score||turned||snake[0].x!==6?'Пауза':'Змейка',36,63,13);
      label('Стрелки или 2 4 6 8',36,76,11);
    }
  }
  if (page==='sms') {
    frame(`SMS        ${message.length}/70`,clearPrompt?'Да                       C Отмена':'* Аа    # Очистить    C ←');
    if (clearPrompt) {
      label('Очистить черновик?',9,59,14);
    } else {
      const lines=wrap(message.slice(0,cursor)+'▏'+message.slice(cursor));
      const caretLine=lines.findIndex(line=>line.includes('▏'));
      lines.slice(Math.max(0,caretLine-3),Math.max(0,caretLine-3)+4).forEach((line,i)=>label(line,8,37+i*16,13));
      label(uppercase?'АБВ':'абв',8,101,11);
      label('0 — пробел',103,101,11);
    }
  }
  if (page==='tone') {
    frame('Рингтон',playing?'Остановить          C Назад':'Играть                  C Назад');
    label('Ретро-звонок',8,37,14);
    for (let i=0;i<22;i++) {
      const active=playing&&motif[noteIndex][0]>0;
      const h=active?5+Math.round(34*Math.abs(Math.sin((i+1)*.48+noteIndex*1.7))*Math.sin((i+1)*Math.PI/23)):2;
      box(9+i*8,69-Math.floor(h/2),5,h);
    }
    label(toneError?'Звук недоступен':playing?'Воспроизведение':'Оригинальная мелодия',8,100,11);
  }
  const pixels=ctx.getImageData(0,0,192,126);
  const data=pixels.data;
  for(let i=0;i<data.length;i+=4) {
    const dark=data[i+1]<126;
    data[i]=dark?38:182;
    data[i+1]=dark?53:199;
    data[i+2]=dark?31:123;
  }
  ctx.putImageData(pixels,0,0);
}
function placeFood() {
  const free=[];
  for(let y=0;y<11;y++) for(let x=0;x<22;x++) {
    if(!snake.some(part=>part.x===x&&part.y===y)) free.push({x,y});
  }
  food=free.length?free[Math.floor(Math.random()*free.length)]:null;
}
function resetSnake(start=false) {
  snake=[{x:6,y:5},{x:5,y:5},{x:4,y:5}];
  heading=nextHeading={x:1,y:0};
  running=start; lost=won=turned=false; score=0;
  placeFood();
}
function snakeStep() {
  if (!running || page!=='snake') return;
  heading=nextHeading; turned=false;
  const head={x:snake[0].x+heading.x,y:snake[0].y+heading.y};
  const eating=food&&head.x===food.x&&head.y===food.y;
  if(head.x<0||head.x>=22||head.y<0||head.y>=11||snake.slice(0,eating?snake.length:-1).some(part=>part.x===head.x&&part.y===head.y)) {
    running=false; lost=true; announce(`Игра окончена. Счёт ${score}.`);
  } else {
    snake.unshift(head);
    if(eating) {
      score++; best=Math.max(score,best); placeFood();
      if(!food) { running=false; won=true; }
      announce(won?`Победа! Счёт ${score}.`:`Счёт ${score}.`);
    } else snake.pop();
  }
  render();
}
setInterval(snakeStep,155);
function stopTone() {
  audioRequest++;
  playing=false;
  clearTimeout(toneTimer);
  if(voice) { voice.stop(); voice=null; }
}
function playNote() {
  const [frequency,duration]=motif[noteIndex];
  if(frequency) {
    const oscillator=audio.createOscillator();
    const gain=audio.createGain();
    const now=audio.currentTime;
    voice=oscillator;
    oscillator.type='square'; oscillator.frequency.value=frequency;
    gain.gain.setValueAtTime(.001,now);
    gain.gain.exponentialRampToValueAtTime(.055,now+.012);
    gain.gain.exponentialRampToValueAtTime(.001,now+duration/1000-.016);
    oscillator.connect(gain).connect(audio.destination);
    oscillator.onended=()=>{ oscillator.disconnect(); gain.disconnect(); if(voice===oscillator) voice=null; };
    oscillator.start(); oscillator.stop(now+duration/1000);
  }
  render();
  toneTimer=setTimeout(()=>{ noteIndex=(noteIndex+1)%motif.length; playNote(); },duration);
}
async function startTone() {
  const request=++audioRequest;
  try {
    audio ||= new (window.AudioContext||window.webkitAudioContext)();
    await audio.resume();
    if(request!==audioRequest||page!=='tone') return;
    playing=true; toneError=false; noteIndex=0;
    announce('Воспроизведение рингтона.'); playNote();
  } catch {
    if(request!==audioRequest) return;
    toneError=true; announce('Звук недоступен.'); render();
  }
}
function insert(text) {
  if(message.length>=70) { announce('Достигнут предел в 70 символов.'); return false; }
  message=message.slice(0,cursor)+text+message.slice(cursor);
  cursor++;
  return true;
}
function smsKey(key) {
  if(clearPrompt) {
    if(key==='ok') { message=''; cursor=0; announce('Черновик очищен.'); }
    if(key==='ok'||key==='back') clearPrompt=false;
    return;
  }
  if(key in letters) {
    const options=uppercase?letters[key]:letters[key].toLowerCase();
    const now=performance.now();
    if(pending?.key===key&&now-pending.time<850) {
      const index=(pending.index+1)%options.length;
      message=message.slice(0,cursor-1)+options[index]+message.slice(cursor);
      pending={key,index,time:now};
    } else {
      pending=insert(options[0])?{key,index:0,time:now}:null;
    }
    if(message) announce(`${message.length} из 70. ${message}`);
    return;
  }
  pending=null;
  if(key==='*') { uppercase=!uppercase; announce(uppercase?'Верхний регистр.':'Нижний регистр.'); }
  if(key==='#'&&message) { clearPrompt=true; announce('Очистить черновик? Enter подтверждает, Esc отменяет.'); }
  if(key==='left'||key==='up') cursor=Math.max(0,cursor-1);
  if(key==='right'||key==='down') cursor=Math.min(message.length,cursor+1);
  if(key==='delete' || (key==='back'&&message)) {
    const index=key==='delete'?cursor:cursor-1;
    if(index>=0&&index<message.length) {
      message=message.slice(0,index)+message.slice(index+1);
      if(key==='back') cursor--;
      announce(message||'Пустой черновик.');
    } else if(key==='back') leavePage();
  } else if(key==='ok'||key==='back'||key==='exit') leavePage();
  if(key.startsWith('text:')&&insert(key.slice(5))) announce(`${message.length} из 70. ${message}`);
}
function leavePage() {
  running=false; clearPrompt=false; pending=null; stopTone();
  page='menu'; announce(`Меню. ${menu[selected]}.`);
}
function openPage() {
  page=['snake','sms','tone'][selected];
  if(page==='snake') resetSnake();
  if(page==='tone') toneError=false;
  announce(page==='sms'?'Черновик SMS. Набирайте кнопками или буквами. Enter сохраняет черновик и открывает меню.':menu[selected]);
}
const directions={up:{x:0,y:-1},down:{x:0,y:1},left:{x:-1,y:0},right:{x:1,y:0}};
const gameKeys={2:'up',4:'left',6:'right',8:'down'};
function press(key) {
  if(key==='power') {
    if(page==='off') leavePage();
    else { leavePage(); page='off'; announce('Телефон выключен.'); }
  } else if(page==='menu') {
    if(key==='ok') openPage();
    else if(/^[123]$/.test(key)) { selected=Number(key)-1; openPage(); }
    else if(key in directions) {
      selected=(selected+(key==='up'||key==='left'?2:1))%3;
      announce(menu[selected]);
    }
  } else if(page==='sms') smsKey(key);
  else if(page!=='off') {
    if(key==='back'||key==='exit') leavePage();
    else if(page==='tone'&&key==='ok') {
      if(playing) { stopTone(); announce('Рингтон остановлен.'); }
      else startTone();
    } else if(page==='snake') {
      if(key==='#'||((lost||won)&&(key==='ok'||key==='5'))) { resetSnake(true); announce('Новая игра.'); }
      else if(key==='ok'||key==='5') { running=!running; announce(running?'Игра идёт.':'Пауза.'); }
      else {
        const direction=directions[gameKeys[key]||key];
        if(running&&!turned&&direction&&heading.x+direction.x!==0&&heading.y+direction.y!==0) {
          nextHeading=direction; turned=true;
        } else if(running&&!turned&&direction&&heading.x*direction.x+heading.y*direction.y===0) {
          nextHeading=direction; turned=true;
        }
      }
    }
  }
  render();
}
const buttons=[...document.querySelectorAll('button[data-key]')];
buttons.forEach(button=>button.addEventListener('click',()=>press(button.dataset.key)));
const shortcuts={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',Enter:'ok',' ':'ok',Escape:'exit',Backspace:'back',Delete:'delete',F2:'power'};
window.addEventListener('keydown',event=>{
  if(event.ctrlKey||event.metaKey||event.altKey) return;
  if((event.key==='Enter'||event.key===' ')&&event.target instanceof HTMLButtonElement) return;
  let key=shortcuts[event.key];
  if(page==='sms'&&event.key===' ') key='text: ';
  if(page==='sms'&&event.key==='Escape'&&clearPrompt) key='back';
  if(!key&&/^[0-9*#]$/.test(event.key)) key=event.key;
  if(!key&&page==='sms'&&/^[а-яёa-z.,!?-]$/i.test(event.key)) key=`text:${event.key}`;
  if(!key) return;
  event.preventDefault();
  if(event.repeat&&['ok','power','#','*','exit'].includes(key)) return;
  press(key);
  const button=buttons.find(item=>item.dataset.key===key);
  if(button) {
    button.classList.add('pressed');
    setTimeout(()=>button.classList.remove('pressed'),115);
  }
});
render();
announce('Меню. Змейка.');
