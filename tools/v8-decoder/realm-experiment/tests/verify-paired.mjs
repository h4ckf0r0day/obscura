// Offline only. Verify binding vs preparation from instrumented stderr order.
// Usage: node tests/verify-paired.mjs report.json [--control-only]
import {readFileSync} from 'node:fs';
import assert from 'node:assert/strict';
const [file,flag]=process.argv.slice(2);
assert(file&&(!flag||flag==='--control-only'),'Expected report.json [--control-only]');
const report=JSON.parse(readFileSync(file,'utf8'));
assert.equal(report.ok,true,report.error);
const limit=Number(process.env.OBSCURA_TEST_REALM_LIMIT ?? 8);
assert([8,12,16].includes(limit),'Unsupported document limit');
assert.equal(report.limit ?? 8,limit,'Report used a different document limit');
assert.equal(report.mode,'paired');
assert.deepEqual(report.runs.map(r=>r.role),flag?['control']:['control','candidate']);
const site=i=>i>=52&&i<=55?'B':'A';
for(const run of report.runs){
  assert(run.binary);assert.equal(run.ok,true);assert.equal(run.mode,'paired');
  assert.equal(run.rows.length,60);assert.equal(run.accepted,59);assert.equal(run.restores,2);
  assert.deepEqual(run.hits,['A/signal/live/59']);
  const expected=[],requests=[],ids=new Set(),nodes=new Set(),bound=[];
  const perOwner=[0,0],rollbacks=[];
  for(const [i,r] of run.rows.entries()){
    assert.equal(r.visit,i);assert.equal(r.owner,i%2);assert.equal(r.site,site(i));
    assert.equal(r.jump,i===52||i===56);
    assert(Number.isInteger(r.context)&&r.context>0&&!ids.has(r.context),'Repeated context');ids.add(r.context);
    for(const n of [r.root,r.anchor]){
      assert(Number.isInteger(n)&&n>0&&!nodes.has(n),'Repeated frontend node ID');nodes.add(n);
    }
    if(r.jump)requests.push(site(i-1)+'/jump/'+i);
    requests.push(site(i)+'/doc/'+i);
    if(r.bound!==null){
      assert(i>=2&&site(i)===site(i-2),'Owner origin mismatch');
      assert(Number.isInteger(r.bound)&&r.bound>=2&&r.bound<=limit,'Invalid generation');
      assert.equal(r.bound,(run.rows[i-2].bound??1)+1,'Wrong generation for returning owner');
      expected.push('B'+r.bound);bound.push(r.bound);
      if(i<52)perOwner[i%2]++;
    }
    if(i>0)expected.push('H');
    if(i===54||i===57){
      requests.push(i===54?'B/reject':'A/hold');
      expected.push('R');
      rollbacks.push({visit:i,type:i===54?'reject':'stop',site:site(i),context:r.context,root:r.root,anchor:r.anchor,preserved:true});
    }
  }
  requests.push('A/signal/live/59');
  assert.deepEqual(run.rollbacks,rollbacks);assert.deepEqual(run.requests,requests);
  const trace=run.trace.join('\n');
  const observed=Array.from(trace.matchAll(/OBSCURA_BOUND_REPLACEMENT generation=(\d+)|parallel runtime (accepted navigation|restored provisional navigation)/g),
      m=>m[1]?'B'+m[1]:m[2].startsWith('accepted')?'H':'R');
  assert.deepEqual(observed,expected,'Bind, transfer or rollback logs differ from visit records');
  assert.equal(run.prepared,(trace.match(/OBSCURA_REALM_RESTORED generation=/g)||[]).length);
  if('discarded' in run)assert.equal(run.discarded,(trace.match(/OBSCURA_DISCARDED_REPLACEMENT/g)||[]).length);
  assert.deepEqual(run.bindings,bound);assert.deepEqual(run.sameOriginPerOwner,perOwner);
  if(run.role==='candidate'){
    assert.notEqual(run.binary,report.runs[0].binary);
    assert(perOwner.every(n=>n>0)&&perOwner[0]+perOwner[1]>=20,'Insufficient confirmed same-origin binds');
  }else assert.deepEqual(bound,[]);
  console.log(JSON.stringify({role:run.role,visits:run.rows.length,transfers:run.accepted,rollbacks:run.restores,
    prepared:run.prepared,bound:bound.length,sameOriginPerOwner:perOwner,discardedAtBinding:run.discarded,signals:run.hits}));
}
