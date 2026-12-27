const lcd=document.getElementById('lcd'),ctx=lcd.getContext('2d',{willReadFrequently:true}),hint=document.getElementById('hint'),statusBox=document.getElementById('status');
const labels=['.,!?','АБВГ','ДЕЖЗ','ИЙКЛ','МНОП','РСТУ','ФХЦЧ','ШЩЪЫ','ЬЭЮЯ','↵','␣','Аа'];
const digits=['1','2','3','4','5','6','7','8','9','*','0','#'];
const latin=['','ABC','DEF','GHI','JKL','MNO','PQRS','TUV','WXYZ','','+',''];
digits.forEach((d,i)=>{const b=document.createElement('button');b.dataset.key=d;b.setAttribute('aria-label',`${d} ${labels[i]}`);b.append(d);const s=document.createElement('small');s.textContent=labels[i]+(latin[i]?'\n'+latin[i]:'');b.append(s);document.getElementById('keys').append(b)});
const ink='#20351e',paper='#b5c88b',menu=['Змейка','Сообщения','Мелодии'];
let page='home',choice=0,previous='',notice='',noticeTimer,confirmAction='',draft='',upper=true,lastDigit='',lastTime=0,tap=0,gameTimer,snake=[],food,dir,next,score=0,best=0,game='ready',audio,playing=false,step=0,musicTimer,volume=3,voice;
try{draft=memoryStore.getItem('3310sms')||'';best=Number(memoryStore.getItem('3310best'))||0}catch{}
function save(){try{memoryStore.setItem('3310sms',draft);memoryStore.setItem('3310best',best)}catch{}}
function box(x,y,w,h,c=ink){ctx.fillStyle=c;ctx.fillRect(x,y,w,h)}
function text(t,x,y,size=14,align='left',color=ink){ctx.fillStyle=color;ctx.font=`bold ${size}px Arial,sans-serif`;ctx.textAlign=align;ctx.textBaseline='top';ctx.fillText(t,x,y)}
function center(t,y,size=14){text(t,84,y,size,'center')}
function bottom(t){box(0,88,168,1);center(t,91,14)}
function title(t){center(t,2,14);box(0,19,168,1)}
function outline(x,y,w,h){box(x,y,w,1);box(x,y+h-1,w,1);box(x,y,1,h);box(x+w-1,y,1,h)}
function pixels(){const a=ctx.getImageData(0,0,168,108),p=a.data;for(let i=0;i<p.length;i+=4){const dark=p[i+1]<126;p[i]=dark?32:181;p[i+1]=dark?53:200;p[i+2]=dark?30:139;p[i+3]=255}ctx.putImageData(a,0,0)}
function feedback(t){notice=t;clearTimeout(noticeTimer);noticeTimer=setTimeout(()=>{notice='';draw()},1500);draw()}
function draw(){box(0,0,168,108,paper);let description='',help='↑ ↓ выбор · Enter открыть · Esc назад';
if(page==='off'){description='Телефон выключен';help='Верхняя кнопка или P — включить'}
if(page==='home'){
for(let i=0;i<5;i++){box(4,69-i*9,3+i*2,6);box(153,69-i*9,11,6)}outline(153,18,11,8);box(156,15,5,3);box(4,16,2,11);box(1,14,8,2);box(2,17,6,2);
center('RU GSM',23,17);center(new Date().toLocaleTimeString('ru-RU',{hour:'2-digit',minute:'2-digit'}),49,22);bottom('Меню');description='RU GSM. Меню';help='Enter — меню · 1 Змейка · 2 SMS · 3 Мелодии'}
if(page==='menu'){title('Меню');menu.forEach((m,i)=>{if(i===choice)box(3,22+i*21,162,20);text(`${i+1}  ${m}`,9,24+i*21,15,'left',i===choice?paper:ink)});bottom('Выбрать');description=menu[choice]}
if(page==='snake'){
text('Счёт '+score,2,1,12);text('Рекорд '+best,166,1,12,'right');outline(2,16,164,77);
snake.forEach(([x,y],i)=>{box(4+x*5,18+y*5,5,5);if(!i)box(5+x*5,19+y*5,1,1,paper)});if(food){const [x,y]=food;box(5+x*5,18+y*5,3,5);box(4+x*5,19+y*5,5,3)}
if(game!=='play'){box(19,33,130,41,paper);outline(19,33,130,41);center(({ready:'Змейка',paused:'Пауза',over:'Игра окончена',win:'Победа!'})[game],37,15);center(game==='ready'?'2  4  6  8':'Счёт '+score,56,12)}
center(({ready:'Старт',play:'Пауза',paused:'Продолжить',over:'Ещё раз',win:'Ещё раз'})[game],94,12);description='Змейка. Счёт '+score;help='Стрелки или 2 4 6 8 · Enter пауза · 0 заново · C выход'}
if(page==='sms'){
text(upper?'АБВ':'абв',3,2,13);text(`${draft.length}/160`,165,2,13,'right');box(0,18,168,1);
ctx.font='bold 13px Arial';let lines=[''];for(const ch of draft){let line=lines.length-1;if(ch==='\n')lines.push('');else if(ctx.measureText(lines[line]+ch+'|').width>160)lines.push(ch);else lines[line]+=ch}lines[lines.length-1]+='|';lines.slice(-4).forEach((l,i)=>text(l,3,22+i*16,13));bottom('Функции');description='SMS. '+draft;help='Повтор цифры — буква · # регистр · * новая строка · C стереть'}
if(page==='options'){title('Сообщение');['Сохранить','Очистить','В меню'].forEach((m,i)=>{if(choice===i)box(3,22+i*21,162,20);text(m,8,24+i*21,15,'left',choice===i?paper:ink)});bottom('Выбрать');description=['Сохранить','Очистить','В меню'][choice]}
if(page==='confirm'){title('Подтверждение');center(confirmAction==='clear'?'Очистить SMS?':'Начать заново?',37,16);center('C — отмена',63,12);bottom('Да');description='Подтверждение';help='Enter — подтвердить · C или Esc — отменить'}
if(page==='music'){
title('Звонок 01');for(let i=0;i<16;i++){let n=playing?Math.round(2+Math.abs(Math.sin(i*.74+step*.67))*((tune[step%tune.length]||300)/95+2)):1;for(let j=0;j<Math.min(10,n);j++)box(5+i*10,64-j*4,7,3)}
text('Громкость',4,72,12);for(let i=0;i<5;i++){outline(91+i*14,74,11,9);if(i<volume)box(93+i*14,76,7,5)}bottom(playing?'Стоп':'Слушать');description=playing?'Мелодия играет':'Мелодия остановлена';help='Enter — играть или стоп · ↑ ↓ громкость · C назад'}
if(notice&&page!=='off'){box(7,35,154,37,paper);outline(7,35,154,37);center(notice,46,13);description=notice}
pixels();hint.textContent=help;lcd.setAttribute('aria-label',description);if(statusBox.textContent!==description)statusBox.textContent=description}
function moveTo(p){notice='';lastDigit='';if(p!=='music')stopMusic();if(p!=='snake')clearInterval(gameTimer);page=p;draw()}
function openItem(i){choice=i;if(i===0){resetSnake();moveTo('snake')}else moveTo(i===1?'sms':'music')}
function spawnFood(){const free=[];for(let y=0;y<14;y++)for(let x=0;x<32;x++)if(!snake.some(s=>s[0]===x&&s[1]===y))free.push([x,y]);food=free[Math.floor(Math.random()*free.length)]}
function resetSnake(){clearInterval(gameTimer);snake=[[16,7],[15,7],[14,7],[13,7]];dir=next=[1,0];score=0;game='ready';spawnFood()}
function runSnake(){clearInterval(gameTimer);game='play';gameTimer=setInterval(tick,Math.max(78,180-score*4));draw()}
function tick(){dir=next;const x=snake[0][0]+dir[0],y=snake[0][1]+dir[1],eat=food&&x===food[0]&&y===food[1];if(x<0||x>=32||y<0||y>=14||snake.slice(0,eat?snake.length:-1).some(s=>s[0]===x&&s[1]===y)){clearInterval(gameTimer);game='over';draw();return}snake.unshift([x,y]);if(eat){score++;best=Math.max(best,score);save();spawnFood();if(!food){game='win';clearInterval(gameTimer)}else runSnake()}else snake.pop();draw()}
const directions={up:[0,-1],down:[0,1],left:[-1,0],right:[1,0],'2':[0,-1],'4':[-1,0],'6':[1,0],'8':[0,1]};
const letters={'1':'.,!?1','2':'АБВГ2','3':'ДЕЁЖЗ3','4':'ИЙКЛ4','5':'МНОП5','6':'РСТУ6','7':'ФХЦЧ7','8':'ШЩЪЫ8','9':'ЬЭЮЯ9','0':' 0'};
function addChar(ch){if(draft.length<160){draft+=ch;save()}else feedback('Лимит 160 знаков')}
function smsKey(k){if(letters[k]){const now=Date.now(),same=k===lastDigit&&now-lastTime<850;if(same){draft=draft.slice(0,-1);tap=(tap+1)%letters[k].length}else tap=0;let ch=letters[k][tap];if(draft.length<160){addChar(upper?ch:ch.toLowerCase());lastDigit=k;lastTime=now}else{lastDigit='';feedback('Лимит 160 знаков')}return}lastDigit='';if(k==='back'){if(draft){draft=draft.slice(0,-1);save()}else{choice=1;moveTo('menu')}}else if(k==='#')upper=!upper;else if(k==='*')addChar('\n');else if(k==='ok'){choice=0;moveTo('options')}}
// Оригинальный одноголосный звонок.
const tune=[659,784,988,784,880,0,587,740,880,1175,988,0,784,659,880,740,587,0,494,587,784,988,784,0];
function stopMusic(){playing=false;clearInterval(musicTimer);if(voice){try{voice.stop()}catch{}voice=null}}
function note(){if(!playing)return;const f=tune[step%tune.length];if(f&&volume){const osc=audio.createOscillator(),gain=audio.createGain(),t=audio.currentTime;osc.type='square';osc.frequency.value=f;gain.gain.setValueAtTime(.0001,t);gain.gain.exponentialRampToValueAtTime(volume*.018,t+.006);gain.gain.exponentialRampToValueAtTime(.0001,t+.143);osc.connect(gain).connect(audio.destination);osc.start(t);osc.stop(t+.15);voice=osc}draw();step=(step+1)%tune.length}
function toggleMusic(){if(playing){stopMusic();draw();return}try{audio=audio||new (window.AudioContext||window.webkitAudioContext)();audio.resume().catch(()=>{stopMusic();feedback('Звук недоступен')});playing=true;step=0;note();musicTimer=setInterval(note,165)}catch{feedback('Звук недоступен')}}
function press(k){notice='';if(k==='power'){moveTo(page==='off'?'home':'off');return}if(page==='off')return;
if(page==='home'){if(['1','2','3'].includes(k))openItem(+k-1);else if(['ok','up','down'].includes(k)){choice=0;moveTo('menu')}}
else if(page==='menu'||page==='options'){
if(k==='back'||k==='escape'){moveTo(page==='menu'?'home':'sms');return}if(k==='up'||k==='down')choice=(choice+(k==='up'?2:1))%3;
if(['1','2','3'].includes(k)){choice=+k-1;k='ok'}if(k==='ok'){if(page==='menu')openItem(choice);else if(choice===0){save();moveTo('sms');feedback('Черновик сохранён')}else if(choice===1){confirmAction='clear';previous='sms';moveTo('confirm')}else{choice=1;moveTo('menu')}}}
else if(page==='confirm'){if(k==='ok'){if(confirmAction==='clear'){draft='';save();moveTo('sms');feedback('SMS очищено')}else{resetSnake();moveTo('snake');runSnake()}}else if(k==='back'||k==='escape')moveTo(previous)}
else if(k==='escape'||(k==='back'&&page!=='sms')){choice=page==='snake'?0:page==='sms'?1:2;moveTo('menu')}
else if(page==='sms')smsKey(k);
else if(page==='snake'){if(k==='ok'){if(game==='play'){clearInterval(gameTimer);game='paused'}else{if(game==='over'||game==='win')resetSnake();runSnake()}}else if(k==='0'){if(game==='play'){clearInterval(gameTimer);game='paused'}previous='snake';confirmAction='restart';moveTo('confirm')}else if(directions[k]){const d=directions[k];if(d[0]!==-dir[0]||d[1]!==-dir[1])next=d;if(game==='ready')runSnake()}}
else if(page==='music'){if(k==='ok')toggleMusic();if(k==='up'||k==='down')volume=Math.max(0,Math.min(5,volume+(k==='up'?1:-1)))}draw()}
document.querySelectorAll('button').forEach(b=>b.addEventListener('click',()=>press(b.dataset.key)));
document.addEventListener('keydown',e=>{if(e.altKey||e.ctrlKey||e.metaKey)return;if(e.target.tagName==='BUTTON'&&(e.key==='Enter'||e.key===' ')&&e.target.matches(':focus-visible'))return;
if(page==='sms'&&e.key.length===1&&!digits.includes(e.key)){e.preventDefault();lastDigit='';addChar(e.key);draw();return}
const map={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',Enter:'ok',' ':'ok',Escape:'escape',Backspace:'back',Delete:'back',c:'back',C:'back',p:'power',P:'power'};const k=map[e.key]||(digits.includes(e.key)?e.key:null);if(!k)return;e.preventDefault();if(e.repeat&&!['up','down','left','right','back'].includes(k))return;const b=document.querySelector(`[data-key="${k}"]`);if(b){b.classList.add('pressed');setTimeout(()=>b.classList.remove('pressed'),100)}press(k)});
let start;lcd.addEventListener('pointerdown',e=>{start=[e.clientX,e.clientY];lcd.setPointerCapture(e.pointerId)});lcd.addEventListener('pointerup',e=>{if(!start)return;const x=e.clientX-start[0],y=e.clientY-start[1];start=null;press(Math.max(Math.abs(x),Math.abs(y))<12?'ok':Math.abs(x)>Math.abs(y)?x>0?'right':'left':y>0?'down':'up')});
document.addEventListener('visibilitychange',()=>{if(document.hidden){if(game==='play'){clearInterval(gameTimer);game='paused'}stopMusic();draw()}});setInterval(()=>{if(page==='home')draw()},10000);draw();