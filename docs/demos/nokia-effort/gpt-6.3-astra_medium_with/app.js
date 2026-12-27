'use strict';
const canvas=document.querySelector('#lcd'),ctx=canvas.getContext('2d',{willReadFrequently:true});
const W=184,H=136,ink='#253622',paper='#b3c18c';
const statusBox=document.querySelector('#status'),navi=document.querySelector('.navi');
const legends=[['1',''],['2','abc'],['3','def'],['4','ghi'],['5','jkl'],['6','mno'],['7','pqrs'],['8','tuv'],['9','wxyz'],['*','+'],['0','␣'],['#','↑']];
for(const [key,letters] of legends){const button=document.createElement('button');button.dataset.key=key;button.setAttribute('aria-label',key+(letters?' '+letters:''));button.innerHTML='<b>'+key+'</b><small>'+letters+'</small>';document.querySelector('#keys').append(button)}
const menu=['Змейка','Написать SMS','Мелодия'];
const alphabet={'1':'.,!?-:1','2':'абвг2','3':'деёжз3','4':'ийкл4','5':'мноп5','6':'рсту6','7':'фхцч7','8':'шщъы8','9':'ьэюя9','0':' 0','*':'+()/@*'};
let page='home',selection=0,mode=0,message=read('sms',''),cursor=message.length,lastKey='',lastTap=0,tapIndex=0,confirmChoice=0,notice='',noticeUntil=0;
let best=Number(read('best','0'))||0,snake=[],food,dir,queue=[],score=0,nextMove=0,gameState='ready';
let audioContext=null,oscillator=null,gain=null,playing=false,note=0,nextNote=0,volume=3,elapsed=0,started=0;
const tune=[[76,2],[79,1],[83,1],[81,2],[74,2],[78,1],[81,1],[79,2],[76,2],[71,1],[74,1],[78,2],[76,3],[0,1],[79,1],[83,1],[86,2],[84,1],[83,1],[79,2],[81,1],[78,1],[74,2],[76,4],[0,2]];
const beat=125,total=tune.reduce((a,b)=>a+b[1]*beat,0);
function read(k,f){try{return memoryStore.getItem('n3310-'+k)??f}catch{return f}}
function save(k,v){try{memoryStore.setItem('n3310-'+k,v)}catch{}}
function say(s){if(statusBox.textContent!==s)statusBox.textContent=s;canvas.setAttribute('aria-label',s)}
function flash(s){notice=s;noticeUntil=performance.now()+1200;say(s)}
function rect(x,y,w,h,c=ink){ctx.fillStyle=c;ctx.fillRect(Math.round(x),Math.round(y),Math.round(w),Math.round(h))}
function text(s,x,y,size=14,align='left',color=ink){ctx.font='bold '+size+'px Arial, sans-serif';ctx.textAlign=align;ctx.textBaseline='top';ctx.fillStyle=color;ctx.fillText(s,Math.round(x),Math.round(y))}
function center(s,y,size=14,c=ink){text(s,92,y,size,'center',c)}
function line(y){rect(4,y,176,1)}
function soft(s){line(113);center(s,116,16);navi.setAttribute('aria-label',s)}
function header(s){center(s,3,15);line(21)}
function threshold(){const img=ctx.getImageData(0,0,W,H),p=img.data;for(let i=0;i<p.length;i+=4){const dark=p[i]<107;p[i]=dark?37:179;p[i+1]=dark?54:193;p[i+2]=dark?34:140;p[i+3]=255}ctx.putImageData(img,0,0)}
function home(){const d=new Date(),time=String(d.getHours()).padStart(2,'0')+':'+String(d.getMinutes()).padStart(2,'0');
rect(5,5,2,12);rect(2,5,8,2);rect(3,7,6,2);rect(4,9,4,2);
for(let i=0;i<7;i++){rect(3,94-i*10,4+i,7);rect(177-i,94-i*10,4+i,7)}
rect(170,5,11,14);rect(173,3,5,2);rect(172,7,7,10,paper);rect(173,8,5,8);
text(time,161,4,14,'right');center('NOKIA',35,22);center('3310',59,15);
rect(76,87,32,2);rect(76,89,2,13);rect(106,89,2,13);rect(76,102,32,2);for(let i=0;i<8;i++){rect(78+i*2,89+i,2,2);rect(104-i*2,89+i,2,2)}
soft('Меню');say('Nokia 3310. '+time+'. Меню')}
function drawMenu(){header('Меню');menu.forEach((s,i)=>{const y=26+i*28;if(i===selection)rect(3,y,178,25);text(String(i+1),9,y+5,14,'left',i===selection?paper:ink);text(s,29,y+4,16,'left',i===selection?paper:ink)});soft('Выбрать');say('Меню. '+menu[selection])}
function resetGame(){snake=[{x:11,y:7},{x:10,y:7},{x:9,y:7},{x:8,y:7},{x:7,y:7}];dir=[1,0];queue=[];score=0;food={x:21,y:7};gameState='ready'}
function spawnFood(){const empty=[];for(let y=0;y<15;y++)for(let x=0;x<30;x++)if(!snake.some(p=>p.x===x&&p.y===y))empty.push({x,y});if(!empty.length){gameState='won';return}food=empty[Math.floor(Math.random()*empty.length)]}
function turn(d){const prev=queue.length?queue[queue.length-1]:dir;if(d[0]===-prev[0]&&d[1]===-prev[1])return;if(queue.length<2&&(d[0]!==prev[0]||d[1]!==prev[1]))queue.push(d);if(gameState==='ready')toggleGame()}
function toggleGame(){if(gameState==='over'||gameState==='won')resetGame();gameState=gameState==='running'?'paused':'running';nextMove=performance.now()+190;draw()}
function move(now){if(queue.length)dir=queue.shift();const head={x:snake[0].x+dir[0],y:snake[0].y+dir[1]},eat=head.x===food.x&&head.y===food.y;
if(head.x<0||head.x>=30||head.y<0||head.y>=15||snake.slice(0,eat?snake.length:-1).some(p=>p.x===head.x&&p.y===head.y)){gameState='over';return}
snake.unshift(head);if(eat){score+=10;if(score>best){best=score;save('best',best)}spawnFood()}else snake.pop();nextMove=now+Math.max(73,195-score*.55)}
function drawGame(){text('Счёт '+score,3,2,13);text('Рекорд '+best,181,2,13,'right');rect(0,18,184,94);rect(2,20,180,90,paper);
snake.forEach((p,i)=>{const x=2+p.x*6,y=20+p.y*6;rect(x,y,5,5);if(!i){rect(x+1,y+1,1,1,paper);rect(x+3,y+3,1,1,paper)}});
if(food){const x=2+food.x*6,y=20+food.y*6;rect(x+1,y,3,5);rect(x,y+1,5,3);rect(x+2,y+2,1,1,paper)}
const labels={ready:'Змейка',paused:'Пауза',over:'Игра окончена',won:'Победа!'};
if(gameState!=='running'){rect(15,35,154,56);rect(17,37,150,52,paper);center(labels[gameState],43,17);center(gameState==='ready'?'2 4 6 8  ·  стрелки':gameState==='paused'?'0 — новая игра':'Счёт: '+score,67,12)}
soft(({running:'Пауза',paused:'Продолжить',ready:'Старт',over:'Заново',won:'Заново'})[gameState]);say('Змейка. '+(labels[gameState]||'Игра идёт')+'. Счёт '+score+'. Рекорд '+best)}
function finishTap(){lastKey='';lastTap=0;tapIndex=0}
function editMessage(k){const now=performance.now();if(k==='#'){mode=(mode+1)%3;finishTap();return}
if(k==='back'){finishTap();if(cursor>0){message=message.slice(0,cursor-1)+message.slice(cursor);cursor--}else if(!message)page='menu';save('sms',message);return}
if(k==='left'||k==='up'||k==='right'||k==='down'){finishTap();cursor=Math.max(0,Math.min(message.length,cursor+(['left','up'].includes(k)?-1:1)));return}
if(!alphabet[k])return;
let chars=mode===2?k:alphabet[k];if(mode===1)chars=chars.toUpperCase();const repeat=mode!==2&&lastKey===k&&now-lastTap<850&&cursor>0;
if(repeat){tapIndex=(tapIndex+1)%chars.length;message=message.slice(0,cursor-1)+chars[tapIndex]+message.slice(cursor)}else{if(message.length>=160){flash('Лимит 160 знаков');return}tapIndex=0;message=message.slice(0,cursor)+chars[0]+message.slice(cursor);cursor++}
lastTap=now;lastKey=k;save('sms',message)}
function drawSMS(){text(['абв','АБВ','123'][mode],4,3,14);text('SMS',92,3,14,'center');text(String(160-message.length),180,3,14,'right');line(20);
ctx.font='bold 14px Arial, sans-serif';let rows=[''],row=0,caretRow=0,caretX=0;
for(let i=0;i<=message.length;i++){const ch=message[i]||'';if(ctx.measureText(rows[row]+ch).width>170){rows.push('');row++}if(i===cursor){caretRow=row;caretX=ctx.measureText(rows[row]).width}rows[row]+=ch}
const first=Math.max(0,caretRow-3);rows.slice(first,first+4).forEach((s,i)=>text(s,5,25+i*17,14));
if(Math.floor(performance.now()/500)%2===0||lastKey)rect(5+caretX,25+(caretRow-first)*17,2,15);
if(!message){text('Введите текст',9,26,14);center('2–9 — буквы',51,13);center('0 — пробел',69,13)}
center(lastKey&&mode!==2?alphabet[lastKey].toUpperCase():'# регистр · C удалить',97,12);soft('Опции');say('SMS. '+message+'. Осталось знаков '+(160-message.length))}
const options=['Сохранить','Очистить','В меню'];
function drawOptions(){header('Опции SMS');options.forEach((s,i)=>{const y=26+i*28;if(i===confirmChoice)rect(3,y,178,25);center(s,y+4,16,i===confirmChoice?paper:ink)});soft('Выбрать');say(options[confirmChoice])}
function drawConfirm(){header('SMS');center('Удалить весь',36,17);center('текст?',56,17);center('C — отмена',87,13);soft('Удалить');say('Удалить весь текст? C — отмена')}
function silence(){if(oscillator){try{oscillator.stop()}catch{}oscillator=null}}
function tone(midi,duration){silence();if(!audioContext||!midi||!volume)return;const t=audioContext.currentTime;oscillator=audioContext.createOscillator();gain=audioContext.createGain();oscillator.type='square';oscillator.frequency.value=440*Math.pow(2,(midi-69)/12);gain.gain.setValueAtTime(.0001,t);gain.gain.linearRampToValueAtTime(.018*volume,t+.006);gain.gain.setValueAtTime(.018*volume,t+duration*.75);gain.gain.exponentialRampToValueAtTime(.0001,t+duration*.9);oscillator.connect(gain);gain.connect(audioContext.destination);oscillator.start(t);oscillator.stop(t+duration)}
function startTune(){try{const AC=window.AudioContext||window.webkitAudioContext;if(AC&&!audioContext)audioContext=new AC();if(audioContext)audioContext.resume().catch(()=>flash('Звук недоступен'));else flash('Без звука')}catch{flash('Без звука')}
if(note>=tune.length){note=0;elapsed=0}playing=true;started=performance.now()-elapsed;nextNote=performance.now();playStep(nextNote)}
function playStep(now){if(note>=tune.length){playing=false;elapsed=total;silence();return}const [pitch,len]=tune[note++];tone(pitch,len*beat/1000);nextNote=now+len*beat}
function pauseTune(){if(playing){playing=false;silence();note=Math.max(0,note-1);elapsed=tune.slice(0,note).reduce((a,b)=>a+b[1]*beat,0)}}
function stopTune(){playing=false;note=0;elapsed=0;silence()}
function drawTune(now){header('Мелодия');center('Классика',25,15);const idx=Math.max(0,note-1),pitch=tune[idx][0],phase=playing?(now-nextNote)/(beat*tune[idx][1]):0;
for(let i=0;i<21;i++){const a=playing&&pitch?Math.max(2,Math.round((.5+.5*Math.cos((i-pitch)*.67+phase*4))*25+Math.sin(i*2.1+idx)*5+8)):3+Math.round(4*(1+Math.sin(i*1.18)));const h=Math.max(2,Math.min(37,a));for(let j=0;j<h;j+=4)rect(9+i*8,81-j,6,3)}
rect(7,88,170,5);rect(8,89,168,3,paper);const progress=playing?Math.min(total,now-started):elapsed;rect(8,89,Math.round(168*progress/total),3);
text('Громкость',7,97,12);for(let i=0;i<5;i++){rect(77+i*8,106-i*2,6,3+i*2);if(i>=volume)rect(78+i*8,107-i*2,4,1+i*2,paper)}text('0 стоп',177,97,12,'right');soft(playing?'Пауза':note>=tune.length?'Повторить':elapsed?'Продолжить':'Слушать');say('Классика. '+(playing?'Воспроизведение':'Остановлено')+'. Громкость '+volume)}
function draw(){const now=performance.now();rect(0,0,W,H,paper);if(page==='home')home();else if(page==='menu')drawMenu();else if(page==='snake')drawGame();else if(page==='sms')drawSMS();else if(page==='options')drawOptions();else if(page==='confirm')drawConfirm();else if(page==='tune')drawTune(now);else if(page==='off'){say('Телефон выключен');navi.setAttribute('aria-label','Включить')}
if(now<noticeUntil&&page!=='off'){rect(3,44,178,44);rect(5,46,174,40,paper);center(notice,58,15);say(notice)}threshold()}
function openItem(i){selection=i;page=['snake','sms','tune'][i];if(page==='snake')resetGame();if(page==='sms'){cursor=message.length;finishTap()}if(page==='tune')stopTune()}
function press(k){noticeUntil=0;if(k==='power'){stopTune();finishTap();page=page==='off'?'home':'off';draw();return}if(page==='off'){if(k==='ok')page='home';draw();return}
if(k==='escape'){if(page==='sms'){finishTap();page='menu'}else k='back';if(k==='escape'){draw();return}}
if(page==='home'){if(k==='ok'||k==='up'||k==='down'){page='menu';selection=k==='up'?2:0}else if(['1','2','3'].includes(k))openItem(Number(k)-1)}
else if(page==='menu'){if(k==='back')page='home';else if(k==='ok')openItem(selection);else if(['1','2','3'].includes(k))openItem(Number(k)-1);else if(['up','left','down','right'].includes(k))selection=(selection+(['up','left'].includes(k)?2:1))%3}
else if(page==='snake'){const directions={up:[0,-1],down:[0,1],left:[-1,0],right:[1,0],'2':[0,-1],'8':[0,1],'4':[-1,0],'6':[1,0]};if(k==='back')page='menu';else if(k==='ok'||k==='5')toggleGame();else if(k==='0'){resetGame();toggleGame()}else if(directions[k])turn(directions[k])}
else if(page==='sms'){if(k==='ok'){finishTap();confirmChoice=0;page='options'}else editMessage(k)}
else if(page==='options'){if(k==='back')page='sms';else if(k==='up'||k==='down')confirmChoice=(confirmChoice+(k==='up'?2:1))%3;else if(k==='ok'){if(confirmChoice===0){save('sms',message);page='sms';flash('Сохранено')}else if(confirmChoice===1)page='confirm';else page='menu'}}
else if(page==='confirm'){if(k==='back')page='sms';if(k==='ok'){message='';cursor=0;save('sms','');page='sms';flash('Текст удалён')}}
else if(page==='tune'){if(k==='back'){stopTune();page='menu'}else if(k==='ok'||k==='5'){if(playing)pauseTune();else startTune()}else if(k==='0')stopTune();else if(k==='up'||k==='down'||k==='left'||k==='right'){volume=Math.max(0,Math.min(5,volume+(['up','right'].includes(k)?1:-1)));if(!volume)silence()}}
draw()}
const buttons=[...document.querySelectorAll('[data-key]')];
buttons.forEach(b=>b.addEventListener('click',()=>press(b.dataset.key)));
const keyMap={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',Enter:'ok',Escape:'escape',Backspace:'back',Delete:'back',' ':'ok'};
window.addEventListener('keydown',e=>{if(e.ctrlKey||e.metaKey||e.altKey)return;if(e.target instanceof HTMLButtonElement&&(e.key==='Enter'||e.key===' '))return;let k=keyMap[e.key]||(/^[0-9*#]$/.test(e.key)?e.key:null);
if(page==='sms'&&(/^[а-яёa-z .,!?-]$/iu.test(e.key))){e.preventDefault();finishTap();if(message.length<160){message=message.slice(0,cursor)+e.key+message.slice(cursor);cursor++;save('sms',message)}else flash('Лимит 160 знаков');draw();return}
if(!k&&e.key.toLowerCase()==='p')k='power';if(!k)return;e.preventDefault();if(e.repeat&&!['up','down','left','right','back'].includes(k))return;const b=buttons.find(b=>b.dataset.key===(k==='escape'?'back':k));if(b){b.classList.add('pressed');setTimeout(()=>b.classList.remove('pressed'),105)}press(k)});
let lastDraw=0;function tick(now){let redraw=false;if(page==='snake'&&gameState==='running'&&now>=nextMove){move(now);redraw=true}if(page==='tune'&&playing){if(now>=nextNote)playStep(now);if(now-lastDraw>55||!playing)redraw=true}if(page==='sms'&&lastKey&&now-lastTap>=850){finishTap();redraw=true}if(noticeUntil&&now>=noticeUntil){noticeUntil=0;redraw=true}if((page==='sms'&&now-lastDraw>240)||(page==='home'&&now-lastDraw>1000))redraw=true;if(redraw){draw();lastDraw=now}requestAnimationFrame(tick)}
document.addEventListener('visibilitychange',()=>{if(document.hidden){if(page==='snake'&&gameState==='running')gameState='paused';pauseTune();draw()}});
draw();requestAnimationFrame(tick);