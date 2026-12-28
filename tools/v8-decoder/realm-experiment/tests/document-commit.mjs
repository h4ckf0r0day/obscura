// Node 22+. A loopback test of document publication and script ordering.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {setTimeout as sleep} from 'node:timers/promises';

async function listen(service) {
  service.listen(0, '127.0.0.1');
  await once(service, 'listening');
  return service.address().port;
}
async function waitFor(check, description) {
  for(let i=0;i<500;i++){
    const v=await check();
    if(v) return v;
    await sleep(10);
  }
  throw new Error('Timed out waiting for '+description);
}
let release;
const fixture=createServer((req,res)=>{
  const url=new URL(req.url,'http://127.0.0.1');
  if(url.pathname==='/chain'){
    res.writeHead(200,{'Content-Type':'text/html'});
    res.end('<!doctype html><script src="/hold.js"></script><script>location.href="/page?chain"</script>');
  } else if(url.pathname==='/redirect'){
    res.writeHead(302,{Location:'/page?redirected'});
    res.end();
  } else if(url.pathname==='/hold.js'){
    const finish=()=>{res.writeHead(200,{'Content-Type':'application/javascript'});res.end('document.title="done";');};
    const timeout=setTimeout(finish,8000);
    release=()=>{clearTimeout(timeout);finish();};
  } else {
    res.writeHead(200,{'Content-Type':'text/html; charset=utf-8'});
    res.end('<!doctype html><title>start</title><body><p id="new">ok</p>'+(url.pathname==='/hold'?'<script src="/hold.js"></script>':'<script>document.title="done"</script>'));
  }
});
const origin='http://127.0.0.1:'+await listen(fixture);
const unused=createServer();
const port=await listen(unused);
await new Promise(r=>unused.close(r));
const browser=spawn(process.argv[2],['serve','--allow-private-network','--port',String(port)],{
  env:{...process.env,OBSCURA_DOCUMENT_COMMIT:'1',OBSCURA_EARLY_PREPARE:'1',OBSCURA_PARALLEL_RUNTIME:'1'},
  stdio:['ignore','ignore','inherit']
});
let ws;
try{
  const uri=new URL(await waitFor(async()=>{
    assert.equal(browser.exitCode,null);
    try{return (await (await fetch('http://127.0.0.1:'+port+'/json/version')).json()).webSocketDebuggerUrl;}
    catch{return false;}
  },'CDP'));
  uri.hostname='127.0.0.1';
  ws=new WebSocket(uri);
  let sessionId,id=0,events=[];
  const pending=new Map();
  const call=(method,params={})=>new Promise((resolve,reject)=>{
    const n=++id;
    const timeout=setTimeout(()=>{pending.delete(n);reject(new Error(method+' timeout'));},10000);
    pending.set(n,m=>{clearTimeout(timeout);pending.delete(n);m.error?reject(new Error(JSON.stringify(m.error))):resolve(m.result);});
    ws.send(JSON.stringify({id:n,method,params,sessionId}));
  });
  ws.addEventListener('message',e=>{
    const msg=JSON.parse(e.data);
    if(msg.id) pending.get(msg.id)?.(msg);
    else if(msg.sessionId===sessionId) events.push(msg);
  });
  await once(ws,'open');
  const {targetId}=await call('Target.createTarget',{url:'about:blank'});
  sessionId=(await call('Target.attachToTarget',{targetId,flatten:true})).sessionId;
  for(const d of ['Page','Runtime','DOM','Network']) await call(d+'.enable');
  await call('Page.setLifecycleEventsEnabled',{enabled:true});
  await call('DOM.getDocument',{depth:1});
  for(const path of ['/page?one','/hold','/redirect','/chain','/page?two']){
    events=[];
    const ack=await call('Page.navigate',{url:origin+path});
    const all=k=>events.filter(x=>x.method===k);
    const at=k=>events.findIndex(x=>x.method===k);
    if(path==='/hold' || path==='/chain'){
      await waitFor(()=>release && at('DOM.documentUpdated')>=0,'installed document before blocked script');
      assert.equal(at('Page.loadEventFired'),-1);
      const root=call('DOM.getDocument',{depth:1});
      release();release=undefined;
      assert((await root).root.nodeId);
    }
    await waitFor(()=>at('Page.loadEventFired')>=0,'load');
    const state=await call('Runtime.evaluate',{expression:'[location.href, document.title, document.querySelector("#new").textContent]',returnByValue:true});
    const urls=path==='/chain'?[origin+'/chain',origin+'/page?chain']:[origin+(path==='/redirect'?'/page?redirected':path)];
    assert.deepEqual(state.result.value,[urls.at(-1),'done','ok']);
    assert.equal(all('Page.loadEventFired').length,1);
    for(const event of ['Page.frameNavigated','DOM.documentUpdated','Runtime.executionContextsCleared']){
      assert.equal(all(event).length,urls.length,event+' '+path);
    }
    const frames=all('Page.frameNavigated').map(x=>x.params.frame);
    assert.deepEqual(frames.map(x=>x.url),urls);
    assert.equal(frames[0].loaderId,ack.loaderId);
    assert.equal(new Set(frames.map(x=>x.loaderId)).size,frames.length);
    for(const [i,frame] of frames.entries()){
      const requestId=frame.loaderId;
      const mark=event=>{
        const matches=all(event).filter(x=>x.params.requestId===requestId);
        assert.equal(matches.length,1,event+' '+path);
        return events.indexOf(matches[0]);
      };
      const start=mark('Network.requestWillBeSent');
      const response=mark('Network.responseReceived');
      const done=mark('Network.loadingFinished');
      assert.equal(events[start].params.request.url,frame.url);
      assert.equal(events[response].params.response.url,frame.url);
      assert(start<response && response<done && done<at('Page.loadEventFired'));
      const nav=events.indexOf(all('Page.frameNavigated')[i]);
      const doc=events.indexOf(all('DOM.documentUpdated')[i]);
      assert(start<nav && nav<doc && doc<at('Page.loadEventFired'));
      assert(events.slice(nav+1,doc).some(e=>e.method==='Runtime.executionContextCreated'));
      const body=await call('Network.getResponseBody',{requestId});
      const html=body.base64Encoded?Buffer.from(body.body,'base64').toString():body.body;
      assert(html.includes(frame.url.endsWith('/chain')?'location.href':'id="new"'),frame.url);
    }
    assert.equal(all('Runtime.exceptionThrown').length,0);
    console.log('PASS',path);
  }
} finally {
  if(release) release();
  ws?.close();
  browser.kill();
  fixture.closeAllConnections();
  fixture.close();
}
