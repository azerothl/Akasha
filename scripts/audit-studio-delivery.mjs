// Independent acceptance runner. Plan files live outside the generated project.
import { mkdirSync, readFileSync, mkdtempSync, writeFileSync, rmSync, lstatSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { homedir, tmpdir } from 'node:os';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { setTimeout as wait } from 'node:timers/promises';
import { createRequire } from 'node:module';
import { strict as assert } from 'node:assert';
import { DatabaseSync } from 'node:sqlite';

const [project, planPath, exportPath] = process.argv.slice(2);
assert(project && planPath, 'Usage: node scripts/audit-studio-delivery.mjs PROJECT PLAN.json [NEW_DIRECTORY]');
const root = resolve(project);
const read = name => readFileSync(join(root, name));
const json = name => JSON.parse(read(name).toString().replace(/^\uFEFF/, ''));
const hash = data => createHash('sha256').update(data).digest();
const bytes = readFileSync(planPath);
const plan = JSON.parse(bytes.toString().replace(/^\uFEFF/, ''));
const report = {plan: hash(bytes).toString('hex'), checks: [], errors: [], passed: false};
function inspect() {
  const {tickets, events} = json('.akasha-studio-tickets.json');
  const matches = tickets.filter(t => t.creation_key === 'bootstrap:node-sqlite' && (!plan.ticket || plan.ticket === t.id));
  assert.equal(matches.length, 1, 'Sélectionner un seul ticket Node/SQLite');
  const t = matches[0];
  const revision = createHash('sha256').update(JSON.stringify([
    t.project_id,t.id,t.title,t.description,t.creation_key,t.review_agent,t.acceptance_criteria
  ], (_, value) => value && typeof value === 'object' && !Array.isArray(value)
    ? Object.fromEntries(Object.keys(value).sort().map(key => [key, value[key]]))
    : value));
  const files = ['server.mjs','smoke.test.mjs','package.json'].map(name => {
    const meta = lstatSync(join(root, name));
    assert(meta.isFile() && meta.size <= 1024*1024, name);
    const data = read(name);
    revision.update(hash(data));
    return data;
  });
  const digest = revision.digest('hex');
  const proof = events.findLast(e => e.ticket_id === t.id && e.event_type === 'studio_release_check' && e.actor === 'daemon')?.payload;
  const approved = t.status === 'done' && t.review_outcome === 'approved' && proof?.passed === true &&
    proof.decision === 'approved' && proof.task === t.related_task_id && proof.revision === digest;
  return {digest, approved, source:files[0], files, ticket:t.id, brief:t.description};
}
const dir = mkdtempSync(join(tmpdir(),'studio-acceptance-'));
let child, browser, page, url;
const db = join(dir,'test.sqlite');
async function stop() {
  if(child && child.exitCode === null && !child.signalCode) {
    const exit = once(child,'exit');
    child.kill();
    await exit;
  }
}
async function start() {
  const socket = createServer().listen(0,'127.0.0.1');
  await once(socket,'listening');
  const port = socket.address().port;
  await new Promise(done=>socket.close(done));
  url='http://127.0.0.1:'+port;
  child=spawn(process.execPath,['--permission','--allow-fs-read='+dir,'--allow-fs-write='+dir,'server.mjs'],
    {cwd:dir, windowsHide:true,stdio:'ignore',env:{SystemRoot:process.env.SystemRoot,PORT:String(port),DB_PATH:db}});
  for(let i=0;i<50;i++) {
    await wait(100);
    assert(child.exitCode === null, 'Serveur arrêté');
    try { if((await fetch(url,{signal:AbortSignal.timeout(800)})).ok) return; } catch {}
  }
  throw Error('Serveur indisponible');
}
async function api(item) {
  const r=await fetch(url+'/items',{signal:AbortSignal.timeout(2500),...(item?{
    method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(item)
  }:{})});
  if(item) return r.status;
  assert(r.ok,'GET /items');
  return r.json();
}
async function check(step) {
  const before=await api();
  if(step.add) {
    const fields=page.locator('input:visible');
    await fields.nth(0).fill(step.add.name);
    await fields.nth(1).fill(String(step.add.qty));
    await page.getByRole('button',{name:/ajouter/i}).click();
  } else if(step.reject) {
    const status=await api(step.reject);
    assert(status>=400 && status<500,'Rejet attendu, HTTP '+status);
    assert.deepEqual(await api(),before,'Mutation après refus');
  } else if(step.remove) {
    const target=before.find(r=>r.name===step.remove);
    assert(target,'Ligne absente');
    if(await page.locator('input:visible').count()===3) {
      await page.locator('input:visible').nth(2).fill(String(target.id));
      await page.getByRole('button',{name:/suppr/i}).click();
    } else {
      await page.getByText(step.remove,{exact:false}).first().locator('xpath=ancestor-or-self::*[.//button][1]').getByRole('button',{name:/suppr/i}).click();
    }
  } else if(step.restart) {
    await stop();
    const store=new DatabaseSync(db,{readOnly:true});
    try { assert.equal(store.prepare('pragma integrity_check').get().integrity_check,'ok'); } finally {store.close();}
    await start();
    await page.goto(url);
    assert.deepEqual(await api(),before,'Données modifiées après redémarrage');
  } else throw Error('Opération inconnue');
  if(!step.reject) {
    const expected=step.add?[...before,step.add]:step.remove?before.filter(r=>r.name!==step.remove):before;
    const records=rows=>rows.map(r=>[r.name,r.qty]).sort();
    await wait(650);
    assert.deepEqual(records(await api()),records(expected),'Contenu de la base');
    const text=await page.locator('body').innerText();
    for(const row of expected) assert(text.includes(row.name),'Nom absent '+row.name);
    if(step.remove) assert(!text.includes(step.remove),'Suppression non affichée');
    assert(step.expect?.length,'Attentes absentes');
    for(const pattern of step.expect) assert(new RegExp(pattern,'imu').test(text),'Affichage inattendu pour '+pattern+' dans '+text.slice(0,480));
  }
  report.checks.push(step.id);
}
try {
  assert([false,undefined].includes(json('.akasha-studio.json').containerized), 'Projet conteneurisé non pris en charge');
  const initial=inspect();
  Object.assign(report,{ticket:initial.ticket,revision:initial.digest,review:initial.approved});
  assert.equal(plan.brief,initial.brief,'Cahier des charges différent');
  if(Array.isArray(plan.edges)) {
    assert(plan.edges.length>=2,'Parcours incomplet');
    writeFileSync(join(dir,'server.mjs'),initial.source);
    writeFileSync(join(dir,'plan.json'),bytes);
    const runner=fileURLToPath(new URL('./audit-studio-workflow.mjs',import.meta.url));
    const result=JSON.parse(execFileSync(process.execPath,[runner,dir,join(dir,'plan.json')],{
      encoding:'utf8',windowsHide:true,timeout:60000
    }));
    assert.equal(result.passed,true);
    report.checks.push(...result.checks);
  } else {
    assert(plan.steps.every(s=>s.id)&&new Set(plan.steps.map(s=>s.id)).size===plan.steps.length,'Identifiants de tests invalides');
    const actions=plan.steps.map(s=>{
      const ops=['add','remove','reject','restart'].filter(key=>s[key]);
      assert.equal(ops.length,1,'Opération ambiguë '+s.id);
      if(!s.reject) assert(Array.isArray(s.expect)&&s.expect.length>0&&s.expect.every(e=>typeof e==='string'&&e.trim()&&!new RegExp(e,'imu').test('')),'Attente vide '+s.id);
      return ops[0];
    });
    assert(actions.filter(op=>op==='add').length>=2 && actions.includes('reject')&&actions.includes('add')&&actions.indexOf('remove')>actions.indexOf('add')&&actions.lastIndexOf('restart')>actions.indexOf('remove'),'Parcours incomplet');
    writeFileSync(join(dir,'server.mjs'),initial.source);
    const {chromium}=createRequire(import.meta.url)(join(homedir(),'akasha/tools/studio-browser/1.59.1/playwright-core'));
    await start();
    browser=await chromium.launch({channel:process.platform==='win32'?'msedge':undefined,chromiumSandbox:true});
    page=await browser.newPage({serviceWorkers:'block',viewport:{width:390,height:850}});
    page.setDefaultTimeout(4000);
    await page.route('**/*',r=>new URL(r.request().url()).origin===url?r.continue():r.abort());
    page.on('pageerror',e=>report.errors.push(e.message));
    page.on('dialog',d=>d.accept().catch(()=>{}));
    await page.goto(url);
    assert.deepEqual(await api(),[],'Base initiale non vide');
    for(const s of plan.steps) await check(s);
  }
  const final=inspect();
  assert.equal(final.digest,initial.digest,'Version modifiée pendant la recette');
  assert(final.approved && initial.approved,'Preuve Kanban absente ou périmée');
  if(exportPath && !report.errors.length) {
    // Use the immutable buffers from the start of this run. Never copy a
    // working database, other project files, or a later edit from disk.
    const dest=resolve(exportPath);
    const manifest=JSON.parse(initial.files[2].toString());
    assert.deepEqual(manifest.scripts,{build:'node --check server.mjs',start:'node server.mjs',test:'node --check server.mjs && node smoke.test.mjs'});
    assert(!Object.keys(manifest).some(key=>!['private','type','scripts','name','version'].includes(key)),'Manifeste hors contrat');
    mkdirSync(dest);
    try {
      const put=(name,data)=>writeFileSync(join(dest,name),data,{flag:'wx'});
      ['server.mjs','smoke.test.mjs','package.json'].forEach((name,i)=>put(name,initial.files[i]));
      put('acceptance.json',bytes);
      put('start.mjs',readFileSync(new URL('./studio-local-start.mjs',import.meta.url)));
      put('Lancer.cmd','@echo off\r\ncd /d "%~dp0"\r\nnode start.mjs\r\nif errorlevel 1 pause\r\n');
      put('README.md',[
        '# Application locale', '',
        'Prérequis Windows avec Node.js 22.13 ou supérieur et node:sqlite. Aucune installation npm nécessaire.',
        'Double-cliquer sur Lancer.cmd ou exécuter `node start.mjs`, puis ouvrir le lien local affiché. Arrêter avec Ctrl+C.',
        'Le port est choisi automatiquement. Pour le fixer sous PowerShell, utiliser `$env:PORT=3100` avant le démarrage.',
        'Les données sont créées dans data/application.sqlite. Arrêter le serveur avant de sauvegarder le dossier data.',
        'Les fichiers acceptance.json et verification.json décrivent la demande et les contrôles réalisés. Relire le cahier des charges avant de partager ce dossier.',
        ...(plan.edges?['Usage local uniquement. Inscrivez immédiatement le premier compte responsable. Déconnectez-vous puis inscrivez un membre pour créer les dossiers. Utilisez deux profils de navigateur pour travailler en parallèle. Sessions de 60 minutes, invalidées au redémarrage. Ne pas exposer sur le réseau.']:[]),
        'Version vérifiée '+initial.digest
      ].join('\n'));
      report.delivery=dest;
      put('verification.json',JSON.stringify({...report,delivery:undefined,passed:true},null,2));
    } catch (e) {
      throw Error('Export incomplet, ne pas utiliser ce dossier : '+e.message);
    }
  }
  report.passed=report.errors.length===0;
} catch(e) { report.errors.push(e.message); }
finally {
  await stop();
  await browser?.close();
  rmSync(dir,{recursive:true,force:true});
}
console.log(JSON.stringify(report,null,2));
process.exitCode=report.passed?0:1;
