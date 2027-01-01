import http from 'node:http';
import { fileURLToPath } from 'node:url';
import { loadConfig } from './config.js';
import { HostRegistry } from './registry.js';
import { Hub } from './hub.js';

export const VERSION = '0.18.3';

function sendJson(res, status, payload) {
  const body = JSON.stringify(payload);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
  });
  res.end(body);
}

export function createYuanLianServer(config, deps = {}) {
  const logger = deps.logger || console;
  const registry = new HostRegistry(config.dataDir, logger);
  const hub = new Hub(config, registry, logger);
  const startedAt = Date.now();

  const server = http.createServer((req, res) => {
    let url;
    try {
      url = new URL(req.url, 'http://localhost');
    } catch {
      sendJson(res, 400, { error: 'bad_request' });
      return;
    }

    if (url.pathname === '/api/health') {
      if (req.method !== 'GET' && req.method !== 'HEAD') {
        sendJson(res, 405, { error: 'method_not_allowed' });
        return;
      }
      sendJson(res, 200, {
        ok: true,
        name: 'yuanlian',
        version: VERSION,
        p2pPort: hub.p2p.port,
        uptimeSeconds: Math.floor((Date.now() - startedAt) / 1000),
        ...hub.stats(),
      });
      return;
    }

    if (url.pathname.startsWith('/api/')) {
      sendJson(res, 404, { error: 'not_found' });
      return;
    }

    if (config.logRequests) {
      const started = Date.now();
      res.on('finish', () => {
        logger.info?.(`[http] ${req.method} ${url.pathname} ${res.statusCode} ${Date.now() - started}ms`);
      });
    }

    // The relay only serves the API and WebSocket endpoints. Both sides of a
    // remote session use the YuanLian desktop client; there is no browser UI.
    if (url.pathname === '/' && (req.method === 'GET' || req.method === 'HEAD')) {
      sendJson(res, 200, {
        ok: true,
        name: 'yuanlian',
        version: VERSION,
        service: 'relay',
        message: '请在需要互连的电脑上安装并运行远联 YuanLian 客户端；本服务只负责设备注册与中继转发。',
        health: '/api/health',
      });
      return;
    }

    sendJson(res, 404, { error: 'not_found' });
  });

  server.on('upgrade', (req, socket, head) => {
    socket.on('error', () => { /* client vanished during handshake */ });
    hub.handleUpgrade(req, socket, head);
  });

  server.on('clientError', (_error, socket) => {
    if (socket.writable) socket.end('HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n');
  });

  return {
    server,
    hub,
    registry,
    async start() {
      await new Promise((resolve, reject) => {
        const onError = (error) => {
          server.off('listening', onListening);
          reject(error);
        };
        const onListening = () => {
          server.off('error', onError);
          resolve();
        };
        server.once('error', onError);
        server.once('listening', onListening);
        server.listen(config.port, config.host);
      });
      await hub.p2p.listen(config.p2pPort, logger);
      return server.address();
    },
    async close() {
      hub.close();
      await new Promise((resolve) => {
        server.close(() => resolve());
        server.closeAllConnections?.();
        // Do not let a stuck upgraded socket keep test runners alive.
        setTimeout(resolve, 500).unref?.();
      });
    },
  };
}

async function main() {
  let config;
  try {
    config = loadConfig();
  } catch (error) {
    console.error(`[yuanlian] ${error.message}`);
    process.exit(1);
  }

  const app = createYuanLianServer(config);
  try {
    const address = await app.start();
    const shownHost = config.host === '0.0.0.0' || config.host === '::' ? 'localhost' : config.host;
    console.log(`[yuanlian] server ${VERSION} listening on http://${shownHost}:${address.port}`);
    console.log(`[yuanlian] data: ${config.dataDir}  registered hosts: ${app.registry.size()}`);
    console.log('[yuanlian] no accounts, no cookies. Deploy behind HTTPS/WSS in production.');
  } catch (error) {
    console.error(`[yuanlian] failed to start: ${error.message}`);
    process.exit(1);
  }

  let stopping = false;
  const shutdown = async (signal) => {
    if (stopping) return;
    stopping = true;
    console.log(`[yuanlian] ${signal} received, shutting down`);
    await app.close();
    process.exit(0);
  };
  process.on('SIGINT', () => shutdown('SIGINT'));
  process.on('SIGTERM', () => shutdown('SIGTERM'));
}

const isEntrypoint = process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1];
if (isEntrypoint) {
  main();
}
