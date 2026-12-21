// Trusted harness, separate from the generated process. Never run project tests here.
const {chromium}=require(require('node:path').join(require('node:os').homedir(),'akasha/tools/studio-browser/1.59.1/playwright-core'));
const {spawn}=require('node:child_process'), {once}=require('node:events');
const {join}=require('node:path'),fs=require('node:fs'),{setTimeout:wait}=require('node:timers/promises');
const options=require('./probe.json'), dir=join(process.cwd(),'app'),db=join(dir,'check.sqlite');
const result={checks:[],errors:[],views:[],required:[]};
for(const key of ['blank','unique','integer'])if(options[key])result.required.push(key);
if(options.integer)result.required.push('apiInteger');
if(options.strictRange)result.required.push('lowerBound','upperBound');
const sameRows=(a,b)=>a.length===b.length&&a.every(x=>b.some(y=>x.id===y.id&&x.name===y.name&&x.qty===y.qty));
let child,browser,page,base,startError='';
const check=(id,ok,why)=>{if(ok)result.checks.push(id);else result.errors.push(why);return ok};
async function request(url, options) {
 try { return await fetch(url,options) }
 catch (err) {
  const hint=options?.body==='{'?' JSON mal formé, intercepter JSON.parse dans le traitement du corps et répondre 400 sans arrêt.':'';
  throw Error((options?.method||'GET')+' '+new URL(url).pathname+hint+' '+err.message);
 }
}
const api=async()=>{const r=await request(base+'/items',{signal:AbortSignal.timeout(2000)});if(!r.ok)throw Error('GET /items '+r.status);const rows=await r.json();if(!Array.isArray(rows))throw Error('GET /items doit répondre par un tableau');return rows};
async function stop(){
 if(child && child.exitCode===null && !child.signalCode){const end=once(child,'exit');child.kill();await end}
}
async function start(){
 const socket=require('node:net').createServer().listen(0,'127.0.0.1');await once(socket,'listening');
 const port=socket.address().port;await new Promise(r=>socket.close(r));base='http://127.0.0.1:'+port;
 child=spawn(process.execPath,['--permission','--allow-fs-read='+dir,'--allow-fs-write='+dir,'server.mjs'],{windowsHide:true,cwd:dir,env:{SystemRoot:process.env.SystemRoot,DB_PATH:db,PORT:String(port)},stdio:['ignore','ignore','pipe']});
 startError='';
 child.stderr.on('data',chunk=>{startError=(startError+chunk.toString()).slice(-1600)});
 for(let i=0;i<45;i++){await wait(80);if(child.exitCode!==null)break;try{if((await fetch(base,{signal:AbortSignal.timeout(800)})).ok)return true}catch{}}
 return false;
}
async function view(){
 const text=(await page.locator('body').innerText()).replace(/\s+/g,' ').slice(0,600);
 result.views.push(text);return text;
}
// Only use unambiguous per-record counts in the explicit capacity unit.
// An API can bypass browser-only limits. Fill exactly to capacity and
// challenge one additional valid row only if both units are identical.
function exactFill(o){
 if(!o.capacity||!o.strictRange||!o.unit||!o.limit||!o.pricingBrief)return;
 const qty=o.pricingBrief.match(/\d+\s+(\p{L}+)\s+(?:entiers|entières)\s*\(qty\)/u);
 if(!qty || qty[1].replace(/s$/,'')!==o.unit.replace(/s$/,''))return;
 const n=Math.ceil(o.limit/o.max);
 if(!Number.isSafeInteger(n)||n<1||n>5||o.min<1||n*o.min>o.limit)return;
 return Array.from({length:n},(_,i)=>Math.floor(o.limit/n)+(i<o.limit%n?1:0));
}
async function capacityChallenge(payload){
 const sizes=exactFill(options);
 if(!sizes||!payload||!Number.isSafeInteger(payload.qty))return;
 const send=(name,qty)=>request(base+'/items',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({...payload,name,qty}),signal:AbortSignal.timeout(2000)});
 let rows=await api();
 if(rows.length)return;
 for(const [i,x] of sizes.entries()){
   const name='Cap'+String.fromCharCode(65+i);
   const response=await send(name,x);
   const next=await api();
   if(!response.ok||next.length!==rows.length+1||!next.some(row=>row.name===name&&row.qty===x)){
     result.errors.push('La somme exacte '+sizes.join(' + ')+' = '+options.limit+' '+options.unit+' doit être autorisée. Échec sur '+name+' : HTTP '+response.status+'. Vérifier la borne inclusive et le cumul réel.');return;
   }
   rows=next;
 }
 const response=await send('CapPlus',options.min);
 const next=await api();
 check('capacityApi',response.status>=400&&response.status<500&&sameRows(rows,next),
  'Dépassement côté serveur : '+sizes.join(' + ')+' + '+options.min+' > '+options.limit+' '+options.unit+'. HTTP '+response.status+'. Rejeter en 4xx sans écriture. Vérifier la somme SQLite avec un alias explicite, puis comparer avant insertion.');
}
async function checkLimit(rows){
 if(!options.capacity||!options.limit||!options.unit||!rows.length||result.errors.some(e=>e.startsWith('Cumul ')))return;
 const unit=options.unit.replace(/s$/,'');
 if(!/^\p{L}+$/u.test(unit))return;
 const re=new RegExp('(?:^|[^\\d.,+−-])(\\d+)\\s*'+unit+'(?:s|\\(s\\))?(?=$|[,;:.)\\s])','giu');
 const lines=await page.getByRole('button',{name:/\bsuppr(?:imer)?\b/i}).evaluateAll(bs=>bs.map(b=>
  (b.closest('li,tr,article')||b.parentElement)?.innerText||''));
 if(lines.length!==rows.length)return;
 const counts=[];
 for(const row of rows){
  const matches=lines.filter(t=>t.includes(row.name));
  if(matches.length!==1||rows.some(other=>other!==row&&matches[0].includes(other.name)))return;
  const values=[...matches[0].matchAll(re)];
  if(values.length!==1)return;
  counts.push(Number(values[0][1]));
 }
 const sum=counts.reduce((a,b)=>a+b,0);
 if(Number.isSafeInteger(sum)&&sum>options.limit)
  result.errors.push('Cumul '+counts.join(' + ')+' = '+sum+' '+options.unit+' affiché pour '+rows.map(r=>r.name).join(', ')+', capacité '+options.limit+'. Vérifier la somme des consommations individuelles avant insertion et dans le rendu.');
}
// Verify explicit sums of two per-unit rates. Only use quantities whose
// units are unambiguous. Never infer a rate or a conversion from examples.
function additivePrices(brief,rows,lines,amounts){
 if(!brief||rows.length!==2||amounts.some(a=>a.length!==1))return;
 const qty=brief.match(/\d+\s+(\p{L}+)\s+(?:entiers|entières)\s*\(qty\)/u);
 const rates=[...brief.matchAll(/(?:^|[.!?]\s+)(?:facturer|tarif\s*:|prix\s*:)\s+(\d{1,5})\s*(?:euros?|€)\s+par\s+(\p{L}+)\s+(?:plus|\+)\s+(\d{1,5})\s*(?:euros?|€)\s+par\s+(\p{L}+)\s*(?=[.!?]|$)/gu)];
 if(!qty||rates.length!==1||/remise|réduction|supplément|majoration|hors taxe|gratuit|rabais|minimum de facturation/.test(brief))return;
 const singular=t=>t.replace(/s$/,'');
 const [,a,u,b,v]=rates[0];
 const terms=[[+a,singular(u)],[+b,singular(v)]];
 const count=singular(qty[1]);
 if(terms.filter(t=>t[1]===count).length!==1)return;
 const other=terms.find(t=>t[1]!==count)[1];
 if(other.length<3)return;
 const tests=[];
 for(const row of rows){
   const i=lines.findIndex(t=>t.includes(row.name));
   if(i<0||!Number.isSafeInteger(row.qty)||row.qty<0||row.qty>1000000)return;
   const numbers=[...lines[i].toLowerCase().matchAll(new RegExp('(?:^|[^\\p{L}])'+other+'s?(?:\\s*[:=]\\s*|\\s+)(\\d{1,6})(?![\\d.,])','gu'))];
   if(numbers.length!==1)return;
   const pieces=terms.map(([rate,unit])=>({rate,unit,n:unit===count?row.qty:Number(numbers[0][1])}));
   const expected=pieces.reduce((sum,t)=>sum+t.rate*t.n,0);
   tests.push({name:row.name,formula:pieces.map(t=>t.n+' '+t.unit+' × '+t.rate).join(' + '),expected,actual:amounts[i][0]/100});
 }
 return tests;
}
async function checkPrices(rows){
 if(!(options.rowPrices||options.lineAmount)||rows.length!==2)return;
 result.lineEvidence=false;
 let lines=await page.getByRole('button',{name:/\bsuppr(?:imer)?\b/i}).evaluateAll(bs=>bs.map(b=>
  (b.closest('li,tr,article')||b.parentElement)?.innerText||''));
 if(lines.length===1){
  const visible=(await page.locator('body').innerText()).split(/\n/);
  lines=visible.filter(line=>rows.some(r=>line.includes(r.name)));
 }
 if(lines.length!==rows.length||!rows.every(r=>lines.filter(t=>t.includes(r.name)).length===1))return;
 if(options.collection&&options.extra){
  const key=options.extra.toLowerCase().replace(/s$/,'');
  const label=new RegExp('\\d\\s+'+key+'s?(?!\\p{L})','iu');
  if(lines.some(t=>!label.test(t))){
   result.errors.push('Mesure par ligne absente : '+options.extra+'. Dans rules(qty), renvoyer details avec la clé exacte "'+options.extra+'" et sa valeur numérique calculée par entrée.');
   return;
  }
  result.checks.push('rowMetric');
 }
 const cents=t=>[...t.matchAll(/(?:€\s*[:=]?\s*(\d+(?:[.,]\d{1,2})?)|(\d+(?:[.,]\d{1,2})?)\s*(?:€|euros?\b))/gi)].map(m=>Math.round(Number((m[1]||m[2]).replace(',','.'))*100));
 const body=await page.locator('body').innerText();
 const amounts=lines.map(cents);
 if(options.rowPrices && amounts.every(v=>v.length===1)){
   const samples=rows.map(({name,qty})=>({name,qty,cents:amounts[lines.findIndex(t=>t.includes(name))][0]}));
   if(samples.every(x=>Number.isSafeInteger(x.qty)&&Number.isSafeInteger(x.cents)))
     result.rowSamples=samples.sort((a,b)=>a.name.localeCompare(b.name));
 }
 const pricing=additivePrices(options.pricingBrief,rows,lines,amounts);
 if(pricing){
   result.priceEvidence=pricing;
   const bad=pricing.filter(t=>t.actual!==t.expected);
   if(!bad.length)result.checks.push('unitPrices');
   for(const t of bad)result.errors.push(t.name+' : '+t.formula+' = '+t.expected+' €, affiché '+t.actual+' €. Chaque tarif multiplie uniquement la quantité de son unité. Additionner les montants individuels pour le total.');
 }
 if(options.extra&&options.rowPrices&&amounts.every(v=>v.length===1)&&
    rows.every(r=>Number.isInteger(r.qty)&&lines.some(t=>{
      if(!t.includes(r.name)||t.toLowerCase().includes(options.extra.replace(/s$/,'')))return false;
      const left=t.replace(r.name,'').replace(/€\s*\d+(?:[.,]\d+)?|\d+(?:[.,]\d+)?\s*(?:€|euros?\b)/i,'');
      const numbers=left.match(/\d+(?:[.,]\d+)?/g)||[];
      return numbers.length===1&&Number(numbers[0])===r.qty;
    }))){
   result.errors.push('Mesure par ligne absente : '+options.extra+'. Orion et Vega ne montrent chacun que la quantité saisie et le prix. Afficher aussi la valeur calculée demandée.');
   return;
 }
 // Bare amounts are meaningful only in an explicitly labelled table column.
 const tableAmounts=await page.locator('table:visible').evaluateAll((tables,names)=>{
  for(const table of tables){
   const header=[...table.rows].find(r=>r.querySelector('th'));
   if(!header)continue;
   const cols=[...header.cells].map(c=>c.innerText.trim());
   const monetary=cols.map((t,i)=>/^(?:€|euros?|eur|(?:prix|coût|tarif|montant)(?: final| net)?(?: en euros| \(€\))?)$/i.test(t)?i:-1).filter(i=>i>=0);
   if(monetary.length!==1)continue;
   const idx=monetary[0];
   if(idx<0)continue;
   const values=names.map(name=>{
    const row=[...table.rows].find(r=>[...r.cells].some(c=>c.innerText.trim()===name));
    return row?.cells[idx]?.innerText.trim()||'';
   });
   if(values.every(t=>/^\d+(?:[.,]\d{1,2})?$/.test(t)))return values.map(t=>Math.round(Number(t.replace(',','.'))*100));
  }
  return null;
 },rows.map(r=>r.name));
 if(tableAmounts&&options.rowPrices&&!options.rowDiscount){
  const summary=body.split(/\n/).filter(t=>/total/i.test(t)&&!rows.some(r=>t.includes(r.name)));
  const expected=tableAmounts.reduce((x,y)=>x+y,0);
  const samples=rows.map(({name,qty},i)=>({name,qty,cents:tableAmounts[i]}));
  if(samples.every(x=>Number.isSafeInteger(x.qty)&&Number.isSafeInteger(x.cents)))
   result.rowSamples=samples.sort((a,b)=>a.name.localeCompare(b.name));
  const totals=summary.flatMap(t=>cents(t.replace(/\btotal\s+(?:en\s+)?(?:euros?|eur)\s*[:=]\s*/gi,'Total €: ')));
  if(totals.includes(expected)){
   result.checks.push('currencyTotal');
   result.lineEvidence=true;
  }else if(!cents(body).length&&summary.length===1&&/^\s*total\s+\p{L}+\s*:\s*\d+\s*$/iu.test(summary[0])&&
     !/(?:prix|montant|coût|tarif|somme|frais|euro)/i.test(summary[0])&&
     !body.split(/\n/).some(t=>/^(?:prix|montant|coût|tarif|somme|frais)\s*:/i.test(t.trim()))){
    result.errors.push('Total monétaire absent : colonne de montants '+tableAmounts.map(v=>v/100).join(' + ')+' €, seul récapitulatif « '+summary[0].trim().slice(0,90)+' ». Ajouter le total en euros.');
  }
  return;
 }
 // For individually requested prices require separate evidence on both rows.
 // Ambiguous layouts block an approval without inventing a repair instruction.
 const evidence=rows.map(row=>{
  const line=lines.find(t=>t.includes(row.name));
  if(!line||rows.some(other=>other!==row&&line.includes(other.name)))return false;
  const local=line.replace(row.name,'');
  const prices=cents(local);
  const deduction=/(?:remise|réduction|rabais|discount)/i.test(local);
  if(options.rowDiscount&&(!deduction||prices.length<2))return false;
  return prices.length>0&&(!deduction||prices.length>1);
 });
 result.lineEvidence=evidence.every(Boolean);
 if(options.rowPrices && result.lineEvidence){
  const outside=body.split(/\n/).filter(t=>!rows.some(r=>t.includes(r.name))).join(' ');
  const count=amounts.flat().length;
  const separate=cents(body).length>count;
  if(separate)result.checks.push('currencyTotal');
  else if(/total/i.test(outside)&&!/(?:€|euros?|eur\b)/i.test(outside)&&
     !/\b(?:prix|coût|montant|tarif|factur|somme)\b/i.test(outside)&&
     /total\s+\p{L}+/iu.test(outside)){
   result.errors.push('Total monétaire absent : les montants individuels sont visibles mais le récapitulatif ne présente pas leur total en euros. Conserver les autres totaux.');
  }else result.lineEvidence=false;
 }
 if(options.rowDiscount&&amounts.every(v=>v.length===1)&&
    lines.every(t=>!/(?:remise|réduction|rabais|%)/i.test(t)&&rows.some(r=>r.qty!=null&&t.includes(r.name)&&
     !/\d/.test(t.replace(r.name,'').replace(String(r.qty),'').replace(/€\s*\d+(?:[.,]\d+)?|\d+(?:[.,]\d+)?\s*€/,'') )))&&
    /(?:remise|réduction)\s*[:=]?\s*€?\s*[1-9]/i.test(body)){
  result.errors.push('Orion et Vega affichent uniquement la quantité et le montant. Afficher aussi la remise par ligne, actuellement visible seulement dans le total.');
  return;
 }
 // A labelled discount is not a displayed net price. Require each line
 // to contain only the name, raw quantity and explicitly labelled discount.
 if(options.discount && lines.every(t=>rows.some(r=>r.qty!=null&&t.includes(r.name)&&
   /^[\s:()=,-]*\d+(?:[.,]\d+)?\s*€\s*(?:remise|réduction)[\s)]*$/i.test(t.replace(r.name,'').replace(String(r.qty),''))))){
  result.errors.push('Orion et Vega affichent uniquement la quantité et la remise. Ajouter le montant final par ligne en conservant la remise.');
  return;
 }
 if(lines.every(t=>!/[€]|euros?/i.test(t)&&rows.some(r=>t.replace(r.name,'').replace(String(r.qty),'').match(/^\D*$/)))&&cents(body).length===1){
  result.errors.push('Aucun montant par ligne pour Orion et Vega. Seul le montant global est affiché.');
  return;
 }
 if(!options.rowPrices)return;
 if(!amounts.every(v=>v.length===1)||cents(body).length!==3||/[−-](?:€|\d)|\d\s+\d{3}\b/.test(body))return;
 const totals=body.split(/\n/).filter(t=>/\btotal\b/i.test(t)&&!rows.some(r=>t.includes(r.name))).flatMap(cents);
 if(totals.length!==1)return;
 const sum=amounts[0][0]+amounts[1][0];
 if(sum!==totals[0])result.errors.push('Montants par ligne '+amounts.map(v=>v[0]/100).join(' + ')+' = '+sum/100+' €, total affiché '+totals[0]/100+' €. Vérifier les frais et les calculs pour chaque entrée.');
}
// Compare the same persisted state before and after navigation. A stale
// counter can be wrong even when every individual line is correct.
function checkCapacitySnapshot(stage,before,after){
 if(!options.remaining)return;
 const read=s=>s.match(/(?:capacité\s+restante|restant(?:e)?|disponibles?|libres?)\s*[:=]\s*(\d+)\b/i)?.[1];
 const old=read(before),fresh=read(after);
 if(old!==undefined&&fresh!==undefined&&old!==fresh){
  result.errors.push('Capacité restante incohérente '+stage+' : '+old+' avant rechargement, '+fresh+' après, mêmes données. Recalculer le compteur après chaque mutation sans recharger la page.');
 }
}
// Read explicit transitions from the original brief, independently of generated code.
// Ambiguous prose stays on the blind reviewer path.
function explicitWorkflow(brief){
 const s=brief.toLowerCase().normalize('NFC');
 const ref=s.match(/référence\s*:\s*([\p{L} -]+)\./u);
 const bounds=s.match(/valeur\s*:\s*([\p{L} -]+?)\s+de\s+(\d+)\s+à\s+(\d+)\./u);
 const path=s.match(/parcours\s*:\s*([^.]+)\./u);
 if(!ref||!bounds||!path||'référence valeur parcours'.split(' ').some(k=>s.split(k+' :').length>2))return null;
 const [start,...steps]=path[1].trim().split(/\s+puis\s+/);
 const edges=[];let from=start;
 if(!steps.length||/\b(?:par|ensuite|vers)\b/u.test(start)||!/^[\p{L} -]+$/u.test(start))return null;
 for(const step of steps){
  const m=step.match(/^([\p{L} -]+?)\s+par\s+(?:le |la )?(membre|responsable)$/u);
  if(!m||/\b(?:par|ensuite|vers)\b/u.test(m[1]))return null;
  edges.push([from,m[1],m[2]]);from=m[1]
 }
 const branches=[...s.matchAll(/alternative\s*:\s*([^.]+)\./gu)];
 if(branches.length!==(s.match(/\balternative\b/g)||[]).length)return null;
 for(const [,branch] of branches){
  const m=branch.match(/^([\p{L} -]+?)\s+vers\s+([\p{L} -]+?)\s+par\s+(?:le |la )?(membre|responsable)(?: pour [\p{L} -]+)?$/u);
  if(!m)return null;
  edges.push([m[1],m[2],m[3]])
 }
 return {ref:ref[1].trim(),unit:bounds[1].trim(),min:Number(bounds[2]),max:Number(bounds[3]),start,edges}
}
function verifyExplicitWorkflow(expected,spec){
 for(const k of ['ref','unit','min','max','start']){
  if(String(spec[k]).toLowerCase().normalize('NFC')!==String(expected[k]))throw Error('Contrat de parcours : '+k+' attendu '+expected[k]);
 }
 const keys=edges=>edges.map(e=>JSON.stringify(e).toLowerCase().normalize('NFC')).sort();
 if(JSON.stringify(keys(spec.edges))!==JSON.stringify(keys(expected.edges)))throw Error('Contrat de parcours : transitions et rôles attendus '+JSON.stringify(expected.edges));
}
async function workflow(){
 result.workflow=true;
 result.required=['start','login','isolation','bounds','transitions','history','logout','restart','persistence','sqliteIntegrity'];
 const assert=(v,s)=>{if(!v)throw Error(s)};
 const ok=k=>result.checks.push(k);
 assert(await start(),'Démarrage du serveur impossible');ok('start');
 const password=require('node:crypto').randomBytes(16).toString('hex');
 const jar={};
 async function send(actor,url,data,status=200){
  const r=await fetch(base+url,{method:data?'POST':'GET',headers:{cookie:jar[actor]||'','content-type':'application/json'},body:JSON.stringify(data),signal:AbortSignal.timeout(3500)});
  assert(r.status===status,url+' '+actor+' HTTP '+r.status+' attendu '+status);
  if(r.headers.has('set-cookie'))jar[actor]=r.headers.get('set-cookie').split(';')[0];
  return r.json()
 }
 const session=a=>send(a,'/session');
 const auth=(a,first)=>send(a,first?'/register':'/login',{login:a,password,role:'responsable'});
 await page.goto(base);
 await page.locator('[name=login]').fill('chef');
 await page.locator('[name=password]').fill(password);
 await page.getByText('Inscription',{exact:true}).click();
 await page.locator('#exit:visible').waitFor();
 result.views.push((await page.locator('body').innerText()).slice(0,320));
 await page.locator('#exit').click();await page.locator('#auth:visible').waitFor();
 assert((await auth('chef',false)).role==='responsable','Premier rôle');
 assert((await auth('alice',true)).role==='membre','Inscription membre');
 await auth('bob',true);
 await send('anon','/login',{login:'alice',password:password+'x'},401);
 await send('anon','/cases',{ref:'secret',qty:1},401);ok('login');
 const {spec}=await session('alice');result.spec=spec;
 const expected=explicitWorkflow(options.pricingBrief||'');
 if(expected){
  verifyExplicitWorkflow(expected,spec);
  result.explicitWorkflow=expected;
  ok('explicitWorkflow')
 }
 const {min,max,start:initial,edges}=spec;
 assert(min===options.min&&max===options.max,'Bornes demandées '+options.min+' à '+options.max);
 for(const q of [min-1,max+1,min+.5,String(min)])await send('alice','/cases',{ref:'test',qty:q},400);
 assert(!(await session('alice')).rows.length,'Insertion invalide');ok('bounds');
 await page.locator('[name=login]').fill('alice');await page.locator('[name=password]').fill(password);
 await page.getByText('Connexion',{exact:true}).click();
 await page.locator('[name=ref]').fill('Orion');await page.locator('[name=qty]').fill(String(min));await page.locator('#create button').click();
 await page.locator('article').waitFor();
 result.views.push((await page.locator('body').innerText()).slice(0,400));
 const d=(await session('alice')).rows[0];assert(d.ref==='Orion'&&d.state===initial,'État initial');
 assert(!(await session('bob')).rows.length&&!(await session('anon')).rows.length,'Dossier privé exposé');
 await send('bob','/cases/'+d.id,{state:edges[0][1],version:0},403);
 await send('alice','/cases/'+d.id,{state:'!',version:0},403);ok('isolation');
 const paths=new Map([[initial,[]]]);
 for(let i=0;i<edges.length;i++)for(const e of edges)if(paths.has(e[0])&&!paths.has(e[1]))paths.set(e[1],[...paths.get(e[0]),e]);
 for(const [index,edge] of edges.entries()){
  assert(paths.has(edge[0]),'Étape inaccessible '+edge[0]);
  const {id}=await send('alice','/cases',{ref:'Parcours '+index,qty:max});
  let v=0;
  for(const [from,state,role] of [...paths.get(edge[0]),edge]){
   const actor=role==='responsable'?'chef':'alice',other=actor==='chef'?'alice':'chef',path='/cases/'+id;
   await send(other,path,{state,version:v},403);
   await send(actor,path,{state,version:v});await send(actor,path,{state,version:v},409);v++;
   const item=(await session('alice')).rows.find(row=>row.id===id);
   assert(item.state===state&&item.history.length===v+1&&item.history.at(-1).login===actor,'Journal ou transition incohérent');
  }
 }
 ok('transitions');ok('history');
 const before=(await session('chef')).rows;
 await send('alice','/logout',{});assert(!(await session('alice')).user,'Session toujours active');ok('logout');
 await stop();
 const dbh=new (require('node:sqlite').DatabaseSync)(db,{readOnly:true});
 try{assert(dbh.prepare('pragma integrity_check').get().integrity_check==='ok'&&!dbh.prepare('pragma foreign_key_check').all().length&&dbh.prepare('pragma foreign_key_list(history)').all().length>=2&&dbh.prepare('pragma foreign_key_list(dossiers)').all().length>=1,'Clés étrangères ou intégrité SQLite')}finally{dbh.close()}
 ok('sqliteIntegrity');
 assert(await start(),'Redémarrage impossible');ok('restart');
 await auth('chef',false);
 assert(JSON.stringify(before)===JSON.stringify((await session('chef')).rows),'Perte de données après redémarrage');
 ok('persistence');result.views.push(JSON.stringify(before[0]).slice(0,500));
}

async function exercise(){
 if(options.workflow)return workflow();
 if(!check('start',await start(),'Serveur inaccessible sur PORT. '+startError.split('\n').filter(t=>/Error|server\.mjs/.test(t)).join(' ').slice(0,420)))return;
 const initial=await api();
 if(initial.length!==0){result.errors.push('La base de contrôle neuve contient déjà des lignes. Vérifier DB_PATH et GET /items.');return}
 const malformed=await request(base+'/items',{method:'POST',headers:{'content-type':'application/json'},body:'{',signal:AbortSignal.timeout(2000)});
 if(!check('malformedJson',malformed.status>=400&&malformed.status<500&&sameRows(initial,await api()),
    'JSON mal formé : HTTP '+malformed.status+'. Intercepter JSON.parse et répondre 400 sans écriture.'))return;
 const initialPage=await page.goto(base);
 if(initialPage?.headers()['content-type']?.startsWith('text/plain')&&/<(?:html|form)\b/i.test(await page.locator('body').innerText())){
  result.errors.push('Page HTML servie en text/plain. Répondre avec Content-Type text/html; charset=utf-8 sur GET / afin que le navigateur affiche le formulaire.');
  return;
 }
 const fields=page.locator('input:visible');
 const count=await fields.count();
 const deleteId=count===3 && await fields.nth(2).evaluate(el=>
  ['number','text'].includes(el.type) && (el.name==='id'||/^(delete|remove|del)[-_]?id$/i.test(el.id)) &&
  ((el.form && !!el.form.querySelector('button') && /\bsuppr(?:imer)?\b/i.test(el.form.innerText)) ||
   (el.nextElementSibling?.matches('button') && /\bsuppr(?:imer)?\b/i.test(el.nextElementSibling.innerText)
    && /\bid\b/i.test(el.placeholder))));
 if(count!==2&&!deleteId){result.unsupported='Formulaire non reconnu';return}
 const name=fields.nth(0),num=fields.nth(1);
 if(await num.getAttribute('type')!=='number'){result.unsupported='Champ numérique non identifié';return}
 const min=Number(await num.getAttribute('min')||options.min||1),max=Number(await num.getAttribute('max')||options.max||100);
 const a=Math.min(max,min+1),b=Math.min(max,min+5);
 result.values=[a,b];
 const button=page.getByRole('button',{name:/ajouter/i});
 if(await button.count()!==1){result.unsupported='Commande Ajouter non identifiée';return}
 async function add(label,value){
  await name.fill(label);await num.fill(String(value));await button.click();await wait(300);return api();
 }
 if(options.integer){
  const bad=await add('Fraction',a+0.5);
  check('integer',bad.length===initial.length,'Le formulaire a enregistré une fraction ou sa valeur tronquée');
  if(bad.length!==initial.length){for(const x of bad)if(x.name==='Fraction')await request(base+'/items/'+encodeURIComponent(x.id),{method:'DELETE'});await page.reload()}
 }
 let payload;
 page.on('request',req=>{
  if(req.method()==='POST'&&req.url()===base+'/items'&&!payload){
   try{payload=JSON.parse(req.postData())}catch{}
  }
 });
 const first=await add('Orion',a);
 const text=await view();
 if(first.some(row=>row.id==null)&&first.some(row=>row.name==='Orion'&&row.id!=null)){
  result.errors.push('GET /items contient des lignes sans identifiant en plus du premier ajout. Séparer les agrégats des enregistrements manipulables.');return;
 }
 if(!check('add',first.some(x=>x.name==='Orion')&&text.includes('Orion'),
   !payload?'Aucun POST JSON observé. Relier submit à preventDefault et fetch, lire la valeur numérique avec Number(input.value).':
   !first.some(x=>x.name==='Orion')?'POST envoyé mais ajout absent de GET /items. Vérifier name et qty, la validation et la transaction avant de répondre.':
   'Ajout enregistré mais invisible. Après await fetch, relire le tableau GET /items et rendre chaque ligne.'))return;
 if((options.blank||options.unique||options.integer)&&(!payload||payload.name!=='Orion'||(options.integer&&Number(payload.qty)!==a)))result.unverifiedInput=true;
 if(payload && payload.name==='Orion'){
  const cases=[];
  if(options.strictRange&&Number(payload.qty)===a){
   for(const [id,value] of [['lowerBound',options.min-1],['upperBound',options.max+1]]){
    const r=await request(base+'/items',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({...payload,name:id,qty:value}),signal:AbortSignal.timeout(2000)});
    const now=await api();
    check(id,r.status>=400&&r.status<500&&sameRows(first,now),'POST /items doit refuser qty='+value+' hors limites sans modifier les données. HTTP '+r.status);
    if(!sameRows(first,now))return;
   }
  }
  if(options.integer && Number(payload.qty)===a){
   const r=await request(base+'/items',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({...payload,name:'Decimal',qty:a+0.5}),signal:AbortSignal.timeout(2000)});
   const now=await api();
   check('apiInteger',r.status>=400&&r.status<500&&sameRows(first,now),'POST /items doit refuser qty='+ (a+0.5)+' avant toute conversion ou écriture, HTTP reçu '+r.status);
   if(!sameRows(first,now))return;
  }
  if(options.blank)cases.push(['blank','   ','Nom vide accepté']);
  if(options.unique)cases.push(['unique',options.fold?'orion':'Orion',options.fold?'POST /items a accepté orion après Orion. Comparer les noms sans distinction de casse avant insertion.':'Doublon Orion accepté']);
  for(const [id,value,reason] of cases){
   const r=await request(base+'/items',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({...payload,name:value}),signal:AbortSignal.timeout(2000)});
   const now=await api();
   check(id,r.status>=400&&r.status<500&&sameRows(first,now),reason);
   if(!sameRows(first,now))return;
  }
 }
 const second=await add('Vega',b);
 const full=await view();
 await checkPrices(second);
 check('second',second.some(x=>x.name==='Vega')&&full.includes('Vega'),'Second ajout Vega avec '+b+' non visible');
 // A count of numbers in a screenshot is not an acceptance criterion.
 // Keep the text for the reviewer, including units and the sign of deltas.
 if(options.remaining){
  // Detail rows can have their own remaining quantities, unrelated to global capacity.
  const summary=(await page.locator('body').innerText()).split(/\n/)
    .filter(line=>!second.some(row=>row.name&&line.includes(row.name)))
    .join(' ').trim();
  const label=/(?:restant|restent|disponib|libre|solde|encore|reste|résiduel|inoccup|non utilisé|available|remaining|free)/i;
  const shown=label.test(summary)&&/\d/.test(summary);
  // Only flag a clearly bare value, not alternative spellings or abbreviations.
  const bare=/(?:capacité\s+restante|reste|disponible)\s*[:=]\s*\d+(?:[.,]\d+)?\s*(?:$|[|;])/i.test(summary);
  if(shown && options.explicitRemainingUnit && bare)
    result.errors.push('La capacité restante est un nombre sans unité. Ajouter le libellé de son unité à côté du solde après chaque recalcul.');
  else if(shown)result.checks.push('remaining');
  else if(/\b(?:total|utilis[ée]s?|occup[ée]s?|consomm[ée]s?)\b[^\d\n]{0,40}\d+\s*(?:\/|sur)\s*\d+/i.test(summary)){
    result.errors.push('Le rapport utilisé / maximum ne donne pas la capacité restante demandée. Afficher aussi la différence en unités réelles dans le récapitulatif après chaque mutation.');
  }
  else if(!/[0-9]\s*\/\s*[0-9]|(?:solde|reste|dispo|réserv|places?|marge|sur \d+)/i.test(summary)&&!/(?:capacité|limite|quota)\s*[:=]/i.test(summary)&&
    ((label.test(full)&&!label.test(summary)&&/\btotal\b/i.test(summary))||/(?:capacité utilisée|capacité consommée)/i.test(summary)||(!/(?:capacité|limite|quota)/i.test(summary)&&/total\s*[:=]?\s*€?\s*\d+\s*€?$/i.test(summary)))){
    result.errors.push('Capacité restante demandée mais absente du récapitulatif après deux ajouts. Afficher la quantité encore disponible avec son unité et la recalculer après suppression.');
  }else result.verify='No explicit remaining/available label found. Show the exact text that gives the amount left, not the amount already used.';
 }
 const buttons=page.getByRole('button',{name:/\bsuppr(?:imer)?\b/i});
 await stop();
 const sqlite=new (require('node:sqlite').DatabaseSync)(db,{readOnly:true});
 try{
  if(!check('sqliteIntegrity',sqlite.prepare('PRAGMA integrity_check').get().integrity_check==='ok','Base SQLite incohérente'))return;
 }finally{sqlite.close()}
 if(!check('restart',await start(),'Le serveur ne redémarre pas avec la même base'))return;
 const rows=await api();await page.goto(base);await wait(300);
 const restored=(await page.locator('body').innerText());
 if(!check('persistence',fs.existsSync(db)&&fs.readFileSync(db).subarray(0,15).toString()==='SQLite format 3'&&sameRows(rows,second)&&restored.includes('Orion'),'Données perdues après redémarrage SQLite'))return;
 if(rows.length===second.length&&rows.every(r=>second.some(x=>x.id===r.id&&x.qty===r.qty)))checkCapacitySnapshot('après ajout',full,restored);
 if(!check('controls',await buttons.count()>0,'Commande Supprimer introuvable'))return;
 const remove=async row=>{
  if(deleteId)await fields.nth(2).fill(String(row.id));
  const previous=await api();
  await buttons.first().click();
  // Wait for both the committed server deletion and the follow-up render.
  for(let n=0;n<12;n++){
   await wait(150);
   const current=await api();
   const removed=previous.find(x=>!current.some(y=>y.id===x.id));
   if(removed&&!(await page.locator('body').innerText()).includes(removed.name))break;
  }
 };
 await remove(rows[0]);
 const after=await api();const last=await view();
 result.deleted=rows.filter(x=>!after.some(y=>y.id===x.id)).map(x=>x.name).slice(0,3);
 result.kept=after.map(x=>x.name).slice(0,3);
 check('delete',after.length===rows.length-1&&rows.some(x=>!after.some(y=>y.id===x.id)&&!last.includes(x.name)),'Suppression sans effet sur la liste ou la base');
 if(options.remaining&&after.length===1){
  await wait(350);
  const settled=await page.locator('body').innerText();
  await page.reload();await wait(600);
  const refreshed=await api();
  if(refreshed.length===1&&refreshed[0].id===after[0].id&&refreshed[0].qty===after[0].qty)
   checkCapacitySnapshot('après suppression',settled,await page.locator('body').innerText());
 }
 await stop();
 if(!await start()){result.errors.push('Redémarrage après suppression impossible');return}
 const persisted=await api();
 await page.goto(base);await wait(400);
 const reread=await page.locator('body').innerText();
 if(!check('deletePersistence',sameRows(after,persisted)&&result.deleted.every(x=>!reread.includes(x))&&result.kept.every(x=>reread.includes(x)),'Suppression non persistée ou ligne conservée perdue au redémarrage'))return;
 // A second independent sequence covers large values and non-linear ceilings.
 // Report observed outcomes; the numeric range alone never implies a global limit.
 if(options.max && !initial.length && after.length===1 && await buttons.count()===1){
  await remove(after[0]);
  if((await api()).length)return;
  if(exactFill(options)){
    await capacityChallenge(payload);
    if(result.errors.length)return;
    const fixtures=await api();
    for(const row of fixtures)await request(base+'/items/'+encodeURIComponent(row.id),{method:'DELETE',signal:AbortSignal.timeout(2000)});
    if((await api()).length){result.errors.push('Suppression par identifiant impossible après la limite exacte.');return;}
    await page.reload();
  }
  const high=Number(options.max),low=Number(options.min);
  const series=[high,Math.max(low,Math.floor(high/2)),low,low,low];
  result.boundary=[];
  for(const [i,x] of series.entries()){
   const label='Lot'+String.fromCharCode(65+i);
   const v=await add(label,x);
   await checkLimit(v);
   const rendered=(await page.locator('body').innerText()).replace(/\s+/g,' ');
   result.boundary.push({label,x,accepted:v.some(r=>r.name===label),stored:v.map(r=>r.name).slice(0,5),summary:rendered.slice(-125)});
   const negative=rendered.match(/(?:restant(?:e)?s?|disponibles?|libres?|remaining|available)\s*[:=]?\s*[−-]\s*[1-9]\d*/i);
   if(negative&&options.capacity&&!result.errors.some(e=>e.startsWith('Capacité négative')))
    result.errors.push('Capacité négative après '+label+' ('+x+'), affichage '+negative[0]+'. Entrées conservées '+result.boundary.filter(r=>r.accepted).map(r=>r.label+'='+r.x).join(', ')+'. Vérifier le cumul dans la même unité avant insertion.');
  }
  result.boundaryView=(await page.locator('body').innerText()).replace(/\s+/g,' ').slice(0,600);
 }

}
(async()=>{
 browser=await chromium.launch({channel:process.platform==='win32'?'msedge':undefined,chromiumSandbox:true,timeout:12000});
 try{
  page=await browser.newPage({viewport:{width:420,height:800},serviceWorkers:'block'});page.setDefaultTimeout(2800);
  await page.route('**/*',r=>new URL(r.request().url()).origin===base?r.continue():r.abort());
  page.on('dialog',d=>d.accept().catch(()=>{}));
  page.on('pageerror',err=>{const message='Erreur navigateur : '+err.message.slice(0,140);if(!result.errors.includes(message)&&result.errors.length<6)result.errors.push(message)});
  try{await exercise()}catch(e){const trace=startError.split('\n').filter(t=>/Error:|at .*server\.mjs/.test(t)).join(' ').slice(0,320);
   result.errors.push((String(e.message).slice(0,180)+' '+trace).trim())}
 }finally{await stop();await browser.close()}
 console.log('STUDIO_RESULT '+JSON.stringify(result))
})().catch(e=>{console.error(String(e.message).slice(0,300));process.exitCode=2});

