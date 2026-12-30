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
    controlUrl: (id) => `ws://${base}/ws/control?id=${encodeURIComponent(id)}&e2ee=1`,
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
    type: 'register', e2ee: 1,
    name: 'Test Mac',
    platform: 'macos',
    version: '0.1.0',
    ...overrides,
  });
  const registered = await client.nextJson('registered');
  return { client, id: registered.id, secret: registered.secret };
}

async function startSession(env, host, { clipboard = true, files = false, nativeHost = false, nativeViewer = false, p2p = false, hostMux = false, viewerMux = false } = {}) {
  const ctrl = await Client.connect(env.controlUrl(host.id));
  const requesting = await ctrl.nextJson('requesting');
  const incoming = await host.client.nextJson('incoming');
  assert.equal(incoming.requestId, requesting.requestId);
  assert.equal(requesting.e2ee, 1);
  const requestId = requesting.requestId;
  for (let step = 1; step <= 5; ++step) {
    const [from, to] = step % 2 ? [ctrl, host.client] : [host.client, ctrl];
    const data = JSON.stringify(['opaque-or-tls', step]);
    from.sendJson({ type: 'auth', requestId, data, files, nativeVideo: nativeViewer, p2p, mux: viewerMux, clipboard });
    assert.deepEqual(await to.nextJson('auth'), { type: 'auth', step, requestId, data });
  }
  const proof = 'A'.repeat(44);
  host.client.sendJson({ type: 'auth_result', requestId, proof, ok: true, files, nativeVideo: nativeHost, p2p, mux: hostMux, clipboard });
  const connected = await ctrl.nextJson('connected');
  assert.equal(connected.proof, proof);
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

test('complete session: auth, TLS records, busy rejection and host kick', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const { ctrl, requestId, connected, peerConnected } = await startSession(env, host);
    assert.equal(connected.host.name, 'Test Mac');
    assert.equal(connected.host.platform, 'macos');
    assert.equal(peerConnected.requestId, requestId);
    assert.equal(env.app.hub.stats().activeSessions, 1);

    const packet = Buffer.concat([Buffer.from([23, 3, 3, 0, 32]), Buffer.alloc(32, 77)]);
    host.client.sendBinary(packet);
    assert.deepEqual(await ctrl.nextBinary(), packet);
    ctrl.sendBinary(packet);
    assert.deepEqual(await host.client.nextBinary(), packet);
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
    await startSession(env, host);
    assert.equal(env.app.hub.stats().activeSessions, 1);
    host.client.close();
  } finally {
    await env.cleanup();
  }
});

test('legacy endpoints are rejected before a password is requested', async () => {
  const env = await makeServer();
  try {
    const old = await Client.connect(env.agentUrl);
    old.sendJson({ type: 'register' });
    assert.equal((await old.nextJson('error')).code, 'upgrade_required');
    assert.equal((await old.closed).code, 4009);
    const host = await registerHost(env);
    const ctrl = await Client.connect(env.controlUrl(host.id).split('&')[0]);
    assert.equal((await ctrl.nextJson('error')).code, 'upgrade_required');
    await assert.rejects(host.client.nextJson('incoming', 60));
  } finally { await env.cleanup(); }
});

test('raw passwords and premature approvals cannot open a session', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const ctrl = await Client.connect(env.controlUrl(host.id));
    const { requestId } = await ctrl.nextJson('requesting');
    host.client.sendJson({ type: 'auth_result', requestId, ok: true, proof: 'a'.repeat(44) });
    ctrl.sendJson({ type: 'auth', requestId, password: 'forbidden' });
    assert.equal((await ctrl.nextJson('error')).code, 'upgrade_required');
    await assert.rejects(host.client.nextJson('auth', 60));
    assert.equal(env.app.hub.stats().activeSessions, 0);
  } finally { await env.cleanup(); }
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

test('plaintext session data is discarded in both directions', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const { ctrl, requestId } = await startSession(env, host);
    for (const from of [ctrl, host.client]) {
      for (const type of ['clipboard', 'control', 'input', 'lan_video', 'file', 'ping', 'pong']) {
        from.sendJson({ type, requestId, text: 'private', kind: 'key', action: 'next_monitor' });
      }
      from.sendBinary(Buffer.from('YLI1-plaintext-screenshot'));
      from.sendBinary(Buffer.from('YLF1-plaintext-JPEG'));
    }
    await Promise.all([ctrl, host.client].map(c => assert.rejects(c.next(undefined, 90))));
  } finally { await env.cleanup(); }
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

test('wrong request, out-of-order and oversized handshake data are dropped', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    const ctrl = await Client.connect(env.controlUrl(host.id));
    const { requestId } = await ctrl.nextJson('requesting');
    await host.client.nextJson('incoming');
    host.client.sendJson({ type: 'auth', requestId, data: 'early' });
    ctrl.sendJson({ type: 'auth', requestId: 'stale', data: 'old' });
    ctrl.sendJson({ type: 'auth', requestId, data: 'x'.repeat(16385) });
    await Promise.all([ctrl, host.client].map(c => assert.rejects(c.next(undefined, 60))));
    ctrl.sendJson({ type: 'auth', requestId, data: 'valid' });
    assert.equal((await host.client.nextJson('auth')).data, 'valid');
    host.client.sendJson({ type: 'auth_result', requestId, ok: false, reason: 'denied' });
    assert.equal((await ctrl.nextJson('auth_result')).ok, false);
    assert.equal((await ctrl.closed).code, 4003);
    await host.client.nextJson('request_cancelled');
  } finally { await env.cleanup(); }
});

test('negotiated session capabilities are limited to mutual support', async () => {
  const env = await makeServer();
  try {
    const host = await registerHost(env);
    for (const enabled of [false, true]) {
      const {ctrl, connected, peerConnected} = await startSession(env, host, { files: enabled, clipboard: enabled });
      for (const e of [connected, peerConnected]) {
        assert.equal(e.files, enabled);
        assert.equal(e.clipboard, enabled);
      }
      ctrl.close();
      await host.client.nextJson('peer_disconnected');
    }
  } finally { await env.cleanup(); }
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
    assert.ok(!('token' in a.config) && !('token' in b.config));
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

test('JPEG-only sessions need mutual multiplexing support before P2P', async () => {
  for (const [hostMux, viewerMux] of [[true, false], [false, true], [true, true]]) {
    const env = await makeServer();
    try {
      await env.app.hub.p2p.listen(0, silentLogger, true);
      const host = await registerHost(env);
      const { ctrl, connected, peerConnected } = await startSession(env, host,
        { hostMux, viewerMux, p2p: true });
      assert.equal(connected.nativeVideo, false);
      assert.equal(connected.p2p, hostMux && viewerMux);
      assert.equal(peerConnected.p2p, connected.p2p);
      ctrl.close();
    } finally {
      await env.cleanup();
    }
  }
});

test('native video requires mutual support', async () => {
  for (const [nativeHost, nativeViewer] of [[false,true], [true,false], [true,true]]) {
    const env = await makeServer();
    try {
      const host = await registerHost(env);
      const { ctrl, connected, peerConnected } = await startSession(env, host, { nativeHost, nativeViewer });
      const supported = nativeHost && nativeViewer;
      assert.equal(connected.p2p, false);
      assert.equal(connected.nativeVideo, supported);
      assert.equal(peerConnected.nativeVideo, supported);
      ctrl.close();
    } finally {
      await env.cleanup();
    }
  }
});

test('only primary-issued cluster tickets register the same ID on a replica', async () => {
  const clusterKey = crypto.randomBytes(32).toString('hex');
  assert.throws(() => loadConfig({ replica: true, clusterKey: '' }));
  const primary = await makeServer({ clusterKey });
  const replica = await makeServer({ clusterKey, replica: true });
  try {
    const agent = await Client.connect(primary.agentUrl);
    agent.sendJson({ type: 'register', e2ee: 1 });
    const { id, ticket, secret } = await agent.nextJson('registered');
    assert.notEqual(ticket, secret);
    assert.equal(ticket.length, 43);
    const url = 'ws://' + replica.base + '/ws/replica';
    await assert.rejects(Client.connect(replica.agentUrl), { statusCode: 404 });
    for (const bad of [secret, 'a'.repeat(43), undefined]) {
      const reject = await Client.connect(url);
      reject.sendJson({ type: 'register', e2ee: 1, id, ticket: bad });
      assert.equal((await reject.nextJson('error')).code, 'invalid_ticket');
    }
    const secondary = await Client.connect(url);
    secondary.sendJson({ type: 'register', e2ee: 1, id, ticket });
    const reply = await secondary.nextJson('registered');
    assert.equal(reply.id, id);
    assert.equal(reply.secret, undefined);
    assert.equal(replica.app.hub.stats().registeredHosts, 0);
    const probe = await Client.connect('ws://' + replica.base + '/ws/probe?id=' + id);
    for (let i = 0; i < 3; i++) {
      probe.ws.send('?');
      assert.equal((await probe.nextJson('sample')).queued, 0);
    }
    probe.ws.send('?');
    assert.equal((await probe.nextBinary()).length, 16384);
    assert.equal(replica.app.hub.stats().pending, 0);
    assert.equal(secondary.queue.length, 0);
    probe.close();
    const { ctrl } = await startSession(replica, { id, client: secondary });
    ctrl.ws.close(4011, 'route_change');
    assert.equal((await secondary.nextJson('peer_disconnected')).interrupted, true);
    secondary.close();
    agent.close();
  } finally {
    await primary.cleanup();
    await replica.cleanup();
  }
});

test('independent STUN listeners require an allowlisted endpoint and matching secret', async () => {
  const addr = '127.0.0.1:3478';
  const secret = 'bc'.repeat(32);
  assert.throws(() => loadConfig({ stunNodes: addr + '=invalid' }));
  assert.throws(() => loadConfig({ stunNodes: addr + '=' + secret + ',127.0.0.1:3479=' + secret }));
  const env = await makeServer({ stunNodes: addr + '=' + secret });
  try {
    const join = (endpoint, key) => Client.connect('ws://' + env.base + '/ws/stun-node', {
      headers: { 'X-Yuanlian-Stun': endpoint, Authorization: 'Bearer ' + key }
    });
    await assert.rejects(join(addr, 'a'.repeat(64)), { statusCode: 403 });
    await assert.rejects(join('127.0.0.1:9999', secret), { statusCode: 403 });
    const client = await join(addr, secret);
    const configs = [], results = [];
    const dispose = env.app.hub.p2p.pair((i,c) => { configs[i] = c; }, (i,p) => results.push(p));
    assert.deepEqual(configs[0].nodes, [addr]);
    assert.ok(!JSON.stringify(configs).includes(secret));
    const first = await client.next(() => true);
    assert.deepEqual(Object.keys(first.json).sort(), ['family','id','key']);
    dispose();
    client.sendJson({ id:first.json.id, address:'127.0.0.1', port:3333 });
    client.close();
    await client.closed;
    assert.deepEqual(results, []);
    assert.equal(env.app.hub.p2p.pending.size, 0);
  } finally {
    await env.cleanup();
  }
});
