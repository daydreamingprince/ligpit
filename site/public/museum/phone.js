'use strict';
const shoot=label=>`<label class="btn primary">${label}<input type="file" accept="image/*" capture="environment"></label>`;
const sheet=h=>`<div class="sheet">${h}</div>`;
const STATES={
 ready:['Ready',sheet('<p>Lay the paper flat in good light, then take one photo.</p>')+shoot('Take a photo')],
 code:['Code entry',sheet('<p>Enter the six-digit code shown on your computer.</p><input type="text" inputmode="numeric" maxlength="7" aria-label="Six-digit code">')+'<button class="btn primary" type="button">Connect</button>'],
 'wrong-code':['Wrong code',sheet('<p>That code doesn’t match. Check the screen on your computer and try again.</p><input type="text" inputmode="numeric" maxlength="7" aria-label="Six-digit code" value="481 960">')+'<button class="btn primary" type="button">Connect</button>'],
 sending:['Sending',sheet('<p>Sending…</p><div class="bar" role="progressbar" aria-label="Sending"><i></i></div>')],
 sent:['Sent',sheet('<div class="tick" aria-hidden="true">✓</div><p><b>Sent. You can take another.</b></p><p class="muted">It is on your desk on the computer.</p>')+shoot('Take another')],
 failed:['Did not send',sheet('<p>That didn’t send. Check the Wi-Fi and try again.</p>')+'<button class="btn primary" type="button">Try again</button>'+shoot('Take a new photo').replace('primary','')],
 'too-large':['Too large',sheet('<p>That photo is too large. Try one under 20 MB.</p>')+shoot('Take a photo')],
 expired:['Expired',sheet('<p>This link has expired. Scan the code on your computer again.</p>')]
};
function draw(){const k=location.hash.slice(1)in STATES?location.hash.slice(1):'ready';
 document.getElementById('page').innerHTML=`<h1>Add to Ligpit</h1>${STATES[k][1]}<p class="note">Use this on your home Wi-Fi. Uploads are not encrypted, so someone on the same network could read them.</p><nav aria-label="Preview states, not part of the page">${Object.entries(STATES).map(([id,s])=>`<a href="#${id}">${s[0]}</a>`).join('')}<a href="index.html">All screens</a></nav>`}
addEventListener('hashchange',draw);draw();
