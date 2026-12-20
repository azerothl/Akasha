// Run against an approved project and its original plan. Never edit the user's files.
import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync, mkdtempSync, writeFileSync, copyFileSync, appendFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
const [project, plan] = process.argv.slice(2);
assert(project && plan,'Usage: node scripts/test-studio-delivery.mjs PROJECT PLAN.json');
const runner=fileURLToPath(new URL('./audit-studio-delivery.mjs',import.meta.url));
function replay(t) {
  const dir=mkdtempSync(join(tmpdir(),'studio-replay-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true}));
  for(const name of ['server.mjs','smoke.test.mjs','package.json','.akasha-studio.json','.akasha-studio-tickets.json'])
    copyFileSync(join(project,name),join(dir,name));
  writeFileSync(join(dir,'private.sqlite'),'test');
  const spec=JSON.parse(readFileSync(plan,'utf8').replace(/^\uFEFF/,''));
  return {dir,spec,run(){
    const file=join(dir,'plan.json');
    writeFileSync(file,JSON.stringify(spec));
    const r=spawnSync(process.execPath,[runner,dir,file,join(dir,'delivery')],{encoding:'utf8',windowsHide:true,timeout:90000});
    assert.ifError(r.error);
    assert([0,1].includes(r.status),r.stderr);
    const report=JSON.parse(r.stdout);
    assert.equal(report.passed,r.status===0);
    const out=join(dir,'delivery');
    assert.equal(existsSync(out),report.passed);
    if(report.passed){
      assert.deepEqual(readdirSync(out).sort(),['Lancer.cmd','README.md','acceptance.json','package.json','server.mjs','smoke.test.mjs','start.mjs','verification.json']);
      for(const name of ['server.mjs','smoke.test.mjs','package.json'])
        assert.deepEqual(readFileSync(join(out,name)),readFileSync(join(dir,name)));
      assert.equal(JSON.parse(readFileSync(join(out,'verification.json'))).revision,report.revision);
    }
    return report;
  }};
}
test('version approuvée et résultats attendus',t=>{
  const {run,spec}=replay(t);
  const r=run();
  assert.equal(r.passed,true,JSON.stringify(r.errors));
  assert.deepEqual(r.checks,spec.steps.map(s=>s.id));
});
test('modification des sources après revue',t=>{
  const {run,dir}=replay(t);
  appendFileSync(join(dir,'server.mjs'),'\n// drift\n');
  const r=run();
  assert.equal(r.passed,false);
  assert.match(r.errors.join(' '),/Preuve Kanban/);
});
test('résultat métier contradictoire malgré une approbation',t=>{
  const {run,spec}=replay(t);
  spec.steps.find(s=>s.expect).expect.push('(?!)');
  const r=run();
  assert.equal(r.review,true);
  assert.equal(r.passed,false);
  assert.match(r.errors.join(' '),/Affichage inattendu/);
});
test('plan incomplet',t=>{
  const {run,spec}=replay(t);
  spec.steps=spec.steps.filter(s=>!s.restart);
  const r=run();
  assert.equal(r.passed,false);
  assert.match(r.errors.join(' '),/Parcours incomplet/);
});
