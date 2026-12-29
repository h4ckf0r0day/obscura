// Run with "flock round10/build.lock node tests/frames.mjs <candidate> [control]".
// No navigation, external network or benchmark. Each binary gets a fresh loopback server.
import {WebSocket} from 'ws';
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {spawn} from 'node:child_process';
import {createServer} from 'node:net';
import {resolve} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';

const binaries = process.argv.slice(2);
assert(binaries.length >= 1 && binaries.length <= 2, 'expected candidate [control]');
const timeout = 12000;
async function bounded(promise, label) {
  let timer;
  try {
    return await Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(Error('Timed out waiting for ' + label)), timeout);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

async function exercise(binary) {
  const temp = createServer();
  temp.listen(0, '127.0.0.1');
  await once(temp, 'listening');
  const port = String(temp.address().port);
  await new Promise(done => temp.close(done));
  const proc = spawn(binary, ['serve', '--port', port], {
    detached: true, stdio: ['ignore', 'ignore', 'pipe']
  });
  let ws, phase = 'startup', failure, stderr = '';
  const rows = [];
  proc.on('error', e => { failure = e; });
  proc.stderr.on('data', data => { stderr = (stderr + data).slice(-2000); });
  try {
    const deadline = Date.now() + timeout;
    let endpoint;
    while (!endpoint && Date.now() < deadline) {
      if (failure) throw failure;
      assert(proc.exitCode === null && !proc.signalCode, 'server exited');
      try {
        const version = await fetch('http://127.0.0.1:' + port + '/json/version',
          {signal: AbortSignal.timeout(500), redirect: 'error'});
        endpoint = (await version.json()).webSocketDebuggerUrl;
      } catch {}
      if (!endpoint) await sleep(20);
    }
    assert(endpoint, 'no debugger endpoint');
    const url = new URL(endpoint);
    assert.equal(url.protocol, 'ws:');
    assert.equal(url.port, port);
    assert(['127.0.0.1','localhost','0.0.0.0'].includes(url.hostname));
    url.hostname = '127.0.0.1';
    ws = new WebSocket(url, {perMessageDeflate: false});
    const inbox = [];
    let wake;
    function receive(item) {
      inbox.push(item);
      wake?.();
    }
    ws.on('error', error => receive({error}));
    ws.on('close', code => receive({error: Error('socket closed, code ' + code)}));
    ws.on('pong', bytes => receive({pong: bytes}));
    ws.on('message', (data, binary) => {
      try {
        assert.equal(binary, false);
        const msg = JSON.parse(data.toString());
        if (msg.id !== undefined) receive({msg});
        else assert(msg.method && msg.method !== 'Runtime.exceptionThrown', 'unexpected notification');
      } catch (error) {
        receive({error});
      }
    });
    await bounded(once(ws, 'open'), 'open');
    async function read() {
      if (!inbox.length) {
        await bounded(new Promise(done => { wake = done; }), phase);
        wake = null;
      }
      const item = inbox.shift();
      if (item.error) throw item.error;
      return item;
    }
    let id = 0, replies = 0, pongs = 0;
    async function reply(expected, session) {
      const {msg} = await read();
      assert(msg, 'expected CDP reply');
      assert.equal(msg.id, expected, 'out-of-order or duplicate response');
      assert.equal(msg.sessionId, session, 'wrong session');
      if (msg.error) throw Error('CDP ' + msg.error.message);
      assert(msg.result && !msg.result.exceptionDetails, 'unsuccessful CDP command');
      replies++;
      return msg.result;
    }
    async function command(method, params, sessionId) {
      phase = method;
      ws.send(JSON.stringify({id: ++id, method, params, sessionId}));
      return reply(id, sessionId);
    }
    async function ping() {
      const token = Buffer.from('check-' + id + '-' + pongs + '-✓');
      ws.ping(token);
      const {pong} = await read();
      assert(pong?.equals(token), 'early response or altered pong during fragmented message');
      pongs++;
    }
    const {targetId} = await command('Target.createTarget', {url: 'about:blank'});
    const {sessionId} = await command('Target.attachToTarget', {targetId, flatten: true});
    assert(sessionId && targetId);
    await command('Runtime.enable', {}, sessionId);
    const encode = value => Buffer.from(JSON.stringify({
      id, method: 'Runtime.evaluate', params: {expression: JSON.stringify(value)}, sessionId
    }));
    async function echo(size, fragment = false) {
      phase = (fragment ? 'fragmented ' : 'single ') + size;
      id++;
      const prefix = String(id) + '🐬';
      const suffix = size > 512 ? '漢字é☀️"\\\n' + id : '';
      const available = size - encode(prefix + suffix).length;
      assert(available >= 0, 'command header too large for ' + size);
      const pattern = 'abc-' + id + '-xyz0123456789';
      const value = prefix + pattern.repeat(Math.ceil(available / pattern.length)).slice(0, available) + suffix;
      const wire = encode(value);
      assert.equal(wire.length, size);
      if (fragment) {
        // Split a 4-byte UTF-8 character and an escape sequence. Require each
        // pong before sending the continuation, even while waiting for FIN.
        const dolphin = wire.indexOf('🐬');
        const escape = wire.lastIndexOf('\\');
        const cuts = [1, dolphin + 1, dolphin + 2, dolphin + 3, 4096, 8193, escape + 1];
        let start = 0;
        for (const end of cuts) {
          assert(start < end && end < size);
          ws.send(wire.subarray(start, end), {binary: false, fin: false});
          await ping();
          start = end;
        }
        ws.send(wire.subarray(start), {binary: false, fin: true});
      } else {
        ws.send(wire, {binary: false});
      }
      const result = await reply(id, sessionId);
      assert.equal(result.result.type, 'string');
      assert(result.result.value === value, 'echo content changed at ' + phase);
      rows.push({bytes: size, fragments: fragment ? 8 : 1});
    }
    for (const size of [125,126,4095,4096,4097,65535,65536,131071,131072,131073,4194304]) {
      await echo(size);
    }
    await echo(125);
    await echo(16385, true);
    await echo(1048577, true);
    // Confirm a burst of small commands after large messages retains ordering.
    phase = 'burst';
    const burst = [];
    for (let i = 0; i < 32; i++) {
      const value = 'after-' + i + '✓';
      burst.push({id: ++id, value});
      ws.send(encode(value), {binary: false});
    }
    for (const item of burst) {
      const result = await reply(item.id, sessionId);
      assert.equal(result.result.value, item.value);
    }
    await ping();
    await command('Target.detachFromTarget', {sessionId});
    await command('Target.closeTarget', {targetId});
    assert.equal(replies, id);
    assert.equal(pongs, 15);
    assert.equal(inbox.length, 0);
    return {binary, rows, burst: burst.length, replies, pongs};
  } catch (e) {
    throw Object.assign(e, {evidence: {binary, phase, rows, stderr}});
  } finally {
    ws?.terminate();
    if (proc.pid && proc.exitCode === null && !proc.signalCode) {
      const exited = once(proc, 'exit').catch(() => {});
      try {
        process.kill(-proc.pid, 'SIGTERM');
        await Promise.race([exited, sleep(500, null, {ref: false})]);
      } catch {}
      if (proc.exitCode === null && !proc.signalCode) {
        try { process.kill(-proc.pid, 'SIGKILL'); } catch {}
        await exited;
      }
    }
  }
}

const runs = [];
try {
  for (const binary of binaries.reverse()) runs.push(await exercise(resolve(binary)));
  console.log(JSON.stringify({ok: true, runs}, null, 2));
} catch (e) {
  console.log(JSON.stringify({ok: false, runs, error: e.stack, ...e.evidence}, null, 2));
  process.exitCode = 1;
}
