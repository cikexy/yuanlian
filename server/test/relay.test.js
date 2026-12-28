import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { Rendezvous } from '../src/p2p.js';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { WebSocket } from 'ws';
import { loadConfig } from '../src/config.js';
import { createYuanLianServer } from '../src/index.js';

const silentLogger = { info() {}, warn() {}, error() {} };

class Client {
  constructor(ws) {
    this.ws = ws;
    this.queue = [];
    this.waiters = [];
    this.closed = new Promise((resolve) => ws.on('close', (code, reason) => resolve({ code, reason: reason.toString() })));
    ws.on('message', (data, isBinary) => {
      const item = { data: isBinary ? Buffer.from(data) : data.toString('utf8'), isBinary };
      if (!isBinary) item.json = JSON.parse(item.data);
      const index = this.waiters.findIndex((waiter) => waiter.match(item));
      if (index >= 0) {
        const [waiter] = this.waiters.splice(index, 1);
        clearTimeout(waiter.timer);
        waiter.resolve(item);
      } else {
        this.queue.push(item);
      }
    });
    ws.on('error', () => {});
  }

  static async connect(url, options) {
    const ws = new WebSocket(url, options);
    const client = new Client(ws);
    await new Promise((resolve, reject) => {
      ws.once('open', resolve);
      ws.once('unexpected-response', (_req, res) => reject(Object.assign(new Error(`HTTP ${res.statusCode}`), { statusCode: res.statusCode })));
    });
    return client;
  }

  next(match = () => true, timeout = 2000) {
    const predicate = typeof match === 'string' ? (item) => item.json?.type === match : typeof match === 'function' ? match : () => true;
    const index = this.queue.findIndex(predicate);
    if (index >= 0) return Promise.resolve(this.queue.splice(index, 1)[0]);
    return new Promise((resolve, reject) => {
      const waiter = {
        match: predicate,
        resolve,
        timer: setTimeout(() => {
          this.waiters = this.waiters.filter((w) => w !== waiter);
          const error = new Error(`Timed out waiting for message; queued=${JSON.stringify(this.queue.map((q) => q.json || '<binary>'))}`);
          error.stack = `${error.message}\n    at Client.next (${new Error().stack.split('\n').slice(2, 5).join('\n')}`;
          reject(error);
        }, timeout),
      };
      this.waiters.push(waiter);
    });
  }

  async nextJson(type, timeout) {
    const item = await this.next(type, timeout);
    return item.json;
  }

  async nextBinary(timeout) {
    const item = await this.next((m) => m.isBinary, timeout);
    return item.data;
  }

  sendJson(payload) {
    this.ws.send(JSON.stringify(payload));
  }

  sendBinary(data) {
    this.ws.send(data, { binary: true });
  }

  close() {
    this.ws.close();
  }
}

async function makeServer(overrides = {}, dataDir) {
  const dir = dataDir || fs.mkdtempSync(path.join(os.tmpdir(), 'yuanlian-test-'));
  const config = loadConfig({
    port: 0,
    host: '127.0.0.1',
    dataDir: dir,
    logRequests: false,
    ...overrides,
  });
  const app = createYuanLianServer(config, { logger: silentLogger });
  const address = await app.start();
  const base = `127.0.0.1:${address.port}`;
  return {
    app,
    dir,
    base,
    controlUrl: (id) => `ws://${base}/ws/control?id=${encodeURIComponent(id)}`,
    agentUrl: `ws://${base}/ws/agent`,
    cleanup: async ({ keepDir = false } = {}) => {
      await app.close();
      if (!keepDir) fs.rmSync(dir, { recursive: true, force: true });
    },
  };
}

async function registerHost(env, overrides = {}) {
  const client = await Client.connect(env.agentUrl);
  client.sendJson({
    type: 'register',
    name: 'Test Mac',
    platform: 'macos',
    version: '0.1.0',
    ...overrides,
  });
  const registered = await client.nextJson('registered');
  return { client, id: registered.id, secret: registered.secret };
}

async function startSession(env, host, { password = 'secret-pass', name = 'Viewer', files = false, nativeHost = false, nativeViewer = false, p2p = false } = {}) {
  const ctrl = await Client.connect(env.controlUrl(host.id));
  const requesting = await ctrl.nextJson('requesting');
  const incoming = await host.client.nextJson('incoming');
  assert.equal(incoming.requestId, requesting.requestId);
  ctrl.sendJson({ type: 'auth', requestId: requesting.requestId, password, files, nativeVideo: nativeViewer, p2p });
  const auth = await host.client.nextJson('auth');
  assert.equal(auth.password, password);
  host.client.sendJson({ type: 'auth_result', requestId: auth.requestId, ok: true, files, nativeVideo: nativeHost, p2p });
  const connected = await ctrl.nextJson('connected');
  const peerConnected = await host.client.nextJson('peer_connected');
  return { ctrl, requestId: requesting.requestId, connected, peerConnected };
}

test('registration issues a stable 9-digit ID and persists it across restarts', async () => {
  const env = await makeServer();
  const first = await registerHost(env);
  assert.match(first.id, /^[1-9]\d{8}$/);
  assert.ok(first.secret.length >= 24);
  assert.equal(env.app.hub.stats().onlineHosts, 1);

  // A parallel identity with the same secret reuses the ID and replaces the old socket.
  const second = await registerHost(env, { id: first.id, secret: first.secret });
  assert.equal(second.id, first.id);
  assert.equal(second.secret, first.secret);
  const oldClose = await first.client.closed;
  assert.equal(oldClose.code, 4001);
  assert.equal(env.app.hub.stats().onlineHosts, 1);

  // Wrong secret must never be allowed to claim an existing ID.
  const impostor = await registerHost(env, { id: first.id, secret: 'wrong-secret' });
  assert.notEqual(impostor.id, first.id);

  second.client.close();
  impostor.client.close();
  await env.cleanup({ keepDir: true });

  const restarted = await makeServer({}, env.dir);
  const again = await registerHost(restarted, { id: first.id, secret: first.secret });
  assert.equal(again.id, first.id);
  assert.equal(again.secret, first.secret);
  assert.equal(restarted.app.registry.size(), 2);
  again.client.close();
  await restarted.cleanup();
  fs.rmSync(env.dir, { recursive: true, force: true });
});

test('complete session: auth, frames, input, ping, busy rejection and host kick', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const { ctrl, requestId, connected, peerConnected } = await startSession(env, host);
    assert.equal(connected.host.name, 'Test Mac');
    assert.equal(connected.host.platform, 'macos');
    assert.equal(peerConnected.requestId, requestId);
    assert.equal(env.app.hub.stats().activeSessions, 1);

    host.client.sendJson({ type: 'lan_video', requestId: 'old-session' });
    const offer = { type: 'lan_video', requestId, offer: { address: '192.168.1.9:50001' } };
    host.client.sendJson(offer);
    assert.deepEqual(await ctrl.nextJson('lan_video'), offer);

    const frame = Buffer.concat([Buffer.from('YLF1'), Buffer.from([0, 0, 0, 1]), Buffer.from([0xff, 0xd8, 0xff, 0xd9])]);
    host.client.sendBinary(frame);
    assert.deepEqual(await ctrl.nextBinary(), frame);

    ctrl.sendJson({ type: 'input', kind: 'mouse_move', x: 0.25, y: 0.75 });
    const move = await host.client.nextJson('input');
    assert.deepEqual(move, { type: 'input', kind: 'mouse_move', x: 0.25, y: 0.75 });

    ctrl.sendJson({ type: 'input', kind: 'bogus', x: 1 });
    ctrl.sendJson({ type: 'input', kind: 'text', text: '' });
    ctrl.sendJson({ type: 'input', kind: 'key', code: 'KeyA', action: 'down' });
    const key = await host.client.nextJson('input');
    assert.equal(key.code, 'KeyA');

    ctrl.sendJson({ type: 'ping', t: 12345 });
    const ping = await host.client.nextJson('ping');
    assert.equal(ping.t, 12345);
    host.client.sendJson({ type: 'pong', t: 12345 });
    const pong = await ctrl.nextJson('pong');
    assert.equal(pong.t, 12345);

    // A second viewer is rejected while a session is active.
    const busy = await Client.connect(env.controlUrl(host.id));
    const busyError = await busy.nextJson('error');
    assert.equal(busyError.code, 'host_busy');
    assert.equal((await busy.closed).code, 4005);

    // Host ends the session: viewer is told and closed, host stays online.
    host.client.sendJson({ type: 'kick' });
    const kicked = await ctrl.nextJson((m) => m.json?.type === 'error');
    assert.equal(kicked.code, 'disconnected_by_host');
    assert.equal((await host.client.nextJson('kicked')).requestId, requestId);
    assert.equal((await ctrl.closed).code, 4008);
    assert.equal(env.app.hub.stats().activeSessions, 0);

    // The host can accept a new viewer after kicking.
    await startSession(env, host, { password: 'another-pass' });
    assert.equal(env.app.hub.stats().activeSessions, 1);
    host.client.close();
  } finally {
    await env.cleanup();
  }
});

test('wrong passwords are rejected and the viewer is closed after five failures', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const ctrl = await Client.connect(env.controlUrl(host.id));
    const { requestId } = await ctrl.nextJson('requesting');
    await host.client.nextJson('incoming');

    for (let attempt = 1; attempt <= 4; attempt += 1) {
      ctrl.sendJson({ type: 'auth', requestId, password: `wrong-${attempt}` });
      const auth = await host.client.nextJson('auth');
      assert.equal(auth.password, `wrong-${attempt}`);
      host.client.sendJson({ type: 'auth_result', requestId, ok: false, reason: '密码错误' });
      const result = await ctrl.nextJson('auth_result');
      assert.deepEqual(result, { type: 'auth_result', ok: false, reason: '密码错误' });
    }

    ctrl.close();
    await host.client.nextJson('request_cancelled');
    await ctrl.closed;

    const ctrl2 = await Client.connect(env.controlUrl(host.id));
    const req2 = await ctrl2.nextJson('requesting');
    await host.client.nextJson('incoming');
    for (let attempt = 1; attempt <= 5; attempt += 1) {
      ctrl2.sendJson({ type: 'auth', requestId: req2.requestId, password: 'nope' });
      await host.client.nextJson('auth');
      host.client.sendJson({ type: 'auth_result', requestId: req2.requestId, ok: false, reason: '密码错误' });
      if (attempt < 5) await ctrl2.nextJson('auth_result');
    }
    const error = await ctrl2.nextJson('error');
    assert.equal(error.code, 'auth_failed');
    const closed = await ctrl2.closed;
    assert.equal(closed.code, 4003);
    const cancelled = await host.client.nextJson('request_cancelled');
    assert.equal(cancelled.requestId, req2.requestId);
    assert.equal(env.app.hub.stats().pending, 0);
    host.client.close();
  } finally {
    await env.cleanup();
  }
});

test('disconnects in both directions propagate cleanly and free the host', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);

    // Viewer leaves while paired -> host notified, can accept again.
    const first = await startSession(env, host);
    first.ctrl.close();
    const peerDisconnected = await host.client.nextJson('peer_disconnected');
    assert.equal(peerDisconnected.requestId, first.requestId);
    assert.equal(env.app.hub.stats().activeSessions, 0);

    // Host leaves while paired -> viewer receives host_offline and closes.
    const second = await startSession(env, host);
    host.client.close();
    const error = await second.ctrl.nextJson('error');
    assert.equal(error.code, 'host_offline');
    assert.equal((await second.ctrl.closed).code, 4004);
    assert.equal(env.app.hub.stats().onlineHosts, 0);
    assert.equal(env.app.hub.stats().activeSessions, 0);

    // New connections to the offline ID are rejected immediately.
    const offline = await Client.connect(env.controlUrl(host.id));
    assert.equal((await offline.nextJson('error')).code, 'host_offline');
    assert.equal((await offline.closed).code, 4004);
  } finally {
    await env.cleanup();
  }
});

test('pending request cancellation is forwarded to the host and host replacement evicts the old session', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const waiting = await Client.connect(env.controlUrl(host.id));
    const req = await waiting.nextJson('requesting');
    await host.client.nextJson('incoming');
    waiting.close();
    const cancelled = await host.client.nextJson('request_cancelled');
    assert.equal(cancelled.requestId, req.requestId);
    assert.equal(env.app.hub.stats().pending, 0);

    const session = await startSession(env, host);
    const replacement = await registerHost(env, { id: host.id, secret: host.secret });
    const err = await session.ctrl.nextJson('error');
    assert.equal(err.code, 'host_reconnected');
    assert.equal((await session.ctrl.closed).code, 4006);
    assert.equal((await host.client.closed).code, 4001);
    assert.equal(env.app.hub.stats().onlineHosts, 1);
    replacement.client.close();
  } finally {
    await env.cleanup();
  }
});

test('invalid IDs, cross-origin browsers and abusive connection rates are rejected at the edge', async () => {
  const env = await makeServer();
  try {
    const invalid = await Client.connect(env.controlUrl('abc'));
    assert.equal((await invalid.nextJson('error')).code, 'invalid_id');

    await assert.rejects(
      Client.connect(env.controlUrl('123456789'), { origin: 'https://evil.example' }),
      (error) => error.statusCode === 403,
    );
  } finally {
    await env.cleanup();
  }

  const env2 = await makeServer({ controlConnectionsPerMinute: 2 });
  try {
    await assert.rejects(
      Client.connect(env2.controlUrl('123456789'), { origin: 'https://evil.example' }),
      (error) => error.statusCode === 403,
    );
    const first = await Client.connect(env2.controlUrl('123456789'));
    assert.equal((await first.nextJson('error')).code, 'host_offline');
    await first.closed;
    const second = await Client.connect(env2.controlUrl('123456789'));
    assert.equal((await second.nextJson('error')).code, 'host_offline');
    await second.closed;
    await assert.rejects(
      Client.connect(env2.controlUrl('123456789')),
      (error) => error.statusCode === 429,
    );
  } finally {
    await env2.cleanup();
  }
});

test('forwards audio frames and clipboard text both ways with size limits', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const { ctrl } = await startSession(env, host);

    // Audio packets (YLA1) share the binary channel with YLF1 video frames.
    const audio = Buffer.concat([
      Buffer.from('YLA1'),
      Buffer.from([0, 0, 0, 1]),
      Buffer.from([0, 0, 0xbb, 0x80]),
      Buffer.from([0, 2, 0, 0]),
      Buffer.alloc(16 * 2, 0x11),
    ]);
    host.client.sendBinary(audio);
    assert.deepEqual(await ctrl.nextBinary(), audio);

    // Viewer -> host clipboard text.
    const toHost = '复制自控制端：'.repeat(200);
    ctrl.sendJson({ type: 'clipboard', text: toHost });
    const hostClip = await host.client.nextJson('clipboard');
    assert.deepEqual(hostClip, { type: 'clipboard', text: toHost });

    // Host -> viewer clipboard text larger than the old 16 KB control limit.
    const toViewer = '被控端原文🙂'.repeat(3300);
    assert.ok(toViewer.length > 16384 && toViewer.length <= 32768);
    host.client.sendJson({ type: 'clipboard', text: toViewer });
    const viewerClip = await ctrl.nextJson('clipboard');
    assert.equal(viewerClip.text, toViewer);

    // 32768 emoji are 65536 UTF-16 code units and must still pass the relay.
    const emoji = '🙂'.repeat(32768);
    ctrl.sendJson({ type: 'clipboard', text: emoji });
    assert.equal((await host.client.nextJson('clipboard')).text, emoji);

    // Over-limit/empty clipboard payloads and input text over 4096 chars are dropped.
    ctrl.sendJson({ type: 'clipboard', text: 'x'.repeat(65537) });
    ctrl.sendJson({ type: 'clipboard', text: '' });
    ctrl.sendJson({ type: 'input', kind: 'text', text: 'y'.repeat(4097) });
    ctrl.sendJson({ type: 'clipboard', text: 'marker-after-invalid' });
    assert.equal((await host.client.nextJson('clipboard')).text, 'marker-after-invalid');

    host.client.close();
  } finally {
    await env.cleanup();
  }
});

test('forwards whitelisted control center commands and notices', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const { ctrl } = await startSession(env, host);

    ctrl.sendJson({ type: 'control', action: 'next_monitor' });
    assert.deepEqual(await host.client.nextJson('control'), { type: 'control', action: 'next_monitor' });

    ctrl.sendJson({ type: 'control', action: 'quality', preset: 'balanced' });
    assert.deepEqual(await host.client.nextJson('control'), { type: 'control', action: 'quality', preset: 'balanced' });

    ctrl.sendJson({ type: 'control', action: 'visibility', active: 'no' });
    for (const active of [false, true]) {
      ctrl.sendJson({ type: 'control', action: 'visibility', active });
      assert.deepEqual(await host.client.nextJson('control'), { type: 'control', action: 'visibility', active });
    }

    // Unknown actions and out-of-range presets are dropped without reaching the host.
    ctrl.sendJson({ type: 'control', action: 'run_shell' });
    ctrl.sendJson({ type: 'control', action: 'quality', preset: 'ultra' });
    ctrl.sendJson({ type: 'control', action: 'quality', preset: 'auto', extra: 'ignored' });
    assert.deepEqual(await host.client.nextJson('control'), { type: 'control', action: 'quality', preset: 'auto' });

    host.client.sendJson({ type: 'control_status', action: 'monitor', ok: true, message: '已切换到显示器 2', displayIndex: 1 });
    const notice = await ctrl.nextJson('control_status');
    assert.equal(notice.message, '已切换到显示器 2');
    assert.equal(notice.displayIndex, 1);

    host.client.close();
  } finally {
    await env.cleanup();
  }
});

test('health endpoint reports version and live counters', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const response = await fetch(`http://${env.base}/api/health`);
    assert.equal(response.status, 200);
    const body = await response.json();
    assert.equal(body.ok, true);
    assert.equal(body.onlineHosts, 1);
    assert.equal(body.activeSessions, 0);
    assert.equal(response.headers.get('x-content-type-options'), 'nosniff');
    host.client.close();
  } finally {
    await env.cleanup();
  }
});

test('either endpoint can disable clipboard sync for both directions', async () => {
  for (const viewerEnabled of [true, false]) {
    const env = await makeServer();
    try {
      const host = await registerHost(env);
      const ctrl = await Client.connect(env.controlUrl(host.id));
      const { requestId } = await ctrl.nextJson('requesting');
      await host.client.nextJson('incoming');
      ctrl.sendJson({ type: 'hello', clipboard: viewerEnabled });
      ctrl.sendJson({ type: 'auth', requestId, password: 'pw' });
      await host.client.nextJson('auth');
      host.client.sendJson({ type: 'auth_result', requestId, ok: true, clipboard: !viewerEnabled });
      assert.equal((await ctrl.nextJson('connected')).clipboard, false);
      assert.equal((await host.client.nextJson('peer_connected')).clipboard, false);
      ctrl.sendJson({ type: 'clipboard', text: 'disabled' });
      ctrl.sendJson({ type: 'ping', t: 1 });
      await host.client.nextJson('ping');
      host.client.sendJson({ type: 'clipboard', text: 'disabled' });
      host.client.sendJson({ type: 'pong', t: 1 });
      await ctrl.nextJson('pong');
      for (const client of [host.client, ctrl]) {
        assert.ok(!client.queue.some(({ json }) => json?.type === 'clipboard'));
      }
    } finally { await env.cleanup(); }
  }
});

test('viewer hello is sanitized and forwarded with auth; connected includes host id', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env, { name: '办公室 Mac' });
    const ctrl = await Client.connect(env.controlUrl(host.id));
    ctrl.sendJson({
      type: 'hello',
      id: '952 897 884',
      name: '  家里的 Windows\u0007 ',
      platform: 'windows',
    });
    const requesting = await ctrl.nextJson('requesting');
    const incoming = await host.client.nextJson('incoming');
    assert.equal(incoming.requestId, requesting.requestId);

    ctrl.sendJson({ type: 'auth', requestId: requesting.requestId, password: 'pw' });
    const auth = await host.client.nextJson('auth');
    assert.deepEqual(auth.viewer, {
      id: '952 897 884',
      name: '家里的 Windows',
      platform: 'windows',
    });
    host.client.sendJson({ type: 'auth_result', requestId: auth.requestId, ok: true });
    const connected = await ctrl.nextJson('connected');
    assert.deepEqual(connected.host, { id: host.id, name: '办公室 Mac', platform: 'macos' });
    await host.client.nextJson('peer_connected');
  } finally {
    await env.cleanup();
  }
});

test('forwards binary clipboard images both ways and respects clipboard off', async () => {
  for (const clipboard of [true, false]) {
    const env = await makeServer();
    try {
      const host = await registerHost(env);
      const ctrl = await Client.connect(env.controlUrl(host.id));
      const { requestId } = await ctrl.nextJson('requesting');
      await host.client.nextJson('incoming');
      ctrl.sendJson({ type: 'hello', clipboard });
      ctrl.sendJson({ type: 'auth', requestId, password: 'pw' });
      await host.client.nextJson('auth');
      host.client.sendJson({ type: 'auth_result', requestId, ok: true, clipboard });
      assert.equal((await ctrl.nextJson('connected')).clipboard, clipboard);
      await host.client.nextJson('peer_connected');
      const image = Buffer.concat([Buffer.from('YLI1'), Buffer.from([0, 0, 0, 16, 0, 0, 0, 16]), Buffer.from([0x89, 0x50, 0x4e, 0x47, 1, 2, 3])]);
      ctrl.sendBinary(image);
      host.client.sendBinary(image);
      if (clipboard) {
        assert.deepEqual(await host.client.nextBinary(), image);
        assert.deepEqual(await ctrl.nextBinary(), image);
      } else {
        ctrl.sendJson({ type: 'ping', t: 1 });
        await host.client.nextJson('ping');
        host.client.sendJson({ type: 'pong', t: 1 });
        await ctrl.nextJson('pong');
        assert.ok(!host.client.queue.some(({ isBinary }) => isBinary));
        assert.ok(!ctrl.queue.some(({ isBinary }) => isBinary));
      }
    } finally { await env.cleanup(); }
  }
});

test('file messages require a paired session, mutual support, current request and bounded chunks', async () => {
  for (const files of [false, true]) {
    const env = await makeServer();
    try {
      const host = await registerHost(env);
      const { ctrl, requestId, connected, peerConnected } = await startSession(env, host, { files });
      assert.equal(connected.files, files);
      assert.equal(peerConnected.files, files);
      const offer = { type: 'file', requestId, data: { op: 'offer', id: 42, name: '测试.txt', size: 10 } };
      const chunk = { type: 'file', requestId, data: { op: 'chunk', id: 42, offset: 0, bytes: 'A'.repeat(131072) } };
      for (const [sender, receiver] of [[ctrl, host.client], [host.client, ctrl]]) {
        sender.sendJson({ ...offer, requestId: 'stale' });
        sender.sendJson({ ...offer, data: { op: 'unknown', id: 42 } });
        sender.sendJson({ ...chunk, data: { ...chunk.data, bytes: chunk.data.bytes + 'A' } });
        sender.sendJson(offer);
        if (files) {
          assert.deepEqual(await receiver.nextJson('file'), offer);
          sender.sendJson(chunk);
          assert.deepEqual(await receiver.nextJson('file'), chunk);
        } else {
          await assert.rejects(receiver.nextJson('file', 80));
        }
      }
    } finally {
      await env.cleanup();
    }
  }
});

test('P2P only signals two verified UDP returns, once, for the matching sockets', () => {
  const service = new Rendezvous();
  const configs = [], peers = [], replies = [];
  const dispose = service.pair((i,c) => { configs[i] = c; }, (i,peer) => peers.push([i,peer.port]));
  const socket = { send(bytes) { replies.push(bytes); } };
  function send(side, port, id, valid = true) {
    const header = Buffer.from('000100182112a442' + id, 'hex');
    const mac = crypto.createHmac('sha1', Buffer.from(configs[side].bindingKey)).update(header).digest();
    if (!valid) mac[0] ^= 1;
    service.receive(socket, Buffer.concat([header,Buffer.from('00080014','hex'),mac]),
      { family:'IPv4', address:'127.0.0.1', port });
  }
  send(0, 11000, configs[0].tickets.IPv4, false);
  assert.equal(replies.length, 0);
  for (let side = 0; side < 2; side++) {
    const port = 11000 + side;
    send(side, port, configs[side].tickets.IPv4);
    const proof = replies.at(-1).subarray(36,48).toString('hex');
    send(side, port + 100, proof);
    assert.equal(peers.length, 0);
    send(side, port, proof);
    send(side, port, proof);
  }
  assert.deepEqual(peers, [[0,11001],[1,11000]]);
  dispose();
  const count = replies.length;
  send(0, 11000, configs[0].tickets.IPv4);
  assert.equal(replies.length, count);
});

test('P2P requires approval, a live session and relay-verified addresses', async () => {
  const env = await makeServer();
  const rendezvous = env.app.hub.p2p;
  try {
    await rendezvous.listen(0, silentLogger, true);
    const host = await registerHost(env);
    const { ctrl, requestId, connected, peerConnected } = await startSession(env, host,
      { nativeHost: true, nativeViewer: true, p2p: true });
    assert.ok(connected.p2p && peerConnected.p2p);
    const certificate = Array(320).fill(1);
    host.client.sendJson({ type: 'p2p_offer', requestId: 'expired', certificate });
    host.client.sendJson({ type: 'p2p_peer', requestId, address: '127.0.0.1', port: 9999 });
    host.client.sendJson({ type: 'p2p_start', requestId });
    const offer = { type: 'p2p_offer', requestId, certificate };
    host.client.sendJson(offer);
    host.client.sendJson(offer);
    const a = await host.client.nextJson('p2p_start');
    const b = await ctrl.nextJson('p2p_start');
    assert.equal(b.requestId, requestId);
    assert.deepEqual(b.certificate, certificate);
    assert.deepEqual(a.config.local, b.config.remote);
    assert.deepEqual(a.config.token, b.config.token);
    assert.notEqual(a.config.tickets.IPv4, b.config.tickets.IPv4);
    assert.equal(rendezvous.pending.size, 8);
    await assert.rejects(ctrl.nextJson('p2p_peer', 80));
    ctrl.close();
    await host.client.nextJson('peer_disconnected');
    assert.equal(rendezvous.pending.size, 0);
  } finally {
    await env.cleanup();
  }
});

test('native video requires mutual support and the decoder can request JPEG', async () => {
  for (const [nativeHost, nativeViewer] of [[false,true], [true,false], [true,true]]) {
    const env = await makeServer();
    try {
      const host = await registerHost(env);
      const { ctrl, connected, peerConnected } = await startSession(env, host, { nativeHost, nativeViewer });
      const supported = nativeHost && nativeViewer;
      assert.equal(connected.p2p, false);
      assert.equal(connected.nativeVideo, supported);
      assert.equal(peerConnected.nativeVideo, supported);
      ctrl.sendJson({ type:'control', action:'video_fallback', extra:'ignored' });
      ctrl.sendJson({ type:'control', action:'next_monitor' });
      if (supported) {
        assert.deepEqual(await host.client.nextJson('control'), { type:'control', action:'video_fallback' });
      }
      assert.equal((await host.client.nextJson('control')).action, 'next_monitor');
    } finally {
      await env.cleanup();
    }
  }
});
