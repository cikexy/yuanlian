import crypto from 'node:crypto';
import { WebSocket, WebSocketServer } from 'ws';
import { isValidHostId } from './registry.js';
import { Rendezvous } from './p2p.js';

// 4K JPEG frames can be a few MB each; keep enough socket headroom for them
// while still dropping video under sustained backpressure (never buffering unbounded).
const MAX_BUFFERED_FRAMES = 8 * 1024 * 1024;
// Generous ceiling for host -> viewer JSON (clipboard, pong, status). Input
// text is still capped separately at 4096 characters.
const MAX_CONTROL_TEXT = 256 * 1024;
const FILE_OPS = new Set(['offer', 'accept', 'chunk', 'ack', 'finish', 'saved', 'cancel']);
function fileMessage(msg, ctrl) {
  const data = msg.data;
  if (!ctrl.files || msg.requestId !== ctrl.id || !FILE_OPS.has(data?.op)
      || !Number.isInteger(data.id) || data.id < 0 || data.id > 0xffffffff) return false;
  if (data.op === 'chunk') return typeof data.bytes === 'string' && data.bytes.length <= 131072;
  return JSON.stringify(data).length <= 1024;
}
const MAX_INPUT_TEXT = 4096;
// 32768 Unicode characters can be up to 65536 UTF-16 code units in JS.
const MAX_CLIPBOARD_CHARS = 64 * 1024;
// YLI1 = clipboard image (PNG). Kept below the 32 MB WebSocket payload limit.
const CLIPBOARD_IMAGE_MAGIC = Buffer.from('YLI1');
const MAX_CLIPBOARD_IMAGE_BYTES = 24 * 1024 * 1024;
const MAX_AUTH_ATTEMPTS = 5;
const MAX_PASSWORD_LENGTH = 128;
const INPUT_KINDS = new Set(['mouse_move', 'mouse_button', 'wheel', 'key', 'text']);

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
  return value.replace(/[\u0000-\u001f\u007f]/g, '').trim().slice(0, maxLength);
}

export class Hub {
  constructor(config, registry, logger = console) {
    this.config = config;
    this.registry = registry;
    this.logger = logger;
    this.hosts = new Map();
    this.controls = new Map();
    this.p2p = new Rendezvous();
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

    if (url.pathname === '/ws/agent') {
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
    this.p2p.close();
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
        if (isBinary) return;
        let msg;
        try { msg = JSON.parse(data.toString('utf8')); } catch { return; }
        if (!msg || msg.type !== 'register') return;
        clearTimeout(registrationTimer);
        host = this.#registerHost(ws, ip, msg);
        return;
      }

      if (isBinary) {
        this.#fromHostBinary(host, data);
        return;
      }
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
    const credentials = this.registry.register(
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

    sendJson(ws, { type: 'registered', id: host.id, secret: credentials.secret });
    this.logger.info?.(`[hub] host online id=${host.id} ip=${ip} platform=${host.platform} reused=${credentials.reused}`);
    return host;
  }

  #fromHost(host, msg) {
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
      if (!ctrl.p2p || ctrl.disposeP2P || ctrl.state !== 'paired' || !ctrl.nativeVideo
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
    if (msg.type === 'p2p_start' || msg.type === 'p2p_peer' || msg.type === 'connected') return;
    if (msg.type === 'lan_video' && msg.requestId !== ctrl.id) return;
    if (msg.type === 'file' && !fileMessage(msg, ctrl)) return;
    if (msg.type === 'clipboard' && (!ctrl.clipboard || typeof msg.text !== 'string'
      || !msg.text.length || msg.text.length > MAX_CLIPBOARD_CHARS)) return;
    if (msg.type === 'pong') {
      sendJson(ctrl.ws, { type: 'pong', t: msg.t });
      return;
    }

    // Forward small control/status JSON from host to the paired viewer.
    const encoded = JSON.stringify(msg);
    if (encoded.length > MAX_CONTROL_TEXT) return;
    if (ctrl.ws.readyState === WebSocket.OPEN) {
      try { ctrl.ws.send(encoded); } catch { /* close handler cleans up */ }
    }
  }

  #fromHostBinary(host, data) {
    const ctrl = host.controller;
    if (!ctrl || ctrl.ws.readyState !== WebSocket.OPEN) return;
    // YLF1 = JPEG video frame, YLA1 = PCM system-audio packet. Only video is
    // dropped under backpressure; audio packets are tiny and keep flowing so
    // sound never cuts out just because the video link is congested.
    const isAudio = data.length >= 4
      && data[0] === 0x59 && data[1] === 0x4c && data[2] === 0x41 && data[3] === 0x31;
    const isClipboardImage = data.length >= 4 && data.subarray(0, 4).equals(CLIPBOARD_IMAGE_MAGIC);
    if (isClipboardImage && (!ctrl.clipboard || data.length > MAX_CLIPBOARD_IMAGE_BYTES)) return;
    if (!isAudio && !isClipboardImage && ctrl.ws.bufferedAmount > MAX_BUFFERED_FRAMES) return;
    try {
      ctrl.ws.send(data, { binary: true });
    } catch {
      /* close handler cleans up */
    }
  }

  #handleAuthResult(host, msg) {
    const ctrl = host.pending;
    if (!ctrl || msg.requestId !== ctrl.id) return;
    ctrl.authInFlight = false;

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
      ctrl.p2p = Boolean(this.p2p.port && ctrl.nativeVideo && ctrl.p2p && msg.p2p === true);
      ctrl.clipboard = ctrl.clipboard !== false && msg.clipboard !== false;
      sendJson(ctrl.ws, {
        type: 'connected',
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
    ctrl.failedAttempts += 1;
    ctrl.authAttempts += 1;
    if (ctrl.failedAttempts >= MAX_AUTH_ATTEMPTS) {
      this.#failControl(ctrl, 4003, 'auth_failed', '密码错误次数过多，请重新连接');
      return;
    }
    sendJson(ctrl.ws, { type: 'auth_result', ok: false, reason });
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
      failedAttempts: 0,
      authAttempts: 0,
      authInFlight: false,
      authTimer: null,
      connectedAt: Date.now(),
      viewer: null,
    };
    this.controls.set(ctrl.id, ctrl);

    ws.isAlive = true;
    ws.on('pong', () => { ws.isAlive = true; });
    ws.on('error', () => { /* close handler cleans up */ });
    ws.on('close', () => this.#detachController(ctrl));
    ws.on('message', (data, isBinary) => this.#fromControl(ctrl, data, isBinary));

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

    sendJson(ctrl.ws, { type: 'requesting', requestId: ctrl.id });
    sendJson(host.ws, { type: 'incoming', requestId: ctrl.id, viewer: ctrl.viewer });
  }

  #fromControl(ctrl, data, isBinary) {
    if (isBinary) {
      // Binary clipboard image (screenshot) from viewer to host.
      if (ctrl.state !== 'paired' || !ctrl.clipboard) return;
      if (data.length <= 12 || data.length > MAX_CLIPBOARD_IMAGE_BYTES) return;
      if (!data.subarray(0, 4).equals(CLIPBOARD_IMAGE_MAGIC)) return;
      const host = ctrl.host;
      if (!host || host.controller !== ctrl || host.ws.readyState !== WebSocket.OPEN) return;
      try { host.ws.send(data, { binary: true }); } catch { /* close handler cleans up */ }
      return;
    }
    const raw = data.toString('utf8');
    if (raw.length > MAX_CONTROL_TEXT) return;
    let msg;
    try { msg = JSON.parse(raw); } catch { return; }
    if (!msg || typeof msg.type !== 'string') return;

    if (msg.type === 'hello' && ctrl.state === 'pending' && !ctrl.authInFlight) {
      ctrl.clipboard = msg.clipboard !== false;
      // Optional display identity of the viewer, forwarded to the host for
      // connection history and approval prompts. Never trusted for auth.
      ctrl.viewer = {
        id: textField(msg.id, 24),
        name: textField(msg.name, 48),
        platform: textField(msg.platform, 24),
      };
      return;
    }

    if (ctrl.state === 'pending') {
      if (msg.type !== 'auth') return;
      if (ctrl.authInFlight) return;
      if (typeof msg.password !== 'string' || msg.password.length === 0 || msg.password.length > MAX_PASSWORD_LENGTH) {
        sendJson(ctrl.ws, { type: 'auth_result', ok: false, reason: '密码格式不正确' });
        return;
      }
      const host = ctrl.host;
      if (!host || host.pending !== ctrl || host.ws.readyState !== WebSocket.OPEN) {
        this.#failControl(ctrl, 4004, 'host_offline', '被控设备已离线');
        return;
      }
      ctrl.authInFlight = true;
      ctrl.files = msg.files === true;
      ctrl.nativeVideo = msg.nativeVideo === true;
      ctrl.p2p = msg.p2p === true;
      sendJson(host.ws, { type: 'auth', requestId: ctrl.id, password: msg.password, viewer: ctrl.viewer });
      return;
    }

    if (ctrl.state !== 'paired') return;
    const host = ctrl.host;
    if (!host || host.controller !== ctrl || host.ws.readyState !== WebSocket.OPEN) return;

    if (msg.type === 'file') {
      if (fileMessage(msg, ctrl)) sendJson(host.ws, { type: 'file', requestId: ctrl.id, data: msg.data });
    } else if (msg.type === 'input') {
      if (!INPUT_KINDS.has(msg.kind)) return;
      if (msg.kind === 'text' && (typeof msg.text !== 'string' || msg.text.length === 0 || msg.text.length > MAX_INPUT_TEXT)) return;
      sendJson(host.ws, msg);
    } else if (msg.type === 'clipboard' && ctrl.clipboard) {
      // Plain-text clipboard sync from viewer to host.
      if (typeof msg.text !== 'string' || msg.text.length === 0 || msg.text.length > MAX_CLIPBOARD_CHARS) return;
      sendJson(host.ws, { type: 'clipboard', text: msg.text });
    } else if (msg.type === 'control') {
      // Whitelisted 控制中心 commands from the paired viewer to the host.
      if (msg.action === 'video_fallback' && ctrl.nativeVideo) {
        ctrl.nativeVideo = false;
        sendJson(host.ws, { type: 'control', action: 'video_fallback' });
      } else if (msg.action === 'visibility' && typeof msg.active === 'boolean') {
        sendJson(host.ws, { type: 'control', action: 'visibility', active: msg.active });
      } else if (msg.action === 'next_monitor') {
        sendJson(host.ws, { type: 'control', action: 'next_monitor' });
      } else if (msg.action === 'quality' && ['auto', 'original', 'balanced', 'smooth'].includes(msg.preset)) {
        sendJson(host.ws, { type: 'control', action: 'quality', preset: msg.preset });
      }
    } else if (msg.type === 'ping') {
      sendJson(host.ws, { type: 'ping', t: msg.t });
    }
  }

  #detachController(ctrl) {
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
      sendJson(host.ws, { type: 'peer_disconnected', requestId: ctrl.id });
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
