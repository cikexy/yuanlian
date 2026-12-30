// Optional independent STUN listener. No device records or desktop traffic.
// One authenticated outbound WSS connection receives short-lived binding
// tickets, not ICE credentials. UDP validation happens here, not over WSS.
import crypto from 'node:crypto';
import { isIP } from 'node:net';
import { fileURLToPath } from 'node:url';
import { once } from 'node:events';
import { WebSocket } from 'ws';
import { Rendezvous } from './p2p.js';

function endpoint(value) {
  const parts = /^(\[[0-9a-fA-F:]+\]|[0-9.]+):(\d{1,5})$/.exec(value);
  if (!parts) throw Error('Expected IP:port for STUN node');
  const address = parts[1].replace(/[\[\]]/g, '');
  const port = Number(parts[2]);
  const family = isIP(address);
  if (!family || port < 1024 || port > 65535) throw Error('Invalid STUN node endpoint');
  return { family: 'IPv' + family, port };
}

export function nodeKeys(raw) {
  const result = new Map();
  if (!raw) return result;
  for (const item of raw.split(',')) {
    const [addr, key, ...extra] = item.trim().split('=');
    if (extra.length || !/^[a-f0-9]{64}$/.test(key ?? '') || result.has(addr)
        || result.size >= 4 || [...result.values()].some(n => n.key === key)) {
      throw Error('STUN_NODES requires up to four distinct IP:port=64hex entries');
    }
    result.set(addr, { ...endpoint(addr), key });
  }
  return result;
}

export function authorize(keys, headers) {
  const addr = headers['x-yuanlian-stun'];
  const node = keys?.get(addr);
  const auth = headers.authorization;
  if (!node || !/^Bearer [0-9a-f]{64}$/.test(auth ?? '')) return;
  if (crypto.timingSafeEqual(Buffer.from(node.key), Buffer.from(auth.slice(7)))) return addr;
}

// The node reports only a verified response for a ticket sent to this socket.
export function register(service, addr, ws) {
  const { family } = endpoint(addr);
  const tickets = new Map();
  const tick = setInterval(() => {
    if (!ws.alive) return ws.terminate();
    ws.alive = false;
    ws.ping();
  }, 12000);
  tick.unref();
  ws.alive = true;
  ws.on('pong', () => { ws.alive = true; });
  ws.on('error', () => ws.terminate());
  ws.on('close', () => {
    clearInterval(tick);
    tickets.clear();
    if (service.nodes.get(addr) === slot) service.nodes.delete(addr);
  });
  ws.on('message', data => {
    let msg;
    try { msg = JSON.parse(data); } catch { return; }
    const record = tickets.get(msg?.id);
    if (!record || !Number.isInteger(msg.port) || msg.port < 1024 || msg.port > 65535 ||
        'IPv' + isIP(msg.address) !== family || service.pending.get(msg.id) !== record) return;
    tickets.delete(msg.id);
    if (!record.verified) {
      record.verified = true;
      record.onVerified(msg.address, msg.port);
    }
  });
  const slot = {
    ws, family,
    issue(id, record) {
      if (record.family !== family || ws.readyState !== WebSocket.OPEN ||
          tickets.size >= 4096 || ws.bufferedAmount > 65536) return;
      tickets.set(id, record);
      ws.send(JSON.stringify({ id, key: record.key.toString('hex'), family }));
    },
    forget(id) { tickets.delete(id); },
  };
  service.nodes.get(addr)?.ws.terminate();
  service.nodes.set(addr, slot);
}

// Called with a loopback socket in integration tests.
export async function connectNode(service, target, addr, key) {
  const { family } = endpoint(addr);
  const url = new URL(target);
  if ((url.protocol !== 'wss:' && !(url.protocol === 'ws:' && url.hostname === '127.0.0.1')) ||
      url.username || url.password || !/^[a-f0-9]{64}$/.test(key ?? '')) throw Error('Invalid node settings');
  const ws = new WebSocket(new URL('/ws/stun-node', url), {
    headers: { 'X-Yuanlian-Stun': addr, Authorization: 'Bearer ' + key },
    handshakeTimeout: 5000, maxPayload: 512, perMessageDeflate: false, followRedirects: false,
  });
  let watchdog;
  const reset = () => {
    clearTimeout(watchdog);
    watchdog = setTimeout(() => ws.terminate(), 30000);
    watchdog.unref();
  };
  ws.on('ping', reset);
  ws.on('error', () => ws.terminate());
  ws.on('close', () => { clearTimeout(watchdog); service.pending.clear(); });
  ws.on('message', data => {
    let msg;
    try { msg = JSON.parse(data); } catch { return; }
    if (msg?.family !== family || !/^[a-f0-9]{24}$/.test(msg.id) ||
        !/^[a-f0-9]{64}$/.test(msg.key) || service.pending.size >= 8192) return;
    const proof = crypto.randomBytes(12).toString('hex');
    const state = { family, key: Buffer.from(msg.key, 'hex'), proof, remaining: 10,
      onVerified(address, port) {
        if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ id: msg.id, address, port }));
      }
    };
    service.pending.set(msg.id, state);
    service.pending.set(proof, state);
    setTimeout(() => {
      if (service.pending.get(msg.id) === state) service.pending.delete(msg.id);
      service.pending.delete(proof);
    }, 15000).unref();
  });
  await once(ws, 'open');
  reset();
  return ws;
}

async function main() {
  const addr = process.env.STUN_ENDPOINT;
  const { port, family } = endpoint(addr);
  const url = new URL(process.env.STUN_PRIMARY);
  if (url.protocol !== 'wss:' || !/^[a-f0-9]{64}$/.test(process.env.STUN_KEY ?? '')) {
    throw Error('STUN_PRIMARY requires WSS and STUN_KEY requires 64 lowercase hex characters');
  }
  const service = new Rendezvous();
  await service.listen(port, console, false, family);
  if (!service.port) throw Error('Cannot bind STUN port');
  for (;;) {
    try {
      const ws = await connectNode(service, url, addr, process.env.STUN_KEY);
      console.log('STUN listener connected');
      await once(ws, 'close');
    } catch { console.warn('STUN link unavailable'); }
    await new Promise(resolve => setTimeout(resolve, 3000));
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main().catch(() => { console.error('Check STUN node address, port and credentials'); process.exitCode = 1; });
}
