const $=s=>document.querySelector(s), all=s=>[...document.querySelectorAll(s)]
const lcd=$('#lcd'),ctx=lcd.getContext('2d'),ink='#253415'
const letters=[' .','.,?!','абвг','дежз','ийкл','мноп','рсту','фхцч','шщъы','ьэюя']
letters[3]='деёжз'
const latin=[' ', '.,?!','abc','def','ghi','jkl','mno','pqrs','tuv','wxyz']
function key(id,x,y,angle,path,label,content){
 $('#keys').insertAdjacentHTML('beforeend',`<g class="key" data-id="${id}" role="button" aria-label="${label}" tabindex="0" transform="translate(${x} ${y}) rotate(${angle})"><path d="${path}" transform="translate(0 3)" stroke="#080917" stroke-width="4" fill="#525563"/><path d="${path}" stroke="#333544" fill="url(#key)"/><g pointer-events="none" fill="#242638" font-family="Arial" font-weight="bold" text-anchor="middle">${content}</g></g>`)
}
const oval='M-39 0Q-40 -19 -14 -20L14 -20Q40 -19 39 0Q38 20 0 20Q-38 20 -39 0'
key('ok',165,350,0,'M-61 -4Q-66 -23 -38 -20Q0 -16 38 -20Q66 -23 61 -4Q49 21 0 23Q-49 21 -61 -4','Выбрать','<path d="M-23 0Q0 5 23 0" stroke="#205493" stroke-width="6" fill="none" stroke-linecap="round"/>')
key('c',71,378,33,oval,'Назад или стереть','<text y="8" font-size="24">C</text>')
for(const [id,x,y,angle] of [['up',271,356,-40],['down',230,386,-29]]){
 key(id,x,y,angle,'M-27 0Q-27 -16 0 -16Q27 -16 27 0Q27 16 0 16Q-27 16 -27 0',id==='up'?'Вверх':'Вниз',`<path transform="rotate(${-angle+(id==='up'?0:180)})" d="M-9 5L0 -6L9 5Z"/>`)
}
;[...'123456789*0#'].forEach((id,i)=>{
 const col=i%3-1,row=Math.floor(i/3),sub=['.,?!','abc','def','ghi','jkl','mno','pqrs','tuv','wxyz','+','␣','⇧'][i]
 key(id,165+col*(91-row),438+row*58-(col?10:0),-col*10,oval,id,`<text x="-16" y="8" font-size="24">${id}</text><text x="12" y="6" font-size="14">${sub}</text>`)
})
const themes=[['#363f60','#20263f','#687397'],['#888b8c','#505359','#cdd0cf'],['#853849','#461729','#bc6877']]
all('#colors button').forEach((b,i)=>{
 b.style.backgroundColor=themes[i][0]
 b.onclick=()=>{
  all('#colors button').forEach(t=>t.classList.toggle('active',t===b))
  themes[i].forEach((v,j)=>$('#phone').style.setProperty(['--mid','--dark','--light'][j],v))
 }
})
$('#colors button').click()
function read(k){try{return memoryStore.getItem(k)||''}catch{return ''}}
function save(k,v){try{memoryStore.setItem(k,v)}catch{}}
let started=false,mode=0,sound=false,audio,playing=false,dead=false,score=0,best=+read('best'),snake,food,dir,queue,timer
let sms=read('sms'),layout=0,upper=true,last='',stamp=0,cycle=0,saved=false
let ringing=false,beat=0,ringTimer
const tune=[76,0,71,74,79,0,78,74,71,0,67,71,74,0,0,0,72,76,81,0,79,76,72,69,71,74,78,0,76,0,0,0]
function tone(note,duration=.065){
 if(!sound||!note||!audio)return
 const osc=audio.createOscillator(),gain=audio.createGain(),t=audio.currentTime
 osc.type='square';osc.frequency.value=440*2**((note-69)/12)
 gain.gain.setValueAtTime(.035,t);gain.gain.exponentialRampToValueAtTime(.0001,t+duration)
 osc.connect(gain).connect(audio.destination);osc.start();osc.stop(t+duration)
}
$('#sound').onclick=()=>{
 sound=!sound
 if(sound){audio??=new AudioContext();audio.resume();tone(80)}
 $('#sound span').textContent=sound?'Звук вкл.':'Звук выкл.'
 $('#sound').setAttribute('aria-pressed',sound)
 $('#waves').setAttribute('d',sound?'M16 9q3 3 0 6m3-9q6 6 0 12':'M16 9l6 6m0-6-6 6')
}
function rect(x,y,w,h){ctx.fillStyle=ink;ctx.fillRect(x,y,w,h)}
function label(str,x,y,size=10,align='center'){
 ctx.font='bold '+size+'px Arial';ctx.textAlign=align;ctx.fillStyle=ink;ctx.fillText(str,x,y)
}
function reset(){
 started=playing=dead=false;score=0;queue=[];dir=[1,0];food=[16,4]
 snake=[[12,4],[11,4],[10,4],[9,4],[9,3],[9,2],[9,1],[8,1],[7,1],[6,1],[5,1],[4,1],[4,2],[4,3],[4,4],[4,5],[4,6],[5,6],[6,6]]
}
function step(){
 if(!playing)return
 dir=queue.shift()||dir
 const x=snake[0][0]+dir[0],y=snake[0][1]+dir[1],eat=x===food[0]&&y===food[1]
 if(x<0||y<0||x>=21||y>=9||snake.slice(0,eat?undefined:-1).some(p=>p[0]===x&&p[1]===y)){
  playing=false;dead=true;tone(48,.4);draw();return
 }
 snake.unshift([x,y])
 if(!eat)snake.pop()
 else{
  tone(88,.15);score++
  if(score>best){best=score;save('best',score)}
  if(snake.length===189){dead=true;playing=false;draw();return}
  do{food=[Math.floor(Math.random()*21),Math.floor(Math.random()*9)]}while(snake.some(p=>p[0]===food[0]&&p[1]===food[1]))
 }
 draw();timer=setTimeout(step,Math.max(115,320-score*10))
}
function game(k){
 if(k==='c'){clearTimeout(timer);reset();return}
 if(k==='ok'||k==='5'){
  if(dead)reset()
  started=true;playing=!playing;clearTimeout(timer);if(playing)timer=setTimeout(step,360);return
 }
 const d=({'2':[0,-1],'4':[-1,0],'6':[1,0],'8':[0,1],up:[0,-1],down:[0,1]})[k]
 if(!d||dead)return
 const prev=queue.at(-1)||dir
 if(queue.length<2&&(d[0]*prev[0]+d[1]*prev[1]===0))queue.push(d)
 if(!playing)game('ok')
}
function compose(k,direct=false){
 saved=false
 if(direct){if(sms.length<70)sms+=k;last=''}
 else if(/^\d$/.test(k)){
 const group=layout===2?k:(layout?latin:letters)[k]+k
 const repeat=layout!==2&&k===last&&Date.now()-stamp<850
 if(!repeat&&sms.length>=70)return
 if(repeat)sms=sms.slice(0,-1)
 cycle=repeat?(cycle+1)%group.length:0
 sms+=upper?group[cycle].toUpperCase():group[cycle]
 last=k;stamp=Date.now()
 }else{
 last=''
 if(k==='c')sms=sms.slice(0,-1)
 if(k==='*'||k==='up')layout=(layout+1)%3
 if(k==='#'||k==='down')upper=!upper
 if(k==='ok')saved=true
 }
 save('sms',sms)
}
function ring(k){
 if(k==='c'){ringing=false;beat=0;clearInterval(ringTimer)}
 if(k==='ok'||k==='5'){
 ringing=!ringing;clearInterval(ringTimer)
 if(ringing){const tick=()=>{tone(tune[beat],.17);beat=(beat+1)%tune.length;draw()};tick();ringTimer=setInterval(tick,165)}
 }
}
function draw(){
 ctx.clearRect(0,0,108,74)
 let action
 if(mode===0){
 label(String(score).padStart(3,'0'),4,10,10,'left')
 label('★ '+best,53,10)
 rect(87,4,15,7);rect(102,6,2,3)
 for(let i=0;i<3;i++)ctx.clearRect(88+i*5,5,1,5)
 rect(1,13,106,1);rect(1,60,106,1)
 if(dead){label(snake.length===189?'Победа!':'Игра окончена',54,35,12);label('Счёт '+score,54,50)}
 else{
 snake.forEach(([x,y],i)=>{rect(2+x*5,15+y*5,4,4);if(!i)ctx.clearRect(3+x*5,16+y*5,1,1)})
 const x=food[0]*5+2,y=food[1]*5+15
 rect(x-1,y,6,4);rect(x,y-1,4,6);rect(x+2,y-3,2,2)
 }
 action=dead?'Заново':playing?'Пауза':!started?'Играть':'Продолжить'
 }else if(mode===1){
 label(['АБВ','ABC','123'][layout][upper?'toUpperCase':'toLowerCase'](),3,10,10,'left')
 label((70-sms.length)+'/70',105,10,10,'right');rect(2,13,104,1)
 let lines=[''];ctx.font='bold 10px Arial'
 for(const ch of sms){if(ctx.measureText(lines.at(-1)+ch).width>99)lines.push('');lines[lines.length-1]+=ch}
 lines.slice(-4).forEach((s,i)=>label(s,3,24+i*11,10,'left'))
 rect(4+Math.ceil(ctx.measureText(lines.at(-1)).width),16+(Math.min(4,lines.length)-1)*11,1,10)
 action=saved?'Сохранено':'Сохранить'
 }else{
 label('♫ Классика',54,12,12)
 for(let i=0;i<17;i++){
 const h=1+Math.floor(Math.abs(Math.sin((i+beat)*.63)*Math.cos((i-beat)*.24))*8)
 for(let j=0;j<h;j++)rect(4+i*6,48-j*4,4,3)
 }
 rect(4,55,100,1);rect(4+Math.floor(96*beat/32),54,4,3)
 action=ringing?'Пауза':'Играть'
 }
 label(action,54,71,11)
 const data=ctx.getImageData(0,0,108,74)
 for(let i=3;i<data.data.length;i+=4)data.data[i]=data.data[i]>104?255:0
 ctx.putImageData(data,0,0)
 lcd.ariaLabel=all('nav button')[mode].textContent+' '+(mode===1?sms:mode===0?score:'')+' '+action
}
const tips=[
 [['↑','↓','←','→',''],['2','4','6','8','Ход'],['Enter','Старт / пауза'],['C','Сброс']],
 [['2–9','Буквы'],['0','Пробел'],['*','Язык / цифры'],['#','Регистр'],['C','Стереть']],
 [['Enter','Старт / пауза'],['C','Сброс']]
]
function select(i){
 clearTimeout(timer);playing=false;ring('c');mode=i;last='';saved=false
 all('nav button').forEach((b,j)=>b.classList.toggle('active',i===j))
 $('#tips').innerHTML=tips[i].map(row=>'<div>'+row.slice(0,-1).map(k=>'<kbd>'+k+'</kbd>').join('')+'<span>'+row.at(-1)+'</span></div>').join('')
 draw()
}
function press(k){
 const el=$('[data-id="'+k+'"]')
 if(el){el.classList.add('pressed');setTimeout(()=>el.classList.remove('pressed'),110)}
 if(mode!==2)tone(72)
 ;[game,compose,ring][mode](k);draw()
}
all('nav button').forEach((b,i)=>b.onclick=()=>{select(i);b.blur()})
all('.key').forEach(g=>g.onclick=()=>{press(g.dataset.id);g.blur()})
lcd.onclick=()=>press('ok')
document.addEventListener('keydown',e=>{
 if(e.metaKey||e.ctrlKey||e.altKey)return
 if(e.key==='Enter'&&e.target.matches('.key')){press(e.target.dataset.id);return}
 if(e.key==='Enter'&&e.target.matches('button')&&e.target.matches(':focus-visible'))return
 const k=e.key
 if(mode===1&&k.length===1&&!/[0-9*#]/.test(k)){e.preventDefault();compose(k,true);draw();return}
 const id=({ArrowUp:'2',ArrowDown:'8',ArrowLeft:'4',ArrowRight:'6',Enter:'ok',' ':'ok',Escape:'c',Backspace:'c',c:'c',C:'c',с:'c',С:'c'})[k]||k
 if(/^(ok|c|[0-9*#])$/.test(id)){e.preventDefault();if(!e.repeat||id==='c')press(id)}
})
document.addEventListener('visibilitychange',()=>{if(document.hidden){if(playing)game('ok');if(ringing)ring('ok');draw()}})
reset();select(0)
