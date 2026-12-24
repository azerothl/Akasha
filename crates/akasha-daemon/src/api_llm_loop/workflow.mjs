import {createServer} from 'node:http';
import {DatabaseSync} from 'node:sqlite';
import {randomBytes,scryptSync,timingSafeEqual} from 'node:crypto';
const spec=null/*SPEC*/;
const port=Number(process.env.PORT||3000),db=new DatabaseSync(process.env.DB_PATH||'./data.sqlite');
db.exec(`PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS accounts(id INTEGER PRIMARY KEY, login TEXT NOT NULL UNIQUE, salt TEXT NOT NULL, digest BLOB NOT NULL, role TEXT NOT NULL CHECK(role IN ('responsable','membre')));
CREATE TABLE IF NOT EXISTS dossiers(id INTEGER PRIMARY KEY,owner INTEGER NOT NULL REFERENCES accounts(id),ref TEXT NOT NULL,qty INTEGER NOT NULL,state TEXT NOT NULL,version INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS history(id INTEGER PRIMARY KEY,dossier INTEGER NOT NULL REFERENCES dossiers(id),actor INTEGER NOT NULL REFERENCES accounts(id),state TEXT NOT NULL,created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);`);
const sql=s=>db.prepare(s),tokens=new Map(),rand=()=>randomBytes(32).toString('hex');
function atomic(fn){
 db.exec('BEGIN IMMEDIATE');
 try{const x=fn();db.exec('COMMIT');return x}catch(e){db.exec('ROLLBACK');throw e}
}
const deny=(status=400)=>{throw Object.assign(Error(),{status})};
const actions=(u,d)=>spec.edges.filter(([a,b,r])=>a===d.state&&r===u.role&&(r==='responsable'||d.owner===u.id)).map(e=>e[1]);
const html=`<!doctype html><html lang="fr"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Dossiers</title>
<style>body{margin:5vh auto;max-width:780px;padding:16px;background:#eef3f6;color:#17364b;font:17px system-ui}article,form{padding:18px;border-radius:14px;background:white;margin:15px 0;box-shadow:0 4px 16px #17364b12;overflow-wrap:anywhere}input,button{box-sizing:border-box;font:inherit;border:1px solid #879aa9;border-radius:7px;padding:10px;max-width:100%;margin:6px 6px 6px 0}label{display:block}button{background:#116457;color:white;cursor:pointer}output{color:#982f2f}small{display:block;margin:8px 0}h2{font-size:20px}</style>
<h1></h1><p id="who"></p><form id="auth"><label>Identifiant <input name="login" required autocomplete="username"></label><label>Mot de passe <input name="password" type="password" minlength="12" maxlength="128" required autocomplete="current-password"></label><small>12 caractères minimum. Le premier compte local devient responsable.</small><button>Connexion</button><button value="register">Inscription</button></form>
<button id="exit" hidden>Déconnexion</button>
<form id="create" hidden><label><span id="label"></span> <input name="ref" maxlength="120" required></label><label><span id="unit"></span> <input name="qty" type="number" step="1" required></label><button>Créer</button></form>
<output role="alert"></output><main></main>
<script>
const el=s=>document.querySelector(s),auth=el('#auth'),form=el('#create'),exit=el('#exit'),main=el('main');
function text(parent,tag,value){const child=document.createElement(tag);child.textContent=value;parent.append(child);return child}
async function api(path,data){
 const r=await fetch(path,data?{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(data)}:{});
 const x=await r.json();if(!r.ok)throw Error(x.error);return x
}
let generation=0;
async function refresh(){
 const ticket=++generation;
 const {user,spec,rows}=await api('/session');
 if(ticket!==generation)return;
 document.title=el('h1').textContent=spec.title;
 auth.hidden=!!user;exit.hidden=!user;form.hidden=user?.role!=='membre';
 el('#who').textContent=user?user.login+' · '+user.role:'';
 el('#label').textContent=spec.ref;
 el('#unit').textContent=spec.unit+' ('+spec.min+' à '+spec.max+')';
 form.qty.min=spec.min;form.qty.max=spec.max;main.replaceChildren();
 for(const d of rows){
  const card=text(main,'article','');
  text(card,'h2',d.ref+' · '+d.state);
  text(card,'p',d.login+' · '+d.qty+' '+spec.unit);
  for(const a of d.actions)text(card,'button',a).onclick=()=>act('/cases/'+d.id,{state:a,version:d.version});
  text(card,'strong','Historique');
  for(const h of d.history)text(card,'small',h.created+' UTC · '+h.login+' · '+h.state)
 }
}
async function act(path,data){
 el('output').textContent='';
 try{await api(path,data);auth.reset();form.reset()}catch(e){el('output').textContent=e.message}
 await refresh()
}
auth.onsubmit=e=>{e.preventDefault();act(e.submitter?.value?'/register':'/login',Object.fromEntries(new FormData(auth)))};
form.onsubmit=e=>{e.preventDefault();act('/cases',{ref:form.ref.value,qty:form.qty.valueAsNumber})};
exit.onclick=()=>act('/logout',{});
refresh();
</script></html>`;
createServer(async(req,res)=>{
 res.setHeader('Cache-Control','no-store');res.setHeader('X-Frame-Options','DENY');
 function send(status,x){res.writeHead(status,{'Content-Type':'application/json; charset=utf-8'});res.end(JSON.stringify(x))}
 try{
  const path=req.url,host=req.headers.host;
  if(!['127.0.0.1:'+port,'localhost:'+port].includes(host)||req.headers.origin&&req.headers.origin!=='http://'+host)deny(403);
  const sid='sid'+port+'=';
  const token=req.headers.cookie?.split(';').map(v=>v.trim()).find(v=>v.startsWith(sid))?.slice(sid.length);
  const now=Date.now();for(const [key,item] of tokens)if(item.until<=now)tokens.delete(key);
  const u=tokens.get(token)?.user;
  if(req.method==='GET'){
   if(path==='/'){res.writeHead(200,{'Content-Type':'text/html; charset=utf-8'});return res.end(html)}
   // Public catalog is empty. Private records never use this legacy endpoint.
   if(path==='/items')return send(200,[]);
   if(path==='/session'){
    const rows=u?sql('SELECT d.*,a.login FROM dossiers d JOIN accounts a ON a.id=d.owner WHERE d.owner=? OR ? ORDER BY d.id DESC').all(u.id,Number(u.role==='responsable')):[];
    for(const d of rows){
     d.actions=actions(u,d);
     d.history=sql('SELECT h.state,h.created,a.login FROM history h JOIN accounts a ON a.id=h.actor WHERE dossier=? ORDER BY h.id').all(d.id);
    }
    return send(200,{spec,user:u||null,rows})
   }
   deny(404)
  }
  if(req.method!=='POST'||req.headers['content-type']?.split(';')[0]!=='application/json')deny(415);
  req.setEncoding('utf8');let body='';for await(const s of req){body+=s;if(body.length>4096)deny(413)}
  let x;try{x=JSON.parse(body)}catch{deny()}
  if(!x||typeof x!=='object')deny();
  const cookie=(v,ttl)=>res.setHeader('Set-Cookie',sid+v+'; HttpOnly; SameSite=Strict; Path=/; Max-Age='+ttl);
  if(path==='/logout'){tokens.delete(token);cookie('',0);return send(200,{ok:true})}
  if(path==='/register'||path==='/login'){
   if(typeof x.login!=='string'||typeof x.password!=='string'||x.password.length<12||x.password.length>128)deny();
   const login=x.login.trim().normalize('NFC').toLowerCase();
   if(!/^[\p{L}\p{N}_.-]{2,48}$/u.test(login))deny();
   if(path==='/register'){
    const salt=rand(),digest=scryptSync(x.password,salt,64);
    atomic(()=>{
     if(sql('SELECT id FROM accounts WHERE login=?').get(login))deny(409);
     const role=sql('SELECT id FROM accounts LIMIT 1').get()?'membre':'responsable';
     sql('INSERT INTO accounts(login,salt,digest,role) VALUES(?,?,?,?)').run(login,salt,digest,role)
    })
   }
   const a=sql('SELECT * FROM accounts WHERE login=?').get(login);
   const hash=scryptSync(x.password,a?.salt||rand(),64);
   if(!a||!timingSafeEqual(hash,a.digest))deny(401);
   tokens.delete(token);const key=rand(),user={id:a.id,login,role:a.role};
   tokens.set(key,{user,until:Date.now()+3600000});cookie(key,3600);return send(200,user)
  }
  if(!u)deny(401);
  const id=atomic(()=>{
   let id,state;
   if(path==='/cases'){
    if(u.role!=='membre')deny(403);
    if(typeof x.ref!=='string'||!x.ref.trim()||x.ref.length>120||!Number.isSafeInteger(x.qty)||x.qty<spec.min||x.qty>spec.max)deny();
    state=spec.start;
    id=sql('INSERT INTO dossiers(owner,ref,qty,state) VALUES(?,?,?,?)').run(u.id,x.ref.trim(),x.qty,state).lastInsertRowid
   }else{
    if(!/^\/cases\/\d+$/.test(path))deny(404);
    id=Number(path.slice(7));state=x.state;
    const d=sql('SELECT * FROM dossiers WHERE id=?').get(id);
    if(!d||u.role!=='responsable'&&d.owner!==u.id)deny(403);
    if(d.version!==x.version)deny(409);
    if(!actions(u,d).includes(state))deny(403);
    sql('UPDATE dossiers SET state=?,version=version+1 WHERE id=?').run(state,id)
   }
   sql('INSERT INTO history(dossier,actor,state) VALUES(?,?,?)').run(id,u.id,state);
   return id
  });
  return send(200,{id})
 }catch(e){const status=e.status||500;send(status,{error:({400:'Saisie invalide',401:'Identifiants ou session invalides',403:'Action interdite',409:'Conflit, vérifiez les données'})[status]||'Opération impossible'})}
}).listen(port,'127.0.0.1');
