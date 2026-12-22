'use strict';
/* The desk: the waiting pile, one paper, one sentence, six drawers. */
const Desk=(()=>{
 const pageW=(el,w)=>{el.setAttribute('width',Math.round(w))};
 const svgSize=(el,w,h)=>{el.setAttribute('width',Math.round(w));el.setAttribute('height',Math.round(h))};
 function fitInto(box,art){const r=Papers.ratio(art);let w=box.clientWidth-28,h=box.clientHeight-22;if(w/h>r)w=h*r;else h=w/r;return[Math.max(40,w),Math.max(40,h)]}

 /* ----- the pile ----- */
 const stateWord=p=>p.state==='reading'?'Reading…':p.state==='locked'?'Needs its password':p.state==='unreadable'?'Couldn’t read this page':p.state==='noText'?'No text found':p.doubt?'Check the date':!p.shelf?'Needs a drawer':'';
 function pile(){const el=$('#pile'),n=S.queue.length;el.hidden=n<2&&!S.reading;if(el.hidden){el.innerHTML='';return}
  const look=S.queue.filter(id=>needsLook(S.papers[id])).length;
  /* up to five papers get large thumbnails, sized to the height available */
  const room=$('#desk').clientHeight||520,th=Math.min(80,Math.floor((room-32)/n)-54),big=n<=5&&th>=52;
  const scroll=$('.pile-list',el)?.scrollTop||0;
  el.innerHTML=`<div class="pile-head"><h2 id="pile-h">Waiting <span class="mono">${n}</span></h2>
   ${S.reading?`<div class="batch"><span>Reading <span class="mono">${S.reading[0]} of ${S.reading[1]}</span></span><span class="meter" role="progressbar" aria-label="Reading your files" aria-valuenow="${S.reading[0]}" aria-valuemax="${S.reading[1]}"><i></i></span></div>`:''}
   ${n>5&&look?`<button type="button" class="link look" data-act="all" data-filter="look">${look} need a look</button>`:''}</div>
  <ul class="pile-list ${big?'big':'rows'}" role="listbox" aria-labelledby="pile-h">${S.queue.map(id=>{const p=S.papers[id],on=id===S.cur,w=stateWord(p);
   return `<li role="option" tabindex="${on?0:-1}" aria-selected="${on}" data-act="pick" data-id="${id}" title="${esc(title(p))}" aria-label="${esc(title(p))}${w?', '+w:''}"><span class="thumb">${Papers.svg(p,{crop:big?.62:1.22})}</span><span class="cap"><b>${esc(title(p))}</b>${w?`<small>${w}</small>`:''}</span></li>`}).join('')}</ul>
  ${n>5?`<button type="button" class="tb all" data-act="all">${icon('grid')}See all ${n}</button>`:''}`;
  const bar=$('.meter i',el);if(bar)bar.style.width=(S.reading[0]/S.reading[1]*100)+'%';
  $$('.thumb svg',el).forEach(s=>{const li=s.closest('li'),p=S.papers[li.dataset.id],art=p.art;const r=Papers.ratio(art);let h=big?th:56,w=h/1.2*1;
   if(big){w=Math.min(128,th*1.6);h=th;if(r>1.2){w=Math.min(128,th*r);h=w/r}}else{w=46;if(r>1.2)h=w/r;else if(r<.6)w=36}svgSize(s,w,h);if(big)li.querySelector('.thumb').style.height=th+'px'});
  const list=$('.pile-list',el);list.scrollTop=scroll;const on=$('[aria-selected="true"]',list);if(on){const o=on.getBoundingClientRect(),l=list.getBoundingClientRect();if(o.top<l.top)list.scrollTop-=l.top-o.top;else if(o.bottom>l.bottom)list.scrollTop+=o.bottom-l.bottom}}

 /* ----- the paper ----- */
 function paper(enter){const st=$('#stage'),p=cur();if(!p){st.innerHTML='';return}
  st.innerHTML=`<button type="button" class="sheet${enter?' in':''}" data-act="preview" aria-label="Look closer at ${esc(title(p))}">${Papers.svg(p)}</button>`;
  const[w,h]=fitInto(st,p.art);const s=$('svg',st);svgSize(s,w,h);if(p.turn){s.style.rotate=p.turn+'deg';if(p.turn%180)s.style.scale=String(Math.min(1,h/w,w/h))}}

 /* ----- the sentence ----- */
 const slotHtml=(p,slot)=>{
  if(slot==='shelf')return `<span class="nw"><button type="button" class="chip ${p.shelf?cls(p.shelf):'none'}" data-act="shelfmenu" aria-haspopup="menu" aria-expanded="false" aria-label="Drawer: ${p.shelf||'not chosen'}. Change">${p.shelf||Sentence.emptyText(p,'shelf')}</button>`;
  if(slot==='altDate')return `<button type="button" class="ed alt" data-act="swapdate" aria-label="Use ${esc(p.altDate)} instead">${esc(p.altDate)}</button>`;
  const v=slot==='name'?(p.name??title(p)):p[slot],doubt=p.doubt===slot;
  return `<span class="ed${doubt?' doubt':''}${slot==='date'||slot==='remind'?' nw':''}" contenteditable="plaintext-only" role="textbox" tabindex="0" spellcheck="false" data-field="${slot}" data-placeholder="${esc(Sentence.emptyText(p,slot))}" aria-label="${Sentence.LABEL[slot]}${doubt?', please check':''}">${esc(v)}</span>`};
 function sentenceHtml(p){return Sentence.parts(p).map(l=>{let h=l.parts.map((x,i)=>x.text!==undefined?esc(x.text):slotHtml(p,x.slot)).join('');
   if(l.key==='shelf')h=h.replace(/<\/button>(\.|。)?/,(m,d)=>'</button>'+(d||'')+'</span>');return h}).join(' ')}
 function note(p){if(p.state==='locked')return `<p class="note">${icon('lock')}<span>This PDF needs its password. You can still file it.</span></p>`;
  if(p.state==='unreadable')return `<p class="note">${icon('info')}<span>Couldn’t read this page. Try a clearer photo or enter the details by hand.</span></p><p class="note-acts"><button type="button" class="link" data-act="reread">Try reading again</button></p>`;
  if(p.doubt==='date')return `<p class="note">${icon('info')}<span>Check the underlined date. It could be read two ways.</span></p>`;
  if(p.doubt)return `<p class="note">${icon('info')}<span>Check the underlined word. It was hard to read.</span></p>`;
  return ''}
 function sayPanel(){const el=$('#say'),p=cur();if(!p)return;const reading=p.state==='reading',ready=!reading&&!!p.shelf;
  el.classList.remove('nudge');
  el.innerHTML=`${comingCard()}<div class="say-mid"><div class="say-scroll"><p class="sentence" data-len="">${sentenceHtml(p)}</p>${note(p)}${reading?'':`<p class="saved">Saved as <span data-filename>${esc(filename(p))}</span></p>`}<p class="textlink"><button type="button" class="link" data-act="showtext">Show the text</button></p></div>
   <div class="acts">${reading?'':`<button type="button" class="primary" data-act="file" aria-disabled="${!ready}">File it <kbd>⏎</kbd></button>`}${reading?'':`<button type="button" class="tb" data-act="rotate">${icon('turn')}Rotate</button><button type="button" class="tb" data-act="tools" aria-haspopup="menu" aria-expanded="false">${icon('tool')}PDF tools</button>`}</div>
   <p class="hint">${reading?'':p.shelf?'Underlined words can be changed.':'Press <kbd>1</kbd> to <kbd>6</kbd> to choose a drawer.'}</p></div>`;
  size(p)}
 function size(p){const s=$('.sentence');if(!s)return;const n=Sentence.plain(p).length;s.dataset.len=n>185?'dense':n>130?'compact':'';
  const sc=$('.say-scroll');if(sc.scrollHeight>sc.clientHeight+1)s.dataset.len=s.dataset.len==='compact'?'dense':'compact'}
 function comingCard(){if(!S.due)return '';return `<button type="button" class="leaf" data-act="comingup"><span class="day" aria-hidden="true"><small>Dec</small>29</span><span><b>Water bill, Meridian Water</b><small>Due in 7 days, and 1 more coming up</small></span></button>`}

 /* ----- drawers ----- */
 function cabinet(){$('#cabinet').innerHTML=SHELVES.map((n,i)=>`<button type="button" class="drawer ${cls(n)}" data-act="drawer" data-shelf="${n}">
   <span class="peek" aria-hidden="true"><i></i><i></i></span><span class="front"><span class="label"><span>${n}</span><em></em></span><span class="last"></span><span class="pull"><kbd>${i+1}</kbd><b></b><span class="verb">Open</span></span></span></button>`).join('')}
 function drawers(){const p=cur(),desk=S.view==='desk';$$('#cabinet .drawer').forEach(b=>{const n=b.dataset.shelf,goes=desk&&!!p&&p.shelf===n&&p.state!=='reading',open=S.view==='drawer'&&S.drawer===n;
   b.classList.toggle('goes',goes);b.classList.toggle('open',open);$('em',b).textContent=S.counts[n];$('.verb',b).textContent=goes?'Goes here':'Open';
   const last=S.filed.find(f=>f.shelf===n);$('.last',b).textContent=last?title(last):'';
   b.setAttribute('aria-current',open?'page':'false');b.setAttribute('aria-label',`Open ${n}, ${S.counts[n]} papers${goes?'. This paper goes here':''}`)})}

 /* ----- empty desks ----- */
 function clear(){const done=S.hist.filter(h=>h.type==='file'),n=done.length,d=$('#clear');
  if(!n){d.innerHTML=`<h1>Your desk is ready.</h1><p>Drop a receipt, bill or ID anywhere in this window.</p><button type="button" class="secondary" data-act="snap">${icon('phone')}Snap with phone <kbd>P</kbd></button>`;return}
  const show=done.slice(-5),tilt=['t1','t2','t3','t4','t1'];
  d.innerHTML=`${S.due?`<div class="clear-leaf">${comingCard()}</div>`:''}<div class="fan">${show.map((h,i)=>{const p=S.papers[h.id];return `<figure class="${tilt[i]} ${cls(p.shelf)}">${Papers.svg(p)}<figcaption>${p.shelf}</figcaption></figure>`}).join('')}</div><h1>Your desk is clear.</h1><p>${n===1?'1 paper is':n+' papers are'} exactly where you’d look for ${n===1?'it':'them'}.</p>`;
  $$('.fan figure',d).forEach((f,i)=>{const p=S.papers[show[i].id],r=Papers.ratio(p.art),k=innerHeight<720||$('#win').offsetHeight<700?.72:1,h=(r>1?108:172)*k;svgSize($('svg',f),h*r,h)})}

 function render(why){const has=!!cur();$('#desk').hidden=!has;$('#clear').hidden=has;
  if(has){pile();sayPanel();if(why!=='shelf'&&why!=='edit')paper(why==='filed'||why==='undo'||why==='pick')}else clear();drawers()}

 /* ----- filing: stamp, then into the drawer ----- */
 const STAMP_AT={warranty:[50,88],receipt:[50,83],bill:[64,29],idc:[70,66],medical:[36,68],letter:[68,88],invoice:[66,68],photo:[50,76],locked:[50,76],crumpled:[50,70]};
 function capture(p){if(reduced())return null;const s=$('#stage .sheet');if(!s)return null;const svg=$('svg',s),r=s.getBoundingClientRect(),g=document.createElement('div');g.className='ghost';g.dataset.id=p.id;
  g.style.left=r.left+'px';g.style.top=r.top+'px';g.style.width=s.offsetWidth+'px';g.style.height=s.offsetHeight+'px';g.appendChild(svg.cloneNode(true));
  const st=document.createElement('span');st.className='stamp '+cls(p.shelf);st.innerHTML=`${p.shelf}<small>filed 22 Dec 2026</small>`;const at=STAMP_AT[p.art]||[50,75];st.style.left=at[0]+'%';st.style.top=at[1]+'%';if(s.offsetWidth<260)st.classList.add('small');g.appendChild(st);g.from=r;return g}
 const TIMING={stamp:90,hold:70,drop:300};
 function fly(p,g){const b=$(`#cabinet [data-shelf="${p.shelf}"]`),ack=()=>{$$('.got').forEach(e=>e.classList.remove('got'));void b.offsetWidth;b.classList.add('got')};
  if(!g){ack();return}
  document.body.appendChild(g);const r=g.from,t=$('.front',b).getBoundingClientRect(),s=Math.min((t.width-30)/g.offsetWidth,.3),x=t.left+(t.width-g.offsetWidth*s)/2-r.left,y=t.top-r.top-18;
  const total=TIMING.stamp+TIMING.hold+TIMING.drop,a0=TIMING.stamp/total,a1=(TIMING.stamp+TIMING.hold)/total;
  $('.stamp',g).animate([{transform:'translate(-50%,-50%) rotate(-11deg) scale(1.4)',opacity:0},{transform:'translate(-50%,-50%) rotate(-11deg) scale(1)',opacity:1}],{duration:TIMING.stamp,easing:'cubic-bezier(.3,.7,.4,1)',fill:'both'});
  const an=g.animate([
   {offset:0,transform:'none',clipPath:'inset(0 0 0% 0)'},
   {offset:a0,transform:'translate(0px,4px) scale(.988)',clipPath:'inset(0 0 0% 0)'},
   {offset:a1,transform:'translate(0px,0px) scale(1)',clipPath:'inset(0 0 0% 0)',easing:'cubic-bezier(.45,0,.2,1)'},
   {offset:a1+(1-a1)*.72,transform:`translate(${x}px,${y-26}px) scale(${s}) rotate(2deg)`,clipPath:'inset(0 0 0% 0)'},
   {offset:1,transform:`translate(${x}px,${y+34}px) scale(${s})`,clipPath:'inset(0 0 100% 0)'}],{duration:total,fill:'forwards'});
  an.onfinish=()=>{g.remove();ack()}}

 function next(i){const ready=id=>S.papers[id].state!=='reading';return S.queue.slice(i).find(ready)??S.queue.slice(0,i).reverse().find(ready)??S.queue[0]??null}
 function file(){const p=cur();if(!p||p.state==='reading')return;const a=document.activeElement;if(a&&a.isContentEditable)a.blur();
  if(!p.shelf){nudge();return}
  if(S.moveFails){slip('This file couldn’t be moved. It’s still in Inbox. Check that the folder is available, then try again.',{ms:10000});return}
  const i=S.queue.indexOf(p.id),g=capture(p);S.queue.splice(i,1);S.counts[p.shelf]++;S.filed.unshift(Object.assign(p,{year:+(p.iso||'2026').slice(0,4)}));S.hist.push({type:'file',id:p.id,i});S.cur=next(i);
  render('filed');fly(p,g);sound('filed');slip(`Filed in ${p.shelf}.`,{shelf:p.shelf,undo:undo});
  say(`Filed ${title(p)} in ${p.shelf}. ${cur()?`Next: ${Sentence.plain(cur())}`:'Your desk is clear.'}`)}
 function undo(){const h=S.hist.pop();if(!h){return}if(h.type!=='file'){h.back();return}
  $$('.ghost').forEach(g=>g.remove());const p=S.papers[h.id];S.counts[p.shelf]--;S.filed=S.filed.filter(f=>f!==p);S.queue.splice(h.i,0,p.id);S.cur=p.id;S.view='desk';App.show('desk','undo');slip('Put back on your desk.',{ms:3000})}
 function nudge(){const el=$('#say');el.classList.add('nudge');$('.hint',el).innerHTML='Choose a drawer first: press <kbd>1</kbd> to <kbd>6</kbd>.';shelfMenu();say('Choose a drawer first, keys 1 to 6.')}
 function setShelf(n){const p=cur();if(!p||p.state==='reading')return;p.shelf=n;closePop();render('shelf');say(`Drawer: ${n}`);$('#win').focus()}
 function shelfMenu(){const a=$('#say .chip');if(!a)return;popover(a,shelfItems(cur().shelf,'shelf'),{label:'Choose a drawer',name:'shelf'})}
 const shelfItems=(now,act)=>SHELVES.map((n,i)=>`<button type="button" role="menuitemradio" aria-checked="${now===n}" data-act="${act}" data-shelf="${n}" class="${cls(n)}"${now===n?' autofocus':''}><kbd>${i+1}</kbd><i></i>${n}</button>`).join('');
 function move(d){const i=S.queue.indexOf(S.cur)+d;if(i>=0&&i<S.queue.length)pick(S.queue[i])}
 function pick(id){if(id===S.cur)return;const inList=document.activeElement&&document.activeElement.closest('#pile');S.cur=id;render('pick');if(inList)$('#pile [aria-selected="true"]')?.focus();say(Sentence.plain(cur()))}
 function edit(field,v){const p=cur();if(!p)return;p[field]=v;if(field!=='name'&&p.doubt===field)delete p.doubt;if(field!=='name'&&p.state==='ok')delete p.name;
  if(field==='date'){const t=Date.parse(v+' UTC');p.iso=t?new Date(t).toISOString().slice(0,10):p.iso}
  $$('[data-filename]').forEach(n=>n.textContent=filename(p))}
 function swapDate(){const p=cur(),a=p.date;p.date=p.altDate;p.altDate=a;p.iso=new Date(Date.parse(p.date+' UTC')).toISOString().slice(0,10);sayPanel();say(`Date is now ${p.date}`)}
 return{render,cabinet,drawers,file,undo,setShelf,shelfMenu,shelfItems,move,pick,edit,swapDate,pile,paper,fitInto,svgSize,comingCard}
})();
