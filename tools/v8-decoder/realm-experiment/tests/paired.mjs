// Local CDP regression test. No external pages, profiles, harness changes or timing assertions.
import {WebSocket} from 'ws';
import {createServer} from 'node:http';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {setTimeout as sleep} from 'node:timers/promises';
import assert from 'node:assert/strict';
import {realpathSync} from 'node:fs';
import {resolve} from 'node:path';

const args=process.argv.slice(2);
const limit=Number(process.env.OBSCURA_TEST_REALM_LIMIT ?? 8);
assert([8,12,16].includes(limit),'Unsupported document limit');
const controlOnly=args.includes('--control-only');
const binaries=args.filter(a=>!a.startsWith('--'));
assert(args.every(a=>!a.startsWith('--')||a==='--control-only'||a==='--check-rollback'));
assert(controlOnly?binaries.length<=1:binaries.length>=1&&binaries.length<=2,
  'Expected paired.mjs [--check-rollback] candidate [control] or paired.mjs [--check-rollback] --control-only [control]');
const candidate=controlOnly?null:resolve(binaries[0]);
const control=resolve((controlOnly?binaries[0]:binaries[1])||'./control');
if(candidate)assert.notEqual(realpathSync(candidate),realpathSync(control),'use a distinct control');
const mode='paired',count=60,rotations=52,timeout=5000;
const siteAt=n=>n>=52&&n<=55?'B':'A';
const rollbackAt=new Map([[54,'reject'],[57,'stop']]);
const checkRollback=args.includes('--check-rollback');
if(checkRollback){
  rollbackAt.set(18,'reject');
  rollbackAt.set(27,'stop');
}

async function poll(fn,label,limit=timeout){
  const end=Date.now()+limit;
  do {const r=await fn();if(r)return r;await sleep(10)} while(Date.now()<end);
  throw new Error('Missing '+label);
}
async function listen(handler){
  const s=createServer(handler);s.listen(0,'127.0.0.1');await once(s,'listening');return s;
}
async function stop(s){
  s.closeAllConnections();await new Promise(done=>s.close(done));
}

function documentSource(i){
  return `<!doctype html><html><head><title>Visit ${i}</title></head><body>
    <a id="now" href="/to/${i}">visit ${i}</a><script>
    const roundLexical = ${i};
    globalThis.visit = {
      n: roundLexical,
      fresh: !('__oldWindow' in globalThis) && !('__oldArray' in Array.prototype)
        && !('__oldElement' in Element.prototype) && !('__oldDoc' in document)
        && !document.getElementById('old') && !document.querySelector('iframe')
        && !(Symbol.for('probe.visits') in globalThis),
      local:localStorage.getItem('probe'), session:sessionStorage.getItem('probe'),
      title:document.title, href:document.getElementById('now').getAttribute('href')
    };
    localStorage.setItem('probe',String(roundLexical));
    sessionStorage.setItem('probe',String(roundLexical));
    window.visit.ready = true;
    </script></body></html>`;
}

async function exercise(binary,role){
  let proc,ws,session,issue,stderr='',nextId=0,events=[],phase='fixture';
  const requests=[],hits=[],held=new Map(),pending=new Map(),errors=[];
  const rows=[],rollbacks=[],seenContexts=new Set(),seenRoots=new Set(),seenLoaders=new Set();
  const past=[],lastStorage={},servers={},bases={};
  let firstFrame,initialTransfers=0;
  for(const site of ['A','B']){
    const server=await listen((q,r)=>{
      r.setHeader('Cache-Control','no-store');
      const path=new URL(q.url,'http://127.0.0.1').pathname;
      requests.push(site+path);
      function send(type,body){r.writeHead(200,{'Content-Type':type});r.end(body)}
      if(/^\/doc\/\d+$/.test(path)){
        const i=Number(path.split('/').at(-1));
        if(siteAt(i)!==site){r.writeHead(404).end();return}
        return send('text/html; charset=utf-8',documentSource(i));
      }
      if(/^\/jump\/\d+$/.test(path)){
        const i=Number(path.split('/').at(-1));
        r.writeHead(302,{Location:bases[siteAt(i)]+'/doc/'+i,'Content-Length':0}).end();return;
      }
      if(path==='/reject'){r.writeHead(404,{'Content-Length':0}).end();return}
      if(path==='/hold'){held.set(site,r);return}
      if(path.startsWith('/signal/')){hits.push(site+path);return send('text/plain','ok')}
      r.writeHead(404).end();
    });
    servers[site]=server;bases[site]='http://127.0.0.1:'+server.address().port;
  }
  const lines=()=>Array.from(stderr.matchAll(/OBSCURA_BOUND_REPLACEMENT generation=(\d+)/g),m=>Number(m[1]));
  const accepts=()=>(stderr.match(/parallel runtime accepted navigation/g)||[]).length;
  const restores=()=>(stderr.match(/parallel runtime restored provisional navigation/g)||[]).length;
  const recorded=()=>stderr.split('\n').filter(s=>/OBSCURA_(?:BOUND|REALM|DISCARDED)|retirement veto|parallel runtime (?:accepted|restored)/.test(s));
  async function call(method,params={},sid=session){
    const id=++nextId;
    if(issue)throw issue;
    if(sid===null)sid=undefined;
    return new Promise((yes,no)=>{
      const timer=setTimeout(()=>{pending.delete(id);no(Error('Timed out '+method))},timeout);
      pending.set(id,(msg)=>{
        clearTimeout(timer);
        if(msg.sessionId!==sid)return no(Error(method+' mismatched response session'));
        if(msg.error)return no(Object.assign(Error(method+' '+msg.error.message),{cdp:msg.error}));
        yes(msg.result);
      });
      ws.send(JSON.stringify({id,method,params,sessionId:sid}));
    });
  }
  async function ev(expression,params={}){
    const r=await call('Runtime.evaluate',{expression,returnByValue:true,...params});
    if(r.exceptionDetails)throw Error('JS '+JSON.stringify(r.exceptionDetails));
    return r.result.value;
  }
  const stale=async(method,params,pattern)=>{
    await assert.rejects(call(method,params),e=>Boolean(e.cdp && pattern.test(e.cdp.message)),method+' accepted a retired handle or returned the wrong error');
  };
  async function checkRetired(p){
    await stale('Runtime.evaluate',{expression:'visit.n',contextId:p.id},/context|target/i);
    await stale('Runtime.evaluate',{expression:'visit.n',uniqueContextId:p.unique},/context|target/i);
    await stale('DOM.querySelector',{nodeId:p.root,selector:'#now'},/node|document/i);
    await stale('DOM.getSearchResults',{searchId:p.search,fromIndex:0,toIndex:1},/search/i);
    await stale('Runtime.getProperties',{objectId:p.handle},/object|context/i);
    await stale('Runtime.callFunctionOn',{objectId:p.handle,functionDeclaration:'function(){return this.n}',returnByValue:true},/object|context/i);
  }
  function only(name){
    const entries=events.filter(e=>e.method===name);
    assert.equal(entries.length,1,name+' count');return entries[0].params;
  }

  async function rollback(i,site,type,p){
    phase='rollback '+type+' after visit '+i;
    const savedHistory=await call('Page.getNavigationHistory');
    const saved=await ev(`(()=>{
      const doc=document, marker=document.getElementById('now'), before=visit;
      globalThis.preserved=()=>[document===doc,document.getElementById('now')===marker,visit===before,before.n];
      marker.textContent='kept '+visit.n;
      return [location.href,document.title,marker.textContent,localStorage.getItem('probe'),sessionStorage.getItem('probe')];
    })()`,{contextId:p.id});
    assert.deepEqual(saved,[bases[site]+'/doc/'+i,'Visit '+i,'kept '+i,String(i),String(i)]);
    const before=lines().length;
    events=[];
    if(type==='reject'){
      await assert.rejects(call('Page.navigate',{url:bases[site]+'/reject'}),
        e=>Boolean(e.cdp&&/HTTP_RESPONSE_CODE_FAILURE|HTTP 404/.test(e.cdp.message)));
    }else{
      const next=call('Page.navigate',{url:bases[site]+'/hold'}).then(result=>({result}),e=>({error:e.message}));
      await poll(()=>held.has(site),'server has precommit request');
      const queued=ev('preserved()').then(result=>({result}),e=>({error:e.message}));
      await call('Page.stopLoading');
      assert.equal((await next).result?.errorText,'net::ERR_ABORTED','failed precommit cancellation');
      assert.deepEqual(await queued,{result:[true,true,true,i]},'queued evaluation used wrong owner');
      held.get(site).destroy();held.delete(site);
    }
    await poll(()=>restores()===rollbacks.length+1,'restored parked owner');
    assert.deepEqual(await ev('preserved()',{uniqueContextId:p.unique}),[true,true,true,i]);
    assert.deepEqual(await ev(`[location.href,document.title,document.getElementById('now').textContent,
      localStorage.getItem('probe'),sessionStorage.getItem('probe')]`,{contextId:p.id}),saved);
    const sameObject=await call('Runtime.callFunctionOn',{objectId:p.handle,
      functionDeclaration:'function(){return this===globalThis.visit}',returnByValue:true});
    assert.equal(sameObject.result.value,true,'remote object was replaced on rollback');
    assert.equal((await call('DOM.querySelector',{nodeId:p.root,selector:'#now'})).nodeId,p.anchor);
    assert.deepEqual((await call('DOM.getSearchResults',{searchId:p.search,fromIndex:0,toIndex:1})).nodeIds,[p.anchor]);
    assert.deepEqual(await call('Page.getNavigationHistory'),savedHistory);
    for(const event of events){
      assert(!['Page.frameNavigated','Runtime.executionContextsCleared','DOM.documentUpdated','Runtime.executionContextCreated'].includes(event.method),
        'unexpected '+event.method+' on '+type);
    }
    assert.equal(lines().length,before,'bound an uncommitted replacement');
    assert.equal(accepts(),initialTransfers+i,'unexpected owner switch after rollback');
    rollbacks.push({visit:i,type,site,context:p.id,root:p.root,anchor:p.anchor,preserved:true});
  }
  try{
    phase='launch';
    const temp=await listen((_,r)=>r.end());const port=String(temp.address().port);await stop(temp);

    const env={...process.env,OBSCURA_PARALLEL_RUNTIME:'1',OBSCURA_EARLY_PREPARE:'1',
      RUST_LOG:'obscura_cdp::server::owners=debug'};
    if(role==='candidate')Object.assign(env,{OBSCURA_PAIRED_REALMS:'1',OBSCURA_REALM_TRACE:'1',OBSCURA_REALM_LIMIT:String(limit)});
    else for(const k of ['OBSCURA_REALM_TRACE','OBSCURA_REALM_LIMIT','OBSCURA_PAIRED_REALMS'])delete env[k];
    proc=spawn(binary,['serve','--allow-private-network','--port',port],{env,detached:true,stdio:['ignore','ignore','pipe']});
    proc.on('error',e=>{issue=e});proc.stderr.on('data',s=>{stderr+=s.toString()});
    const endpoint=await poll(async()=>{
      if(issue)throw issue;
      assert(proc.exitCode===null&&!proc.signalCode,'server exited');
      try{return (await (await fetch('http://127.0.0.1:'+port+'/json/version',{signal:AbortSignal.timeout(400)})).json()).webSocketDebuggerUrl}
      catch{return false}
    },'CDP endpoint');
    const addr=new URL(endpoint);
    assert.equal(addr.protocol,'ws:');assert.equal(addr.port,port);
    assert(['127.0.0.1','localhost','0.0.0.0'].includes(addr.hostname));
    addr.hostname='127.0.0.1';ws=new WebSocket(addr);
    await Promise.race([once(ws,'open'),sleep(timeout,null,{ref:false}).then(()=>{throw Error('WebSocket timeout')})]);
    ws.on('error',e=>{issue=e});
    ws.on('message',raw=>{
      const msg=JSON.parse(raw.toString());
      if(msg.id!==undefined){
        const handler=pending.get(msg.id);
        if(!handler){errors.push('Unpaired response '+msg.id);return}
        pending.delete(msg.id);handler(msg);
      } else if(msg.sessionId===session){
        events.push(msg);
        if(msg.method==='Runtime.exceptionThrown')errors.push(JSON.stringify(msg.params).slice(0,500));
      }
    });
    const {targetId}=await call('Target.createTarget',{url:'about:blank'});
    session=(await call('Target.attachToTarget',{targetId,flatten:true})).sessionId;
    assert(session);
    for(const domain of ['Page','Runtime','DOM','Network'])await call(domain+'.enable');
    await call('Page.setLifecycleEventsEnabled',{enabled:true});
    await call('DOM.getDocument',{depth:1});
    for(let i=0;i<count;i++){
      phase='visit '+i+' navigation';

      const site=siteAt(i),url=bases[site]+'/doc/'+i;
      const jump=i===52||i===56,source=jump?bases[siteAt(i-1)]+'/jump/'+i:url;
      const before=lines().length;
      events=[];
      const ack=await call('Page.navigate',{url:source});
      assert(!ack.errorText&&ack.loaderId,'navigation '+JSON.stringify(ack));
      await poll(()=>events.some(e=>e.method==='Page.loadEventFired'),'load '+i);
      const frame=only('Page.frameNavigated').frame;
      assert.equal(frame.url,url);assert.equal(ack.loaderId,frame.loaderId);
      firstFrame??=frame.id;assert.equal(frame.id,firstFrame);
      assert(!seenLoaders.has(frame.loaderId));seenLoaders.add(frame.loaderId);
      const ctx=events.find(e=>e.method==='Runtime.executionContextCreated'&&e.params.context.auxData.isDefault&&e.params.context.auxData.frameId===frame.id)?.params.context;
      assert(ctx?.id&&ctx.uniqueId,'main execution context');
      for(const key of [ctx.id,ctx.uniqueId]){assert(!seenContexts.has(key),'reused context ID');seenContexts.add(key)}
      const idx=m=>events.findIndex(e=>e.method===m);
      const chain=['Runtime.executionContextsCleared','Page.frameNavigated','Runtime.executionContextCreated','DOM.documentUpdated','Page.loadEventFired'];
      for(const m of chain)if(m!=='Runtime.executionContextCreated')only(m);
      assert(chain.slice(1).every((m,j)=>idx(m)>idx(chain[j])),'context and document event order');
      phase='visit '+i+' clean state';

      if(i>0)await poll(()=>accepts()===initialTransfers+i,'successful owner handoff '+i);
      const previousValue=lastStorage[site]??null;
      lastStorage[site]=String(i);
      const state=await ev('globalThis.visit',{contextId:ctx.id});
      assert.deepEqual(state,{n:i,fresh:true,local:previousValue,session:previousValue,title:'Visit '+i,href:'/to/'+i,ready:true});
      assert.equal(await ev('visit.n',{uniqueContextId:ctx.uniqueId}),i);
      assert(await ev("!('pendingResolver' in globalThis)&&!('watchStarted' in globalThis)&&!('heldTarget' in globalThis)"));

      assert.equal(await ev('location.href'),url);
      assert.equal(await ev("typeof globalThis.preserved"),'undefined','old closure escaped rollback');
      assert.equal(await ev("globalThis.dispatchEvent(new Event('round-probe'));true"),true);
      const root=(await call('DOM.getDocument',{depth:1})).root.nodeId;
      assert(root&&!seenRoots.has(root),'stale document ID');seenRoots.add(root);
      const search=await call('DOM.performSearch',{query:'a[href]'});assert.equal(search.resultCount,1);
      const anchors=await call('DOM.getSearchResults',{searchId:search.searchId,fromIndex:0,toIndex:1});
      assert.equal(anchors.nodeIds.length,1);
      const handle=(await call('Runtime.evaluate',{expression:'visit',contextId:ctx.id,returnByValue:false})).result.objectId;
      assert(handle,'missing remote object');
      const x=await call('Runtime.callFunctionOn',{objectId:handle,functionDeclaration:'function(){return this.n}',returnByValue:true});
      assert.equal(x.result.value,i);
      phase='visit '+i+' stale handles';

      for(const old of past.slice(-2))await checkRetired(old);
      const current={id:ctx.id,unique:ctx.uniqueId,root,search:search.searchId,handle,anchor:anchors.nodeIds[0]};
      past.push(current);
      const bound=lines().slice(before);
      assert(bound.length<=1,'more than one replacement bound to a single visit');
      // On the next turn of this owner, its rolled-back isolate must be gone.
      if(checkRollback&&rollbackAt.has(i-2))assert.deepEqual(bound,[],'recycled after rollback at '+(i-2));
      if(bound.length){
        assert(i>=2&&rows[i-2].site===site,'bound a different origin on the returning owner at '+i);
        assert.equal(bound[0],(rows[i-2].bound??1)+1,'owner generation mismatch at '+i);
        assert(bound[0]>=2&&bound[0]<=limit,'generation out of range');
      }
      if(rollbackAt.has(i))await rollback(i,site,rollbackAt.get(i),current);
      phase='visit '+i+' retired listeners';
      assert.equal(await ev(`(()=>{
        const id=visit.n;
        const send=kind=>fetch('/signal/'+kind+'/'+id).catch(()=>{});
        globalThis.addEventListener('round-probe',()=>send('listener'));
        if(id>=52&&id<59)setTimeout(()=>send('timer'),900);
        return true;
      })()`),true);
      assert(await ev(`(()=>{
        Object.defineProperty(globalThis,'__oldWindow',{value:visit.n,configurable:false});
        Object.defineProperty(Array.prototype,'__oldArray',{value:visit.n,configurable:false});
        Element.prototype.__oldElement=true;document.__oldDoc=true;
        globalThis[Symbol.for('probe.visits')]=visit;
        document.body.appendChild(document.createElement('b')).id='old';
        return true;
      })()`));

      assert.deepEqual(errors,[]);assert.deepEqual(hits,[]);
      if(i===0){
        // A prepared spare can take the first navigation from about:blank.
        initialTransfers=accepts();
        assert(initialTransfers<=1,'multiple transfers from the blank target');
      }
      rows.push({visit:i,owner:i%2,site,jump,context:ctx.id,root,anchor:current.anchor,bound:bound[0]??null});
    }
    phase='late callback observation';
    await ev("setTimeout(()=>fetch('/signal/live/59').catch(()=>{}),950);true");
    await poll(()=>hits.includes('A/signal/live/59'),'live timer');
    await sleep(30);
    assert.deepEqual(hits,['A/signal/live/59'],'retired signal received');
    const expected=[];
    for(const r of rows){
      if(r.jump)expected.push(siteAt(r.visit-1)+'/jump/'+r.visit);
      expected.push(r.site+'/doc/'+r.visit);
      if(rollbackAt.has(r.visit))expected.push(r.site+(rollbackAt.get(r.visit)==='reject'?'/reject':'/hold'));
    }
    expected.push('A/signal/live/59');
    assert.deepEqual(requests,expected,'fixture traffic order');
    assert.equal(pending.size,0);assert.deepEqual(errors,[]);
    phase='teardown';
    await call('Target.detachFromTarget',{sessionId:session},null);
    await call('Target.closeTarget',{targetId},null);
    await sleep(25);

    phase='binding evidence';
    const eligible=rows.slice(0,rotations).filter(r=>r.bound!==null);
    const perOwner=[0,1].map(owner=>eligible.filter(r=>r.owner===owner).length);
    assert.equal(accepts(),initialTransfers+count-1);assert.equal(restores(),rollbackAt.size);
    assert.deepEqual(lines(),rows.flatMap(r=>r.bound?[r.bound]:[]),'unexpected late binding marker');
    if(role==='candidate'){
      assert(eligible.length>=20,'expected at least 20 confirmed same-origin replacements, saw '+eligible.length);
      assert(perOwner.every(n=>n>0),'replacement confirmed on only one owner');
    }else assert.deepEqual(lines(),[]);
    return {ok:true,role,binary,mode,rows,rollbacks,requests,hits,bindings:lines(),sameOriginPerOwner:perOwner,
      initialTransfers,accepted:accepts(),restores:restores(),prepared:(stderr.match(/OBSCURA_REALM_RESTORED generation=/g)||[]).length,
      discarded:(stderr.match(/OBSCURA_DISCARDED_REPLACEMENT/g)||[]).length,trace:recorded()};
  }catch(e){
    throw Object.assign(e,{evidence:{role,binary,mode,phase,rows,rollbacks,requests,hits,errors,trace:recorded(),events:events.map(e=>e.method).slice(-40),stderr:stderr.slice(-3500)}});
  }finally{
    ws?.terminate();
    if(proc?.pid&&proc.exitCode===null&&!proc.signalCode){
      const exited=once(proc,'exit').catch(()=>{});
      try{process.kill(-proc.pid,'SIGTERM');await Promise.race([exited,sleep(400,null,{ref:false})])}catch{}
      if(proc.exitCode===null&&!proc.signalCode){try{process.kill(-proc.pid,'SIGKILL')}catch{}}
    }
    await Promise.all(Object.values(servers).map(stop));
  }
}

const runs=[];
try{
  runs.push(await exercise(control,'control'));
  if(candidate)runs.push(await exercise(candidate,'candidate'));
  console.log(JSON.stringify({ok:true,mode,limit,runs,...(checkRollback?{checkRollback}:{})},null,2));
}catch(e){
  console.log(JSON.stringify({ok:false,mode,limit,runs,...(checkRollback?{checkRollback}:{}),error:e.stack,...e.evidence},null,2));
  process.exitCode=1;
}
