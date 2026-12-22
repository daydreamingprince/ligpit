'use strict';
/* Shared helpers, data, sound, slip, dialogs and keys. Positions are set through the DOM
   (el.style.x), which the app's strict style policy allows; markup never carries style="". */
const $=(s,r=document)=>r.querySelector(s), $$=(s,r=document)=>[...r.querySelectorAll(s)];
const esc=s=>String(s??'').replace(/[&<>"]/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]));
const SHELVES=['Receipts','Warranties','Bills','IDs','Medical','Important'];
const cls=n=>'p-'+n.toLowerCase();
const cap=s=>s?s.charAt(0).toUpperCase()+s.slice(1):s;
const reduced=()=>matchMedia('(prefers-reduced-motion: reduce)').matches;
const P={search:"M7 3a4 4 0 100 8 4 4 0 000-8zM10 10l3.5 3.5",phone:"M5 2h6v12H5zM7 12h2",on:"M3 6h2l3-3v10l-3-3H3zM11 5.5c1.3 1.4 1.3 3.6 0 5",off:"M3 6h2l3-3v10l-3-3H3zM10.5 6l4 4M14.5 6l-4 4",set:"M2 5h12M2 11h12M6 3v4M10 9v4",folder:"M2 4h4l1.5 1.5H14V13H2z",tool:"M4 2h6l3 3v9H4zM10 2v3h3M6 9h5M6 11h4",cal:"M3 4h10v9H3zM3 7h10M6 2.5v3M10 2.5v3",turn:"M3 8a5 5 0 109.5-2.2M13 2v4H9",back:"M9 3L4 8l5 5M4 8h9",lock:"M4 7h8v7H4zM6 7V5a2 2 0 014 0v2",info:"M8 2a6 6 0 100 12A6 6 0 008 2zM8 7v4M8 5v.5",grid:"M3 3h4v4H3zM9 3h4v4H9zM3 9h4v4H3zM9 9h4v4H9z",x:"M4 4l8 8M12 4l-8 8"};
const icon=n=>`<svg class="i" viewBox="0 0 16 16" aria-hidden="true"><path d="${P[n]}"/></svg>`;

/* ---------- platform labels ---------- */
let OS=new URLSearchParams(location.search).get('os')||(/Mac|iPhone|iPad/.test(navigator.platform)?'mac':'win');
const mod=k=>OS==='mac'?'⌘'+k:'Ctrl '+k;
const revealName=()=>OS==='mac'?'Show in Finder':'Show in Explorer';

/* ---------- invented papers ---------- */
const mk=o=>Object.assign({state:'ok',item:'',store:'',date:'',iso:'',shelf:'',remind:'',amount:'',ext:'pdf',pdf:true,subject:''},o);
const BASE_PAPERS={
 w:mk({id:'w',art:'warranty',kind:'warranty',item:'hedge trimmer',store:'Harbourside',date:'4 Mar 2026',iso:'2026-03-04',shelf:'Warranties',remind:'4 Mar 2028',amount:'$189.00'}),
 r:mk({id:'r',art:'receipt',kind:'receipt',item:'groceries',store:'Fennel & Rye',date:'18 Dec 2026',iso:'2026-12-18',shelf:'Receipts',amount:'$63.33',ext:'jpg',pdf:false}),
 b:mk({id:'b',art:'bill',kind:'bill',item:'water',store:'Meridian Water',date:'3 Dec 2026',iso:'2026-12-03',shelf:'Bills',remind:'29 Dec 2026',amount:'$48.20'}),
 i:mk({id:'i',art:'idc',kind:'id',item:'resident pass',store:'Valley of Nowhere',date:'18 Jan 2022',iso:'2022-01-18',remind:'17 Jan 2027',ext:'jpg',pdf:false}),
 m:mk({id:'m',art:'medical',kind:'medical',item:'prescription',store:'Juniper Street Pharmacy',date:'18 Dec 2026',iso:'2026-12-18',shelf:'Medical'}),
 l:mk({id:'l',art:'letter',kind:'letter',item:'tenancy letter',store:'Ashgrove Housing',date:'1 Oct 2026',iso:'2026-10-01',shelf:'Important'}),
 v:mk({id:'v',art:'invoice',kind:'receipt',item:'water inlet repair',store:'Ashgrove Plumbing',date:'21 Aug 2026',iso:'2026-08-21',shelf:'Receipts',amount:'$125.40'}),
 amb:mk({id:'amb',art:'receipt',kind:'receipt',item:'paint and brushes',store:'Quay Hardware',date:'4 Mar 2026',altDate:'3 Apr 2026',iso:'2026-03-04',doubt:'date',shelf:'Receipts',sub:'QUAY LANE, PORT ELLERY',lines:[['Wall paint 2.5L','28.00'],['Primer 1L','11.50'],['Brush set','9.80'],['Roller and tray','7.25'],['Masking tape x2','3.76']],ext:'jpg',pdf:false}),
 miss:mk({id:'miss',art:'warranty',kind:'warranty',store:'Northlight',iso:'2026-12-22',shelf:'Warranties'}),
 unk:mk({id:'unk',art:'letter',kind:'unknown',iso:'2026-12-22'}),
 nt:mk({id:'nt',art:'photo',kind:'unknown',state:'noText',name:'Photo from 12 Dec',date:'12 Dec 2026',iso:'2026-12-12',ext:'jpg',pdf:false}),
 lk:mk({id:'lk',art:'locked',kind:'unknown',state:'locked',name:'statement-november',date:'2 Dec 2026',iso:'2026-12-02'}),
 un:mk({id:'un',art:'crumpled',kind:'unknown',state:'unreadable',name:'Scan from 20 Dec',date:'20 Dec 2026',iso:'2026-12-20',ext:'jpg',pdf:false}),
 rd:mk({id:'rd',art:'bill',kind:'unknown',state:'reading',name:'IMG_4821',ext:'jpg',pdf:false}),
 long:mk({id:'long',art:'warranty',kind:'warranty',item:'cordless hedge trimmer and case',store:'Harbourside Home and Garden Supply',date:'4 Mar 2026',iso:'2026-03-04',shelf:'Warranties',remind:'4 Mar 2028'})
};
const TYPEWORD={receipt:'receipt',warranty:'warranty',bill:'bill'};
function title(p){if(p.name)return p.name;
 const w=TYPEWORD[p.kind];if(!p.item&&!p.store&&!w)return 'Untitled paper';
 const head=w?cap((p.item?p.item+' ':'')+w):cap(p.item||'Paper');return head+(p.store?', '+p.store:'')}
const slug=s=>s.replace(/&/g,'and').replace(/[,\/\\:*?"<>|]/g,'').trim().replace(/\s+/g,'-');
function filename(p){if(p.name&&(p.state!=='ok'||p.product))return `${p.iso||'2026-12-22'}_${slug(p.name)}.${p.ext}`;
 const what=[p.item,TYPEWORD[p.kind]].filter(Boolean).join(' ');return [p.iso||'2026-12-22',p.store&&slug(p.store),p.name?slug(p.name):what&&slug(what).toLowerCase()].filter(Boolean).join('_')+'.'+p.ext}
const needsLook=p=>p.state==='noText'||p.state==='unreadable'||p.state==='locked'||!!p.doubt||(p.state==='ok'&&!p.shelf);

/* earlier filed papers, per drawer, newest first */
const F=(id,art,name,shelf,date,year,extra={})=>{const[head,store='']=name.split(', ');return mk(Object.assign({id,art,name,shelf,date,year,store,product:head.replace(/ (warranty|bill|receipt)$/,''),subject:head,iso:new Date(Date.parse(date+' UTC')).toISOString().slice(0,10)},extra))};
const FILED_SEED=()=>[
 F('f1','receipt','Bike service, Cobble Cycles','Receipts','9 Dec 2026',2026),F('f2','receipt','Hardware, Quay Lane','Receipts','27 Nov 2026',2026),F('f3','invoice','Water inlet repair, Ashgrove Plumbing','Receipts','21 Aug 2026',2026,{store:'Ashgrove Plumbing',text:'replaced water inlet valve under the kitchen sink'}),F('f4','receipt','Desk lamp, Juniper Home','Receipts','14 Jun 2025',2025),
 F('f5','warranty','Kettle warranty, Juniper Home','Warranties','2 Nov 2026',2026,{remind:'2 Nov 2028'}),F('f6','warranty','Washer warranty, Northlight','Warranties','19 Sep 2026',2026),F('f7','warranty','Laptop warranty, Lanternline','Warranties','30 Jan 2025',2025,{remind:'30 Jan 2027'}),F('f8','warranty','Vacuum warranty, Quay Lane','Warranties','8 May 2024',2024),
 F('f9','bill','Power bill, Northlight','Bills','28 Nov 2026',2026),F('f10','bill','Water bill, Meridian Water','Bills','3 Sep 2026',2026),F('f11','bill','Internet bill, Lanternline','Bills','15 Nov 2025',2025),
 F('f12','idc','Library card, Port Ellery','IDs','14 Aug 2026',2026),F('f13','idc','Passport copy, R. Sample','IDs','17 Jan 2022',2022,{remind:'17 Jan 2027'}),
 F('f14','medical','Prescription, Juniper Street','Medical','6 Dec 2026',2026),F('f15','letter','Optician letter, Bright Row','Medical','21 Oct 2025',2025),
 F('f16','letter','Tenancy letter, Larkspur Walk','Important','1 Oct 2026',2026,{text:'the water meter is in the cupboard under the stairs'}),F('f17','letter','Insurance policy, Ashgrove','Important','12 Sep 2025',2025)];
const BASE_COUNTS={Receipts:31,Warranties:8,Bills:19,IDs:4,Medical:6,Important:11};

const S={papers:{},queue:[],cur:null,filed:[],counts:{},hist:[],muted:false,view:'desk',reading:null,due:true,drawer:null,sel:null,n:0};
try{S.muted=localStorage.getItem('ligpit-muted')==='1'}catch(e){}
const cur=()=>S.cur?S.papers[S.cur]:null;
function load(ids,over={}){S.papers={};S.queue=[];ids.forEach(id=>{const src=typeof id==='string'?BASE_PAPERS[id]:id;S.papers[src.id]=Object.assign({},src,over[src.id]);S.queue.push(src.id)});S.cur=S.queue[0]||null}
/* 12 or 50 waiting papers, made from the invented set */
function many(n){const pool=['w','r','b','i','m','l','v','amb','miss','nt','un'],stores=['Cobble Cycles','Bright Row','Lanternline','Northlight','Juniper Home','Quay Lane','Port Ellery'],out=[BASE_PAPERS.w,BASE_PAPERS.r,BASE_PAPERS.b,BASE_PAPERS.i];
 for(let k=4;k<n;k++){const id=pool[k%pool.length],s=BASE_PAPERS[id];out.push(Object.assign({},s,{id:id+k,store:s.store?stores[k%stores.length]:'',name:s.name?s.name+' ('+k+')':undefined,state:s.state}))}return out.slice(0,n)}

/* ---------- sound: exactly three ---------- */
let AC;const SOUND_LOG=[];
function noise(t,dur,freq,q,gain){const b=AC.createBuffer(1,Math.ceil(AC.sampleRate*dur),AC.sampleRate),d=b.getChannelData(0);for(let i=0;i<d.length;i++)d[i]=(Math.random()*2-1)*Math.sin(Math.PI*i/d.length);
 const s=AC.createBufferSource(),f=AC.createBiquadFilter(),g=AC.createGain();s.buffer=b;f.type='bandpass';f.frequency.value=freq;f.Q.value=q;g.gain.value=gain;s.connect(f).connect(g).connect(AC.destination);s.start(t)}
function tone(t,from,to,dur,gain){const o=AC.createOscillator(),g=AC.createGain();o.frequency.setValueAtTime(from,t);o.frequency.exponentialRampToValueAtTime(to,t+dur);g.gain.setValueAtTime(.0001,t);g.gain.exponentialRampToValueAtTime(gain,t+.006);g.gain.exponentialRampToValueAtTime(.0001,t+dur);o.connect(g).connect(AC.destination);o.start(t);o.stop(t+dur+.02)}
const RECIPES={
 arrive:t=>{noise(t,.05,2600,1.2,.12);tone(t,520,380,.07,.05)},
 filed:t=>{tone(t+.07,230,80,.11,.28);noise(t+.07,.04,900,1.5,.18);noise(t+.2,.17,1600,.8,.09);tone(t+.38,140,75,.12,.16)},
 pdf:t=>{tone(t,392,392,.16,.08);tone(t+.11,587,587,.26,.08)}};
function sound(n){if(S.muted)return;SOUND_LOG.push(n);if(!AC){try{AC=new AudioContext()}catch(e){return}}if(AC.state==='suspended')AC.resume();RECIPES[n](AC.currentTime+.005)}

function say(m){const l=$('#live');l.textContent='';l.textContent=m}

/* ---------- the slip: one message, above the drawer it is about ---------- */
let slipTimer;
function slip(msg,{shelf,undo,label='Undo',ms=8000}={}){const el=$('#slip');el.innerHTML=`<span class="slip-msg">${esc(msg)}</span>${undo?`<button type="button" data-act="slip-undo">${label}${label==='Undo'?` <kbd>${mod('Z')}</kbd>`:''}</button>`:''}`;
 el.slipUndo=undo;el.className='slip on'+(shelf?' '+cls(shelf):'');
 const win=$('#win').getBoundingClientRect(),d=shelf&&$(`#cabinet [data-shelf="${shelf}"]`),w=el.offsetWidth;
 let x=d?d.getBoundingClientRect().left+d.offsetWidth/2-win.left-w/2:(win.width-w)/2;
 el.style.left=Math.max(12,Math.min(x,win.width-w-12))+'px';
 const cab=$('#cabinet');el.style.bottom=((cab.hidden?0:cab.offsetHeight)+6)+'px';
 clearTimeout(slipTimer);const hide=()=>{if(el.matches(':hover,:focus-within'))slipTimer=setTimeout(hide,2000);else el.classList.remove('on')};slipTimer=setTimeout(hide,ms);say(msg)}
const hideSlip=()=>{$('#slip').classList.remove('on')};

/* ---------- dialogs and popovers ---------- */
let LAYERS=[];
function dialog({name,title:h,body,foot='',size='',onKey,onClose}){closePop();const wrap=document.createElement('div');wrap.className='layer';wrap.dataset.name=name;
 wrap.innerHTML=`<div class="dlg ${size}" role="dialog" aria-modal="true" aria-labelledby="dlg-h-${name}"><header><h2 id="dlg-h-${name}">${esc(h)}</h2><button type="button" class="tb" data-act="close" aria-label="Close">${icon('x')}</button></header><div class="dlg-body">${body}</div>${foot?`<footer>${foot}</footer>`:''}</div>`;
 $('#layers').appendChild(wrap);const opener=document.activeElement;LAYERS.push({wrap,opener,onKey,onClose});
 const f=$('[autofocus]',wrap)||$('.dlg-body button,.dlg-body input,.dlg-body select,.dlg-body [tabindex]',wrap)||$('footer button:last-child',wrap)||$('button',wrap);f&&f.focus();return wrap}
function closeDialog(){const l=LAYERS.pop();if(!l)return;l.wrap.remove();l.onClose&&l.onClose();(l.opener&&l.opener.isConnected&&l.opener!==document.body?l.opener:$('#win')).focus()}
function closeAll(){while(LAYERS.length)closeDialog();closePop()}
const setBody=(w,h,f)=>{$('.dlg-body',w).innerHTML=h;if(f!==undefined){let ft=$('footer',w);if(!ft){ft=document.createElement('footer');$('.dlg',w).appendChild(ft)}ft.innerHTML=f}};
function popover(anchor,html,{label,name}={}){closePop();const p=document.createElement('div');p.className='pop';p.id='pop';p.dataset.name=name||'';p.setAttribute('role','menu');p.setAttribute('aria-label',label||'Menu');p.innerHTML=html;$('#win').appendChild(p);
 const r=anchor.getBoundingClientRect(),w=$('#win').getBoundingClientRect();let x=r.left-w.left,y=r.bottom-w.top+6;
 if(y+p.offsetHeight>w.height-8)y=r.top-w.top-p.offsetHeight-6;p.style.left=Math.max(8,Math.min(x,w.width-p.offsetWidth-8))+'px';p.style.top=Math.max(56,y)+'px';
 p.anchor=anchor;anchor.setAttribute('aria-expanded','true');/* an unchosen drawer has no default item, so a second Enter cannot pick one by accident */
 const f=$('[autofocus]',p)||(name==='shelf'?p:$('button,input',p));if(f===p)p.tabIndex=-1;f&&f.focus();return p}
function closePop(back){const p=$('#pop');if(!p)return false;const a=p.anchor;p.remove();if(a&&a.isConnected){a.setAttribute('aria-expanded','false');if(back)a.focus()}return true}
