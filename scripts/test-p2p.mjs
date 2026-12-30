// Local fixture for the Rust ICE/QUIC test. Bind only loopback and send
// the same session signals as Hub, using stdout instead of real accounts.
import { Rendezvous } from '../server/src/p2p.js';
import dgram from 'node:dgram';
const rendezvous = new Rendezvous();
await rendezvous.listen(0, console, true);
if (!rendezvous.port) throw Error('no loopback UDP socket');

// Optional pair of endpoint-independent port mappings with restricted
// inbound filtering. Drop the first ICE check until both sides send.
const mode = process.argv[2];
const ip = '127.0.0.1';
async function bind() {
  const socket = dgram.createSocket('udp4');
  await new Promise(resolve => socket.bind(0, ip, resolve));
  socket.unref();
  return socket;
}
const nat = [];
if (mode === 'nat' || mode === 'blocked' || mode === 'impaired') {
  for (let i = 0; i < 2; i++) {
    const inside = await bind(), outside = await bind();
    const mapping = { inside, outside };
    nat.push(mapping);
    inside.on('message', (bytes, src) => {
      mapping.port ??= src.port;
      if (src.port === mapping.port) outside.send(bytes, rendezvous.port, ip);
    });
    outside.on('message', (bytes, src) => {
      if (src.port === rendezvous.port && mapping.port) {
        inside.send(bytes, mapping.port, ip);
        return;
      }
      const other = nat[1 - i];
      if (!mapping.port || src.port !== other.port || mode === 'blocked') return;
      other.open = true;
      if (!mapping.open) return;
      if (mode === 'impaired') {
        mapping.packets = (mapping.packets ?? 0) + 1;
        if (mapping.packets % 173 === 0) return;
        setTimeout(() => other.outside.send(bytes, mapping.port, ip), 3);
      } else other.outside.send(bytes, mapping.port, ip);
    });
  }
}
rendezvous.pair(
  (side, config) => {
    if (nat.length) config.port = nat[side].inside.address().port;
    console.log(JSON.stringify({side, type:'p2p_start', config}));
  },
  (side, peer) => console.log(JSON.stringify({side, type:'p2p_peer', ...peer})),
);
setTimeout(() => rendezvous.close(), 16000);
