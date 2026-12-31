// Disposable loopback relay for the Rust end-to-end integration test.
import { loadConfig } from '../server/src/config.js';
import { createYuanLianServer } from '../server/src/index.js';
import { Rendezvous } from '../server/src/p2p.js';
import { connectNode } from '../server/src/stun-node.js';
const satellite = new Rendezvous();
const backup = process.env.YUANLIAN_TEST_STUN === '1';
if (backup) await satellite.listen(0, console, true, 'IPv4');
const endpoint = '127.0.0.1:' + satellite.port;
const testKey = '9a'.repeat(32);
const cluster = process.argv[3] === '--cluster';
const config = loadConfig({stunNodes: backup ? endpoint + '=' + testKey : '', clusterKey: cluster ? 'ab'.repeat(32) : '', replica: false, host: '127.0.0.1', port: 0, p2pPort: 0, dataDir: process.argv[2]});
const relay = createYuanLianServer(config, { logger: { info() {}, warn() {}, error() {} } });
// Count encrypted application records in the disposable test process only.
const extensions = process.argv[3] === '--extensions';
if (!cluster && (extensions || process.env.YUANLIAN_TEST_LAN || process.env.YUANLIAN_TEST_WAN)) {
  let bytes = 0;
  let leaks = 0;
  const patterns = ['yl-marker.bin', 'yl-synthetic-file-body', 'TransferOffer', 'TerminalOpen', 'TerminalData', 'yl-pty-sentinel', 'yl_ext', 'YLX1'].flatMap(s =>
    [s, Buffer.from(s).toString('base64'), Buffer.from(s).toString('hex')]);
  const wss = relay.hub.wss;
  const upgrade = wss.handleUpgrade.bind(wss);
  wss.handleUpgrade = (req, socket, head, cb) => upgrade(req, socket, head, ws => {
    let tail = Buffer.alloc(0);
    ws.on('message', (data, binary) => {
      if (binary) bytes += data.length;
      if (!extensions) return;
      const chunk = Buffer.concat([tail, data]);
      if (patterns.some(p => chunk.includes(p))) leaks++;
      tail = chunk.subarray(-64);
    });
    cb(ws);
  });
  process.stdin.on('data', () => console.log(extensions ? JSON.stringify({bytes, leaks}) : bytes));
}
const address = await relay.start();
if (!cluster && process.env.YUANLIAN_TEST_WAN) {
  await relay.hub.p2p.listen(0, { warn() {} }, true);
}
if (backup) {
  // The main UDP endpoint drops every packet. Both clients must move
  // to a different STUN listener using separate, verified UDP challenges.
  for (const socket of relay.hub.p2p.sockets) socket.removeAllListeners('message');
  await connectNode(satellite, 'ws://127.0.0.1:' + address.port, endpoint, testKey);
}
console.log(address.port);
const live = new Map([[address.port, relay]]);
if (cluster) {
  const second = createYuanLianServer({ ...config, replica: true, dataDir: config.dataDir + '/replica' },
    { logger: { info() {}, warn() {}, error() {} } });
  const replica = await second.start();
  live.set(replica.port, second);
  console.log(replica.port);
  process.stdin.on('data', async data => {
    const port = Number(data.toString().trim());
    const node = live.get(port);
    if (!node) return;
    live.delete(port);
    await node.close();
  });
}
process.stdin.resume();
process.stdin.on('end', async () => {
  satellite.close();
  for (const node of live.values()) await node.close();
  process.exit(0);
});
