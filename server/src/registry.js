import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';

const ID_MIN = 100_000_000;
const ID_MAX = 999_999_999;

function hashSecret(secret) {
  return crypto.createHash('sha256').update(String(secret), 'utf8').digest('hex');
}

function safeEqualHex(a, b) {
  if (typeof a !== 'string' || typeof b !== 'string') return false;
  const left = Buffer.from(a, 'utf8');
  const right = Buffer.from(b, 'utf8');
  if (left.length !== right.length) return false;
  return crypto.timingSafeEqual(left, right);
}

export function isValidHostId(id) {
  return typeof id === 'string' && /^[1-9]\d{8}$/.test(id);
}

/**
 * Persistent mapping of device ID -> secret hash. The server never stores the
 * raw agent secret or the temporary session password.
 */
export class HostRegistry {
  constructor(dataDir, logger = console) {
    this.file = path.join(dataDir, 'agents.json');
    this.logger = logger;
    this.records = new Map();
    this.persistent = true;
    this.#load();
  }

  #load() {
    try {
      fs.mkdirSync(path.dirname(this.file), { recursive: true });
      if (!fs.existsSync(this.file)) return;
      const parsed = JSON.parse(fs.readFileSync(this.file, 'utf8'));
      const entries = parsed && parsed.agents ? Object.entries(parsed.agents) : [];
      for (const [id, record] of entries) {
        if (isValidHostId(id) && record && typeof record.secretHash === 'string') {
          this.records.set(id, {
            secretHash: record.secretHash,
            createdAt: record.createdAt || Date.now(),
          });
        }
      }
    } catch (error) {
      this.logger.warn?.(`[registry] cannot load ${this.file}: ${error.message}; using memory only`);
      this.persistent = false;
    }
  }

  #save() {
    if (!this.persistent) return;
    try {
      fs.mkdirSync(path.dirname(this.file), { recursive: true });
      const agents = Object.fromEntries(this.records);
      const tmp = `${this.file}.${process.pid}.tmp`;
      fs.writeFileSync(tmp, JSON.stringify({ version: 1, agents }, null, 2), { mode: 0o600 });
      fs.renameSync(tmp, this.file);
    } catch (error) {
      this.logger.warn?.(`[registry] cannot persist ${this.file}: ${error.message}; continuing in memory`);
      this.persistent = false;
    }
  }

  /**
   * Reuse an existing identity only when its secret matches. Anything else
   * (unknown ID, reset server data, wrong secret) receives a fresh identity.
   */
  register(existingId, existingSecret) {
    if (isValidHostId(existingId) && typeof existingSecret === 'string') {
      const record = this.records.get(existingId);
      if (record && safeEqualHex(record.secretHash, hashSecret(existingSecret))) {
        return { id: existingId, secret: existingSecret, reused: true };
      }
    }

    for (let attempt = 0; attempt < 100; attempt += 1) {
      const id = String(crypto.randomInt(ID_MIN, ID_MAX + 1));
      if (this.records.has(id)) continue;
      const secret = crypto.randomBytes(24).toString('base64url');
      this.records.set(id, { secretHash: hashSecret(secret), createdAt: Date.now() });
      this.#save();
      return { id, secret, reused: false };
    }
    throw new Error('Unable to allocate a host ID');
  }

  size() {
    return this.records.size;
  }
}
