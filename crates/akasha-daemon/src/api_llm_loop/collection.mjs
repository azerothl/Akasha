import {createServer} from 'node:http';
import {DatabaseSync} from 'node:sqlite';
// @rules
const db=new DatabaseSync(process.env.DB_PATH||'./data.sqlite');
db.exec('CREATE TABLE IF NOT EXISTS items(id INTEGER PRIMARY KEY,name TEXT NOT NULL,qty INTEGER NOT NULL)');
function compute(qty){
 const {price,used,details={}}=rules(qty);
 if(![price,used].every(Number.isFinite)||used<0||!Number.isSafeInteger(Math.round(price*100)))throw Error('Calcul invalide');
 const key=s=>s.trim().toLowerCase().replace(/\s+enti(?:ers?|ères?)$/u,'').replace(/s$/,'');
 const input=key(cfg.quantityUnit),capacity=key(cfg.unit);
 const extra=Object.fromEntries(Object.entries(details).filter(([k,v])=>{
  const label=key(k);
  if(!Number.isFinite(v)||!label||['qty','quantité','prix','montant'].includes(label))return false;
  if(label===input||label===capacity||/[\d€]|\bpar\b/iu.test(label))return false;
  return ![capacity,input].some(unit=>label.startsWith(unit+' ')||label.startsWith(unit+'s '));
 }));
 if(capacity!==input)extra[cfg.unit]=used;
 return {price:Math.round(price*100)/100,used,details:extra};
}
const list=()=>db.prepare('SELECT * FROM items ORDER BY id').all().map(row=>({...row,...compute(row.qty)}));
const page=`<!doctype html><html lang="fr"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<style>body{font:17px system-ui;background:#f3f6fa;color:#16334b;margin:6vh auto;padding:1rem;max-width:820px}form,li,footer{background:white;border-radius:12px;padding:1rem;margin:.75rem 0;display:flex;align-items:center;gap:12px;flex-wrap:wrap;box-shadow:0 3px 12px #1641620d}ul{padding:0}input,button{padding:.65rem;border-radius:7px;border:1px solid #879aa9;font:inherit;max-width:100%;box-sizing:border-box}button,footer{background:#09695e;color:white;font-weight:600;cursor:pointer}li button{margin-left:auto;background:#fff;color:#952c3b}output{color:#932030}footer{cursor:auto}</style>
<h1></h1><form><label>Nom <input required maxlength="160"></label><label><span>Quantité</span> <input type="number" step="1" required></label><button>Ajouter</button></form>
<output role="alert"></output><ul></ul><footer aria-live="polite"></footer>
<script>
const el=s=>document.querySelector(s), form=el('form'),[person,count]=form.querySelectorAll('input');
async function send(path,method='GET',body){
 const r=await fetch(path,{method,headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
 const data=await r.json();if(!r.ok)throw Error(data.error);return data
}
async function refresh(){
 const cfg=await send('/config'),rows=await send('/items');
 document.title=el('h1').textContent=cfg.title;count.min=cfg.min;count.max=cfg.max;el('span').textContent='Quantité ('+cfg.quantityUnit+')';
 const ul=el('ul');ul.replaceChildren();let total=0,used=0;
 for(const r of rows){
  const li=document.createElement('li'),del=document.createElement('button');
  li.textContent=[r.name,r.qty+' '+cfg.quantityUnit,...Object.entries(r.details).map(([k,v])=>v+' '+k),r.price+' €'].join(' · ');
  del.textContent='Supprimer';del.onclick=()=>change('/items/'+r.id,'DELETE');li.append(del);ul.append(li);
  total+=Math.round(r.price*100);used+=r.used;
 }
 el('footer').textContent='Total : '+total/100+' € · Capacité restante : '+Number((cfg.limit-used).toFixed(8))+' '+cfg.unit;
}
async function change(path,method,data){
 el('output').textContent='';
 try{await send(path,method,data);if(data)form.reset();await refresh()}catch(e){el('output').textContent=e.message}
}
form.onsubmit=e=>{e.preventDefault();change('/items','POST',{name:person.value,qty:count.valueAsNumber})};
refresh().catch(e=>el('output').textContent=e.message);
</script></html>`;
const cfg=rules(1);
if(![cfg.min,cfg.max,cfg.limit].every(Number.isFinite)||cfg.max<cfg.min||!cfg.unit||!cfg.title||!cfg.quantityUnit)throw Error('Configuration invalide');
createServer(async(req,res)=>{
 const send=(status,value)=>{res.writeHead(status,{'Content-Type':'application/json; charset=utf-8'});res.end(JSON.stringify(value))};
 const fail=(error,status=400)=>send(status,{error});
 try{
  const path=req.url;
  if(req.method==='GET'){
   if(path==='/'){res.writeHead(200,{'Content-Type':'text/html; charset=utf-8'});return res.end(page)}
   if(path==='/items')return send(200,list());
   if(path==='/config'){const {title,min,max,limit,unit,quantityUnit}=cfg;return send(200,{title,min,max,limit,unit,quantityUnit})}
  }
  if(req.method==='POST'&&path==='/items'){
   let body='';req.setEncoding('utf8');for await(const s of req){body+=s;if(body.length>8192)return fail('Requête trop longue',413)}
   let data;try{data=JSON.parse(body)}catch{return fail('JSON invalide')}
   const name=typeof data?.name==='string'?data.name.trim().normalize('NFC'):'',qty=data?.qty;
   if(!name||name.length>160||!Number.isSafeInteger(qty)||qty<cfg.min||qty>cfg.max)return fail('Nom ou quantité invalide');
   const values=compute(qty);
   db.exec('BEGIN IMMEDIATE');
   try{
    const rows=list();
    if(rows.some(r=>r.name.toLowerCase()===name.toLowerCase())){db.exec('ROLLBACK');return fail('Nom déjà utilisé',409)}
    if(rows.reduce((a,r)=>a+r.used,values.used)>cfg.limit){db.exec('ROLLBACK');return fail('Capacité dépassée',409)}
    const id=db.prepare('INSERT INTO items(name,qty) VALUES(?,?)').run(name,qty).lastInsertRowid;
    db.exec('COMMIT');return send(201,{id,name,qty,...values});
   }catch(e){db.exec('ROLLBACK');throw e}
  }
  if(req.method==='DELETE'&&/^\/items\/\d+$/.test(path)){
   if(db.prepare('DELETE FROM items WHERE id=?').run(Number(path.slice(7))).changes)return send(200,{ok:true})
  }
  return fail('Introuvable',404);
 }catch(e){console.error(e);return fail('Erreur de calcul ou de stockage',500)}
}).listen(Number(process.env.PORT||3000),'127.0.0.1');
