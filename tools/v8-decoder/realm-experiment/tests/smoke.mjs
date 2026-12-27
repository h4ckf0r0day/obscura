// Run with Node 20+ from the workspace. The parent controls all browser launches.
// node tests/smoke.mjs candidate [./control]
import {WebSocket} from 'ws';
import {createServer} from 'node:http';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {setTimeout as sleep} from 'node:timers/promises';
import assert from 'node:assert/strict';
import {realpathSync} from 'node:fs';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const [arg, other, extra] = process.argv.slice(2);
assert(arg && !extra, 'Expected candidate [control] or --control-only [control]');
const control = resolve(other || fileURLToPath(new URL('../control', import.meta.url)));
const candidate = arg === '--control-only' ? null : resolve(arg);
if (candidate) assert.notEqual(realpathSync(candidate), realpathSync(control));
const deadline = 6500;

async function listen(fn) {
  const server = createServer(fn);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return server;
}
async function close(server) {
  server.closeAllConnections();
  await new Promise(done => server.close(done));
}
async function until(fn, label) {
  const end = Date.now() + deadline;
  do {
    const result = await fn();
    if (result) return result;
    await sleep(10);
  } while (Date.now() < end);
  throw Error('Timed out waiting for ' + label);
}

// Small, valid Wasm module exporting a function returning 42. Also exercise a
// rejected synchronous compile, where no successful compile counter can help.
const bytes = 'new Uint8Array([0,97,115,109,1,0,0,0,1,5,1,96,0,1,127,3,2,1,0,7,5,1,1,102,0,0,10,6,1,4,0,65,42,11])';
const cases = [
  ['wasm-sync', 'wasm', /^Wasm/, 'new WebAssembly.Instance(new WebAssembly.Module(' + bytes + ')).exports.f()', 42],
  ['wasm-async', 'wasm', /^Wasm/, 'WebAssembly.instantiate(' + bytes + ').then(x => x.instance.exports.f())', 42, true],
  ['wasm-rejected', 'wasm', /^Wasm/, `(() => {
      try { new WebAssembly.Module(new Uint8Array([0])); return false; }
      catch (error) { return error instanceof WebAssembly.CompileError; }
    })()`, true],
  ['shared-buffer', 'sab', /^SharedArrayBuffer$/, `(() => {
      const a = new Int32Array(new SharedArrayBuffer(4));
      Atomics.store(a, 0, 37);
      return [Atomics.add(a, 0, 5), Atomics.load(a, 0)];
    })()`, [37, 42]],
  ['wait-settled', 'wait', /^Atomics\.waitAsync$/, `(async () => {
      const a = new Int32Array(new SharedArrayBuffer(4));
      const waiter = Atomics.waitAsync(a, 0, 0);
      const notified = Atomics.notify(a, 0, 1);
      return [waiter.async, notified, await waiter.value];
    })()`, [true, 1, 'ok'], true],
  ['wait-pending', 'wait', /^Atomics\.waitAsync$/, `(() => {
      globalThis.savedWait = new Int32Array(new SharedArrayBuffer(4));
      const waiter = Atomics.waitAsync(savedWait, 0, 0, 500);
      const signal = fetch.bind(globalThis, '/signal/retired-wait');
      waiter.value.then(() => signal()).catch(() => {});
      return waiter.async;
    })()`, true]
];

async function exercise(binary, role, baseline) {
  const test = role === 'candidate';
  const out = {role, binary, cases: [], hits: [], failures: []};
  let proc, ws, session, targetId, issue, stderr = '', id = 0, visit = 0, stage = 'launch';
  let events = [];
  const pending = new Map();
  const server = await listen((req, res) => {
    const path = new URL(req.url, 'http://127.0.0.1').pathname;
    res.setHeader('Cache-Control', 'no-store');
    if (/^\/doc\/\d+$/.test(path)) {
      res.writeHead(200, {'Content-Type':'text/html; charset=utf-8'});
      res.end('<!doctype html><title>' + path + '</title><body>probe</body>');
    } else if (path.startsWith('/signal/')) {
      out.hits.push({stage, path});
      res.writeHead(200, {'Content-Type':'text/plain'}).end('ok');
    } else res.writeHead(404).end();
  });
  const origin = 'http://127.0.0.1:' + server.address().port;
  const check = (ok, msg) => { if (!ok) out.failures.push(stage + ' ' + msg); };
  function call(method, params = {}, sid = session) {
    if (issue) throw issue;
    const key = ++id;
    return new Promise((yes, no) => {
      const timer = setTimeout(() => { pending.delete(key); no(Error('Timed out ' + method)); }, deadline);
      pending.set(key, msg => {
        clearTimeout(timer);
        if (msg.sessionId !== sid) return no(Error('Session mismatch ' + method));
        if (msg.error) return no(Error(method + ' ' + JSON.stringify(msg.error)));
        yes(msg.result);
      });
      ws.send(JSON.stringify({method, params, sessionId:sid, id:key}));
    });
  }
  async function evaluate(expression, awaitPromise = false) {
    const result = await call('Runtime.evaluate', {expression, returnByValue:true, awaitPromise, timeout:3500});
    if (result.exceptionDetails) throw Error(JSON.stringify(result.exceptionDetails));
    return result.result.value;
  }
  async function enter() {
    ({targetId} = await call('Target.createTarget', {url:'about:blank'}));
    ({sessionId:session} = await call('Target.attachToTarget', {targetId, flatten:true}));
    assert(session);
    await call('Page.enable');
    await call('Runtime.enable');
    await navigate();
  }
  async function leave() {
    const sessionId = session;
    session = undefined;
    await call('Target.detachFromTarget', {sessionId});
    await call('Target.closeTarget', {targetId});
  }
  async function navigate() {
    events = [];
    const path = '/doc/' + (++visit);
    const start = stderr.length;
    const ack = await call('Page.navigate', {url:origin + path});
    assert(!ack.errorText && ack.loaderId, JSON.stringify(ack));
    await until(() => events.includes('Page.loadEventFired'), 'load ' + path);
    assert.deepEqual(await evaluate(`[document.title, 'oldToken' in globalThis,
      'savedWait' in globalThis, 'doomed' in globalThis, 'oldRegistry' in globalThis]`),
      [path, false, false, false, false], 'wrong or contaminated page');
    await evaluate('globalThis.oldToken = true');
    // The stderr pipe and CDP socket are independent. Give both time to drain.
    await sleep(15);
    const trace = stderr.slice(start);
    return {
      restored: [...trace.matchAll(/OBSCURA_REALM_RESTORED generation=(\d+)/g)].map(m => +m[1]),
      vetoes: [...trace.matchAll(/\[realm\] retirement veto: ([^\r\n]+)/g)].map(m => m[1]),
      fallbacks: [...trace.matchAll(/OBSCURA_REALM_FALLBACK (\S+)/g)].map(m => m[1])
    };
  }
  function expectRestore(trace, n) {
    check(test ? trace.restored.length === 1 && trace.restored[0] === n : !trace.restored.length,
      'expected ' + (test ? 'generation ' + n : 'control with no reuse') + ' ' + JSON.stringify(trace));
  }

  try {
    const temp = await listen((_, r) => r.end());
    const port = String(temp.address().port);
    await close(temp);
    const env = {...process.env, OBSCURA_PARALLEL_RUNTIME:'0', OBSCURA_EARLY_PREPARE:'0',
      OBSCURA_REALM_TRACE:'1', OBSCURA_REALM_LIMIT:'8'};
    proc = spawn(binary, ['serve', '--allow-private-network', '--port', port],
      {env, detached:true, stdio:['ignore','ignore','pipe']});
    proc.on('error', e => { issue = e; });
    proc.stderr.on('data', data => { stderr += data; });
    const endpoint = await until(async () => {
      if (issue) throw issue;
      assert(proc.exitCode === null && !proc.signalCode, 'browser exited');
      try {
        const response = await fetch('http://127.0.0.1:' + port + '/json/version', {signal:AbortSignal.timeout(450)});
        return (await response.json()).webSocketDebuggerUrl;
      } catch { return false; }
    }, 'CDP endpoint');
    const addr = new URL(endpoint);
    assert(addr.protocol === 'ws:' && addr.port === port && ['127.0.0.1','localhost','0.0.0.0'].includes(addr.hostname));
    addr.hostname = '127.0.0.1';
    ws = new WebSocket(addr);
    await Promise.race([once(ws, 'open'), sleep(deadline, null, {ref:false}).then(() => { throw Error('WebSocket timeout'); })]);
    ws.on('error', e => { issue = e; });
    ws.on('message', raw => {
      const m = JSON.parse(raw.toString());
      if (m.id !== undefined) {
        const reply = pending.get(m.id);
        if (!reply) { issue = Error('Unexpected CDP response ' + m.id); return; }
        pending.delete(m.id);
        reply(m);
      } else if (m.sessionId === session) {
        events.push(m.method);
        if (m.method === 'Runtime.exceptionThrown') out.failures.push(stage + ' ' + JSON.stringify(m.params).slice(0, 500));
        if (m.method === 'Runtime.consoleAPICalled' && m.params.args?.some(x => x.value === 'retired-finalizer')) {
          out.failures.push(stage + ' retired finalizer logged');
        }
      }
    });
    stage = 'capabilities';
    await enter();
    out.features = await evaluate(`({
      wasm: typeof WebAssembly === 'object' && typeof WebAssembly.instantiate === 'function',
      sab: typeof SharedArrayBuffer === 'function',
      wait: typeof SharedArrayBuffer === 'function' && typeof Atomics.waitAsync === 'function',
      registry: typeof FinalizationRegistry === 'function' && typeof WeakRef === 'function'
    })`);
    if (test) assert.deepEqual(out.features, baseline.features, 'baseline capability difference');
    await leave();

    for (const [name, capability, reason, code, expected, async] of cases) {
      stage = name;
      const row = {name};
      out.cases.push(row);
      if (!out.features[capability]) { row.skipped = 'unavailable on control'; continue; }
      await enter();
      row.clean = await navigate();
      expectRestore(row.clean, 2);
      row.value = await evaluate(code, async);
      assert.deepEqual(row.value, expected, name + ' behavior');
      row.afterUse = await navigate();
      check(!row.afterUse.restored.length, 'unexpected reuse after sensitive feature');
      if (test) check(row.afterUse.vetoes.some(v => reason.test(v)), 'missing sticky veto ' + JSON.stringify(row.afterUse));
      // A failed retirement must discard the old isolate. A fresh clean
      // document on a new isolate should be eligible immediately.
      row.recovery = await navigate();
      expectRestore(row.recovery, 2);
      if (name === 'wait-pending') {
        await sleep(570);
        await evaluate('new Promise(done => setTimeout(() => done(1), 5))', true);
      }
      await leave();
    }

    stage = 'gc';
    const gc = out.gc = {};
    if (out.features.registry) {
      await enter();
      gc.clean = await navigate();
      expectRestore(gc.clean, 2);
      // Register unreachable objects while retaining the registries, not the
      // targets. Bind signal functions in advance so a detached global lookup
      // cannot by itself explain silence. Force GC only after navigating.
      assert.equal(await evaluate(`(() => {
        const report = console.log.bind(console, 'retired-finalizer');
        const signal = fetch.bind(globalThis, '/signal/retired-finalizer');
        const write = localStorage.setItem.bind(localStorage, 'retired-finalizer', 'ran');
        globalThis.oldRegistry = new FinalizationRegistry(() => {
          try { report(); } catch {}
          try { write(); } catch {}
          try { signal().catch(() => {}); } catch {}
        });
        for (let i = 0; i < 8; i++) oldRegistry.register({}, i);
        return true;
      })()`), true);
      gc.retirement = await navigate();
      expectRestore(gc.retirement, 3);
      // Keep one live object strongly reachable as a negative control. Other
      // objects are independently collectible. Give current callbacks and
      // networking a real event-loop turn after every collection.
      assert.equal(await evaluate(`(() => {
        globalThis.liveLog = [];
        const signal = fetch.bind(globalThis, '/signal/live-finalizer');
        globalThis.liveRegistry = new FinalizationRegistry(id => {
          liveLog.push(id);
          if (liveLog.length === 1) signal().catch(() => {});
        });
        globalThis.held = {};
        liveRegistry.register(held, 999);
        globalThis.weakTargets = [];
        for (let i = 0; i < 8; i++) {
          const object = {i};
          weakTargets.push(new WeakRef(object));
          liveRegistry.register(object, i);
        }
        return true;
      })()`), true);
      for (let i = 0; i < 6; ++i) {
        await call('HeapProfiler.collectGarbage');
        await evaluate('new Promise(done => setTimeout(() => done(1), 10))', true);
        gc.observed = await evaluate(`({
          live:liveLog.slice().sort(),
          gone:weakTargets.filter(w => !w.deref()).length,
          old:localStorage.getItem('retired-finalizer')
        })`);
        gc.rounds = i + 1;
        if (gc.observed.live.length >= 8 && i >= 1) break;
      }
      await sleep(65);
      const {live, gone, old} = gc.observed;
      check(old === null, 'retired callback updated storage');
      check(new Set(live).size === live.length && live.every(n => Number.isInteger(n) && n >= 0 && n < 8),
        'duplicate delivery or live object finalized');
      check(live.length <= gone, 'unexpected finalizer count');
      gc.liveSignals = out.hits.filter(h => h.path === '/signal/live-finalizer').length;
      if (live.length) check(gc.liveSignals === 1, 'active callback signal missing or repeated');
      if (test) {
        const prior = baseline.gc.observed;
        if (prior.gone) check(gone > 0, 'no observable collection compared to control');
        if (prior.live.length) check(live.length > 0, 'live callback delivered only by control');
        if (prior.live.length === 8 && gone === 8) check(live.length === 8, 'live delivery incomplete compared to control');
      }
      gc.coverage = live.length ? 'live delivery observed' : 'inconclusive, no live delivery';
      await leave();
    } else gc.skipped = 'FinalizationRegistry or WeakRef unavailable on control';
    stage = 'teardown';
    await sleep(30);
    check(out.hits.every(h => h.path === '/signal/live-finalizer'), 'stale callback hit local endpoint');
    check(!pending.size, 'outstanding CDP responses');
    if (issue) throw issue;
    assert(proc.exitCode === null && !proc.signalCode, 'browser exited during test');
  } catch (e) {
    out.failures.push(stage + ' ' + e.stack);
  } finally {
    ws?.terminate();
    if (proc?.pid && proc.exitCode === null && !proc.signalCode) {
      const exited = once(proc, 'exit').catch(() => {});
      try { process.kill(-proc.pid, 'SIGTERM'); await Promise.race([exited, sleep(450, null, {ref:false})]); } catch {}
      if (proc.exitCode === null && !proc.signalCode) {
        try { process.kill(-proc.pid, 'SIGKILL'); } catch {}
      }
    }
    await close(server);
  }
  out.ok = !out.failures.length;
  if (!out.ok) out.stderrTail = stderr.slice(-4500);
  return out;
}

const runs = [await exercise(control, 'control')];
if (candidate && runs[0].features && runs[0].gc) runs.push(await exercise(candidate, 'candidate', runs[0]));
const ok = runs.every(x => x.ok) && (!candidate || runs.length === 2);
console.log(JSON.stringify({ok, runs}, null, 2));
if (!ok) process.exitCode = 1;
