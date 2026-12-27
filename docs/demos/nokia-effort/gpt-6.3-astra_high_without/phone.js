// The faceplate, keypad and hit areas share a 360 × 784 coordinate system.
const device = document.querySelector('#device');
const paint = {
  blue:['#687591','#38435e','#242c45','#13192c','#090d1d'],
  silver:['#fafafa','#dbd9d2','#adaeaf','#787980','#34363d'],
  red:['#ff8173','#cc3d39','#9a2027','#621120','#36091a'],
  green:['#66bbae','#248677','#145b56','#0c3639','#061d22']
};
function changeCase(color) {
  paint[color].forEach((tone,i)=>device.style.setProperty('--p'+i,tone));
  document.querySelectorAll('.colors button').forEach(b=>b.setAttribute('aria-pressed',b.dataset.case===color));
}

function gradient(id,stops,vertical=false) {
  return '<linearGradient id="'+id+'" '+(vertical?'x2="0" y2="1"':'')+'>'+
    stops.map(stop=>{
      const [pos,color,opacity=1]=stop.split(' ');
      return '<stop offset="'+pos+'%" style="stop-color:'+color+'" stop-opacity="'+opacity+'"/>';
    }).join('')+'</linearGradient>';
}

const outer = 'M180 4 C278 4 321 20 339 70 C361 138 361 272 356 379 C352 478 347 601 337 682 C330 751 301 780 180 780 C59 780 30 751 23 682 C13 601 8 478 4 379 C-1 272 -1 138 21 70 C39 20 82 4 180 4Z';
const band = 'M180 93 C303 93 330 103 337 151 Q344 214 340 296 C339 344 327 398 289 425 Q250 453 180 454 Q110 453 71 425 C33 398 21 344 20 296 Q16 214 23 151 C30 103 57 93 180 93Z';
const glass = 'M180 103 C286 103 314 113 319 146 Q325 215 321 289 Q320 319 296 324 Q180 349 64 324 Q40 319 39 289 Q35 215 41 146 C46 113 74 103 180 103Z';
const cradle = 'M180 354 C240 354 301 333 313 346 C327 363 304 409 265 425 Q232 441 180 441 Q128 441 95 425 C56 409 33 363 47 346 C59 333 120 354 180 354Z';

let svg = `<svg class="shell" viewBox="0 0 360 784" aria-hidden="true">
<defs>
  ${gradient('edge',['0 #070b13','2 var(--p2)','5 var(--p0)','10 var(--p1)','80 var(--p2)','95 var(--p3)','99 #060715','100 #232631'])}
  ${gradient('paint',['0 var(--p3)','1 var(--p2)','2 var(--p1)','4 var(--p0)','7 var(--p1)','17 var(--p1)','55 var(--p2)','87 var(--p2)','94 var(--p3)','97 var(--p2)','100 var(--p4)'])}
  ${gradient('shine',['0 #fff .42','1 #fff .09','6 #fff 0','50 #050519 .13','88 #050519 0','96 #050519 .16','99 #030615 .5','100 #000 .65'],true)}
  ${gradient('chrome',['0 #56585e','2 #aaaeb3','5 #eeeae0','9 #d8d7d4','38 #eceae4','78 #d2d2d0','94 #c0bfba','98 #8d9090','100 #444550'])}
  ${gradient('window',['0 #272d3a','35 #191c25','100 #080b13'],true)}
  ${gradient('rim',['0 #08080c','40 #121419','90 #4a4d53','100 #84868b'],true)}
  ${gradient('rubber',['0 #fafaf6','9 #f5f4ef','33 #e8e8e5','75 #cacbc9','94 #aaacac','100 #8f9294'],true)}
  ${gradient('side',['0 #181e25 .46','5 #b8b9ba .35','13 #fff .16','73 #fff 0','90 #434344 .06','100 #11151a .56'])}
  ${gradient('bevel',['0 #fff','25 #ebebe5','80 #8d8e92','100 #606367'],true)}
  ${gradient('stripe',['0 #09679a','45 #40c9ff','100 #0082cf'],true)}
  <clipPath id="clip"><path d="${outer}"/></clipPath>
  <filter id="soft"><feGaussianBlur stdDeviation="2.2"/></filter>
  <filter id="plastic"><feTurbulence type="fractalNoise" baseFrequency=".84" numOctaves="3" stitchTiles="stitch"/></filter>
</defs>
<path d="${outer}" fill="url(#edge)" stroke="#14151e" stroke-width="2"/>
<g transform="translate(4 0) scale(.978 .989)">
 <path d="${outer}" fill="url(#paint)"/>
 <path d="${outer}" fill="url(#shine)"/>
 <path d="M10 165Q16 61 51 37Q79 14 157 11Q60 23 42 62Q28 94 10 165" fill="white" opacity=".23" filter="url(#soft)"/>
 <path d="M38 712Q72 764 180 759T322 712Q304 770 180 770T38 712" fill="#05081a" opacity=".19" filter="url(#soft)"/>
</g>
<path d="M146 6Q147 2 153 2H207Q213 2 214 6Q180 4 146 6" fill="#262832" stroke="#11121e"/>
<path d="${band}" fill="url(#chrome)" stroke="#0b1021" stroke-width="3"/>
<path d="${band}" fill="url(#shine)" stroke="#ffffff" stroke-opacity=".36" stroke-width="1"/>
<path d="${glass}" fill="url(#window)" stroke="#7a7a7a" stroke-width="2"/>
<path d="${glass}" fill="none" stroke="#080a12" stroke-width="2" transform="translate(0 1)"/>
<svg x="122" y="122" width="116" height="19" style="color:#f5f4f1" viewBox="0 0 194 32"><use href="#nokia"/></svg>
<rect x="51" y="157" width="258" height="156" rx="13" fill="url(#rim)"/>
<rect x="55" y="162" width="250" height="145" rx="9" fill="#080c10"/>
<path d="${cradle}" fill="#10111b" stroke="url(#bevel)" stroke-width="3"/>
<path d="${cradle}" fill="none" stroke="#101420" stroke-width="2" transform="translate(0 -1)"/>
`;

// Six recessed openings in the earpiece.
for (let row=0;row<3;row++) {
  for (const side of [-1,1]) {
    const x = 180 + side*(18+row*1.7), y = 38+row*16;
    svg += `<g transform="translate(${x} ${y}) rotate(${side* -6})">
    <rect x="-14" y="-4" width="28" height="10" rx="5" fill="#fff" opacity=".22"/>
    <rect x="-14" y="-5" width="28" height="10" rx="5" fill="var(--p3)"/>
    <rect x="-12" y="-3" width="24" height="7" rx="3.5" fill="#080a12"/>
    </g>`;
  }
}

const buttons=[];
function hit(code,label,x,y,w,h) {
  buttons.push(`<button class="key" aria-label="${label}" data-key="${code}" style="left:${x/3.6}%;top:${y/7.84}%;width:${w/3.6}%;height:${h/7.84}%"></button>`);
}
function key(code,shape,lettering) {
  return `<path d="${shape}" transform="translate(0 2)" stroke="#fff" stroke-opacity=".17" stroke-width="7"/>
    <path d="${shape}" transform="translate(0 1)" stroke="#080a12" stroke-width="7" fill="#0e0e16"/>
    <g class="cap" id="cap-${code}">
      <path d="${shape}" transform="translate(0 2.5)" fill="#474952" stroke="#383b42" stroke-width="2"/>
      <path d="${shape}" fill="url(#rubber)" stroke="url(#bevel)" stroke-width="2"/>
      <path d="${shape}" fill="url(#side)"/>
      <g fill="#22252b" font-family="Arial,sans-serif" text-anchor="middle">${lettering}</g>
    </g>`;
}

svg+=key('ok','M124 365 Q180 373 236 365 C263 361 240 414 217 417 Q180 424 143 417 C120 414 97 361 124 365Z',
  '<path d="M150 385Q180 389 210 385" stroke="#596268" fill="none" stroke-linecap="round" stroke-width="8"/><path d="M150 386Q180 390 210 386" stroke="url(#stripe)" fill="none" stroke-linecap="round" stroke-width="6"/>');
hit('ok','Выбор',118,357,124,75);
const wing='M57 350 Q75 349 101 360 C107 363 109 390 130 411 Q140 427 108 415 C78 403 55 382 54 359 Q53 353 57 350Z';
svg+=key('back',wing,'<text x="86" y="393" font-size="30" transform="rotate(29 86 382)">C</text>');
hit('back','Назад или удалить',43,343,74,80);
svg+=key('rocker','M303 350 Q285 349 259 360 C253 363 251 390 230 411 Q220 427 252 415 C282 403 305 382 306 359 Q307 353 303 350Z',
  '<path d="M275 373l8 -13 7 13zM245 394h15l-8 13z"/><path d="M264 373l13 16" stroke="#999a9a" stroke-width="2"/><path d="M265 373l13 16" stroke="#fff"/>');
hit('up','Вверх',261,341,57,47);
hit('down','Вниз',230,388,61,47);

const legends=['','abc','def','ghi','jkl','mno','pqrs','tuv','wxyz','+','','⇧'];
const middle='M-44 -11 C-42 -24 -30 -22 0 -22 C30 -22 42 -24 44 -11 C48 14 40 21 0 22 C-40 21 -48 14 -44 -11Z';
const left='M-43 -10 Q-44 -29 -20 -25 Q6 -22 34 -12 C47 -7 49 17 37 22 Q24 29 -14 17 Q-43 9 -43 -10Z';
const right='M43 -10 Q44 -29 20 -25 Q-6 -22 -34 -12 C-47 -7 -49 17 -37 22 Q-24 29 14 17 Q43 9 43 -10Z';

[...'123456789*0#'].forEach((code,i)=>{
  const row=Math.floor(i/3),col=i%3;
  const x=180+(col-1)*(101-row*1.5), y=469+row*62+(col===1?18:0);
  const mainX=code==='0'?0:-15;
  let label=`<text x="${mainX}" y="${code==='*'?20:10}" font-size="${code==='*'?39:29}" font-weight="500">${code}</text>
    <text class="letters" x="12" y="6" font-size="${row===3?20:15}" font-weight="600" letter-spacing="-.6">${legends[i]}</text>`;
  if(code==='1') label+='<path d="M10 4h12m-12 0a4 4 0 1 1 4-4v4m8 0a4 4 0 1 0-4-4v4" stroke="#24262d" stroke-width="2" fill="none"/>';
  if(code==='0') label+='<path d="M14 -3v5h15v-5" fill="none" stroke="#22252b" stroke-width="2"/>';
  svg+=`<g transform="translate(${x} ${y}) rotate(${(1-col)*-row*1.4})">`+
    key(code,[left,middle,right][col],'<g transform="rotate('+(1-col)*12+')">'+label+'</g>')+'</g>';
  hit(code,code,x-47,y-30,94,60);
});
svg+=`<ellipse cx="180" cy="734" rx="6" ry="4" fill="#fff" opacity=".22"/>
<ellipse cx="180" cy="733" rx="6" ry="4" fill="#0a0d18"/>
<g clip-path="url(#clip)" opacity=".092" pointer-events="none" style="mix-blend-mode:overlay"><rect width="360" height="784" filter="url(#plastic)"/></g>
</svg>`;
device.innerHTML = svg+'<div id="lcd"><canvas width="84" height="48" aria-label="Экран"></canvas></div>'+buttons.join('');
changeCase('blue');
