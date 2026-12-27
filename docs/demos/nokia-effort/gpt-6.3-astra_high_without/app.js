const $=selector=>document.querySelector(selector);
const shortcuts=document.querySelectorAll('nav button');
const dialog=$('dialog');
function loadSetting(key,fallback) {
  try {return memoryStore.getItem('3310.'+key)??fallback;} catch {return fallback;}
}
function saveSetting(key,value) {
  try {memoryStore.setItem('3310.'+key,value);} catch {}
}
let mode='home', selection=0;
const apps=['snake','sms','music'];
const names=['Змейка','SMS','Рингтоны'];
const hints={
  menu:'<h2>Меню</h2><p>Листайте стрелками и нажимайте синюю кнопку для выбора.</p>',
  snake:'<h2>Змейка</h2><p><kbd>2</kbd> вверх &nbsp; <kbd>8</kbd> вниз</p><p><kbd>4</kbd> влево &nbsp; <kbd>6</kbd> вправо</p><p><kbd>5</kbd> старт и пауза</p>',
  sms:'<h2>Набор SMS</h2><p>Печатайте с клавиатуры или нажимайте цифру несколько раз.</p><p><kbd>*</kbd> язык &nbsp; <kbd>#</kbd> регистр</p><p><kbd>0</kbd> пробел &nbsp; <kbd>1</kbd> знаки</p><p><kbd>C</kbd> стереть букву</p>',
  music:'<h2>Рингтоны</h2><p>Стрелками выберите мелодию.</p><p>Синяя кнопка включает музыку и ставит её на паузу.</p>'
};
function showHints() {
  $('#hint').hidden=mode!=='home';
  $('#controls').hidden=mode==='home';
  $('#controls').innerHTML=mode==='home'?'':hints[mode]+'<button id="home">На главный экран</button>';
  shortcuts.forEach(b=>b.setAttribute('aria-pressed',b.dataset.mode===mode));
}
function go(next) {
  if(playing||mode==='music') stopMusic(true);
  clearTimeout(gameTimer);
  finishLetter();
  mode=next;
  if(apps.includes(next)) selection=apps.indexOf(next);
  if(next==='snake') resetGame();
  if(next==='sms') {
    smsStep='write';
    cursor=message.length;
    updateLegends();
  } else updateLegends(true);
  showHints();
  draw();
}
function draw() {
  erase();
  lcd.setAttribute('aria-label',({home:'Главный экран. Меню',menu:'Меню. '+names[selection],
    sms:'SMS. '+message,snake:'Змейка. Счёт '+score,music:'Рингтоны. '+tones[track].name})[mode]);
  if(mode==='home') homeScreen();
  if(mode==='menu') list(names,selection);
  if(mode==='sms') smsScreen();
  if(mode==='snake') gameScreen();
  if(mode==='music') musicScreen();
}
function list(items,index) {
  items.forEach((label,i)=>{
    const y=i*12;
    if(i===index) box(0,y,84,11);
    print(label,3,y+2,1,i===index);
  });
  center('Выбор',40,1);
}

let snake, direction, turns, food, gameTimer, statusGame, score=0;
let record=Number(loadSetting('record',0));
const vectors={2:[0,-1],4:[-1,0],6:[1,0],8:[0,1]};
function resetGame() {
  snake=[[8,4],[7,4],[6,4],[5,4],[5,5],[5,6],[4,6],[3,6]];
  direction=vectors[6];
  turns=[];
  food=[14,4];
  score=0;
  statusGame='ready';
}
function placeFood() {
  const free=[];
  for(let x=0;x<20;x++) for(let y=0;y<9;y++)
    if(!snake.some(([a,b])=>x===a && y===b)) free.push([x,y]);
  if(!free.length) statusGame='win';
  else food=free[Math.floor(Math.random()*free.length)];
}
function tickGame() {
  if(statusGame!=='run'||mode!=='snake') return;
  direction=turns.shift()||direction;
  const x=snake[0][0]+direction[0], y=snake[0][1]+direction[1];
  const eating=x===food[0]&&y===food[1];
  if(x<0||x>=20||y<0||y>=9||snake.some(([a,b],i)=>a===x&&b===y&&(eating||i<snake.length-1))) {
    statusGame='over';
    beep(135,.24);
  } else {
    snake.unshift([x,y]);
    if(eating) {
      beep(1400,.09);
      score++;
      if(score>record) saveSetting('record',record=score);
      placeFood();
    } else snake.pop();
    if(statusGame==='run') gameTimer=setTimeout(tickGame,Math.max(105,285-score*9));
  }
  draw();
}
function toggleGame() {
  clearTimeout(gameTimer);
  if(statusGame==='run') statusGame='pause';
  else {
    if(['over','win'].includes(statusGame)) resetGame();
    statusGame='run';
    gameTimer=setTimeout(tickGame,285);
  }
}
function gameInput(key) {
  if(key==='5'||key==='ok') return toggleGame();
  const next=vectors[key];
  if(!next) return;
  if(statusGame==='ready') toggleGame();
  if(statusGame!=='run'||turns.length>=2) return;
  const last=turns.at(-1)||direction;
  if(last[0]*next[0]+last[1]*next[1]===0) turns.push(next);
}
function gameScreen() {
  if(statusGame==='over'||statusGame==='win') {
    center(statusGame==='over'?'Конец игры':'Победа!',1,1);
    center('Счёт '+score,14);
    center('Рекорд '+record,25);
    center('Ещё раз',40,1);
    return;
  }
  print(String(score).padStart(3,'0'),1,0);
  const state={ready:'Старт',run:'Пауза',pause:'Дальше'}[statusGame];
  print(state,83-width(state,1),0,1);
  box(0,9,84,39);
  erase(1,10,82,37);
  snake.forEach(([x,y],i)=>{
    box(2+x*4,11+y*4,4,4);
    if(i) erase(3+x*4,12+y*4,1,1);
  });
  const [fx,fy]=food;
  box(3+fx*4,11+fy*4,2,4);
  box(2+fx*4,12+fy*4,4,2);
  if(statusGame==='pause') {
    erase(21,22,42,12);
    center('Пауза',24,1);
  } else if(statusGame==='ready') center('Змейка',13,1);
}

const alphabets=[
  [' ','.,?!-','абвг','деёжз','ийкл','мноп','рсту','фхцч','шщъы','ьэюя'],
  [' ','.,?!-','abc','def','ghi','jkl','mno','pqrs','tuv','wxyz']
];
let message=loadSetting('draft','').slice(0,160);
let cursor=message.length,language=0,upper=!message, smsStep='write',smsChoice=0, number='';
let lastDigit=null,letterTimer;
function updateLegends(reset=false) {
  for(let i=2;i<=9;i++) {
    const label=document.getElementById('cap-'+i).querySelector('.letters');
    label.textContent=alphabets[reset?1:language][i];
    label.setAttribute('font-size',label.textContent.length>4?12:15);
  }
}
function finishLetter() {
  if(lastDigit!==null && upper) upper=false;
  lastDigit=null;
  clearTimeout(letterTimer);
}
function addChar(ch) {
  if(message.length>=160) return;
  message=message.slice(0,cursor)+ch+message.slice(cursor);
  cursor++;
  saveSetting('draft',message);
}
function removeChar() {
  if(!cursor) return;
  message=message.slice(0,cursor-1)+message.slice(cursor);
  cursor--;
  saveSetting('draft',message);
}
function multiTap(key) {
  const letters=alphabets[language][key]+key;
  let index=0;
  if(lastDigit===key) {
    index=(letters.indexOf(message[cursor-1].toLowerCase())+1)%letters.length;
    removeChar();
  } else finishLetter();
  if(message.length===160) return;
  lastDigit=key;
  addChar(upper?letters[index].toUpperCase():letters[index]);
  clearTimeout(letterTimer);
  letterTimer=setTimeout(()=>{finishLetter();draw();},850);
}
function smsInput(key) {
  const digit=/^\d$/.test(key);
  if(smsStep==='write'&&digit) return multiTap(key);
  finishLetter();
  if(smsStep==='sent') return go('home');
  if(smsStep==='options') {
    if(key==='back') smsStep='write';
    if(key==='up'||key==='down') smsChoice=(smsChoice+(key==='up'?2:1))%3;
    if(key==='ok') {
      if(smsChoice===0) {smsStep='address';number='';}
      if(smsChoice===1) return go('home');
      if(smsChoice===2) smsStep='confirm';
    }
  } else if(smsStep==='confirm') {
    if(key==='ok') {
      message='';cursor=0;upper=true;
      saveSetting('draft','');
      smsStep='write';
    } else if(key==='back') smsStep='options';
  } else if(smsStep==='address') {
    if(key==='back') {
      if(number) number=number.slice(0,-1);
      else smsStep='options';
    } else if(digit&&number.length<15) number+=key;
    else if(key==='ok'&&number) {
      message='';cursor=0;upper=true;
      saveSetting('draft','');
      smsStep='sent';
      beep(1160,.15);
    }
  } else if(key==='back') {
    if(!message) return go('home');
    removeChar();
    if(!message) upper=true;
  } else if(key==='ok') {
    if(!message) return go('home');
    smsChoice=0;
    smsStep='options';
  } else if(key==='up') cursor=Math.max(0,cursor-1);
  else if(key==='down') cursor=Math.min(message.length,cursor+1);
  else if(key==='*') {language=1-language;updateLegends();}
  else if(key==='#') upper=!upper;
}
function smsScreen() {
  if(smsStep==='options') return list(['Отправить','Сохранить','Очистить'],smsChoice);
  if(smsStep==='confirm') {
    center('Удалить SMS?',11);
    center('C - назад',24);
    return center('Удалить',40,1);
  }
  if(smsStep==='address') {
    center('Номер',0,1);
    center(number.slice(-13)+'_',15);
    center('Имитация SMS',28);
    return center(number?'Отправить':'Введите номер',40);
  }
  if(smsStep==='sent') {
    center('Отправлено',8,1);
    center('Имитация SMS',22);
    return center('OK',40,1);
  }
  print(language?(upper?'ABC':'abc'):(upper?'АБВ':'абв'),0,0);
  center('SMS',0);
  const remaining=String(160-message.length);
  print(remaining,84-width(remaining),0);
  box(0,9,84,1);
  const rows=[''];
  let caret;
  for(let i=0;i<=message.length;i++) {
    const ch=message[i]||'';
    if(width(rows.at(-1)+ch)>81) rows.push('');
    if(i===cursor) caret=[width(rows.at(-1))+1,rows.length-1];
    rows[rows.length-1]+=ch;
  }
  const scroll=Math.max(0,caret[1]-2);
  rows.slice(scroll,scroll+3).forEach((s,i)=>print(s,0,12+i*9));
  if(lastDigit!==null) {
    const w=width(message[cursor-1]);
    box(caret[0]-w-1,19+9*(caret[1]-scroll),w,1);
  } else box(caret[0],12+9*(caret[1]-scroll),1,8);
  center(message?'Функции':'Назад',40,1);
}

function press(key) {
  enableAudio();
  if(mode!=='music' && !(mode==='snake'&&statusGame==='run')) beep(700+('123456789*0#'.indexOf(key)+1)*28);
  if(key==='exit'||(key==='back'&&mode!=='sms')) return go('home');
  if(mode==='home') {
    if(['1','2','3'].includes(key)) return go(apps[Number(key)-1]);
    selection=key==='up'?2:0;
    return go('menu');
  }
  if(mode==='menu') {
    if(key==='ok'||key==='5') return go(apps[selection]);
    if(['1','2','3'].includes(key)) return go(apps[Number(key)-1]);
    selection=(selection+(['up','4'].includes(key)?2:1))%3;
  } else if(mode==='snake') {
    gameInput(({up:'2',down:'8'})[key]||key);
  } else if(mode==='sms') {
    smsInput(key);
  } else if(mode==='music') {
    if(key==='ok'||key==='5') {
      if(playing) stopMusic();
      else startMusic();
    } else {
      const resume=playing;
      stopMusic(true);
      track=(track+(['up','4','2'].includes(key)?tones.length-1:1))%tones.length;
      if(resume) startMusic();
    }
  }
  draw();
}

function capFor(key) {
  return document.getElementById('cap-'+(['up','down'].includes(key)?'rocker':key));
}
function flash(key) {
  const cap=capFor(key);
  if(!cap) return;
  cap.classList.add('pressed');
  setTimeout(()=>cap.classList.remove('pressed'),120);
}
for(const button of document.querySelectorAll('.key')) {
  const key=button.dataset.key;
  const cap=capFor(key);
  let hold,held=false;
  button.onpointerenter=()=>cap.classList.add('hover');
  button.onpointerleave=()=>cap.classList.remove('hover');
  button.onpointerdown=e=>{
    if(e.button!==0) return;
    button.setPointerCapture(e.pointerId);
    cap.classList.add('pressed');
    held=false;
    if(key==='back'&&mode==='sms') hold=setTimeout(()=>{held=true;press('exit');},550);
  };
  button.onpointercancel=button.onpointerup=()=>{
    cap.classList.remove('pressed');
    clearTimeout(hold);
  };
  button.onclick=e=>{
    if(!held||!e.detail) {
      flash(key);
      press(key);
    }
    held=false;
    button.blur();
  };
}
for(const button of shortcuts) {
  button.onclick=()=>{
    button.blur();
    enableAudio();
    const next=button.dataset.mode;
    if(mode===next) return go('home');
    beep();
    go(next);
    if(next==='music') startMusic();
  };
}
$('#controls').onclick=e=>{if(e.target.id==='home') go('home');};
for(const button of document.querySelectorAll('.colors button')) {
  button.onclick=()=>{
    changeCase(button.dataset.case);
    saveSetting('color',button.dataset.case);
    button.blur();
  };
}
$('#sound').onclick=e=>{
  enableAudio();
  soundSetting(!soundOn);
  saveSetting('sound',soundOn);
  if(soundOn) beep();
  e.currentTarget.blur();
};
$('#help').onclick=e=>{
  e.currentTarget.blur();
  pauseActivity();
  dialog.showModal();
};
dialog.onclick=e=>{
  if(e.target!==dialog) return;
  const r=dialog.getBoundingClientRect();
  if(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom) dialog.close();
};
function pauseActivity() {
  if(mode==='snake'&&statusGame==='run') toggleGame();
  if(playing) stopMusic();
  draw();
}
document.addEventListener('visibilitychange',()=>{
  if(document.hidden) pauseActivity();
});
window.addEventListener('keydown',e=>{
  if(dialog.open||e.altKey||e.ctrlKey||e.metaKey||e.isComposing) return;
  if(e.target.tagName==='BUTTON'&&(e.key==='Enter'||e.key===' ')) return;
  if(mode==='sms'&&smsStep==='write'&&e.key.length===1&&
     !/^[0-9*#]$/.test(e.key)&&Object.hasOwn(chars,e.key)) {
    e.preventDefault();
    finishLetter();
    addChar(e.key);
    upper=false;
    draw();
    return;
  }
  const keys={Enter:'ok',' ':'ok',Escape:'exit',Backspace:'back',Delete:'back',
    ArrowLeft:'up',ArrowRight:'down',ArrowUp:'up',ArrowDown:'down'};
  if(mode==='snake') Object.assign(keys,{ArrowLeft:'4',ArrowRight:'6',ArrowUp:'2',ArrowDown:'8',
    w:'2',a:'4',s:'8',d:'6',ц:'2',ф:'4',ы:'8',в:'6'});
  const key=keys[e.key]||(/^[0-9*#]$/.test(e.key)?e.key:null);
  if(!key) return;
  e.preventDefault();
  if(e.repeat&&key!=='back') return;
  flash(key);
  press(key);
});

const savedCase=loadSetting('color','blue');
if(Object.hasOwn(paint,savedCase)) changeCase(savedCase);
soundSetting(loadSetting('sound','true')==='true');
go('home');
setInterval(()=>{if(mode==='home') draw();},10000);
