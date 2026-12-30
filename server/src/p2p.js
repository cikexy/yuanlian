import crypto from 'node:crypto';
import dgram from 'node:dgram';

const cookie = 0x2112a442;
const ticket = () => crypto.randomBytes(12).toString('hex');

function ipBytes(ip) {
  if (!ip.includes(':')) return Buffer.from(ip.split('.').map(Number));
  const [left, right] = ip.split('::');
  const words = part => part ? part.split(':') : [];
  const a = words(left), b = words(right);
  const bytes = Buffer.alloc(16);
  for (const [i, part] of [...a, ...Array(8 - a.length - b.length).fill('0'), ...b].entries()) {
    bytes.writeUInt16BE(Number.parseInt(part, 16), 2 * i);
  }
  return bytes;
}

// Binding success with XOR-MAPPED-ADDRESS and an optional private challenge.
// Only a second binding from the same socket proves it received the challenge.
function reply(request, address, port, challenge, key) {
  const ip = ipBytes(address);
  const packet = Buffer.alloc(28 + ip.length + (challenge ? 16 : 0) + 24);
  request.copy(packet, 0, 0, 20);
  packet.writeUInt16BE(0x0101);
  packet.writeUInt16BE(packet.length - 20, 2);
  packet.writeUInt16BE(0x0020, 20);
  packet.writeUInt16BE(ip.length + 4, 22);
  packet[25] = ip.length === 4 ? 1 : 2;
  packet.writeUInt16BE(port ^ 0x2112, 26);
  for (let i = 0; i < ip.length; i++) packet[28 + i] = ip[i] ^ packet[4 + i];
  if (challenge) {
    packet.writeUInt32BE(0xc001000c, 28 + ip.length);
    Buffer.from(challenge, 'hex').copy(packet, 32 + ip.length);
  }
  packet.writeUInt32BE(0x00080014, packet.length - 24);
  crypto.createHmac('sha1', key).update(packet.subarray(0, -24)).digest().copy(packet, packet.length - 20);
  return packet;
}

export class Rendezvous {
  constructor() {
    this.pending = new Map();
    this.nodes = new Map();
    this.sockets = [];
    this.port = 0;
  }

  async listen(port, logger, loopback = false, family) {
    if (!port && !loopback) return;
    for (const type of ['udp4', 'udp6']) {
      if (family && family !== (type === 'udp4' ? 'IPv4' : 'IPv6')) continue;
      const socket = dgram.createSocket({ type, ipv6Only: type === 'udp6' });
      socket.on('message', (msg, peer) => this.receive(socket, msg, peer));
      socket.on('error', err => logger.warn?.('[p2p] ' + err.code));
      const bound = await new Promise(resolve => {
        socket.once('error', () => resolve(false));
        const address = loopback ? (type === 'udp4' ? '127.0.0.1' : '::1') : undefined;
        socket.bind(this.port || port, address, () => resolve(true));
      });
      if (bound) {
        this.sockets.push(socket);
        this.port = socket.address().port;
      } else {
        socket.close();
      }
    }
  }

  close() {
    for (const socket of this.sockets) socket.close();
    this.sockets = [];
    this.port = 0;
    this.pending.clear();
    for (const node of this.nodes.values()) node.ws.terminate();
    this.nodes.clear();
  }

  // No open STUN reflector. Allocate short-lived transactions only after
  // mutual capability negotiation and explicit approval by the host.
  pair(start, candidate) {
    const keys = [];
    const nodes = [...this.nodes].filter(([, n]) => n.ws.readyState === 1);
    const keysForBinding = [crypto.randomBytes(32), crypto.randomBytes(32)];
    const credentials = [0, 1].map(() => ({
      ufrag: crypto.randomBytes(6).toString('hex'),
      pass: crypto.randomBytes(16).toString('hex'),
    }));
    const tickets = [{}, {}];
    for (const family of ['IPv4', 'IPv6']) {
      const peers = [];
      for (let i = 0; i < 2; i++) {
        const id = ticket(), proof = ticket();
        keys.push(id, proof);
        const state = { family, proof, key: keysForBinding[i], remaining: 10, onVerified(address, port) {
          peers[i] = { address, port };
          if (peers[0] && peers[1]) {
            candidate(0, peers[1]);
            candidate(1, peers[0]);
          }
        } };
        this.pending.set(id, state);
        this.pending.set(proof, state);
        for (const [, node] of nodes) node.issue(id, state);
        tickets[i][family] = id;
      }
    }
    const dispose = () => {
      clearTimeout(timer);
      for (const key of keys) {
        this.pending.delete(key);
        for (const [, node] of nodes) node.forget(key);
      }
    };
    const timer = setTimeout(dispose, 15000);
    timer.unref();
    for (let i = 0; i < 2; i++) start(i, {
      nodes: nodes.map(([addr]) => addr), port: this.port, tickets: tickets[i], bindingKey: [...keysForBinding[i]],
      local: credentials[i], remote: credentials[1 - i],
    });
    return dispose;
  }

  receive(socket, msg, { family, address, port }) {
    if (msg.length !== 44 || msg.readUInt32BE() !== 0x00010018 || msg.readUInt32BE(20) !== 0x00080014 ||
        msg.readUInt32BE(4) !== cookie || port < 1024) return;
    const id = msg.subarray(8, 20).toString('hex');
    const state = this.pending.get(id);
    if (!state || state.family !== family || state.remaining <= 0) return;
    const expected = crypto.createHmac('sha1', state.key).update(msg.subarray(0, 20)).digest();
    if (!crypto.timingSafeEqual(expected, msg.subarray(24))) return;
    const proof = id === state.proof;
    if (!state.address && !proof) Object.assign(state, { address, port });
    if (state.address !== address || state.port !== port) return;
    state.remaining--;
    socket.send(reply(msg, address, port, proof ? null : state.proof, state.key), port, address, () => {});
    if (proof && !state.verified) {
      state.verified = true;
      state.onVerified(address, port);
    }
  }
}
