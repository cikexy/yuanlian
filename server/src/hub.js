import { authorize, register } from './stun-node.js';
import crypto from 'node:crypto';
import { WebSocket, WebSocketServer } from 'ws';
import { isValidHostId } from './registry.js';
import { Rendezvous } from './p2p.js';

// Application data is an ordered TLS 1.3 stream. Only endpoints can
// classify frames. Never drop a record: disconnect a stalled peer instead.
const MAX_QUEUED = 40 * 1024 * 1024;
const MAX_SIGNAL = 24 * 1024;
function forwardRecord(ws, data) {
  if (ws.readyState !== WebSocket.OPEN || data.length < 22
    || data[0] !== 23 || data[1] !== 3 || data[2] !== 3) return;
  if (ws.bufferedAmount > MAX_QUEUED) { ws.terminate(); return; }
  try { ws.send(data, { binary: true }); } catch { ws.terminate(); }
}

function handshake(ctrl, msg, fromHost) {
  if (!ctrl || ctrl.state !== 'pending' || ctrl.id !== msg.requestId
    || ctrl.step >= 5 || (ctrl.step % 2 === 1) !== fromHost
    || typeof msg.data !== 'string' || !msg.data.length || msg.data.length > 16384
    || 'password' in msg) return;
  if (!ctrl.step) {
    ctrl.files = msg.files === true;
    ctrl.nativeVideo = msg.nativeVideo === true;
    ctrl.p2p = msg.p2p === true;
    ctrl.mux = msg.mux === true;
    ctrl.clipboard = msg.clipboard === true;
  }
  ctrl.step += 1;
  sendJson(fromHost ? ctrl.ws : ctrl.host.ws,
    { type: 'auth', requestId: ctrl.id, data: msg.data, step: ctrl.step });
}

class SlidingWindowLimiter {
  constructor(limit, windowMs) {
    this.limit = limit;
    this.windowMs = windowMs;
    this.hits = new Map();
  }

  allow(key) {
    const now = Date.now();
    const cutoff = now - this.windowMs;
    const list = (this.hits.get(key) || []).filter((ts) => ts > cutoff);
    if (list.length >= this.limit) {
      this.hits.set(key, list);
      return false;
    }
    list.push(now);
    this.hits.set(key, list);
    if (this.hits.size > 10_000) this.#prune(now);
    return true;
  }

  #prune(now) {
    const cutoff = now - this.windowMs;
    for (const [key, list] of this.hits) {
      if (!list.length || list[list.length - 1] <= cutoff) this.hits.delete(key);
    }
  }
}

function sendJson(ws, payload) {
  if (!ws || ws.readyState !== WebSocket.OPEN) return false;
  try {
    ws.send(JSON.stringify(payload));
    return true;
  } catch {
    return false;
  }
}

function rawHttpError(socket, status, message) {
  const body = JSON.stringify({ error: message });
  socket.write(
    `HTTP/1.1 ${status} ${message}\r\n`
    + 'Content-Type: application/json; charset=utf-8\r\n'
    + `Content-Length: ${Buffer.byteLength(body)}\r\n`
    + 'Connection: close\r\n\r\n'
    + body,
  );
  socket.destroy();
}

function normalizeIp(address = '') {
  if (address.startsWith('::ffff:')) return address.slice(7);
  if (address === '::1') return '127.0.0.1';
  return address;
}

function textField(value, maxLength) {
  if (typeof value !== 'string') return '';
  return [...value.replace(/[\u0000-\u001f\u007f]/g, '').trim()].slice(0, maxLength).join('');
}

export class Hub {
  constructor(config, registry, logger = console) {
    this.config = config;
    this.registry = registry;
    this.logger = logger;
    this.hosts = new Map();
    this.controls = new Map();
    this.probes = new Set();
    this.probeLimiter = new SlidingWindowLimiter(180, 60_000);
    this.p2p = new Rendezvous();
    this.stunWss = new WebSocketServer({ noServer: true, maxPayload: 512, perMessageDeflate: false, clientTracking: false });
    this.controlLimiter = new SlidingWindowLimiter(config.controlConnectionsPerMinute, 60_000);
    this.agentLimiter = new SlidingWindowLimiter(config.agentConnectionsPerMinute, 60_000);
    this.wss = new WebSocketServer({
      noServer: true,
      maxPayload: config.maxPayloadBytes,
      perMessageDeflate: false,
      clientTracking: false,
    });
    this.heartbeatTimer = setInterval(() => this.#heartbeat(), config.heartbeatMs);
    this.heartbeatTimer.unref?.();
  }

  stats() {
    let activeSessions = 0;
    let pending = 0;
    for (const host of this.hosts.values()) {
      if (host.controller) activeSessions += 1;
      if (host.pending) pending += 1;
    }
    return {
      onlineHosts: this.hosts.size,
      activeSessions,
      pending,
      registeredHosts: this.registry.size(),
    };
  }

  handleUpgrade(req, socket, head) {
    let url;
    try {
      url = new URL(req.url, 'http://localhost');
    } catch {
      rawHttpError(socket, 400, 'Bad Request');
      return;
    }

    const ip = this.#clientIp(req);

    if (url.pathname === '/ws/stun-node') {
      const addr = authorize(this.config.stunNodes, req.headers);
      if (!addr || req.headers.origin || !this.agentLimiter.allow(ip)) {
        rawHttpError(socket, 403, 'Forbidden');
        return;
      }
      this.stunWss.handleUpgrade(req, socket, head, ws => register(this.p2p, addr, ws));
      return;
    }

    if (url.pathname === '/ws/probe') {
      if (!this.#originAllowed(req) || !this.probeLimiter.allow(ip) || this.probes.size >= 512) {
        rawHttpError(socket, 429, 'Too Many Requests');
        return;
      }
      this.wss.handleUpgrade(req, socket, head, ws => this.#probe(ws, url.searchParams.get('id')));
      return;
    }

    if (url.pathname === (this.config.replica ? '/ws/replica' : '/ws/agent')) {
      if (!this.agentLimiter.allow(ip)) {
        rawHttpError(socket, 429, 'Too Many Requests');
        return;
      }
      this.wss.handleUpgrade(req, socket, head, (ws) => this.#onAgent(ws, req, url, ip));
      return;
    }

    if (url.pathname === '/ws/control') {
      if (!this.#originAllowed(req)) {
        rawHttpError(socket, 403, 'Forbidden');
        return;
      }
      if (!this.controlLimiter.allow(ip)) {
        rawHttpError(socket, 429, 'Too Many Requests');
        return;
      }
      this.wss.handleUpgrade(req, socket, head, (ws) => this.#onControl(ws, req, url, ip));
      return;
    }

    rawHttpError(socket, 404, 'Not Found');
  }

  close() {
    for (const ws of this.probes) ws.terminate();
    this.p2p.close();
    this.stunWss.close();
    clearInterval(this.heartbeatTimer);
    for (const ctrl of this.controls.values()) {
      clearTimeout(ctrl.authTimer);
      try { ctrl.ws.close(1001, 'server_shutdown'); } catch { /* ignore */ }
    }
    for (const host of this.hosts.values()) {
      try { host.ws.close(1001, 'server_shutdown'); } catch { /* ignore */ }
    }
    this.wss.close();
  }

  #clientIp(req) {
    if (this.config.trustProxy) {
      const forwarded = req.headers['x-forwarded-for'];
      if (typeof forwarded === 'string' && forwarded.trim()) {
        return normalizeIp(forwarded.split(',')[0].trim());
      }
    }
    return normalizeIp(req.socket.remoteAddress || 'unknown');
  }

  #originAllowed(req) {
    const origin = req.headers.origin;
    if (!origin) return true;
    const allowed = this.config.allowedOrigins;
    if (allowed.includes('*') || allowed.includes(origin)) return true;
    try {
      return new URL(origin).host === req.headers.host;
    } catch {
      return false;
    }
  }

  #heartbeat() {
    for (const host of this.hosts.values()) this.#checkAlive(host.ws);
    for (const ctrl of this.controls.values()) this.#checkAlive(ctrl.ws);
  }

  #checkAlive(ws) {
    if (ws.isAlive === false) {
      ws.terminate();
      return;
    }
    ws.isAlive = false;
    try { ws.ping(); } catch { /* socket is going away */ }
  }

  // Probes never allocate a controller or reserve the host for authentication.
  // A ping through the agent socket measures both legs, even during a session.
  #probe(ws, id) {
    const host = id === null ? null : this.hosts.get(id);
    this.probes.add(ws);
    const timeout = setTimeout(() => ws.terminate(), 4500);
    let pending = null;
    let count = 0;
    const reply = () => {
      if (ws.readyState !== WebSocket.OPEN) return;
      pending = null;
      if (count === 4) ws.send(Buffer.alloc(16384));
      else sendJson(ws, { type: 'sample', queued: host?.ws.bufferedAmount ?? 0 });
    };
    const pong = data => {
      if (pending && data.equals(pending)) reply();
    };
    ws.on('error', () => ws.terminate());
    ws.once('close', () => {
      clearTimeout(timeout);
      this.probes.delete(ws);
      host?.ws.off('pong', pong);
    });
    if (id !== null && (!host || host.ws.readyState !== WebSocket.OPEN ||
        host.ws.listenerCount('pong') >= 8)) {
      ws.close(4004, 'unavailable');
      return;
    }
    host?.ws.on('pong', pong);
    ws.on('message', (data, binary) => {
      if (binary || data.length !== 1 || data[0] !== 63 || ++count > 4) {
        ws.terminate();
        return;
      }
      if (!host) return reply();
      if (host.ws.readyState !== WebSocket.OPEN) return ws.terminate();
      pending = crypto.randomBytes(16);
      host.ws.ping(pending);
    });
  }

  #ticket(id) {
    return crypto.createHmac('sha256', Buffer.from(this.config.clusterKey, 'hex'))
      .update('yuanlian-replica-v1:' + id).digest('base64url');
  }

  // ---------------------------------------------------------------- agent side

  #onAgent(ws, req, _url, ip) {
    ws.isAlive = true;
    ws.on('pong', () => { ws.isAlive = true; });
    ws.on('error', () => { /* close handler cleans up */ });

    let host = null;
    const registrationTimer = setTimeout(() => {
      if (!host) {
        try { ws.close(4000, 'registration_timeout'); } catch { /* ignore */ }
      }
    }, 15_000);
    registrationTimer.unref?.();

    ws.on('message', (data, isBinary) => {
      if (!host) {
        if (isBinary || data.length > MAX_SIGNAL) return;
        let msg;
        try { msg = JSON.parse(data.toString('utf8')); } catch { return; }
        if (!msg || msg.type !== 'register') return;
        clearTimeout(registrationTimer);
        if (msg.e2ee !== 1) {
          sendJson(ws, { type: 'error', code: 'upgrade_required', message: '请升级到 v0.15.0 或更高版本' });
          ws.close(4009, 'upgrade_required');
          return;
        }
        host = this.#registerHost(ws, ip, msg);
        return;
      }

      if (isBinary) {
        if (host.controller) forwardRecord(host.controller.ws, data);
        return;
      }
      if (data.length > MAX_SIGNAL) return;
      let msg;
      try { msg = JSON.parse(data.toString('utf8')); } catch { return; }
      if (!msg || typeof msg.type !== 'string') return;
      this.#fromHost(host, msg);
    });

    ws.on('close', () => {
      clearTimeout(registrationTimer);
      if (host) this.#hostClosed(host);
    });
  }

  #registerHost(ws, ip, msg) {
    const replica = this.config.replica;
    if (replica && (!isValidHostId(msg.id) || typeof msg.ticket !== 'string'
      || !/^[A-Za-z0-9_-]{43}$/.test(msg.ticket)
      || !crypto.timingSafeEqual(Buffer.from(msg.ticket), Buffer.from(this.#ticket(msg.id))))) {
      sendJson(ws, { type: 'error', code: 'invalid_ticket', message: '备用中继凭据无效，请检查集群配置' });
      ws.close(4003, 'invalid_ticket');
      return null;
    }
    const credentials = replica ? { id: msg.id, reused: true } : this.registry.register(
      typeof msg.id === 'string' ? msg.id : null,
      typeof msg.secret === 'string' ? msg.secret : null,
    );

    const previous = this.hosts.get(credentials.id);
    if (previous) this.#evictHost(previous, 4001, 'replaced');

    const host = {
      id: credentials.id,
      ws,
      ip,
      name: textField(msg.name, 48) || `设备 ${credentials.id.slice(-4)}`,
      platform: textField(msg.platform, 32) || 'unknown',
      version: textField(msg.version, 24),
      connectedAt: Date.now(),
      pending: null,
      controller: null,
    };
    this.hosts.set(host.id, host);

    const ticket = !replica && this.config.clusterKey ? this.#ticket(host.id) : undefined;
    sendJson(ws, { type: 'registered', e2ee: 1, id: host.id, secret: credentials.secret, ticket, replica });
    this.logger.info?.(`[hub] host online id=${host.id} ip=${ip} platform=${host.platform} reused=${credentials.reused}`);
    return host;
  }

  #fromHost(host, msg) {
    if (msg.type === 'auth') return handshake(host.pending, msg, true);
    if (msg.type === 'auth_result') {
      this.#handleAuthResult(host, msg);
      return;
    }

    if (msg.type === 'kick') {
      if (host.controller) {
        const ctrl = host.controller;
        host.controller = null;
        ctrl.host = null;
        ctrl.state = 'closing';
        this.#failControl(ctrl, 4008, 'disconnected_by_host', '控端已断开连接');
        sendJson(host.ws, { type: 'kicked', requestId: ctrl.id });
        this.logger.info?.(`[hub] host kicked controller host=${host.id}`);
      }
      return;
    }

    if (!host.controller) return;
    const ctrl = host.controller;
    if (msg.type === 'p2p_offer') {
      if (!ctrl.p2p || ctrl.disposeP2P || ctrl.state !== 'paired'
          || msg.requestId !== ctrl.id || !Array.isArray(msg.certificate)
          || msg.certificate.length < 128 || msg.certificate.length > 2048
          || !msg.certificate.every(n => Number.isInteger(n) && n >= 0 && n <= 255)) return;
      const sockets = [host.ws, ctrl.ws];
      ctrl.disposeP2P = this.p2p.pair(
        (i, config) => sendJson(sockets[i], { type: 'p2p_start', requestId: ctrl.id, config,
          certificate: i === 1 ? msg.certificate : undefined }),
        (i, peer) => {
          if (ctrl.host === host && host.controller === ctrl && ctrl.state === 'paired') {
            sendJson(sockets[i], { type: 'p2p_peer', requestId: ctrl.id, ...peer });
          }
        });
      return;
    }
  }

  #handleAuthResult(host, msg) {
    const ctrl = host.pending;
    if (!ctrl || msg.requestId !== ctrl.id) return;
    if (msg.ok === true && (ctrl.step !== 5 || typeof msg.proof !== 'string' || msg.proof.length !== 44)) return;

    if (msg.ok === true) {
      if (host.controller) {
        this.#failControl(ctrl, 4005, 'host_busy', '该设备正在被其他控端控制，请稍后再试');
        return;
      }
      clearTimeout(ctrl.authTimer);
      host.pending = null;
      host.controller = ctrl;
      ctrl.host = host;
      ctrl.state = 'paired';
      ctrl.files = ctrl.files && msg.files === true;
      ctrl.nativeVideo = ctrl.nativeVideo && msg.nativeVideo === true;
      ctrl.mux = ctrl.mux && msg.mux === true;
      ctrl.p2p = Boolean(this.p2p.port && (ctrl.nativeVideo || ctrl.mux) && ctrl.p2p && msg.p2p === true);
      ctrl.clipboard = ctrl.clipboard !== false && msg.clipboard !== false;
      sendJson(ctrl.ws, {
        type: 'connected', proof: msg.proof,
        files: ctrl.files,
        nativeVideo: ctrl.nativeVideo,
        p2p: ctrl.p2p,
        clipboard: ctrl.clipboard,
        requestId: ctrl.id,
        host: { id: host.id, name: host.name, platform: host.platform },
      });
      sendJson(host.ws, { type: 'peer_connected', nativeVideo: ctrl.nativeVideo, p2p: ctrl.p2p, files: ctrl.files, requestId: ctrl.id, clipboard: ctrl.clipboard });
      this.logger.info?.(`[hub] session start host=${host.id} controller=${ctrl.id}`);
      return;
    }

    const reason = textField(msg.reason, 120) || '认证失败';
    sendJson(ctrl.ws, { type: 'auth_result', ok: false, reason });
    ctrl.state = 'closing';
    ctrl.ws.close(4003, 'auth_failed');
  }

  #hostClosed(host) {
    if (this.hosts.get(host.id) !== host) return;
    this.hosts.delete(host.id);

    if (host.pending) {
      const ctrl = host.pending;
      host.pending = null;
      clearTimeout(ctrl.authTimer);
      ctrl.host = null;
      ctrl.state = 'closing';
      this.#failControl(ctrl, 4004, 'host_offline', '被控设备已离线');
    }
    if (host.controller) {
      const ctrl = host.controller;
      host.controller = null;
      ctrl.host = null;
      ctrl.state = 'closing';
      this.#failControl(ctrl, 4004, 'host_offline', '被控设备已离线，连接已断开');
    }
    this.logger.info?.(`[hub] host offline id=${host.id}`);
  }

  /** Remove an existing host (reconnect with same identity, or shutdown). */
  #evictHost(host, closeCode, reason) {
    if (this.hosts.get(host.id) === host) this.hosts.delete(host.id);

    if (host.pending) {
      const ctrl = host.pending;
      host.pending = null;
      clearTimeout(ctrl.authTimer);
      ctrl.host = null;
      ctrl.state = 'closing';
      this.#failControl(ctrl, 4004, 'host_offline', '被控设备连接已重置，请重试');
    }
    if (host.controller) {
      const ctrl = host.controller;
      host.controller = null;
      ctrl.host = null;
      ctrl.state = 'closing';
      this.#failControl(ctrl, 4006, 'host_reconnected', '被控设备已重新连接，请重新建立会话');
    }
    try { host.ws.close(closeCode, reason); } catch { /* ignore */ }
  }

  // -------------------------------------------------------------- control side

  #onControl(ws, req, url, ip) {
    const targetId = url.searchParams.get('id') || '';
    const ctrl = {
      id: crypto.randomUUID(),
      ws,
      ip,
      targetId,
      host: null,
      state: 'new',
      step: 0,
      authTimer: null,
      connectedAt: Date.now(),
    };
    this.controls.set(ctrl.id, ctrl);

    ws.isAlive = true;
    ws.on('pong', () => { ws.isAlive = true; });
    ws.on('error', () => { /* close handler cleans up */ });
    ws.on('close', code => this.#detachController(ctrl, code === 1006 || code === 4011));
    ws.on('message', (data, isBinary) => this.#fromControl(ctrl, data, isBinary));

    if (url.searchParams.get('e2ee') !== '1') {
      this.#failControl(ctrl, 4009, 'upgrade_required', '请升级到 v0.15.0 或更高版本');
      return;
    }
    if (!isValidHostId(targetId)) {
      this.#failControl(ctrl, 4000, 'invalid_id', '设备 ID 格式不正确');
      return;
    }
    const host = this.hosts.get(targetId);
    if (!host || host.ws.readyState !== WebSocket.OPEN) {
      this.#failControl(ctrl, 4004, 'host_offline', '被控设备不在线，请确认 ID 和设备状态');
      return;
    }
    if (host.controller || host.pending) {
      this.#failControl(ctrl, 4005, 'host_busy', '该设备正忙，请稍后再试');
      return;
    }

    host.pending = ctrl;
    ctrl.host = host;
    ctrl.state = 'pending';
    ctrl.authTimer = setTimeout(() => {
      if (ctrl.state !== 'pending') return;
      host.pending = null;
      ctrl.host = null;
      ctrl.state = 'closing';
      sendJson(host.ws, { type: 'request_cancelled', requestId: ctrl.id });
      this.#failControl(ctrl, 4010, 'auth_timeout', '连接请求超时，请重试');
    }, this.config.pendingTimeoutMs);
    ctrl.authTimer.unref?.();

    sendJson(ctrl.ws, { type: 'requesting', e2ee: 1, requestId: ctrl.id });
    sendJson(host.ws, { type: 'incoming', requestId: ctrl.id });
  }

  #fromControl(ctrl, data, isBinary) {
    if (isBinary) {
      if (ctrl.state === 'paired' && ctrl.host?.controller === ctrl) forwardRecord(ctrl.host.ws, data);
      return;
    }
    if (data.length > MAX_SIGNAL || ctrl.state !== 'pending' || ctrl.host?.pending !== ctrl) return;
    let msg;
    try { msg = JSON.parse(data.toString('utf8')); } catch { return; }
    if (msg?.type !== 'auth') return;
    if ('password' in msg) {
      this.#failControl(ctrl, 4009, 'upgrade_required', '禁止明文密码');
      return;
    }
    handshake(ctrl, msg, false);
  }

  #detachController(ctrl, interrupted) {
    clearTimeout(ctrl.authTimer);
    this.controls.delete(ctrl.id);
    ctrl.disposeP2P?.();
    const host = ctrl.host;
    ctrl.host = null;
    if (!host) {
      ctrl.state = 'closed';
      return;
    }
    if (host.pending === ctrl) {
      host.pending = null;
      sendJson(host.ws, { type: 'request_cancelled', requestId: ctrl.id });
    } else if (host.controller === ctrl) {
      host.controller = null;
      sendJson(host.ws, { type: 'peer_disconnected', requestId: ctrl.id, ...(interrupted ? { interrupted } : {}) });
      this.logger.info?.(`[hub] session end host=${host.id} controller=${ctrl.id}`);
    }
    ctrl.state = 'closed';
  }

  #failControl(ctrl, closeCode, errorCode, message) {
    ctrl.disposeP2P?.();
    if (ctrl.state !== 'closing') ctrl.state = 'closing';
    clearTimeout(ctrl.authTimer);
    const open = ctrl.ws.readyState === WebSocket.OPEN;
    if (open) {
      sendJson(ctrl.ws, { type: 'error', code: errorCode, message });
      try { ctrl.ws.close(closeCode, errorCode); } catch { /* ignore */ }
    } else {
      try { ctrl.ws.terminate(); } catch { /* ignore */ }
    }
  }
}
