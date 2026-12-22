'use strict';
/* The five PDF tools share one frame: the page on the left, choices on the right, Cancel and one action. */
const Tools=(()=>{
 const LIST=[['compress','Compress'],['merge','Merge'],['clean','Clean scan'],['sign','Sign'],['redact','Redact']];
 const target=()=>S.view==='drawer'?S.sel:cur();
 function menu(a){const p=target();if(!p)return;const locked=p.state==='locked';
  popover(a,LIST.filter(([k])=>p.pdf||k==='merge'||k==='clean').map(([k,n])=>`<button type="button" role="menuitem" data-act="tool" data-v="${k}"${locked?' disabled':''}>${n}</button>`).join('')+(locked?'<p>Not available while the PDF is locked.</p>':''),{label:'PDF tools',name:'tools'});
  if(locked)$('#pop').tabIndex=-1,$('#pop').focus()}
 const foot=(primary,act,extra='')=>`<span class="grow"></span><button type="button" class="tb" data-act="close">Cancel</button><button type="button" class="primary" data-act="${act}" ${extra}>${primary}</button>`;
 function frame(name,h,left,right,foot_,onKey){const w=dialog({name,title:h,size:'big',body:`<div class="tool"><div class="tool-view">${left}</div><div class="tool-side">${right}</div></div>`,foot:foot_,onKey});size(w);return w}
 function size(w){$$('.tool-page>svg',w).forEach(s=>{const box=s.closest('.tool-view'),r=Papers.ratio(s.closest('.tool-page').dataset.art);let h=Math.min(box.clientHeight-24,520),wd=h*r;const max=box.clientWidth/(+s.closest('.tool-page').dataset.n||1)-28;if(wd>max){wd=max;h=wd/r}Desk.svgSize(s,wd,h)})}
 const page=(p,n=1,extra='')=>`<div class="tool-page" data-art="${p.art}" data-n="${n}">${Papers.svg(p)}${extra}</div>`;
 const finish=(msg,opts={})=>{closeAll();if(opts.pdf)sound('pdf');slip(msg,opts.undo?{shelf:opts.shelf,undo:()=>{hideSlip();slip('Put back as it was.',{ms:2500})}}:{ms:6000,shelf:opts.shelf})};

 function compress(p,mode){const sizes={'2':['1.9 MB','1,904,210 bytes','4.9 MB smaller'],'5':['4.6 MB','4,611,090 bytes','2.2 MB smaller'],'b':['1.9 MB','1,904,210 bytes','4.9 MB smaller']};
  const w=frame('compress','Make this PDF smaller',page(p),`<fieldset><legend>Size</legend>${[['2','Under 2 MB'],['5','Under 5 MB'],['b','Balanced']].map(([v,n])=>`<label class="radio"><input type="radio" name="size" value="${v}"${v===(mode==='missed'?'2':'b')?' checked autofocus':''}>${n}</label>`).join('')}</fieldset><div id="cres" aria-live="polite"></div>`,foot('Save smaller PDF','do-compress'));
  const show=()=>{const v=$('input[name=size]:checked',w).value,r=$('#cres',w),b=$('[data-act=do-compress]',w);
   if(mode==='small'){r.innerHTML=`<p>This PDF is already as small as Ligpit can make it.</p>`;b.disabled=true;return}
   if(mode==='missed'&&v==='2'){r.innerHTML=`<p class="mono">Before 6.8 MB<br><small>6,812,443 bytes</small><br>After 2.4 MB<br><small>2,403,118 bytes</small></p><p>Couldn’t get under 2 MB. The smallest is 2.4 MB. Text was kept readable.</p>`;w.saved='4.4 MB smaller';return}
   r.innerHTML=`<p class="mono">Before 6.8 MB<br><small>6,812,443 bytes</small><br>After ${sizes[v][0]}<br><small>${sizes[v][1]}</small></p><p class="saved-by">${sizes[v][2]}</p>`;w.saved=sizes[v][2]};
  w.addEventListener('change',show);show();w.confirm=()=>finish(`Saved. ${w.saved}.`,{pdf:true,undo:true})}

 function merge(p){let pages=[{p,from:title(p)},{p:BASE_PAPERS.r,from:'Groceries receipt'},{p:BASE_PAPERS.i,from:'Resident pass'}],at=0;
  const w=frame('merge','Merge into one PDF',`<ul class="pages" role="listbox" aria-label="Pages in order"></ul>`,`<button type="button" class="secondary" data-act="add-files">Add files</button><div class="stack"><button type="button" class="tb" data-act="pg" data-v="-1">Move earlier</button><button type="button" class="tb" data-act="pg" data-v="1">Move later</button><button type="button" class="tb" data-act="pg" data-v="0">Remove</button></div><p class="muted">Drag to reorder, or use ${OS==='mac'?'Option':'Alt'} with the arrow keys.</p><p class="boxed">Makes a new file in Inbox. The originals stay as they are.</p>`,foot('Merge','do-merge'),
   e=>{const li=e.target.closest&&e.target.closest('.pages li');if(!li)return;if(e.key==='ArrowLeft'||e.key==='ArrowRight'){e.preventDefault();const d=e.key==='ArrowRight'?1:-1;if(e.altKey)shift(d);else{at=Math.max(0,Math.min(pages.length-1,at+d));draw()}}if(e.key==='Delete'||e.key==='Backspace'){e.preventDefault();shift(0)}});
  const draw=(focus=true)=>{const l=$('.pages',w);l.innerHTML=pages.map((x,i)=>`<li role="option" draggable="true" tabindex="${i===at?0:-1}" aria-selected="${i===at}" data-i="${i}">${Papers.svg(x.p)}<span><b class="mono">${i+1}</b> ${esc(x.from)}</span></li>`).join('');$$('svg',l).forEach((s,i)=>{const r=Papers.ratio(pages[i].p.art);Desk.svgSize(s,r>1?120:96,r>1?120/r:96/r)});
   const b=$('[data-act=do-merge]',w);b.textContent=pages.length<2?'Merge':`Merge ${pages.length} pages`;b.disabled=pages.length<2;b.title=pages.length<2?'Add another file to merge.':'';if(focus)$('li[tabindex="0"]',l)?.focus()};
  const shift=d=>{if(!d){pages.splice(at,1);at=Math.max(0,Math.min(at,pages.length-1))}else{const j=at+d;if(j<0||j>=pages.length)return;[pages[at],pages[j]]=[pages[j],pages[at]];at=j}draw();say(d?`Page moved to position ${at+1}`:'Page removed')};
  w.shift=shift;w.add=()=>{pages.push({p:BASE_PAPERS.b,from:'Water bill'});at=pages.length-1;draw()};
  let drag;w.addEventListener('dragstart',e=>{const li=e.target.closest('li');if(li)drag=+li.dataset.i});w.addEventListener('dragover',e=>{if(e.target.closest('.pages'))e.preventDefault()});w.addEventListener('drop',e=>{const li=e.target.closest('li');if(!li)return;e.preventDefault();const[x]=pages.splice(drag,1);at=+li.dataset.i;pages.splice(at,0,x);draw()});
  w.addEventListener('click',e=>{const li=e.target.closest('.pages li');if(li){at=+li.dataset.i;draw()}});draw(false);
  w.confirm=()=>finish('Merged into merged-2026-12-22-1504.pdf in Inbox.',{pdf:true})}

 function clean(p){const photo=!p.pdf;
  const w=frame('clean','Clean up this scan',`<div class="compare">${page(p,1,'')}<div class="before">${page(p)}</div><i class="divider"></i><span class="tag left">Before</span><span class="tag right">After</span></div>`,
   `<label>Compare<input type="range" id="cmp" min="0" max="100" value="50" aria-label="Before and after divider"></label><label>Straighten<input type="range" min="-8" max="8" value="2" step="0.5"></label><label class="radio"><input type="checkbox" checked>Trim edges</label><label>Lift shadows<input type="range" min="0" max="100" value="60"></label><p class="boxed">${photo?'Makes a new PDF. Your photo is kept.':'The cleaned copy replaces this file. You can undo for 7 days.'}</p>`,foot(photo?'Make PDF':'Save cleaned scan','do-clean'));
  const set=()=>{const v=+$('#cmp',w).value;$('.before',w).style.clipPath=`inset(0 ${100-v}% 0 0)`;$('.divider',w).style.left=v+'%'};w.addEventListener('input',set);set();
  w.confirm=()=>finish(photo?'Made a new PDF. Your photo is kept.':'Saved the cleaned scan.',{undo:!photo})}

 const SIG=`<svg class="sig" viewBox="0 0 170 50" aria-hidden="true"><path d="M6 36c12-30 18-28 14-6 7-12 13-15 13-4 5-8 9-9 11-2 6-2 10-12 15-7s-2 13 7 9 15-18 22-12 2 16 14 10 20-10 44-8" fill="none" stroke="#1D3A73" stroke-width="2" stroke-linecap="round"/></svg>`;
 function sign(p){const saved=S.signature;let x=12,y=80,sc=1,placed=false;
  const side=saved?`<p class="strong">Your saved signature</p><div class="sigbox">${SIG}</div><button type="button" class="secondary" data-act="place">Place on this page</button><button type="button" class="tb" data-act="sig-delete">Delete signature</button><p class="muted">Arrows move, Shift moves faster, + and − resize, Delete removes.</p>`
   :`<div class="seg" role="group" aria-label="How to sign"><button type="button" aria-pressed="true" data-act="sigtab" data-v="draw">Draw</button><button type="button" aria-pressed="false" data-act="sigtab" data-v="type">Type</button></div><div id="sig-draw"><canvas width="240" height="110" aria-label="Signature pad. Draw with the pointer, or choose Type to use the keyboard." tabindex="0"></canvas><button type="button" class="tb" data-act="sig-clear">Clear</button></div><div id="sig-type" hidden><label>Your name<input type="text" id="signame"></label><p class="typed" id="typed"></p></div><button type="button" class="secondary" data-act="sig-save">Save signature</button><p class="muted">Saved on this computer only, never in your folder.</p>`;
  const w=frame('sign','Sign',page(p,1,`<div class="placed" tabindex="0" role="img" aria-label="Signature on the page. Use arrow keys to move." hidden>${SIG}</div>`),`<p class="boxed">This adds a visual signature only. It is not a certified digital signature.</p>${side}`,foot('Save signed PDF','do-sign','disabled'),
   e=>{if(!e.target.classList.contains('placed'))return;const step=e.shiftKey?4:1;const k={ArrowLeft:[-step,0],ArrowRight:[step,0],ArrowUp:[0,-step],ArrowDown:[0,step]}[e.key];if(k){e.preventDefault();x+=k[0];y+=k[1]}else if(e.key==='+'||e.key==='=')sc=Math.min(2,sc+.1);else if(e.key==='-')sc=Math.max(.5,sc-.1);else if(e.key==='Delete'||e.key==='Backspace'){placed=false;w.querySelector('.placed').hidden=true;$('[data-act=do-sign]',w).disabled=true;return}else return;draw()});
  const el=$('.placed',w),draw=()=>{el.style.left=Math.max(0,Math.min(62,x))+'%';el.style.top=Math.max(0,Math.min(92,y))+'%';el.style.scale=sc};
  w.place=()=>{placed=true;el.hidden=false;draw();el.focus();$('[data-act=do-sign]',w).disabled=false};
  el.addEventListener('pointerdown',e=>{el.setPointerCapture(e.pointerId);const b=el.parentElement.getBoundingClientRect(),o=[e.clientX-el.offsetLeft,e.clientY-el.offsetTop];el.onpointermove=m=>{x=(m.clientX-o[0])/b.width*100;y=(m.clientY-o[1])/b.height*100;draw()};el.onpointerup=()=>el.onpointermove=null});
  const c=$('canvas',w);if(c){const g=c.getContext('2d');g.lineWidth=2;g.lineCap='round';g.strokeStyle='#1D3A73';let on=false;const at=e=>{const r=c.getBoundingClientRect();return[(e.clientX-r.left)*c.width/r.width,(e.clientY-r.top)*c.height/r.height]};c.onpointerdown=e=>{on=true;g.beginPath();g.moveTo(...at(e))};c.onpointermove=e=>{if(on){g.lineTo(...at(e));g.stroke()}};c.onpointerup=c.onpointerleave=()=>on=false;
   $('#signame',w).addEventListener('input',e=>$('#typed',w).textContent=e.target.value)}
  w.confirm=()=>finish('Signed.',{undo:true})}

 function redact(p,stage){let boxes=stage?[{x:7,y:21,w:46,h:5}]:[],at=0,step='draw';
  const w=frame('redact','Black out private details',`<div class="redact-wrap">${page(p)}</div>`,'',foot('Review','review','disabled'),
   e=>{const b=e.target.closest&&e.target.closest('.rbox');if(!b||step!=='draw')return;const k={ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,-1],ArrowDown:[0,1]}[e.key];if(k){e.preventDefault();const r=boxes[at];if(e.shiftKey){r.w=Math.max(3,r.w+k[0]);r.h=Math.max(2,r.h+k[1])}else{r.x+=k[0];r.y+=k[1]}draw()}else if(e.key==='Delete'||e.key==='Backspace'){e.preventDefault();boxes.splice(at,1);at=0;draw()}});
  const note=`<p class="boxed strong">Saves a new file. The original stays in place and still contains the information.</p>`;
  const place=(el,r)=>{el.style.left=r.x+'%';el.style.top=r.y+'%';el.style.width=r.w+'%';el.style.height=r.h+'%'};
  const draw=(focus=true)=>{const pg=$('.redact-wrap .tool-page',w);$$('.rbox',pg).forEach(x=>x.remove());boxes.forEach((r,i)=>{const d=document.createElement('button');d.type='button';d.className='rbox'+(i===at&&step==='draw'?' on':'');d.setAttribute('aria-label',`Box ${i+1}, page 1. Arrows move, Shift and arrows resize, Delete removes.`);d.dataset.i=i;place(d,r);pg.appendChild(d)});
   $('.tool-side',w).innerHTML=note+(step==='draw'?`<button type="button" class="secondary" data-act="add-box">Add box</button><h3>Boxes</h3>${boxes.length?`<ul class="boxlist mono">${boxes.map((_,i)=>`<li>Page 1 · box ${i+1}</li>`).join('')}</ul>`:'<p class="muted">Draw at least one box.</p>'}<p class="muted">The new file will be a picture of each page, so its text can’t be selected.</p>`:`<p>This is how the new file will look. ${boxes.length} ${boxes.length===1?'box':'boxes'} on 1 page.</p><button type="button" class="tb" data-act="redact-back">Back to boxes</button>`);
   const b=$('footer .primary',w);b.textContent=step==='draw'?'Review':'Save redacted copy';b.dataset.act=step==='draw'?'review':'do-redact';b.disabled=!boxes.length;if(focus&&step==='draw')$('.rbox.on',pg)?.focus()};
  w.add=()=>{boxes.push({x:30,y:45,w:36,h:5});at=boxes.length-1;draw()};w.review=()=>{step='review';draw();$('footer .primary',w).focus()};w.back=()=>{step='draw';draw()};
  const pg=$('.redact-wrap .tool-page',w);let start;
  pg.addEventListener('pointerdown',e=>{if(step!=='draw')return;const hit=e.target.closest('.rbox');if(hit){at=+hit.dataset.i;draw();return}const r=pg.getBoundingClientRect();start=[(e.clientX-r.left)/r.width*100,(e.clientY-r.top)/r.height*100];pg.setPointerCapture(e.pointerId)});
  pg.addEventListener('pointerup',e=>{if(!start)return;const r=pg.getBoundingClientRect(),x=(e.clientX-r.left)/r.width*100,y=(e.clientY-r.top)/r.height*100;if(Math.abs(x-start[0])>2){boxes.push({x:Math.min(x,start[0]),y:Math.min(y,start[1]),w:Math.abs(x-start[0]),h:Math.max(2,Math.abs(y-start[1]))});at=boxes.length-1;draw()}start=null});
  draw(false);
  w.confirm=()=>done(p);if(stage==='review')w.review()}
 function done(p){closeAll();const name=filename(p).replace(/\.\w+$/,'')+'_redacted.pdf';
  dialog({name:'redact-done',title:'Saved a new file',size:'mid',body:`<p class="strong">Saved as <span class="mono">${esc(name)}</span>.</p><p class="boxed strong">The original still contains the information.</p><p class="muted">Both files are in your folder. Share the new one.</p>`,foot:`<span class="grow"></span><button type="button" class="tb" data-act="show-new">Show new file</button><button type="button" class="primary" data-act="close" autofocus>Done</button>`})}
 function open(kind,opt){const p=target()||BASE_PAPERS.w;closePop(true);({compress:()=>compress(p,opt),merge:()=>merge(p),clean:()=>clean(p),sign:()=>sign(p),redact:()=>redact(p,opt)})[kind]()}
 return{menu,open,done}
})();
