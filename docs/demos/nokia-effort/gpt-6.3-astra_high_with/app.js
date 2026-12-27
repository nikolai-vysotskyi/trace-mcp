'use strict';
const $ = id => document.getElementById(id);
const canvas = $('lcd');
const ctx = canvas.getContext('2d', {willReadFrequently:true});
const W = 168, H = 96;
const paper = '#b8cd8b', ink = '#1c2c21';
const keys = new Map();
const names = ['Змейка','Сообщения','Мелодии'];
const alphabet = ['абв','АБВ','abc','ABC','123'];
const ru = [' 0','.,?!1','абвг2','деёжз3','ийкл4','мноп5','рсту6','фхцч7','шщъы8','ьэюя9'];
const en = [' 0','.,?!1','abc2','def3','ghi4','jkl5','mno6','pqrs7','tuv8','wxyz9'];
const letters = ['','', 'abc','def','ghi','jkl','mno','pqrs','tuv','wxyz'];
let mode = 'menu', menu = 0, sound = true, previous = 'menu';
let mark = 0, audioContext, toneNode, lastClock = '';
let draft = readValue('3310-draft','').slice(0,160), caret = draft.length;
let alphabetIndex = 0, tap = null, option = 0, recipient = '', message = '', returnMode = 'menu';
let best = Number(readValue('3310-best','0')) || 0;
let snake = [], food, direction, queue = [], score = 0, gameTick = 0, won = false;
let song = 0, playing = false, elapsed = 0, started = 0, noteIndex = -1;
const songs = [
  {name:'Классика',beat:148,notes:[76,79,83,0,81,79,74,0,78,81,86,83,79,0,76,0,72,76,79,81,79,76,74,0,71,74,78,76,72,0,0,0]},
  {name:'Капли',beat:172,notes:[84,0,79,0,88,86,0,81,76,0,83,0,79,81,84,0,88,0,83,79,86,0,81,0,79,76,72,0,0,0]},
  {name:'Сигнал',beat:113,notes:[74,74,0,81,81,0,86,0,78,78,0,83,83,0,89,0,81,0,78,81,86,0,81,0,74,0,0,0]}
];
function readValue(key,fallback){try{return memoryStore.getItem(key) ?? fallback}catch{return fallback}}
function saveValue(key,value){try{memoryStore.setItem(key,String(value))}catch{}}
function announce(text){$('status').textContent=text;canvas.setAttribute('aria-label',text)}
function pad(n){return String(n).padStart(2,'0')}
function clockText(){const d=new Date();return `${pad(d.getHours())}:${pad(d.getMinutes())}`}
function rect(x,y,w,h,color=ink){ctx.fillStyle=color;ctx.fillRect(Math.round(x),Math.round(y),Math.round(w),Math.round(h))}
function font(size=13){ctx.font=`bold ${size}px Arial, sans-serif`}
function text(str,x,y,size=13,align='left',color=ink,max=166){font(size);ctx.fillStyle=color;ctx.textAlign=align;ctx.textBaseline='alphabetic';ctx.fillText(String(str),Math.round(x),Math.round(y),max)}
function center(str,y,size=14,max=164){text(str,84,y,size,'center',ink,max)}
function binary(){const pixels=ctx.getImageData(0,0,W,H);const a=pixels.data;for(let i=0;i<a.length;i+=4){const dark=a[i+1]<124;a[i]=dark?28:184;a[i+1]=dark?44:205;a[i+2]=dark?33:139;a[i+3]=255}ctx.putImageData(pixels,0,0)}
function bitmap(rows,x,y,scale=1){rows.forEach((row,j)=>{for(let i=0;i<row.length;i++)if(row[i]==='#')rect(x+i*scale,y+j*scale,scale,scale)})}
function signal(){rect(3,2,2,11);rect(1,2,6,2);for(let i=0;i<4;i++)rect(8+i*4,11-i*3,3,3+i*3);rect(144,3,20,10);rect(146,5,16,6,paper);rect(164,6,2,4);for(let i=0;i<4;i++)rect(147+i*4,5,3,6);center(clockText(),13,13)}
function soft(label){font(13);const width=Math.ceil(ctx.measureText(label).width/2)+7;rect(3,87,Math.max(0,81-width),2);rect(84+width,87,Math.max(0,81-width),2);center(label,93,13,150)}
function arrows(y){for(let i=0;i<6;i++){rect(3+i,y-i,2,i*2+1);rect(163-i,y-i,2,i*2+1)}}
function heading(label){center(label,14,15);rect(2,18,164,2)}
function snakeIcon(){
  const s=3,x=33,y=19;
  const block=(a,b,w,h,c=ink)=>rect(x+a*s,y+b*s,w*s,h*s,c);
  block(0,5,1,4);block(1,7,2,3);block(2,9,6,3);block(6,4,3,7);block(7,2,6,3);block(11,3,3,8);block(12,9,7,3);block(17,5,3,6);block(16,2,7,5);block(17,1,5,1);block(22,3,2,3);block(20,2,1,2,paper);block(22,5,2,1,paper);block(24,5,3,1);block(27,4,1,1);block(27,6,1,1);
  [[3,9],[7,7],[8,3],[12,6],[15,10],[18,8]].forEach(([a,b])=>block(a,b,1,1,paper));
  block(29,5,5,4);block(30,4,3,6);block(31,3,1,2);block(32,2,2,1);block(30,5,1,1,paper);
}
function envelope(x=51,y=24){rect(x,y,66,32);rect(x+3,y+3,60,26,paper);for(let i=0;i<15;i++){rect(x+3+i*2,y+3+i,3,2);rect(x+60-i*2,y+3+i,3,2);rect(x+3+i*2,y+27-i,3,2);rect(x+60-i*2,y+27-i,3,2)}rect(x+29,y+17,8,2)}
function musicIcon(){rect(71,24,4,28);rect(101,19,4,28);for(let i=0;i<8;i++)rect(73+i*4,24-Math.floor(i*.7),4,7);rect(59,47,15,9);rect(62,45,11,13);rect(89,42,15,9);rect(92,40,11,13);bitmap(['##....','..##..','....##','....##','..##..','##....'],112,26,2);bitmap(['##.....','..##...','....##.','.....##','.....##','....##.','..##...','##.....'],124,21,2)}
function drawMenu(){signal();if(menu===0)snakeIcon();if(menu===1)envelope();if(menu===2)musicIcon();arrows(69);center(names[menu],76,19,143);soft('Выбрать')}
function drawStandby(){signal();center('NOKIA',40,17);center(clockText(),68,27);soft('Меню')}
function drawGame(){
  text('Счёт '+score,2,13,13);text('Рек. '+best,166,13,13,'right');rect(0,16,168,1);
  snake.forEach((p,i)=>{const x=p.x*7,y=18+p.y*7;rect(x,y,6,6);if(i===0){const dx=direction.x,dy=direction.y;if(dx){rect(x+(dx>0?4:1),y+1,1,1,paper);rect(x+(dx>0?4:1),y+4,1,1,paper)}else{rect(x+1,y+(dy>0?4:1),1,1,paper);rect(x+4,y+(dy>0?4:1),1,1,paper)}}else{rect(x+2,y+2,2,2,paper)}});
  if(food)bitmap(['...##.','..#...','.####.','######','######','.####.'],food.x*7,18+food.y*7);
  if(mode==='pause'||mode==='over'){
    rect(12,24,144,67);rect(14,26,140,63,paper);
    center(mode==='pause'?'Пауза':won?'Победа!':'Игра окончена',43,16,136);
    center(mode==='pause'?'0 — заново':'Счёт: '+score,61,13);
    center(mode==='pause'?'Продолжить':'Ещё раз',81,14);
  }
}
function wrapSMS(){
  font(14);const lines=[];let line='',start=0;
  for(let i=0;i<draft.length;i++){
    const ch=draft[i];
    if(ch==='\n'){lines.push({text:line,start});line='';start=i+1;continue}
    if(ctx.measureText(line+ch).width>157){lines.push({text:line,start});line='';start=i}
    line+=ch;
  }
  lines.push({text:line,start});return lines;
}
function drawSMS(){
  text('SMS',3,13,13);center(alphabet[alphabetIndex],13,13);text(160-draft.length,165,13,13,'right');rect(2,17,164,1);
  const lines=wrapSMS();let row=0;lines.forEach((line,i)=>{if(line.start<=caret)row=i});
  const first=Math.max(0,row-3);
  lines.slice(first,first+4).forEach((line,i)=>text(line.text,3,31+i*15,14));
  font(14);const l=lines[row],x=3+Math.round(ctx.measureText(l.text.slice(0,caret-l.start)).width),y=31+(row-first)*15;
  rect(Math.min(x,162),y-12,2,14);
  if(tap&&caret>0){const w=Math.ceil(ctx.measureText(draft[caret-1]).width);rect(Math.max(2,x-w),y+1,w,2)}
  if(lines.length>4){rect(165,20,1,57);rect(164,20+Math.round(first/Math.max(1,lines.length-4)*44),3,13)}
  soft('Функции');
}
function drawOptions(){heading('Функции SMS');['Отправить','Очистить','В меню'].forEach((v,i)=>{const y=23+i*18;if(option===i)rect(3,y,162,17);text(v,9,y+13,14,'left',option===i?paper:ink)});soft('Выбрать')}
function drawNumber(){heading('Номер адресата');center(recipient||'Введите номер',47,16,161);center('Демо-отправка',69,12);soft('Далее')}
function drawConfirm(title,subtitle=''){heading('Подтверждение');center(title,43,16,162);if(subtitle)center(subtitle,61,13,161);center('C — отмена',76,12);soft('Да')}
function drawInfo(){heading('Сообщения');center(message,46,16,163);if(mode==='sent')center('Демо • без сети',67,13);soft('ОК')}
function duration(){return songs[song].notes.length*songs[song].beat*2}
function drawTone(){
  const tune=songs[song];center(tune.name,15,16,140);arrows(10);rect(3,19,162,1);
  const n=Math.floor(elapsed/tune.beat),note=tune.notes[n%tune.notes.length],phase=(elapsed%tune.beat)/tune.beat;
  for(let i=0;i<20;i++){
    let height=1;
    if(elapsed>0&&note){const bin=(note-70)*.84;const power=Math.exp(-Math.pow((i-bin)/3.4,2))+.45*Math.exp(-Math.pow((i-(bin+7))/3.2,2));height=Math.max(1,Math.round((1-phase*.68)*(2+power*9+Math.sin(i*2.3+n*1.4)*1.4)))}
    else if(elapsed===0)height=1+Math.round(2.5+2*Math.sin(i*.8)+1.7*Math.sin(i*1.62));
    for(let j=0;j<Math.min(height,10);j++)rect(5+i*8,57-j*3,6,2);
  }
  rect(4,63,160,3);rect(5,64,158,1,paper);rect(4,62,Math.max(2,Math.floor(160*elapsed/duration())),5);
  const time=ms=>'0:'+pad(Math.floor(ms/1000));text(time(elapsed),4,79,11);text(time(duration()),164,79,11,'right');center(playing?'Играет':elapsed?'Пауза':'Готово',79,11);
  soft(playing?'Пауза':elapsed?'Продолжить':'Слушать');
}
function render(){
  rect(0,0,W,H,paper);
  switch(mode){
    case 'menu':drawMenu();break;
    case 'standby':drawStandby();break;
    case 'game':case 'pause':case 'over':drawGame();break;
    case 'exitGame':drawConfirm('Выйти из игры?','Счёт: '+score);break;
    case 'sms':drawSMS();break;
    case 'options':drawOptions();break;
    case 'number':drawNumber();break;
    case 'clear':drawConfirm('Удалить текст?');break;
    case 'send':drawConfirm('Отправить SMS?',recipient);break;
    case 'sent':case 'info':drawInfo();break;
    case 'tone':drawTone();break;
    case 'powerOff':drawConfirm('Выключить?');break;
    case 'off':break;
  }
  binary();
}
function describe(){
  const map={menu:'Меню. '+names[menu]+'. Стрелки для выбора, Enter для запуска.',standby:'Телефон готов. Меню.',game:'Змейка. Счёт '+score+'. Стрелки или 2, 4, 6, 8. Пять — пауза.',pause:'Пауза. Ноль — заново, Enter — продолжить.',over:'Игра окончена. Счёт '+score+'. Enter — ещё раз.',exitGame:'Выйти из игры? Enter — да, C — отмена.',sms:'Создание SMS. '+draft+'. Осталось символов: '+(160-draft.length)+'. Раскладка '+alphabet[alphabetIndex],options:'Функции SMS. '+['Отправить','Очистить','В меню'][option],number:'Номер адресата. '+recipient,clear:'Удалить текст сообщения?',send:'Подтвердить демонстрационную отправку на '+recipient,sent:'Демонстрационное SMS отправлено. Подключения к сети нет.',info:message,tone:'Мелодии. '+songs[song].name+'. '+(playing?'Воспроизведение':elapsed?'Пауза':'Слушать'),powerOff:'Выключить телефон?',off:'Телефон выключен. Нажмите кнопку питания.'};
  announce(map[mode]);
}
function setMode(next){
  if(mode==='sms'&&next!=='sms')finishTap();
  mode=next;updateLabels();hints();render();describe();
}
function home(){stopTone();setMode('menu')}
function info(msg,back){message=msg;returnMode=back;setMode('info')}
function unlockAudio(){
  if(!sound)return;
  try{const AC=window.AudioContext||window.webkitAudioContext;if(!AC)return;if(!audioContext)audioContext=new AC();if(audioContext.state==='suspended')audioContext.resume().catch(()=>{})}catch{}
}
function silence(){if(toneNode){try{toneNode.stop()}catch{}toneNode=null}}
function beep(freq,length=.045,volume=.025,type='sine',music=false){
  if(!sound||!audioContext||audioContext.state==='closed')return;
  try{const t=audioContext.currentTime,osc=audioContext.createOscillator(),gain=audioContext.createGain();osc.type=type;osc.frequency.value=freq;gain.gain.setValueAtTime(.0001,t);gain.gain.exponentialRampToValueAtTime(volume,t+.005);gain.gain.setValueAtTime(volume,t+Math.max(.006,length-.014));gain.gain.exponentialRampToValueAtTime(.0001,t+length);osc.connect(gain);gain.connect(audioContext.destination);osc.start(t);osc.stop(t+length+.01);osc.onended=()=>{osc.disconnect();gain.disconnect()};if(music)toneNode=osc}catch{}
}
$('sound').addEventListener('click',e=>{
  sound=!sound;const b=$('sound');b.setAttribute('aria-pressed',String(sound));b.setAttribute('aria-label',sound?'Выключить звук':'Включить звук');b.querySelector('span').textContent=sound?'Звук вкл.':'Звук выкл.';
  if(!sound)silence();else{unlockAudio();if(playing)noteIndex=-1;else beep(880)}
  if(e.detail)b.blur();
});
function startGame(){
  snake=[{x:10,y:5},{x:9,y:5},{x:8,y:5},{x:7,y:5}];direction={x:1,y:0};food={x:17,y:5};score=0;queue=[];won=false;gameTick=performance.now();setMode('game');
}
function placeFood(){const free=[];for(let y=0;y<11;y++)for(let x=0;x<24;x++)if(!snake.some(p=>p.x===x&&p.y===y))free.push({x,y});food=free[Math.floor(Math.random()*free.length)];if(!food){won=true;setMode('over')}}
function steer(key){
  const dirs={UP:{x:0,y:-1},DOWN:{x:0,y:1},LEFT:{x:-1,y:0},RIGHT:{x:1,y:0}};
  const d=dirs[key],last=queue[queue.length-1]||direction;
  if(d&&queue.length<2&&(last.x*d.x+last.y*d.y===0))queue.push(d);
}
function step(){
  if(queue.length)direction=queue.shift();
  const head={x:(snake[0].x+direction.x+24)%24,y:(snake[0].y+direction.y+11)%11};
  const eats=head.x===food.x&&head.y===food.y;
  if(snake.slice(0,eats?snake.length:snake.length-1).some(p=>p.x===head.x&&p.y===head.y)){beep(155,.24,.045,'square');setMode('over');return}
  snake.unshift(head);
  if(eats){score+=10;beep(1070,.075,.035,'square');if(score>best){best=score;saveValue('3310-best',best)}placeFood();describe()}else snake.pop();
  render();
}
function finishTap(){clearTimeout(mark);tap=null}
function changed(){saveValue('3310-draft',draft);render();describe()}
function insert(value){
  finishTap();const clean=value.replace(/\r/g,'').replace(/[\u0000-\u0009\u000b-\u001f]/g,'').slice(0,160-draft.length);
  if(!clean){beep(180,.12);return}
  draft=draft.slice(0,caret)+clean+draft.slice(caret);caret+=clean.length;changed();
}
function erase(){finishTap();if(caret>0){const n=Array.from(draft.slice(0,caret)).pop().length;draft=draft.slice(0,caret-n)+draft.slice(caret);caret-=n;changed()}else if(!draft)home()}
function tapKey(k){
  if(k==='#'){finishTap();alphabetIndex=(alphabetIndex+1)%alphabet.length;updateLabels();render();describe();return}
  if(alphabetIndex===4&&k!=='*'){insert(k);return}
  let group=k==='*'?'+-:;()@/!"*':(alphabetIndex<2?ru:en)[Number(k)];
  if(alphabetIndex===1||alphabetIndex===3)group=group.toUpperCase();
  if(tap&&tap.key===k){tap.index=(tap.index+1)%group.length;draft=draft.slice(0,caret-1)+group[tap.index]+draft.slice(caret)}else{
    finishTap();if(draft.length>=160){beep(180,.12);return}
    tap={key:k,index:0};draft=draft.slice(0,caret)+group[0]+draft.slice(caret);caret++;
  }
  clearTimeout(mark);mark=setTimeout(()=>{tap=null;if(mode==='sms')render()},850);changed();
}
function stopTone(){playing=false;elapsed=0;noteIndex=-1;silence()}
function toggleTone(){
  if(playing){elapsed=Math.min(duration(),performance.now()-started);playing=false;silence()}
  else{if(elapsed>=duration())elapsed=0;started=performance.now()-elapsed;playing=true;noteIndex=-1}
  hints();render();describe();
}
function changeTone(delta){const resume=playing;stopTone();song=(song+delta+songs.length)%songs.length;if(resume)toggleTone();else{render();describe()}}
function runTone(now){
  elapsed=Math.max(0,now-started);const t=songs[song];
  if(elapsed>=duration()){stopTone();hints();render();describe();return}
  const i=Math.floor(elapsed/t.beat);
  if(i!==noteIndex){noteIndex=i;silence();const midi=t.notes[i%t.notes.length];if(midi)beep(440*Math.pow(2,(midi-69)/12),t.beat*.00083,.037,'square',true)}
  render();
}
function openMenu(){if(menu===0)startGame();else if(menu===1){caret=draft.length;setMode('sms')}else{stopTone();setMode('tone')}}
function power(){
  if(mode==='off'){beep(720,.12,.035);setMode('menu');return}
  if(mode==='powerOff'){setMode(previous);return}
  if(mode==='game')mode='pause';if(mode==='tone'&&playing)toggleTone();previous=mode;setMode('powerOff');
}
function action(k){
  unlockAudio();
  if(k==='POWER'){power();return}
  if(mode==='off')return;
  const ok=k==='OK',back=k==='C'||k==='ESC',up=k==='UP'||k==='LEFT',down=k==='DOWN'||k==='RIGHT',digit=/^[0-9]$/.test(k);
  if(mode!=='game'&&mode!=='tone'&&!playing)beep(ok?885:back?460:680,.029,.018);
  switch(mode){
    case 'menu':
      if(up||down){menu=(menu+(up?2:1))%3;render();describe()}
      else if(ok||k==='5')openMenu();
      else if(['1','2','3'].includes(k)){menu=Number(k)-1;openMenu()}
      else if(back)setMode('standby');
      break;
    case 'standby':if(ok||up||down||back)setMode('menu');else if(digit){menu=1;setMode('sms');insert(k)}break;
    case 'game':
      if(ok||k==='5')setMode('pause');else if(back)setMode('exitGame');else steer(({'2':'UP','4':'LEFT','6':'RIGHT','8':'DOWN'})[k]||k);
      break;
    case 'pause':if(ok||k==='5'){gameTick=performance.now();setMode('game')}else if(k==='0')startGame();else if(back)setMode('exitGame');break;
    case 'over':if(ok||k==='5'||k==='0')startGame();else if(back)home();break;
    case 'exitGame':if(ok)home();else if(back)setMode('pause');break;
    case 'sms':
      if(ok){option=0;setMode('options')}
      else if(k==='ESC')home();else if(k==='C')erase();
      else if(up||down){finishTap();if(up&&caret>0)caret-=Array.from(draft.slice(0,caret)).pop().length;if(down&&caret<draft.length)caret+=Array.from(draft.slice(caret))[0].length;render()}
      else if(digit||k==='#'||k==='*')tapKey(k);
      break;
    case 'options':
      if(up||down){option=(option+(up?2:1))%3;render();describe()}
      else if(back)setMode('sms');
      else if(ok){if(option===0){if(!draft.trim())info('Введите текст','sms');else setMode('number')}else if(option===1){if(draft)setMode('clear');else info('Текст пуст','sms')}else home()}
      break;
    case 'clear':if(ok){draft='';caret=0;saveValue('3310-draft','');setMode('sms')}else if(back)setMode('sms');break;
    case 'number':
      if(digit&&recipient.replace('+','').length<15){recipient+=k;render();describe()}
      else if((k==='*'||k==='+')&&!recipient){recipient='+';render();describe()}
      else if(k==='C'&&recipient){recipient=recipient.slice(0,-1);render();describe()}
      else if(back)setMode('sms');
      else if(ok){if(recipient.replace('+','').length<3)info('Проверьте номер','number');else setMode('send')}
      break;
    case 'send':if(ok){draft='';caret=0;recipient='';saveValue('3310-draft','');message='SMS отправлено';setMode('sent')}else if(back)setMode('number');break;
    case 'sent':if(ok||back)home();break;
    case 'info':if(ok||back)setMode(returnMode);break;
    case 'tone':
      if(up||down)changeTone(up?-1:1);
      else if(ok||k==='5')toggleTone();
      else if(k==='0'){stopTone();toggleTone()}
      else if(back){if(playing||elapsed>0){stopTone();hints();render();describe()}else home()}
      break;
    case 'powerOff':if(ok){stopTone();setMode('off')}else if(back)setMode(previous);break;
  }
}
function keySVG(path,legend,w,h,extra=''){
  return `<svg viewBox="0 0 ${w} ${h}" aria-hidden="true"><path d="${path}" transform="translate(0 3.1)" fill="#0b172b" stroke="#0b1628" stroke-width="5.7" stroke-linejoin="round"/><path d="${path}" transform="translate(0 3.6)" fill="url(#keyEdge)" stroke="#768599" stroke-width="1.5"/><g class="movable"><path d="${path}" fill="url(#keyFace)" stroke="#7b899d" stroke-width="1.5"/><path d="${path}" fill="none" stroke="url(#keyLight)" stroke-width="1.6"/>${extra}<g class="legend">${legend}</g></g></svg>`;
}
function addKey(id,label,x,y,w,h,path,legend,extra=''){
  const button=document.createElement('button');button.type='button';button.className='key';button.dataset.key=id;button.setAttribute('aria-label',label);button.title=label;
  Object.assign(button.style,{left:x/320*100+'%',top:y/732*100+'%',width:w/320*100+'%',height:h/732*100+'%'});
  button.innerHTML=keySVG(path,legend,w,h,extra);$('keys').append(button);keys.set(id,button);
  let timer=0,long=false;
  button.addEventListener('pointerdown',e=>{
    if(e.button!==0)return;long=false;
    if(id==='C'&&mode==='sms'&&draft){timer=setTimeout(()=>{long=true;setMode('clear')},650)}
  });
  ['pointerup','pointercancel','pointerleave'].forEach(ev=>button.addEventListener(ev,()=>clearTimeout(timer)));
  button.addEventListener('click',e=>{clearTimeout(timer);if(!long||e.detail===0)action(id);long=false;if(e.detail)button.blur()});
}
function buildKeys(){
  addKey('OK','Выбрать / подтвердить',91,330,138,55,'M8 3Q69 18 130 3Q136 2 133 10Q128 25 111 37Q94 49 69 49Q44 49 27 37Q10 25 5 10Q2 2 8 3Z','<path d="M49 24Q69 27 89 24" stroke="#738a9d" stroke-width="7" stroke-linecap="round" fill="none"/><path d="M49 23Q69 26 89 23" stroke="url(#blueMark)" stroke-width="5" stroke-linecap="round" fill="none"/>');
  addKey('C','Назад / удалить',24,332,82,79,'M10 3Q24 4 40 15Q60 28 76 52Q85 68 69 71Q51 72 29 60Q10 50 6 34Q2 20 4 10Q5 3 10 3Z','<text x="38" y="46" font-size="25" text-anchor="middle" transform="rotate(27 38 37)">C</text>');
  addKey('UP','Вверх / предыдущий пункт',248,332,48,52,'M38 3Q45 3 45 12Q46 25 41 37Q38 43 34 46L4 22Q19 9 38 3Z','<path d="M18 29L27 15L35 29Z"/>');
  addKey('DOWN','Вниз / следующий пункт',214,357,70,54,'M36 1L66 25Q56 37 40 43Q22 51 9 46Q0 43 6 30Q17 13 36 1Z','<path d="M20 21H39L29 34Z"/>');
  const paths=[
    'M12 3Q38 3 71 13Q82 16 83 26L82 41Q81 50 69 50Q35 49 13 39Q4 35 4 24L4 14Q4 4 12 3Z',
    'M12 5Q43 1 74 5Q84 7 84 17L83 33Q83 43 72 46Q43 51 14 46Q3 43 3 33L2 17Q2 7 12 5Z',
    'M74 3Q48 3 15 13Q4 16 3 26L4 41Q5 50 17 50Q51 49 73 39Q82 35 82 24L82 14Q82 4 74 3Z'
  ];
  const ids=['1','2','3','4','5','6','7','8','9','*','0','#'];
  const ys=[425,486,547,608];
  ids.forEach((id,i)=>{
    const col=i%3,row=Math.floor(i/3),x=[24,117,210][col],y=ys[row]+(col===1?13:0);
    const numSize=id==='*'?32:id==='#'?23:25;
    let legend=`<g transform="rotate(${[8,0,-8][col]} 43 27)"><text x="${id==='0'?31:27}" y="${id==='*'?40:35}" font-size="${numSize}" text-anchor="middle">${id}</text>`;
    if(id==='1')legend+='<g fill="none" stroke="#263c59" stroke-width="2"><circle cx="47" cy="27" r="4"/><circle cx="60" cy="27" r="4"/><path d="M47 31H60"/></g>';
    else if(id==='0')legend+='<path d="M47 25V30H63V25" fill="none" stroke="#263c59" stroke-width="2.2"/>';
    else if(id==='#')legend+='<path d="M48 29L55 21L62 29H58V34H52V29Z"/>';
    else legend+=`<text class="small" x="55" y="33" font-size="${id==='*'?19:14}" text-anchor="middle">${id==='*'?'+':letters[Number(id)]}</text>`;
    legend+='</g>';
    const bumps=id==='5'?'<circle cx="9" cy="25" r="2" fill="#8794a6"/><circle cx="77" cy="25" r="2" fill="#8794a6"/><circle cx="9" cy="24" r="1.3" fill="#fff"/><circle cx="77" cy="24" r="1.3" fill="#fff"/>':'';
    addKey(id,id==='*'?'Звёздочка / символы':id==='#'?'Решётка / раскладка':id,x,y,86,54,paths[col],legend,bumps);
  });
}
function updateLabels(){
  for(let i=2;i<=9;i++){
    const b=keys.get(String(i)),label=b.querySelector('.small');let value=letters[i];
    if(mode==='sms'){value=alphabetIndex===4?'':(alphabetIndex<2?ru:en)[i].slice(0,-1);if(alphabetIndex===1||alphabetIndex===3)value=value.toUpperCase()}
    label.textContent=value;label.setAttribute('font-size',value.length>=5?'10':value.length===4?'11.5':'14');
    const name=String(i)+(value?' '+value:'');b.setAttribute('aria-label',name);b.title=name;
  }
  const okLabel={menu:'Выбрать',game:'Пауза',pause:'Продолжить',over:'Ещё раз',sms:'Функции SMS',tone:playing?'Пауза':'Слушать',standby:'Меню'}[mode]||'Подтвердить';
  keys.get('OK').setAttribute('aria-label',okLabel);keys.get('OK').title=okLabel;
  $('power').setAttribute('aria-label',mode==='off'?'Включить телефон':'Выключить телефон');
}
function hints(){
  let groups=[[['UP','DOWN'],'Листать'],[['OK'],'Выбрать'],[['ESC'],'Назад']];
  if(mode==='game')groups=[[['LEFT','UP','DOWN','RIGHT'],'Ход'],[['OK'],'Пауза'],[['ESC'],'Выход']];
  else if(mode==='pause')groups=[[['0'],'Заново'],[['OK'],'Играть'],[['ESC'],'Выход']];
  else if(mode==='over')groups=[[['OK'],'Ещё раз'],[['ESC'],'Меню']];
  else if(mode==='sms')groups=[[['#'],'Язык'],[['C'],'Стереть'],[['OK'],'Функции'],[['ESC'],'Меню']];
  else if(mode==='tone')groups=[[['UP','DOWN'],'Мелодия'],[['OK'],playing?'Пауза':'Играть'],[['0'],'Сначала'],[['ESC'],playing||elapsed?'Стоп':'Назад']];
  else if(mode==='number')groups=[[['*'],'Плюс'],[['C'],'Стереть'],[['OK'],'Далее']];
  else if(['clear','send','powerOff','exitGame'].includes(mode))groups=[[['OK'],'Да'],[['ESC'],'Отмена']];
  else if(mode==='standby')groups=[[['OK'],'Меню']];
  else if(mode==='off')groups=[[['POWER'],'Включить телефон']];
  else if(mode==='sent'||mode==='info')groups=[[['OK'],'ОК']];
  const labels={UP:'↑',DOWN:'↓',LEFT:'←',RIGHT:'→',OK:'Enter',ESC:'Esc',POWER:'⏻'};
  const box=$('hints');box.replaceChildren();
  groups.forEach(([ids,label])=>{
    const g=document.createElement('div');g.className='hint';const caps=document.createElement('span');caps.className='caps';
    ids.forEach(id=>{const b=document.createElement('button');b.type='button';b.className='cap'+(['UP','DOWN','LEFT','RIGHT'].includes(id)?' arrow':'');b.textContent=labels[id]||id;b.setAttribute('aria-label',label+' '+b.textContent);b.addEventListener('click',e=>{flash(id);action(id);if(e.detail)b.blur()});caps.append(b)});
    const l=document.createElement('span');l.textContent=label;g.append(caps,l);box.append(g);
  });
  updateLabels();
}
function flash(id){const k=keys.get(id==='ESC'?'C':id);if(!k)return;k.classList.add('pressed');setTimeout(()=>k.classList.remove('pressed'),105)}
$('power').addEventListener('click',e=>{action('POWER');if(e.detail)$('power').blur()});
window.addEventListener('keydown',e=>{
  if(e.ctrlKey||e.metaKey||e.altKey||e.isComposing)return;
  if(e.target instanceof HTMLButtonElement&&(e.key==='Enter'||e.key===' '))return;
  const mapped={ArrowUp:'UP',ArrowDown:'DOWN',ArrowLeft:'LEFT',ArrowRight:'RIGHT',Enter:'OK',Escape:'ESC',Backspace:'C',Delete:'C',F2:'POWER'};
  let k=mapped[e.key];
  if(mode==='sms'&&e.shiftKey&&e.key==='Enter'){e.preventDefault();insert('\n');return}
  if(mode==='sms'&&e.key==='Delete'){e.preventDefault();finishTap();if(caret<draft.length){const n=Array.from(draft.slice(caret))[0].length;draft=draft.slice(0,caret)+draft.slice(caret+n);changed()}return}
  if(mode==='sms'&&(e.key==='Home'||e.key==='End')){e.preventDefault();finishTap();caret=e.key==='Home'?0:draft.length;render();return}
  if(mode==='sms'&&e.key.length===1&&e.key!=='#'&&e.key!=='*'){e.preventDefault();unlockAudio();insert(e.key);if(/\d/.test(e.key))flash(e.key);return}
  if(!k&&/^[0-9*#+]$/.test(e.key))k=e.key;
  if(!k&&e.key===' ')k='OK';
  if(!k&&mode==='game')k=({w:'UP',a:'LEFT',s:'DOWN',d:'RIGHT',ц:'UP',ф:'LEFT',ы:'DOWN',в:'RIGHT'})[e.key.toLowerCase()];
  if(!k&&e.key.toLowerCase()==='c')k='C';
  if(!k)return;e.preventDefault();if(e.repeat&&['OK','ESC','POWER','#'].includes(k))return;
  flash(k);action(k);
});
window.addEventListener('paste',e=>{if(mode!=='sms'&&mode!=='number')return;e.preventDefault();const value=e.clipboardData.getData('text');if(mode==='sms')insert(value);else{recipient=(value.trim().startsWith('+')?'+':'')+value.replace(/\D/g,'').slice(0,15);render();describe()}});
let touch=null;
canvas.addEventListener('pointerdown',e=>{touch={x:e.clientX,y:e.clientY,id:e.pointerId};canvas.setPointerCapture(e.pointerId)});
canvas.addEventListener('pointercancel',()=>{touch=null});
canvas.addEventListener('pointerup',e=>{
  if(!touch||touch.id!==e.pointerId)return;
  const dx=e.clientX-touch.x,dy=e.clientY-touch.y;touch=null;
  if(Math.max(Math.abs(dx),Math.abs(dy))>13){action(Math.abs(dx)>Math.abs(dy)?(dx>0?'RIGHT':'LEFT'):(dy>0?'DOWN':'UP'));return}
  const r=canvas.getBoundingClientRect(),x=(e.clientX-r.left)/r.width,y=(e.clientY-r.top)/r.height;
  if((mode==='menu'||mode==='tone')&&x<.2)action('UP');else if((mode==='menu'||mode==='tone')&&x>.8)action('DOWN');else if(mode==='options'&&y>.22&&y<.83){option=Math.min(2,Math.max(0,Math.floor((y*96-22)/18)));action('OK')}else action('OK');
});
document.addEventListener('visibilitychange',()=>{if(document.hidden){if(mode==='game')setMode('pause');if(mode==='tone'&&playing)toggleTone()}});
let lastVisual=0;
function frame(now){
  if(mode==='game'&&now-gameTick>=Math.max(78,210-score*.65)){gameTick=now;step()}
  if(mode==='tone'&&playing&&now-lastVisual>=30){lastVisual=now;runTone(now)}
  requestAnimationFrame(frame);
}
setInterval(()=>{const current=clockText();if(current!==lastClock){lastClock=current;if(mode==='menu'||mode==='standby')render()}},1000);
buildKeys();setMode('menu');requestAnimationFrame(frame);