'use strict';
const canvas=document.getElementById('screen'),ctx=canvas.getContext('2d');
const statusLine=document.getElementById('status'),legend=document.getElementById('legend');
const ink='#213823',paper='#b3c78d';
const modes=['snake','sms','ring'],titles=['Змейка','Сообщения','Мелодия'];
const labels=['1 .,!','2 АБВГ','3 ДЕЖЗ','4 ИЙКЛ','5 МНОП','6 РСТУ','7 ФХЦЧ','8 ШЩЪЫ','9 ЬЭЮЯ','* +','0 ␣','# Аа'];
const pad=document.getElementById('keypad');
labels.forEach(label=>{const [key,letters]=label.split(' ');const button=document.createElement('button');button.dataset.key=key;button.setAttribute('aria-label',key+' '+(key==='0'?'пробел':key==='#'?'сменить регистр':letters));button.append(key);const small=document.createElement('small');small.textContent=letters;button.append(small);pad.append(button)});
function read(key,fallback){try{return localStorage.getItem('classic3310-'+key)??fallback}catch{return fallback}}
function save(key,value){try{localStorage.setItem('classic3310-'+key,value);return true}catch{return false}}
let mode='home',menu=0,dialog='',notice='',noticeUntil=0;
let draft=read('draft','').slice(0,160),upper=true,lastKey='',lastTime=0,tap=0,scroll=0;
let snake=[],food={},direction=[1,0],next=[1,0],score=0,best=Number(read('best','0'))||0,game='ready',lastStep=0;
let audio=null,osc=null,playing=false,note=0,nextBeat=0,volume=3,ringPaused=false;
const tune=[392,523.25,659.25,587.33,0,493.88,392,440,523.25,0,659.25,783.99,698.46,587.33,523.25,0,440,523.25,587.33,698.46,659.25,0,493.88,392,523.25,659.25,587.33,440,392,0,523.25,0];
const lengths=[1,1,2,2,1,1,2,1,3,1,1,1,2,1,3,1,1,1,1,2,2,1,1,2,1,1,2,1,2,1,4,2];
const keys={'2':[0,-1],'4':[-1,0],'6':[1,0],'8':[0,1],up:[0,-1],down:[0,1],left:[-1,0],right:[1,0]};
function say(text){statusLine.textContent=text;canvas.setAttribute('aria-label',text)}
function flash(text){notice=text;noticeUntil=performance.now()+1350;say(text)}
function clearTap(){lastKey='';lastTime=0;tap=0}
function updateUI(){
 document.querySelectorAll('[data-mode]').forEach(b=>b.setAttribute('aria-pressed',String(b.dataset.mode===mode)));
 document.querySelector('.eyebrow span').textContent='0'+(menu+1)+' / 03';
 const hints={home:[['↑ ↓','выбор'],['Enter','открыть'],['1–3','быстрый доступ']],snake:[['↑ ← ↓ →','ход'],['2 4 6 8','ход'],['Enter','старт / пауза'],['#','заново'],['Esc','меню']],sms:[['2–9','буквы'],['0','пробел'],['#','регистр'],['*','очистить'],['C','стереть'],['Enter','сохранить'],['Esc','меню']],ring:[['Enter','пуск / пауза'],['↑ ↓','громкость'],['#','сначала'],['C','стоп'],['Esc','меню']],off:[['Enter','включить']]};
 const list=dialog?[['Enter','подтвердить'],['Esc','отмена']]:hints[mode];
 legend.replaceChildren(...list.map(([key,text])=>{const s=document.createElement('span'),k=document.createElement('kbd');k.textContent=key;s.append(k,text);return s}));
 const action=dialog?'Подтвердить':mode==='home'?'Открыть выбранную функцию':mode==='sms'?'Сохранить SMS':mode==='off'?'Включить телефон':'Старт или пауза';
 document.querySelector('.select').setAttribute('aria-label',action);
}
function enter(target){
 if(mode==='ring')stopRing();if(mode==='snake'&&game==='running')game='paused';
 mode=target;dialog='';notice='';clearTap();scroll=0;
 if(modes.includes(target))menu=modes.indexOf(target);
 if(target==='snake'&&!snake.length)resetGame();
 updateUI();say(target==='home'?'Меню. '+titles[menu]:target==='off'?'Телефон выключен':titles[menu]);draw();
}
function box(x,y,w,h,color=ink){ctx.fillStyle=color;ctx.fillRect(Math.round(x),Math.round(y),Math.round(w),Math.round(h))}
function text(value,x,y,size=12,align='left',color=ink){ctx.fillStyle=color;ctx.font='bold '+size+'px monospace';ctx.textAlign=align;ctx.textBaseline='top';ctx.fillText(value,x,y)}
function center(value,y,size=13,color=ink){text(value,90,y,size,'center',color)}
function header(title){text(title,5,4,12);for(let i=0;i<4;i++)box(132+i*4,13-i*2,3,3+i*2);box(153,6,19,10);box(155,8,15,6,paper);box(172,9,2,4);for(let i=0;i<3;i++)box(156+i*5,9,4,4);box(4,19,172,1)}
function footer(value){box(4,94,172,1);center(value,97,13)}
function drawHome(){header('Меню');titles.forEach((title,i)=>{const y=24+i*23;if(i===menu)box(4,y,172,21);const color=i===menu?paper:ink;text('0'+(i+1),10,y+4,12,'left',color);text(title,37,y+3,14,'left',color);if(i===menu)text('>',166,y+3,14,'center',color)});footer('Выбрать')}
function resetGame(){snake=[{x:11,y:5},{x:10,y:5},{x:9,y:5},{x:8,y:5}];direction=[1,0];next=[1,0];score=0;game='ready';food={x:18,y:5}}
function placeFood(){const free=[];for(let y=0;y<11;y++)for(let x=0;x<24;x++)if(!snake.some(s=>s.x===x&&s.y===y))free.push({x,y});if(!free.length){game='won';say('Победа!');return}food=free[Math.floor(Math.random()*free.length)]}
function startGame(){if(game==='over'||game==='won')resetGame();game='running';lastStep=performance.now();say('Игра началась. Счёт '+score)}
function step(){direction=next;const head={x:snake[0].x+direction[0],y:snake[0].y+direction[1]};const eat=head.x===food.x&&head.y===food.y;
 if(head.x<0||head.x>=24||head.y<0||head.y>=11||snake.slice(0,eat?snake.length:-1).some(s=>s.x===head.x&&s.y===head.y)){game='over';say('Игра окончена. Счёт '+score);return}
 snake.unshift(head);if(eat){score+=10;if(score>best){best=score;save('best',best)}placeFood();say('Счёт '+score)}else snake.pop();
}
function drawSnake(){text('СЧЁТ '+score,5,3,11);text('РЕК '+best,175,3,11,'right');box(4,17,172,81);box(6,19,168,77,paper);
 snake.forEach((s,i)=>{const x=6+s.x*7,y=19+s.y*7;box(x,y,6,6);if(!i){box(x+1,y+1,1,1,paper);box(x+4,y+1,1,1,paper)}});
 const fx=6+food.x*7,fy=19+food.y*7;box(fx+1,fy+2,5,4);box(fx+2,fy+1,3,5);box(fx+4,fy,2,1);
 if(game!=='running'){const title={ready:'ЗМЕЙКА',paused:'ПАУЗА',over:'ИГРА ОКОНЧЕНА',won:'ПОБЕДА!'}[game];box(22,29,136,23);box(24,31,132,19,paper);center(title,34,13);center(game==='ready'?'2 4 6 8':('Счёт: '+score),72,11)}
 center({ready:'Старт',running:'Пауза',paused:'Продолжить',over:'Ещё раз',won:'Ещё раз'}[game],99,12)
}
const letters={'1':'.,!?-:1','2':'абвг2','3':'деёжз3','4':'ийкл4','5':'мноп5','6':'рсту6','7':'фхцч7','8':'шщъы8','9':'ьэюя9','0':' 0'};
function storeDraft(){save('draft',draft);scroll=0;say('SMS. '+draft.length+' из 160. '+draft)}
function typeKey(key){const now=performance.now(),chars=letters[key];if(lastKey===key&&now-lastTime<850){tap=(tap+1)%chars.length;draft=draft.slice(0,-1)}else{tap=0;if(draft.length>=160){flash('Лимит 160');return}}
 const ch=chars[tap];draft+=upper?ch.toUpperCase():ch;lastKey=key;lastTime=now;storeDraft()}
function drawSms(){header('SMS  '+(upper?'АБВ':'абв'));text(draft.length+'/160',127,5,10,'right');const lines=[];for(let i=0;i<draft.length;i+=21)lines.push(draft.slice(i,i+21));if(draft.length%21===0)lines.push('');const start=Math.max(0,lines.length-5-scroll);lines.slice(start,start+5).forEach((line,i)=>text(line,6,23+i*14,12));if(!draft)text('Введите текст',6,23,12,'left','#536d45');if(!scroll&&Math.floor(performance.now()/480)%2===0){const end=lines[lines.length-1];box(6+end.length*7.23,35+(lines.length-1-start)*14,6,2)}if(start>0)text('▲',171,23,9,'center');if(scroll)text('▼',171,81,9,'center');footer('Сохранить')}
function silence(){if(osc){try{osc.stop()}catch{}osc=null}}
function stopRing(){silence();playing=false;ringPaused=false;note=0;nextBeat=0}
function sound(freq,duration){silence();if(!freq||!volume||!audio)return;const o=audio.createOscillator(),g=audio.createGain(),t=audio.currentTime;o.type='square';o.frequency.value=freq;g.gain.setValueAtTime(0,t);g.gain.linearRampToValueAtTime(volume*.014,t+.008);g.gain.setValueAtTime(volume*.014,t+duration*.73);g.gain.linearRampToValueAtTime(0,t+duration*.9);o.connect(g);g.connect(audio.destination);o.start(t);o.stop(t+duration);osc=o}
function playRing(restart=false){if(restart)stopRing();try{const Audio=window.AudioContext||window.webkitAudioContext;if(Audio){audio=audio||new Audio();audio.resume().catch(()=>flash('Без звука'))}else flash('Без звука')}catch{flash('Без звука')}
 playing=true;ringPaused=false;nextBeat=0;say('Воспроизведение звонка')}
function beat(now){if(note>=tune.length){stopRing();say('Звонок завершён');return}const duration=lengths[note]*.145;sound(tune[note],duration);nextBeat=now+duration*1000;note++}
function drawRing(){header('Звонок');center('Классика',23,14);const current=Math.max(0,note-1);for(let i=0;i<24;i++){const f=tune[(current+i+20)%tune.length];const h=playing?Math.max(2,Math.round((f-300)/17)+Math.round(4*Math.sin(i+performance.now()/100))):ringPaused?Math.max(2,Math.round((f-300)/20)):3+(i*7%13);for(let j=0;j<h;j+=4)box(7+i*7,69-j,5,3)}box(6,75,168,2);box(6,74,Math.round(168*note/tune.length),4);text('Громк.',6,81,10);for(let i=0;i<5;i++){box(49+i*6,83,5,6);if(i>=volume)box(50+i*6,84,3,4,paper)}text(String(note).padStart(2,'0')+' / '+tune.length,174,81,10,'right');footer(playing?'Пауза':ringPaused?'Продолжить':'Слушать')}
function draw(){box(0,0,180,114,paper);if(mode==='off'){box(0,0,180,114,'#91a37c');return}if(mode==='home')drawHome();if(mode==='snake')drawSnake();if(mode==='sms')drawSms();if(mode==='ring')drawRing();
 if(dialog){box(6,25,168,64);box(8,27,164,60,paper);center(dialog==='clear'?'Очистить SMS?':'Начать заново?',38,13);center('OK — да',57,12);center('C — отмена',71,11)}
 if(notice&&performance.now()<noticeUntil){box(8,42,164,29);center(notice,49,12,paper)}
}
function ask(value){dialog=value;updateUI();say(value==='clear'?'Очистить SMS?':'Начать игру заново?')}
function handle(key){notice='';
 if(key==='power'){enter(mode==='off'?'home':'off');return}
 if(mode==='off'){if(key==='ok')enter('home');return}
 if(dialog){if(key==='ok'){if(dialog==='clear'){draft='';clearTap();storeDraft();flash('SMS очищено')}else{resetGame();startGame()}}else if(key!=='back'&&key!=='escape')return;dialog='';updateUI();draw();return}
 if(key==='escape'){enter('home');return}
 if(mode==='home'){
 if(key==='up'||key==='down'){menu=(menu+(key==='up'?2:1))%3;updateUI();say(titles[menu])}else if(key==='ok')enter(modes[menu]);else if(['1','2','3'].includes(key))enter(modes[Number(key)-1]);
 }else if(mode==='snake'){
 if(key==='back'){enter('home');return}
 if(key==='#'||key==='*'){if(game==='running')game='paused';ask('restart')}
 else if(key==='ok'||key==='5'){if(game==='running'){game='paused';say('Пауза')}else startGame()}
 else if(keys[key]){if(game==='ready')startGame();const d=keys[key];if(game==='running'&&d[0]!==-direction[0]||game==='running'&&d[1]!==-direction[1])next=d}
 }else if(mode==='sms'){
 if(letters[key])typeKey(key);else{clearTap();if(key==='back'){if(draft){draft=draft.slice(0,-1);storeDraft()}else enter('home')}
 else if(key==='#'){upper=!upper;say(upper?'Заглавные буквы':'Строчные буквы')}
 else if(key==='*'){if(draft)ask('clear');else flash('Текст пуст')}
 else if(key==='ok'){if(draft)flash(save('draft',draft)?'Черновик сохранён':'Нет доступа к памяти');else flash('Текст пуст')}
 else if(key==='up'||key==='down'){scroll=Math.max(0,Math.min(Math.max(0,Math.floor(draft.length/21)-4),scroll+(key==='up'?1:-1)))}
 else if(key.startsWith('type:')){if(draft.length<160){draft+=key.slice(5);storeDraft()}else flash('Лимит 160')}}
 }else if(mode==='ring'){
 if(key==='back'){if(playing||ringPaused){stopRing();say('Остановлено')}else enter('home')}
 else if(key==='ok'||key==='5'){if(playing){playing=false;ringPaused=true;silence();note=Math.max(0,note-1);say('Пауза')}else playRing()}
 else if(key==='#')playRing(true);else if(key==='up'||key==='down'||key==='2'||key==='8'){volume=Math.max(0,Math.min(5,volume+(['up','2'].includes(key)?1:-1)));if(!volume)silence();say('Громкость '+volume)}
 }draw()
}
document.querySelectorAll('[data-mode]').forEach(button=>button.addEventListener('click',()=>enter(button.dataset.mode)));
document.querySelectorAll('[data-key]').forEach(button=>button.addEventListener('click',()=>handle(button.dataset.key)));
const map={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',Escape:'escape',Backspace:'back',Delete:'*',Enter:'ok',' ':'ok'};
document.addEventListener('keydown',event=>{if(event.ctrlKey||event.metaKey||event.altKey||event.isComposing)return;
 if((event.key==='Enter'||event.key===' ')&&event.target instanceof HTMLButtonElement&&event.target.matches(':focus-visible'))return;
 let key=map[event.key]||event.key;
 if(mode==='sms'&&!dialog&&event.key===' ')key='type: ';else if(mode==='sms'&&!dialog&&/^[a-zA-Zа-яА-ЯёЁ.,!?:+\-]$/.test(event.key))key='type:'+event.key;else if(key==='c'||key==='C')key='back';
 if(!Object.values(map).includes(key)&&!key.startsWith('type:')&&!/^[0-9*#]$/.test(key))return;
 event.preventDefault();if(event.repeat&&['ok','escape','#','*'].includes(key))return;
 const button=Array.from(document.querySelectorAll('[data-key]')).find(b=>b.dataset.key===key);if(button){button.classList.add('pressed');setTimeout(()=>button.classList.remove('pressed'),110)}handle(key)
});
document.addEventListener('visibilitychange',()=>{if(document.hidden){if(game==='running')game='paused';if(playing){silence();playing=false;ringPaused=true}draw()}});
let lastDraw=0;function loop(now){if(mode==='snake'&&game==='running'&&!dialog&&now-lastStep>=Math.max(85,220-score*.65)){step();lastStep=now}if(mode==='ring'&&playing&&now>=nextBeat)beat(now);if(now-lastDraw>50){draw();lastDraw=now}requestAnimationFrame(loop)}
enter('home');requestAnimationFrame(loop);