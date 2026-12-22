'use strict';
const groups=new Map();
SCENES.forEach(([id,g,t])=>{if(!groups.has(g))groups.set(g,[]);groups.get(g).push([`app.html#${id}`,t])});
groups.set('On the phone',['ready','code','wrong-code','sending','sent','failed','too-large','expired'].map(s=>[`phone.html#${s}`,'Phone page: '+s.replace('-',' ')]));
document.getElementById('list').innerHTML=[...groups].map(([g,l])=>`<section><h2>${g}</h2><ul>${l.map(([h,t])=>`<li><a href="${h}">${t.replace(/"/g,'&quot;')}</a></li>`).join('')}</ul></section>`).join('');
