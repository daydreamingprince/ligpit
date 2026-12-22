'use strict';
/* The sentence. Each line is one whole message with named slots, never glued from fragments,
   so a translator can reorder words. No article ever sits in front of free text. */
const Sentence=(()=>{
 const MSG={
  'receipt':'This is a receipt for the {item} from {store}, bought {date}.',
  'receipt.noItem':'This is a receipt from {store}, dated {date}.',
  'warranty':'This is a warranty for the {item} from {store}, bought {date}.',
  'bill':'This is a bill for {item} from {store}, sent {date}.',
  'bill.noItem':'This is a bill from {store}, sent {date}.',
  'id':'This is your {item} from {store}, issued {date}.',
  'yours':'This is your {item} from {store}, dated {date}.',
  'unknown':'Ligpit isn’t sure what this is. Call it {name}, dated {date}.',
  'noText':'No words were found on this one. Call it {name}, dated {date}.',
  'locked':'This PDF needs its password, so Ligpit hasn’t read it. Call it {name}, dated {date}.',
  'unreadable':'Ligpit couldn’t read this page. Call it {name}, dated {date}.',
  'reading':'Still reading this one. The papers that are ready can be filed now.',
  'filed':'{name} is in {shelf}, dated {date}.',
  'date.doubt':'Or is it {altDate}?',
  'shelf':'Put it in {shelf}.',
  'remind.warranty':'Remind me when cover ends on {remind}.',
  'remind.bill':'Remind me to pay by {remind}.',
  'remind.id':'Remind me before it runs out on {remind}.',
  'remind.other':'Remind me on {remind}.'
 };
 const EMPTY={item:{warranty:'which item?',yours:'what is it?',id:'what kind of ID?'},store:{id:'who issued it?',other:'who from?'},date:'add a date',name:'give it a name',shelf:'which drawer?'};
 const LABEL={item:'Item',store:'Store or issuer',date:'Date',remind:'Reminder date',name:'Name',shelf:'Drawer',altDate:'Other reading of the date'};
 const SPECIAL=['noText','locked','unreadable'];
 /* which messages describe this paper */
 function keys(p){
  if(p.state==='reading')return['reading'];
  let k;
  if(SPECIAL.includes(p.state))k=p.state;
  else{k={receipt:'receipt',warranty:'warranty',bill:'bill',id:'id',medical:'yours',letter:'yours'}[p.kind]||'unknown';
   if((k==='receipt'||k==='bill')&&!p.item)k+='.noItem'}
  const out=[k];
  if(p.doubt==='date')out.push('date.doubt');
  out.push('shelf');
  if(p.remind)out.push('remind.'+(['warranty','bill','id'].includes(p.kind)?p.kind:'other'));
  return out}
 const emptyText=(p,slot)=>{const e=EMPTY[slot];return typeof e==='string'?e:e?(e[p.kind==='medical'||p.kind==='letter'?'yours':p.kind]||e.other||e.yours):''};
 /* split a message into text and slot parts */
 function parts(p){return keys(p).map(k=>({key:k,parts:MSG[k].split(/(\{\w+\})/).filter(Boolean).map(s=>s[0]==='{'?{slot:s.slice(1,-1)}:{text:s})}))}
 function plain(p){return parts(p).map(l=>l.parts.map(x=>x.text??(p[x.slot]||emptyText(p,x.slot))).join('')).join(' ')}
 return{parts,plain,emptyText,LABEL,MSG}
})();
