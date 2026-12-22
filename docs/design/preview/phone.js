'use strict';
/* The phone page. Drawings are original, inline SVG; classes pick up the tokens in phone.css. */
const svg=(label,body)=>`<svg class="art" viewBox="0 0 240 200" role="img" aria-label="${label}">${body}</svg>`;
const paper=(x,y,w=74,h=104,r=0)=>`<g transform="rotate(${r} ${x+w/2} ${y+h/2})"><rect class="sheet-art" x="${x}" y="${y}" width="${w}" height="${h}" rx="2"/><path class="words" d="M${x+10} ${y+16}h${w*.5}M${x+10} ${y+30}h${w-20}M${x+10} ${y+40}h${w-24}M${x+10} ${y+50}h${w-20}M${x+10} ${y+60}h${w-34}M${x+10} ${y+h-16}h${w*.35}"/></g>`;
const corners=(x,y,w,h,c='frame')=>`<path class="${c}" d="M${x} ${y+22}v-22h22M${x+w-22} ${y}h22v22M${x+w} ${y+h-22}v22h-22M${x+22} ${y+h}h-22v-22"/>`;
const computer=inner=>`<rect class="screen" x="42" y="30" width="156" height="104" rx="8"/><path class="line" d="M24 150h192l-10 12H34z"/>${inner}`;
const digits=[0,1,2,3,4,5].map(i=>`<rect class="digit" x="${56+i*22+(i>2?4:0)}" y="68" width="16" height="24" rx="3"/>`).join('');
const phone=(x,y)=>`<rect class="screen" x="${x}" y="${y}" width="44" height="80" rx="9"/><path class="line" d="M${x+16} ${y+8}h12"/>`;
const ART={
 frame:svg('A sheet of paper lying flat, with all four corners inside the camera frame',`<rect class="table" x="20" y="6" width="200" height="188" rx="14"/>${paper(72,36,96,128)}${corners(52,20,136,160)}`),
 code:svg('Your computer showing a six-digit code',computer(digits)),
 wrong:svg('A code that does not match',computer(digits+'<path class="warn" d="M104 108l32 0"/>')),
 sending:svg('A paper on its way to your computer',`${paper(20,52,60,84,-7)}<path class="path" d="M90 96h40"/><path class="line" d="M122 88l10 8-10 8"/><rect class="screen" x="142" y="58" width="80" height="58" rx="6"/><path class="line" d="M132 128h100"/>`),
 sent:svg('The paper has landed in a drawer',`${paper(83,14,74,96,-4)}<rect class="drawer" x="36" y="92" width="168" height="92" rx="10"/><rect class="label" x="74" y="108" width="92" height="24" rx="4"/><path class="line" d="M100 154a20 12 0 0040 0z"/><circle class="stamp-ring" cx="120" cy="54" r="26"/><path class="stamp-tick" d="M108 55l9 9 17-19"/>`),
 failed:svg('The connection between your phone and computer is broken',`${phone(26,58)}<path class="path" d="M80 98h24M136 98h24"/><path class="warn" d="M112 84l16 28M128 84l-16 28"/><rect class="screen" x="170" y="70" width="52" height="42" rx="5"/><path class="line" d="M162 124h68"/>`),
 big:svg('A photo too large for the frame',`${paper(52,8,136,184,3)}${corners(72,44,96,112,'warn')}`),
 expired:svg('A code that has run out of time',computer(`<g class="faded">${digits}</g>`)+'<circle class="face" cx="190" cy="140" r="28"/><path class="warn" d="M190 124v16l12 7"/>')
};
const shoot=(label,kind='primary')=>`<label class="btn ${kind}">${label}<input type="file" accept="image/*" capture="environment"></label>`;
const button=label=>`<button class="btn primary" type="button">${label}</button>`;
const field=(v,bad)=>`<input type="text" inputmode="numeric" maxlength="7" autocomplete="one-time-code" aria-label="Six-digit code" placeholder="000 000" value="${v}"${bad?' aria-invalid="true"':''}>`;
const STATES={
 ready:['Ready',ART.frame,'<p class="lead">Lay the paper flat in good light, then take one photo.</p><p class="tip">Keep all four corners in view.</p>',shoot('Take a photo')],
 code:['Code entry',ART.code,'<p class="lead">Enter the six-digit code shown on your computer.</p>'+field(''),button('Connect')],
 'wrong-code':['Wrong code',ART.wrong,'<p class="lead">That code doesn’t match. Check the screen on your computer and try again.</p>'+field('481 960',true),button('Connect')],
 sending:['Sending',ART.sending,'<p class="lead">Sending…</p><div class="bar" role="progressbar" aria-label="Sending"><i></i></div><p class="tip">Keep this page open.</p>',''],
 sent:['Sent',ART.sent,'<p class="lead">Sent. You can take another.</p><p class="tip">It is on your desk on the computer.</p>',shoot('Take another')],
 failed:['Did not send',ART.failed,'<p class="lead">That didn’t send. Check the Wi-Fi and try again.</p>',button('Try again')+shoot('Take a new photo','second')],
 'too-large':['Too large',ART.big,'<p class="lead">That photo is too large. Try one under 20 MB.</p>',shoot('Take a photo')],
 expired:['Expired',ART.expired,'<p class="lead">This link has expired. Scan the code on your computer again.</p>','']
};
function draw(){const k=location.hash.slice(1)in STATES?location.hash.slice(1):'ready',[,art,words,actions]=STATES[k];
 document.getElementById('page').innerHTML=`<h1>Add to Ligpit</h1><div class="sheet">${art}${words}</div>${actions?`<div class="actions">${actions}</div>`:''}<p class="note">Use this on your home Wi-Fi. Uploads are not encrypted, so someone on the same network could read them.</p>`;
 document.getElementById('states').innerHTML=Object.entries(STATES).map(([id,s])=>`<a href="#${id}"${id===k?' aria-current="page"':''}>${s[0]}</a>`).join('')+'<a href="index.html">All screens</a>'}
addEventListener('hashchange',draw);draw();
