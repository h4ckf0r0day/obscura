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
const mode=args.includes('--probe')?'probe':'full';
const controlOnly=args.includes('--control-only');
const binaries=args.filter(a=>!a.startsWith('--'));
assert(args.every(a=>!a.startsWith('--')||['--control-only','--probe','--require-all'].includes(a)));
assert(controlOnly?binaries.length<=1:binaries.length>=1&&binaries.length<=2,
  'Expected [--probe] [--require-all] candidate [control] or --control-only [control]');
const candidate=controlOnly?null:resolve(binaries[0]);
const control=resolve((controlOnly?binaries[0]:binaries[1])||'./control');
if(candidate)assert.notEqual(realpathSync(candidate),realpathSync(control),'use a distinct control');
const full=mode==='full', count=full?10:limit+2;
const timeout=5000;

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
const modules = {
  '/root.mjs':`import {originVisit} from './dep.mjs';
    export {originVisit};
    export const visitId=globalThis.visit.n;
    export const url=import.meta.url;
    let sequence=0;
    export function increment(){return ++sequence}`,
  '/dep.mjs':`export const originVisit=globalThis.visit.n`
};

async function exercise(binary,role){
  let proc,ws,session,issue,stderr='',nextId=0,events=[],phase='fixture';
  const requests=[],hits=[],held=new Map(),pending=new Map(),errors=[];
  const rows=[],markers=[],seenContexts=new Set(),seenRoots=new Set(),seenLoaders=new Set();
  let previous,oldAwait,firstFrame;
  const server=await listen((q,r)=>{
    r.setHeader('Cache-Control','no-store');
    const path=new URL(q.url,'http://127.0.0.1').pathname;
    requests.push(path);
    function send(type,body){r.writeHead(200,{'Content-Type':type});r.end(body)}
    if(/^\/doc\/\d+$/.test(path))return send('text/html; charset=utf-8',documentSource(Number(path.split('/').at(-1))));
    if(Object.hasOwn(modules,path))return send('text/javascript',modules[path]);
    if(/^\/held\/(old|live)\/\d+$/.test(path)){held.set(path,r);return}
    if(path.startsWith('/signal/')){hits.push(path);return send('text/plain','ok')}
    r.writeHead(404).end();
  });
  const base='http://127.0.0.1:'+server.address().port;
  const lines=()=>Array.from(stderr.matchAll(/OBSCURA_REALM_RESTORED generation=(\d+)/g),m=>Number(m[1]));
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
  const asyncEv=expression=>ev(expression,{awaitPromise:true,timeout:2200});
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
  function release(path){
    const r=held.get(path);assert(r,'no held '+path);held.delete(path);
    if(!r.destroyed){r.writeHead(200,{'Content-Type':'text/plain'});r.end(path)}
  }
  function only(name){
    const entries=events.filter(e=>e.method===name);
    assert.equal(entries.length,1,name+' count');return entries[0].params;
  }
  async function recycle(i){
    const old='/held/old/'+(i-1),live='/held/live/'+i;
    // Deliver the old response while another promise is outstanding in the replacement.
    const outcome=asyncEv(`fetch('${live}').then(r=>r.text())`).then(value=>({value}),err=>({error:err.message}));
    await poll(()=>held.has(live),'live request');
    release(old);
    await sleep(10);
    release(live);
    assert.deepEqual(await outcome,{value:live},'response reached the wrong document');
    assert.match((await oldAwait).error||'',/context.*destroyed|context.*not found/i,'old CDP evaluation survived');
    await call('HeapProfiler.collectGarbage');
    assert.equal(await ev('visit.n'),i);
  }
  async function checkModules(i){
    // Same module URL on every visit. Its lexical state is per document.
    const module=await asyncEv(`(async()=>{
      const a=await import('/root.mjs');const b=await import('/root.mjs');
      return [a===b,a.visitId,a.originVisit,a.url,a.increment(),b.increment()]
    })()`);
    assert.deepEqual(module,[true,i,i,base+'/root.mjs',1,2],'module cache or lexical state');
  }
  async function checkFrame(i){
    const frame=await ev(`(()=>{
      const f=document.createElement('iframe');document.body.appendChild(f);
      const w=f.contentWindow,d=f.contentDocument;
      const fresh=!!w && !!d && w!==globalThis && w.Array!==Array && !('__prior' in w)
        && !('__prior' in w.Array.prototype) && !d.getElementById('prior');
      w.__prior=visit.n;w.Array.prototype.__prior=visit.n;
      d.body.appendChild(d.createElement('b')).id='prior';
      return [fresh,w.__prior,!!d.getElementById('prior'),!('__prior' in Array.prototype),!document.getElementById('prior')]
    })()`);
    assert.deepEqual(frame,[true,i,true,true,true],'frame state');
  }
  async function checkObserver(i){
    const order=await asyncEv(`(async()=>{
      const o=[], el=document.getElementById('now');
      const mo=new MutationObserver(records=>o.push('mutation:'+records.length));
      mo.observe(el,{attributes:true});el.setAttribute('data-current',String(visit.n));
      await Promise.resolve();await new Promise(done=>setTimeout(done,0));
      mo.disconnect();o.push('settled');
      const key='x-fresh-probe';o.push(!customElements.get(key));
      customElements.define(key,class extends HTMLElement{});
      return o;
    })()`);
    assert.deepEqual(order,['mutation:1','settled',true],'observer or custom element registry');
    // The retired target stays strongly reachable for the old document lifetime.
    // Collection is nondeterministic. Only unexpected callbacks are failures.
    assert.equal(await ev(`(()=>{
      const id=visit.n;const ping=label=>fetch('/signal/'+label+'/'+id).catch(()=>{});
      const target={id};globalThis.heldTarget=target;
      globalThis.registry=new FinalizationRegistry(()=>ping('finalizer'));
      registry.register(target,'held-'+id);
      globalThis.weakTarget=new WeakRef(target);
      globalThis.retiredObserver=new MutationObserver(()=>ping('observer'));
      retiredObserver.observe(document.getElementById('now'),{attributes:true});
      globalThis.addEventListener('round-probe',()=>ping('listener'));
      return weakTarget.deref()===target;
    })()`),true);
  }
  async function watchdog(){
    // Bound the work independently of the command budget. If the watchdog
    // fails the local test still terminates on its own.
    const outcome=await call('Runtime.evaluate',{
      expression:'(()=>{const stop=Date.now()+1500;globalThis.watchStarted=true;while(Date.now()<stop){}return 31})()',returnByValue:true
    }).then(r=>({exception:r.exceptionDetails,completed:r.result?.value}),e=>({error:e.cdp?.message}));
    assert(outcome.exception||/terminat|timeout|budget|exceeded|interrupt/i.test(outcome.error||''),'watchdog did not interrupt '+JSON.stringify(outcome));
    assert.deepEqual(await ev('[globalThis.watchStarted,21+21]'),[true,42],'watchdog recovery');
  }
  async function armRetirement(i){
    const path='/held/old/'+i;
    assert(await ev(`(()=>{
      const id=visit.n;
      setTimeout(()=>fetch('/signal/oldtimer/'+id).catch(()=>{}),600);
      fetch('${path}').then(r=>r.text()).then(()=>fetch('/signal/oldfetch/'+id)).catch(()=>{});
      return true;
    })()`));
    await poll(()=>held.has(path),'old request accepted');
    oldAwait=call('Runtime.evaluate',{expression:'new Promise(resolve=>{globalThis.pendingResolver=resolve})',awaitPromise:true,timeout:3500})
      .then(value=>({value}),e=>({error:e.cdp?.message||e.message}));
    assert(await ev("typeof pendingResolver==='function'"),'pending evaluation did not start');
  }
  try{
    phase='launch';
    const temp=await listen((_,r)=>r.end());const port=String(temp.address().port);await stop(temp);
    const env={...process.env,OBSCURA_PARALLEL_RUNTIME:'0',OBSCURA_EARLY_PREPARE:'0',OBSCURA_CDP_COMMAND_TIMEOUT_MS:'500'};
    if(role==='candidate'){env.OBSCURA_REALM_TRACE='1';env.OBSCURA_REALM_LIMIT=String(limit)}
    else {delete env.OBSCURA_REALM_TRACE;delete env.OBSCURA_REALM_LIMIT}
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
      events=[];const url=base+'/doc/'+i;
      const ack=await call('Page.navigate',{url});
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
      const previousValue=i?String(i-1):null;
      const state=await ev('globalThis.visit',{contextId:ctx.id});
      assert.deepEqual(state,{n:i,fresh:true,local:previousValue,session:previousValue,title:'Visit '+i,href:'/to/'+i,ready:true});
      assert.equal(await ev('visit.n',{uniqueContextId:ctx.uniqueId}),i);
      assert(await ev("!('pendingResolver' in globalThis)&&!('watchStarted' in globalThis)&&!('heldTarget' in globalThis)"));
      if(full)await ev("globalThis.dispatchEvent(new Event('round-probe')); true");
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
      if(previous)await checkRetired(previous);
      previous={id:ctx.id,unique:ctx.uniqueId,root,search:search.searchId,handle};
      if(full&&i===6){phase='late response and deferred evaluation';await recycle(i)}
      if(full){
        if(i===2||i===9){phase='retired registry GC';await call('HeapProfiler.collectGarbage')}
        if([1,2,8,9].includes(i)){phase='observer, custom element and finalizer';await checkObserver(i)}
        if(i===3){phase='watchdog';await watchdog()}
        if(i===4){phase='child frame';await checkFrame(i)}
        if(i===6||i===7){phase='module '+i;await checkModules(i)}
      }
      assert(await ev(`(()=>{
        Object.defineProperty(globalThis,'__oldWindow',{value:visit.n,configurable:false});
        Object.defineProperty(Array.prototype,'__oldArray',{value:visit.n,configurable:false});
        Element.prototype.__oldElement=true;document.__oldDoc=true;
        globalThis[Symbol.for('probe.visits')]=visit;
        document.body.appendChild(document.createElement('b')).id='old';
        return true;
      })()`));
      if(full&&i===5){phase='late fetch setup';await armRetirement(i)}
      assert.deepEqual(errors,[]);assert.deepEqual(hits,[]);
      const trace=lines();markers.push(trace.slice(markers.flat().length));
      rows.push({visit:i,context:ctx.id,root,anchors:anchors.nodeIds,restored:markers.at(-1),scenario:full?['clean','observer','observer+gc','watchdog','child','deferred','release+module','module','observer','observer+gc'][i]:'clean'});
    }
    phase='late callback observation';
    if(full){
      await call('HeapProfiler.collectGarbage');
      await ev("setTimeout(()=>fetch('/signal/live/9').catch(()=>{}),650);true");
      await poll(()=>hits.includes('/signal/live/9'),'live timer response');
      await call('HeapProfiler.collectGarbage');await sleep(30);
      assert.deepEqual(hits,['/signal/live/9'],'retired callback escaped');
      assert(await ev('weakTarget.deref()===heldTarget'),'live target lost during GC');
      assert.equal(held.size,0);
      for(const m of Object.keys(modules))assert.equal(requests.filter(s=>s===m).length,2,'module requests '+m);
    }
    assert.deepEqual(requests.filter(p=>p.startsWith('/doc/')),Array.from({length:count},(_,i)=>'/doc/'+i));
    assert.equal(pending.size,0);assert.deepEqual(errors,[]);
    phase='teardown';
    await call('Target.detachFromTarget',{sessionId:session},null);
    await call('Target.closeTarget',{targetId},null);
    await sleep(25);
    const generations=lines();
    if(role==='candidate'){
      phase='restore evidence';
      assert(generations.length>0,'candidate never confirmed restoration');
      assert(generations.every(n=>n>=2&&n<=limit),'invalid generation');
      assert(generations.every((n,i)=>n===2||n===generations[i-1]+1),'invalid restoration sequence');
      if(args.includes('--require-all'))assert.deepEqual(generations,Array.from({length:limit},(_,i)=>2+i%(limit-1)),'unexpected fallback or incorrect rotation');
    }else assert.deepEqual(generations,[]);
    return {ok:true,role,binary,mode,rows,generations,fallbacks:Array.from(stderr.matchAll(/OBSCURA_REALM_FALLBACK (\S+)/g),m=>m[1]),hits,requests};
  }catch(e){
    throw Object.assign(e,{evidence:{role,binary,mode,phase,rows,requests,hits,errors,trace:lines(),events:events.map(e=>e.method).slice(-40),stderr:stderr.slice(-3500)}});
  }finally{
    ws?.terminate();
    if(proc?.pid&&proc.exitCode===null&&!proc.signalCode){
      const exited=once(proc,'exit').catch(()=>{});
      try{process.kill(-proc.pid,'SIGTERM');await Promise.race([exited,sleep(400,null,{ref:false})])}catch{}
      if(proc.exitCode===null&&!proc.signalCode){try{process.kill(-proc.pid,'SIGKILL')}catch{}}
    }
    await stop(server);
  }
}

const runs=[];
try{
  runs.push(await exercise(control,'control'));
  if(candidate)runs.push(await exercise(candidate,'candidate'));
  console.log(JSON.stringify({ok:true,mode,limit,runs},null,2));
}catch(e){
  console.log(JSON.stringify({ok:false,mode,limit,runs,error:e.stack,...e.evidence},null,2));
  process.exitCode=1;
}
