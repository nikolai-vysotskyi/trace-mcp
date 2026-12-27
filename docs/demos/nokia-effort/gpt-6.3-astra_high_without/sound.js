let audioContext, master;
let soundOn=true;
function enableAudio() {
  const Audio=window.AudioContext||window.webkitAudioContext;
  if(!Audio) return;
  if(!audioContext) {
    audioContext=new Audio();
    master=audioContext.createGain();
    master.gain.value=Number(soundOn);
    master.connect(audioContext.destination);
  }
  if(audioContext.state==='suspended') audioContext.resume();
}
function soundSetting(enabled) {
  soundOn=enabled;
  if(master) master.gain.setTargetAtTime(Number(enabled),audioContext.currentTime,.005);
  const button=document.querySelector('#sound');
  button.setAttribute('aria-pressed',enabled);
  button.title=enabled?'Выключить звук':'Включить звук';
  button.setAttribute('aria-label',button.title);
}
function beep(hz=870,length=.045,volume=.028,start=0) {
  if(!audioContext) return;
  const at=start||audioContext.currentTime;
  const oscillator=audioContext.createOscillator();
  const envelope=audioContext.createGain();
  oscillator.type='square';
  oscillator.frequency.value=hz;
  envelope.gain.setValueAtTime(0,at);
  envelope.gain.linearRampToValueAtTime(volume,at+.005);
  envelope.gain.setValueAtTime(volume,at+length-.01);
  envelope.gain.linearRampToValueAtTime(0,at+length);
  oscillator.connect(envelope).connect(master);
  oscillator.start(at);
  oscillator.stop(at+length);
  return oscillator;
}

// Gran vals by Francisco Tárrega, upper voice, Antich y Tena plate 360.
// Boije collection, The Music and Theatre Library of Sweden. IMSLP #44650.
// Pairs represent pitch (MIDI) and length in ticks. Zero pitch is a rest.
const tones=[
  {name:'Gran Vals',tick:.131,notes:[
    [76,1],[74,1],[66,2],[68,2],[73,1],[71,1],[62,2],[64,2],
    [71,1],[69,1],[61,2],[64,2],[57,6],[0,4]
  ]},
  {name:'Пульс',tick:.115,notes:[
    [67,1],[72,1],[79,2],[0,1],[76,1],[74,2],[67,1],[72,1],[79,1],
    [81,1],[76,2],[0,2],[69,1],[74,1],[77,2],[76,1],[74,1],[72,4],[0,4]
  ]},
  {name:'Орбита',tick:.155,notes:[
    [71,2],[78,1],[0,1],[78,1],[81,1],[79,2],[76,1],[71,2],[0,1],
    [71,2],[78,1],[0,1],[79,1],[78,1],[74,2],[71,3],[0,3]
  ]}
];
let track=0, playing=false, offset=0, startedAt=0, scheduled=[], animation, timer;
const duration=()=>tones[track].notes.reduce((sum,n)=>sum+n[1],0)*tones[track].tick;
const clock=()=>audioContext?audioContext.currentTime:performance.now()/1000;
const position=()=>playing?(clock()-startedAt)%duration():offset;
function scheduleLoop(loopStart) {
  const {notes,tick}=tones[track];
  let t=loopStart;
  const now=clock();
  scheduled=scheduled.filter(note=>note.end>now);
  for(const [pitch,len] of notes) {
    const end=t+tick*len*.89;
    if(pitch && audioContext && end>now+.02) {
      const start=Math.max(t,now);
      scheduled.push({node:beep(440*2**((pitch-69)/12),end-start,.055,start),end});
    }
    t+=tick*len;
  }
  // Queue the next loop before the audio clock reaches its first note.
  timer=setTimeout(()=>scheduleLoop(t),Math.max(0,(t-clock()-.15)*1000));
}
function startMusic() {
  playing=true;
  startedAt=clock()-offset;
  scheduleLoop(startedAt);
  function frame(){
    musicScreen();
    animation=requestAnimationFrame(frame);
  }
  frame();
}
function stopMusic(reset=false) {
  offset=reset?0:position();
  playing=false;
  clearTimeout(timer);
  cancelAnimationFrame(animation);
  scheduled.forEach(({node})=>node.stop());
  scheduled=[];
}
function musicScreen() {
  erase();
  const {name,notes,tick}=tones[track];
  center(name,1,1);
  print('<',1,1);
  print('>',79,1);
  let t=position()/tick;
  let pitch=0;
  for(const note of notes) {
    if(t<note[1]) {pitch=note[0];break;}
    t-=note[1];
  }
  // The bars follow pitch and note duration, even in silent mode.
  for(let i=0;i<16;i++){
    const d=Math.abs(i-(pitch-57)*.6);
    const height=pitch?1+Math.round((5/(1+d*.5)+2*Math.sin(i*.6+t*2)**2)*Math.exp(-t*.36)):1;
    for(let j=0;j<height;j++) box(3+5*i,32-3*j,4,2);
  }
  box(2,36,Math.floor(80*position()/duration()),1);
  center(playing?'Пауза':offset?'Дальше':'Играть',40,1);
}
