import { nodeKeys } from './stun-node.js';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));

function intEnv(name, fallback, { min = 0, max = Number.MAX_SAFE_INTEGER } = {}) {
  const raw = process.env[name];
  if (raw === undefined || raw === '') return fallback;
  const value = Number.parseInt(raw, 10);
  if (!Number.isFinite(value) || value < min || value > max) {
    throw new Error(`Invalid ${name}: expected an integer between ${min} and ${max}`);
  }
  return value;
}

function listEnv(name) {
  return (process.env[name] || '')
    .split(',')
    .map((item) => item.trim())
    .filter(Boolean);
}

export function loadConfig(overrides = {}) {
  const port = overrides.port ?? intEnv('PORT', 18080, { min: 1, max: 65535 });
  const p2pPort = overrides.p2pPort ?? intEnv('P2P_PORT', 0, { max: 65535 });
  if (p2pPort && p2pPort < 1024) throw new Error('P2P_PORT must be zero or between 1024 and 65535');
  const clusterKey = overrides.clusterKey ?? process.env.RELAY_CLUSTER_KEY ?? '';
  const replica = overrides.replica ?? process.env.RELAY_REPLICA === '1';
  if ((replica || clusterKey) && !/^[a-f0-9]{64}$/i.test(clusterKey)) {
    throw new Error('RELAY_CLUSTER_KEY must be 32 random bytes encoded as 64 hex characters');
  }
  const dataDir = overrides.dataDir ?? process.env.DATA_DIR ?? path.join(__dirname, '..', 'data');
  return {
    port,
    p2pPort, clusterKey, replica,
    stunNodes: nodeKeys(overrides.stunNodes ?? process.env.STUN_NODES),
    host: overrides.host ?? process.env.HOST ?? '0.0.0.0',
    dataDir,
    allowedOrigins: overrides.allowedOrigins ?? listEnv('ALLOWED_ORIGINS'),
    // Set to 1 only when a reverse proxy you control sets X-Forwarded-For.
    trustProxy: overrides.trustProxy ?? process.env.TRUST_PROXY === '1',
    // Rate limits are intentionally generous for home/office NATs.
    controlConnectionsPerMinute: overrides.controlConnectionsPerMinute
      ?? intEnv('CONTROL_CONNECTIONS_PER_MINUTE', 60, { min: 1 }),
    agentConnectionsPerMinute: overrides.agentConnectionsPerMinute
      ?? intEnv('AGENT_CONNECTIONS_PER_MINUTE', 120, { min: 1 }),
    maxPayloadBytes: overrides.maxPayloadBytes ?? intEnv('MAX_PAYLOAD_BYTES', 32 * 1024 * 1024, { min: 1024 }),
    pendingTimeoutMs: overrides.pendingTimeoutMs ?? 90_000,
    heartbeatMs: overrides.heartbeatMs ?? 25_000,
    logRequests: overrides.logRequests ?? process.env.LOG_REQUESTS !== '0',
  };
}
