// Usage: node scripts/audit-studio-workflow.mjs project plan.json [screenshot.png]
// Run only copies of local test projects, under Node permissions.
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,readFileSync,copyFileSync,rmSync} from 'node:fs';
import {randomBytes} from 'node:crypto';
import {join,resolve} from 'node:path';
import {tmpdir,homedir} from 'node:os';
import {createServer} from 'node:net';
import {setTimeout as wait} from 'node:timers/promises';
import {DatabaseSync} from 'node:sqlite';
import {createRequire} from 'node:module';
import assert from 'node:assert/strict';
const {chromium}=createRequire(import.meta.url)(join(homedir(),'akasha/tools/studio-browser/1.59.1/playwright-core'));
const [root,plan,png]=process.argv.slice(2);
const {ref,unit,min,max,start,edges}=JSON.parse(readFileSync(plan,'utf8'));
const dir=mkdtempSync(join(tmpdir(),'studio-flow-')),file=join(dir,'verify.sqlite');
const secret=randomBytes(20).toString('hex'),checks=[];
let child,browser,base;
async function boot(){
 const s=createServer().listen(0,'127.0.0.1');await once(s,'listening');const port=s.address().port;await new Promise(r=>s.close(r));
 base='http://127.0.0.1:'+port;
 child=spawn(process.execPath,['--permission','--allow-fs-read='+dir,'--allow-fs-write='+dir,'server.mjs'],{windowsHide:true,cwd:dir,env:{SystemRoot:process.env.SystemRoot,PORT:String(port),DB_PATH:file},stdio:'ignore'});
 for(let i=0;i<60;i++){try{if((await fetch(base,{signal:AbortSignal.timeout(600)})).ok)return}catch{}await wait(80)}
 throw Error('Serveur inaccessible')
}
async function stop(){if(child?.exitCode===null){const done=once(child,'exit');child.kill();await done}}
try{
 copyFileSync(resolve(root,'server.mjs'),join(dir,'server.mjs'));await boot();
 browser=await chromium.launch({channel:process.platform==='win32'?'msedge':undefined,chromiumSandbox:true});
 async function enter(login,register){
  const p=await browser.newPage({viewport:{width:390,height:850},serviceWorkers:'block'});p.setDefaultTimeout(4500);
  await p.route('**/*',r=>new URL(r.request().url()).origin===base?r.continue():r.abort());
  await p.goto(base);await p.locator('[name=login]').fill(login);await p.locator('[name=password]').fill(secret);
  await p.getByRole('button',{name:register?'Inscription':'Connexion'}).click();await p.locator('#exit:visible').waitFor();
  return p
 }
 const admin=await enter('adminlocal',true),alice=await enter('usager',true),bob=await enter('tiers',true);
 const session=async p=>(await p.request.get(base+'/session')).json();
 const post=async(p,path,data,status)=>{const r=await p.request.post(base+path,{data});assert.equal(r.status(),status,path+' statut '+r.status());return r};
 const spec=(await session(alice)).spec;
 for(const [key,val] of Object.entries({ref,unit,min,max,start}))assert.equal(String(spec[key]).toLowerCase(),String(val).toLowerCase(),key+' '+spec[key]);
 assert.deepEqual(spec.edges.map(e=>e.join('|')).sort(),edges.map(e=>e.join('|')).sort());checks.push('contrat');
 assert.equal((await session(admin)).user.role,'responsable');assert.equal((await session(bob)).user.role,'membre');
 await post(bob,'/register',{login:'USAGER',password:secret},409);
 await post(bob,'/login',{login:'usager',password:secret+'x'},401);
 await post(admin,'/cases',{ref:'A',qty:min},403);
 for(const qty of [min-1,max+1,String(min),min+0.5])await post(alice,'/cases',{ref:'Z',qty},400);
 await post(alice,'/cases',{ref:'  ',qty:min},400);
 assert.deepEqual((await session(alice)).rows,[]);checks.push('comptes et bornes');
 async function create(name,n){
  await alice.locator('[name=ref]').fill(name);await alice.locator('[name=qty]').fill(String(n));await alice.locator('#create button').click();
  await alice.getByRole('heading',{name:name+' · '+start}).waitFor();return (await session(alice)).rows.find(r=>r.ref===name)
 }
 const a=await create('Horizon',min),b=await create('Rivage',max);
 assert.equal(a.qty,min);assert.equal(b.qty,max);
 assert.deepEqual((await session(bob)).rows,[]);assert.equal((await session(admin)).rows.length,2);
 await post(bob,'/cases/'+a.id,{state:edges[0][1],version:0},403);
 await post(alice,'/cases/'+a.id,{state:edges.at(-2)[1],version:0},403);
 assert.equal((await session(alice)).rows.find(r=>r.id===a.id).history.length,1);checks.push('confidentialité et saut interdit');
 async function move(d,[from,to,role]){
  const p=role==='membre'?alice:admin,other=p===alice?admin:alice;
  const before=(await session(p)).rows.find(r=>r.id===d.id);assert.equal(before.state,from);
  const data={state:to,version:before.version};await post(other,'/cases/'+d.id,data,403);
  await p.reload();const card=p.locator('article').filter({hasText:d.ref});await card.getByRole('button',{name:to,exact:true}).click();
  await card.getByRole('heading',{name:d.ref+' · '+to}).waitFor();
  await post(p,'/cases/'+d.id,data,409);
  const after=(await session(p)).rows.find(r=>r.id===d.id);assert.equal(after.history.length,before.history.length+1);
  assert.equal(after.history.at(-1).login,p===alice?'usager':'adminlocal');checks.push(from+' → '+to)
 }
 for(const edge of edges.slice(0,-1))await move(a,edge);
 const alt=edges.at(-1);
 for(const edge of edges.slice(0,-1)){if(edge[0]===alt[0])break;await move(b,edge)}
 await move(b,alt);
 if(alt[1]===start)await move(b,edges[0]);
 await admin.reload();await admin.locator('article').first().waitFor();
 assert(await admin.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'Débordement sur mobile');
 if(png)await admin.screenshot({path:png,fullPage:true});
 const rows=(await session(admin)).rows;
 const sid=(await alice.context().cookies()).find(c=>c.name==='sid'+new URL(base).port||c.name==='sid');assert(sid.httpOnly&&sid.sameSite==='Strict');
 await alice.locator('#exit').click();await alice.locator('#auth:visible').waitFor();
 await alice.context().addCookies([sid]);await post(alice,'/cases',{ref:'Z',qty:min},401);
 assert.equal((await session(alice)).user,null);checks.push('révocation');
 await stop();
 const db=new DatabaseSync(file,{readOnly:true});
 try{
  assert.deepEqual(db.prepare('pragma foreign_key_check').all(),[]);assert.equal(db.prepare('pragma integrity_check').get().integrity_check,'ok');
  assert.equal(db.prepare('select count(*) n from history h join accounts a on h.actor=a.id join dossiers d on h.dossier=d.id').get().n,rows.reduce((n,r)=>n+r.history.length,0));
  const accounts=db.prepare('select * from accounts').all();assert.equal(accounts.length,3);assert.equal(new Set(accounts.map(r=>r.salt)).size,3);
  assert(!readFileSync(file).includes(Buffer.from(secret)));checks.push('SQLite et journal')
 }finally{db.close()}
 await boot();assert.equal((await session(admin)).user,null);
 const fresh=await enter('adminlocal',false);assert.deepEqual((await session(fresh)).rows,rows);checks.push('persistance');
 console.log(JSON.stringify({passed:true,checks}))
}finally{await browser?.close();await stop();rmSync(dir,{recursive:true,force:true})}
