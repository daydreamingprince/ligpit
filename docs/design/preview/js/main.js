'use strict';
/* The window, the views, every click and key, and the scenes the index jumps to. */
const App=(()=>{
 let view='desk';
 function show(v,why='view'){view=v;S.view=v==='all'?'desk':v;const desk=v==='desk';
  $('#desk-view').hidden=!desk;$('#view').hidden=desk;
  $('#cabinet').hidden=v==='first'||v==='missing';$('#ledge').hidden=v==='first'||v==='missing';
  $$('.top .nav').forEach(e=>e.hidden=v==='first'||v==='missing');
  if(desk){$('#view').innerHTML='';Desk.render(why)}else{
   if(v==='drawer')Screens.drawer();else if(v==='coming')Screens.coming();else if(v==='all')Screens.all();Desk.drawers()}}
 const back=()=>{closePop();show('desk','view');$('#win').focus()};
 function openDrawer(n){const kb=document.activeElement?.matches(':focus-visible');S.drawer=n;S.sel=null;show('drawer');if(kb)($('.shelf-list [tabindex="0"]')||$('.viewhead button')).focus()}
 function mute(){S.muted=!S.muted;try{localStorage.setItem('ligpit-muted',S.muted?'1':'0')}catch(e){}muteUI();say(S.muted?'Sound off':'Sound on')}
 function muteUI(){const b=$('#mute');b.setAttribute('aria-pressed',S.muted);b.innerHTML=`${icon(S.muted?'off':'on')}<span class="wide">${S.muted?'Sound off':'Sound on'}</span> <kbd>M</kbd>`;b.setAttribute('aria-label',S.muted?'Sound off':'Sound on');const s=$('#sw-sound');s&&s.setAttribute('aria-checked',!S.muted)}
 function shell(){$('#win').innerHTML=`<header class="top"><span class="word">Ligpit</span>
   <button type="button" class="tb nav" data-act="search">${icon('search')}Search <kbd>${mod('K')}</kbd></button><span class="grow"></span>
   <button type="button" class="tb nav" data-act="comingup" aria-label="Coming Up">${icon('cal')}<span class="wide">Coming Up</span></button>
   <button type="button" class="tb nav" data-act="snap">${icon('phone')}Snap with phone <kbd>P</kbd></button>
   <button type="button" class="tb nav" id="mute" data-act="mute"></button>
   <button type="button" class="tb nav" data-act="vault" aria-label="Open Vault Folder">${icon('folder')}<span class="wide">Open Vault Folder</span></button>
   <button type="button" class="tb nav" data-act="settings" aria-label="Settings">${icon('set')}</button></header>
  <div class="notice" id="notice" hidden></div>
  <main class="main" id="main"><div id="desk-view" class="fill"><div class="desk" id="desk"><aside class="pile" id="pile" aria-label="Waiting papers"></aside><div class="stage" id="stage"></div><section class="say" id="say" aria-label="About this paper"></section></div><div class="clear" id="clear" hidden></div></div><div id="view" class="fill" hidden></div></main>
  <div class="ledge" id="ledge"></div><div class="cabinet" id="cabinet" role="group" aria-label="Drawers"></div>
  <div id="layers"></div><div class="slip" id="slip"></div><div class="sr" id="live" aria-live="polite"></div>`;Desk.cabinet();muteUI()}

 /* ----- scenes ----- */
 function reset(){closeAll();$$('.ghost,#drop,#thanks').forEach(e=>e.remove());hideSlip();clearInterval(S.timer);
  Object.assign(S,{hist:[],filed:FILED_SEED(),counts:{...BASE_COUNTS},reading:null,due:true,dueList:null,drawer:null,sel:null,filter:'all',signature:false,indexing:false,notifOff:false,moveFails:false,rotateFails:false});
  load(['w','r','b','i']);const n=$('#notice');n.hidden=true;n.innerHTML=''}
 const front=(id,rest=['r','b','i'])=>{load([id,...rest.filter(x=>x!==id)])};
 function reading(){const list=many(50);load(list,{});S.queue.forEach((id,i)=>{if(i>=14)S.papers[id].state='reading'});S.reading=[14,50];
  const real=many(50);let at=14;S.timer=setInterval(()=>{if(at>=50){clearInterval(S.timer);S.reading=null;if(view==='desk')Desk.pile();return}const id=S.queue.find(q=>S.papers[q].state==='reading');if(id)S.papers[id].state=(real.find(r=>r.id===id)||{}).state||'ok';at++;S.reading=[at,50];if(view==='desk'){Desk.pile();if(id===S.cur)Desk.render('pick')}},700)}
 function fileFirst(n){for(let i=0;i<n;i++){if(cur()&&!cur().shelf)cur().shelf='IDs';const p=cur();if(!p)break;S.counts[p.shelf]++;S.filed.unshift(Object.assign(p,{year:+p.iso.slice(0,4)}));S.hist.push({type:'file',id:p.id,i:0});S.queue.shift();S.cur=S.queue[0]||null}}
 const drawerAt=(shelf,id)=>{S.drawer=shelf;S.sel=S.filed.find(f=>f.id===id)||null;show('drawer')};
 const SCENE={
  desk:()=>{},doubtful:()=>front('amb'),missing:()=>front('miss'),unknown:()=>front('unk'),medical:()=>front('m'),important:()=>front('l'),'no-text':()=>front('nt'),locked:()=>front('lk'),unreadable:()=>front('un'),
  reading:()=>{front('rd');S.reading=[1,4]},'long-name':()=>front('long'),one:()=>load(['w']),twelve:()=>load(many(12)),fifty:reading,'all-fifty':()=>{load(many(50));return 'all'},'need-look':()=>{load(many(50));S.filter='look';return 'all'},
  'nothing-due':()=>{S.due=false},filed:()=>()=>Desk.file(),'move-failed':()=>{S.moveFails=true;return ()=>Desk.file()},
  clear:()=>fileFirst(4),ready:()=>{load([]);S.filed=[];SHELVES.forEach(n=>S.counts[n]=0);S.due=false},
  'first-run':()=>first(),'first-run-sync':()=>first('sync'),'first-run-existing':()=>first('existing'),'first-run-blocked':()=>first('blocked'),
  drop:()=>()=>Screens.drop(),'drop-rejected':()=>()=>Screens.rejected(),
  drawer:()=>()=>drawerAt('Warranties'),'drawer-empty':()=>{S.counts.Medical=0;S.filed=S.filed.filter(f=>f.shelf!=='Medical');return ()=>drawerAt('Medical')},
  'drawer-move':()=>()=>{drawerAt('Warranties');$('.acts [data-act=movemenu]').click()},reminder:()=>()=>{drawerAt('Warranties','f6');$('.acts [data-act=reminder]').click()},
  preview:()=>()=>Screens.preview(),'rotate-failed':()=>{S.rotateFails=true;return ()=>Screens.rotate()},'file-gone':()=>()=>{S.filed.find(f=>f.id==='f5').gone=true;drawerAt('Warranties','f5')},
  search:()=>()=>Screens.search('water'),'search-empty':()=>()=>Screens.search(),'search-none':()=>()=>Screens.search('passprt'),'search-indexing':()=>{S.indexing=true;return ()=>Screens.search('water')},
  'coming-up':()=>{S.dueList=null;return ()=>{S.dueList=[{n:'Power bill, Northlight',s:'Bills',when:'Was due 19 Dec',d:['Dec','19'],note:'Pay online'},{n:'Water bill, Meridian Water',s:'Bills',when:'Due 29 Dec',d:['Dec','29'],note:''},{n:'Passport copy, R. Sample',s:'IDs',when:'Due 17 Jan 2027',d:['Jan','17'],note:'Book a renewal appointment'}];show('coming')}},
  snooze:()=>()=>{SCENE['coming-up']()();$('[data-act=snooze]').click()},'coming-empty':()=>{S.due=false;return ()=>show('coming')},'notifications-off':()=>{S.notifOff=true;return SCENE['coming-up']()},
  snap:()=>()=>Screens.snap(),'snap-received':()=>()=>Screens.snap('received'),'snap-help':()=>()=>Screens.snap('help'),'snap-offline':()=>()=>Screens.snap('offline'),'snap-expired':()=>()=>Screens.snap('expired'),
  text:()=>()=>Screens.showText(),'text-drawer':()=>()=>{drawerAt('Warranties');Screens.showText()},'text-none':()=>{front('nt');return ()=>Screens.showText()},'text-locked':()=>{front('lk');return ()=>Screens.showText()},'text-reading':()=>{front('rd');S.reading=[1,4];return ()=>Screens.showText()},
  tools:()=>()=>$('#say [data-act=tools]').click(),'tools-locked':()=>{front('lk');return ()=>$('#say [data-act=tools]').click()},
  compress:()=>()=>Tools.open('compress'),'compress-missed':()=>()=>Tools.open('compress','missed'),'compress-small':()=>()=>Tools.open('compress','small'),merge:()=>()=>Tools.open('merge'),clean:()=>()=>Tools.open('clean'),'clean-photo':()=>{front('r');return ()=>Tools.open('clean')},
  sign:()=>()=>Tools.open('sign'),'sign-place':()=>{S.signature=true;return ()=>{Tools.open('sign');LAYERS.at(-1).wrap.place()}},
  redact:()=>{front('v');return ()=>Tools.open('redact','draw')},'redact-review':()=>{front('v');return ()=>Tools.open('redact','review')},'redact-done':()=>{front('v');return ()=>Tools.done(cur())},
  settings:()=>{S.signature=true;return ()=>Screens.settings()},about:()=>()=>Screens.about(),
  'undo-failed':()=>()=>slip('Couldn’t undo. The file has since moved or changed, so it stays where it is.',{ms:20000}),recovery:()=>()=>{Screens.recovery();Desk.render('resize')},
  'vault-missing':()=>()=>{show('missing');Screens.missing()},gratitude:()=>{fileFirst(4);return ()=>Screens.gratitude()}
 };
 function first(kind){return ()=>{show('first');Screens.firstRun(kind)}}
 function scene(id){reset();if(!SCENE[id])id='desk';const then=SCENE[id]();show(then==='all'?'all':'desk','reset');if(typeof then==='function')then();if(!LAYERS.length&&!$('#pop')&&view==='desk')$('#win').focus();
  const t=SCENES.find(s=>s[0]===id);const h=$('#scene-title');if(h)h.textContent=t?t[2]:''}

 /* ----- clicks ----- */
 const layer=()=>LAYERS.at(-1)?.wrap;
 const ACT={
  close:()=>closeDialog(),back,search:()=>Screens.search(),comingup:()=>{closeAll();show('coming');$('.viewhead button').focus()},snap:()=>Screens.snap(),mute,settings:()=>Screens.settings(),about:()=>Screens.about(),
  vault:()=>say('Opens in Finder or Explorer.'),reveal:()=>say('Shows the file.'),openapp:()=>say('Opens the file.'),sponsor:()=>say('Opens GitHub Sponsors in your browser.'),copy:()=>slip('Address copied.',{ms:2500}),
  drawer:a=>openDrawer(a.dataset.shelf),pick:a=>Desk.pick(a.dataset.id),jump:a=>{S.cur=a.dataset.id;show('desk','pick');$('#win').focus()},all:a=>{S.filter=a.dataset.filter||'all';show('all')},filter:a=>Screens.all(a.dataset.v),
  file:()=>Desk.file(),'slip-undo':()=>{const u=$('#slip').slipUndo;hideSlip();u&&u()},shelfmenu:()=>$('#pop')?.dataset.name==='shelf'?closePop(true):Desk.shelfMenu(),shelf:a=>Desk.setShelf(a.dataset.shelf),swapdate:()=>Desk.swapDate(),reread:()=>slip('Still couldn’t read it. Fill in what you can.',{ms:4000}),
  preview:()=>Screens.preview(),showtext:()=>Screens.showText(),texttoggle:()=>Screens.toggleText(),copytext:()=>Screens.copyText(),rotate:()=>Screens.rotate(),'pv-prev':()=>layer().turn(-1),'pv-next':()=>layer().turn(1),
  sel:a=>{S.sel=S.filed.find(f=>f.id===a.dataset.id);const kb=a===document.activeElement;show('drawer');if(kb)$('.shelf-list [tabindex="0"]').focus()},movemenu:a=>Screens.moveMenu(a),move:a=>Screens.moveTo(a.dataset.shelf),rename:()=>{const e=$('[data-filed=name]');e.focus();getSelection().selectAllChildren(e)},reminder:a=>Screens.reminder(a),'rem-remove':()=>{const p=S.view==='drawer'?S.sel:cur();p.remind='';closePop();show(S.view);slip('Reminder removed.',{ms:2500})},
  'due-view':()=>{S.drawer='Bills';S.sel=null;show('drawer');Screens.preview()},snooze:a=>Screens.snooze(a),snoozed:a=>Screens.dropDue(+a.dataset.i,a.dataset.v==='Pick a date'?'Snoozed until the date you pick.':`Snoozed: ${a.dataset.v.toLowerCase()}.`),done:a=>Screens.dropDue(+a.dataset.i,'Marked done.'),
  result:a=>Screens.openResult(a.dataset.id),
  tools:a=>$('#pop')?.dataset.name==='tools'?closePop(true):Tools.menu(a),tool:a=>Tools.open(a.dataset.v),'do-compress':()=>layer().confirm(),'do-merge':()=>layer().confirm(),'do-clean':()=>layer().confirm(),'do-sign':()=>layer().confirm(),'do-redact':()=>layer().confirm(),
  pg:a=>layer().shift(+a.dataset.v),'add-files':()=>layer().add(),'add-box':()=>layer().add(),review:()=>layer().review(),'redact-back':()=>layer().back(),'show-new':()=>{closeAll();say('Shows the new file.')},
  place:()=>layer().place(),sigtab:a=>{const t=a.dataset.v;$$('[data-act=sigtab]').forEach(b=>b.setAttribute('aria-pressed',b===a));$('#sig-draw').hidden=t!=='draw';$('#sig-type').hidden=t!=='type'},'sig-clear':()=>{const c=$('canvas');c.getContext('2d').clearRect(0,0,c.width,c.height)},'sig-save':()=>{S.signature=true;closeDialog();Tools.open('sign')},
  'sig-delete':()=>{const inSettings=layer()?.dataset.name==='settings';dialog({name:'confirm',title:'Delete signature',size:'mid',body:'<p>Delete your saved signature? You can draw a new one any time.</p>',foot:`<span class="grow"></span><button type="button" class="tb" data-act="close" autofocus>Keep</button><button type="button" class="secondary" data-act="sig-gone" data-v="${inSettings?'settings':'sign'}">Delete</button>`})},'sig-gone':a=>{S.signature=false;closeAll();a.dataset.v==='settings'?Screens.settings():Tools.open('sign')},'sig-replace':()=>{S.signature=false;closeAll();Tools.open('sign')},
  switch:a=>{if(a.id==='sw-sound')mute();else a.setAttribute('aria-checked',a.getAttribute('aria-checked')!=='true')},rebuild:a=>{a.disabled=true;let n=0;const note=$('#rebuild-note'),t=setInterval(()=>{n+=68;note.textContent=n>=340?'Index rebuilt.':`Rebuilding… ${n} of 340`;if(n>=340){clearInterval(t);a.disabled=false}},300)},
  choose:()=>say('Opens the system folder picker.'),continue:a=>{if(a.getAttribute('aria-disabled'))return;load([]);S.filed=[];SHELVES.forEach(n=>S.counts[n]=0);S.due=false;show('desk');$('#cabinet').classList.add('rise');setTimeout(()=>$('#cabinet').classList.remove('rise'),600);$('#win').focus()},retry:()=>scene('desk'),
  'rec-more':a=>{const m=$('#rec-more');m.hidden=!m.hidden;a.setAttribute('aria-expanded',!m.hidden)},'dismiss-notice':()=>{$('#notice').hidden=true;Desk.render('resize')},'thanks-close':()=>$('#thanks').remove(),
  replay:()=>{scene(location.hash.slice(1));sound('arrive')}
 };
 function init(){shell();
  const mq=matchMedia('(prefers-color-scheme: dark)');let mode=new URLSearchParams(location.search).get('theme')||'system';
  const paint=()=>{if(mode==='system')delete document.documentElement.dataset.theme;else document.documentElement.dataset.theme=mode;$$('[data-mode]').forEach(b=>b.setAttribute('aria-pressed',b.dataset.mode===mode));$$('[data-os]').forEach(b=>b.setAttribute('aria-pressed',b.dataset.os===OS))};
  document.addEventListener('click',e=>{const m=e.target.closest('[data-mode]'),o=e.target.closest('[data-os]'),a=e.target.closest('[data-act]'),p=$('#pop');
   if(m){mode=m.dataset.mode;paint();return}if(o){OS=o.dataset.os;shell();scene(location.hash.slice(1));paint();return}
   if(p&&!p.contains(e.target)&&!(a&&a===p.anchor))closePop();
   if(a&&!a.disabled&&ACT[a.dataset.act])ACT[a.dataset.act](a)});
  /* a mouse click must not move focus, so Enter keeps meaning "File it" */
  document.addEventListener('mousedown',e=>{if(e.target.closest('#desk [data-act]:not(.ed),#cabinet [data-act],.slip [data-act],.review button')){e.preventDefault();const f=document.activeElement;if(f&&f.isContentEditable)f.blur()}});
  document.addEventListener('input',e=>{const d=e.target.dataset;if(d&&d.field)Desk.edit(d.field,e.target.textContent.replace(/\n/g,' '));});
  document.addEventListener('focusin',e=>{const t=e.target;if(t.isContentEditable)t.dataset.before=t.textContent});
  document.addEventListener('focusout',e=>{const t=e.target;if(!t.isContentEditable||!t.isConnected)return;getSelection().removeAllRanges();if(t.dataset.filed==='name'&&t.textContent!==t.dataset.before)setTimeout(()=>Screens.rename(t.textContent));else if(t.dataset.filed==='date'&&t.textContent!==t.dataset.before){S.sel.date=t.textContent;setTimeout(()=>show('drawer'))}});
  document.addEventListener('keydown',keys);
  addEventListener('dragover',e=>{e.preventDefault();if(e.dataTransfer?.types.includes('Files')&&!$('#drop'))Screens.drop()});
  addEventListener('dragleave',e=>{if(!e.relatedTarget)$('#drop')?.remove()});
  addEventListener('drop',e=>{e.preventDefault();if(!$('#drop'))return;$('#drop').remove();const p=Object.assign({},BASE_PAPERS.m,{id:'new'+(++S.n)});S.papers[p.id]=p;S.queue.push(p.id);if(!S.cur)S.cur=p.id;if(view==='desk')Desk.render('pick');sound('arrive');say('Added 1 file to Inbox')});
  addEventListener('hashchange',()=>scene(location.hash.slice(1)));
  let rz;addEventListener('resize',()=>{clearTimeout(rz);rz=setTimeout(()=>{if(view==='desk')Desk.render('resize');else if(view==='drawer')Screens.drawer();layer()?.draw?.()},80)});
  paint();document.fonts.ready.then(()=>scene(location.hash.slice(1)||'desk'))}

 /* ----- keys ----- */
 function rove(e,sel,onPick){const items=$$(sel),i=items.indexOf(e.target);if(i<0)return false;const cols=sel.startsWith('.grid')?Math.max(1,items.filter(x=>x.offsetTop===items[0].offsetTop).length):1;
  const d={ArrowDown:cols,j:cols,ArrowUp:-cols,k:-cols,ArrowRight:1,ArrowLeft:-1}[e.key];if(d){e.preventDefault();const t=items[Math.max(0,Math.min(items.length-1,i+d))];items.forEach(x=>x.tabIndex=x===t?0:-1);t.focus();onPick&&onPick(t);return true}return false}
 function keys(e){const t=e.target,k=e.key.length===1?e.key.toLowerCase():e.key,cmd=e.metaKey||e.ctrlKey,top=LAYERS.at(-1);
  if(k==='Enter'&&e.repeat){e.preventDefault();return}
  if(cmd&&k==='k'){e.preventDefault();if(!top||top.wrap.dataset.name==='search')Screens.search();return}
  if(k==='Escape'&&$('#drop')){$('#drop').remove();return}
  if($('#pop')){const items=$$('#pop button:not(:disabled)'),i=items.indexOf(t);
   if(k==='Escape'){e.preventDefault();closePop(true);return}
   if((k==='ArrowDown'||k==='ArrowUp')&&(i>=0||t.id==='pop')){e.preventDefault();items[i<0?(k==='ArrowDown'?0:items.length-1):(i+(k==='ArrowDown'?1:-1)+items.length)%items.length].focus();return}
   if(k==='Tab'&&$('#pop').getAttribute('role')==='menu'){closePop(true);return}
   const name=$('#pop').dataset.name;if((name==='shelf'||name==='move')&&e.key>='1'&&e.key<='6'){e.preventDefault();(name==='shelf'?Desk.setShelf:Screens.moveTo)(SHELVES[e.key-1])}return}
  const typing=t.isContentEditable||/^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName)&&!['radio','checkbox','range'].includes(t.type);
  if(top){if(k==='Escape'){e.preventDefault();closeDialog();return}
   if(k==='Tab'){const f=$$('button:not(:disabled),input,select,a[href],summary,[tabindex="0"]',top.wrap).concat($('#mute')).filter(x=>x.offsetParent),i=f.indexOf(t);e.preventDefault();f[(i+(e.shiftKey?-1:1)+f.length)%f.length].focus();return}
   if(k==='m'&&!typing&&!cmd){mute();return}
   top.onKey&&top.onKey(e);return}
  if(t.isContentEditable){if(k==='Enter'){e.preventDefault();t.blur();$('#win').focus()}if(k==='Escape'){t.textContent=t.dataset.before;t.dispatchEvent(new Event('input',{bubbles:true}));t.blur();$('#win').focus()}return}
  if(cmd&&k==='z'&&!typing){e.preventDefault();Desk.undo();return}
  if(typing||cmd||e.altKey)return;
  if(k==='Escape'){if($('#thanks')?.contains(t))$('#thanks').remove();else if(view!=='desk'&&view!=='first'&&view!=='missing')back();return}
  if(k==='m'){mute();return}
  if(view==='first'||view==='missing')return;
  if(k==='p'){Screens.snap();return}
  if(rove(e,'.pile-list li',x=>Desk.pick(x.dataset.id)))return;
  if(rove(e,'.shelf-list .row',x=>ACT.sel(x)))return;
  if(rove(e,'.grid li'))return;
  if((k==='Enter'||k===' ')&&t.matches('.pile-list li,.shelf-list .row,.grid li')){e.preventDefault();if(t.matches('.grid li'))ACT.jump(t);else if(k===' '||view==='drawer')Screens.preview();else Desk.file();return}
  if((k==='Enter'||k===' ')&&t.closest('button,a,summary'))return;
  if(view==='desk'){
   if(k==='j'||k==='ArrowDown'||k==='ArrowRight'){e.preventDefault();Desk.move(1)}else if(k==='k'||k==='ArrowUp'||k==='ArrowLeft'){e.preventDefault();Desk.move(-1)}
   else if(e.key>='1'&&e.key<='6')Desk.setShelf(SHELVES[e.key-1]);
   else if(k==='Enter'){e.preventDefault();if(!e.repeat)Desk.file()}else if(k===' '){e.preventDefault();if(cur())Screens.preview()}}
  else if(view==='drawer'){const items=$$('.shelf-list .row'),i=items.findIndex(x=>x.getAttribute('aria-selected')==='true');const d=k==='j'||k==='ArrowDown'?1:k==='k'||k==='ArrowUp'?-1:0;
   if(d&&items[i+d]){e.preventDefault();ACT.sel(items[i+d])}else if(k===' '||k==='Enter'){e.preventDefault();Screens.preview()}}}
 return{init,show,scene}
})();
App.init();
