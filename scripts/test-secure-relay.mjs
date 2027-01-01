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
  let outbound = 0;
  const patterns = ['yl-marker.bin', 'x1-upload.zip', 'x1-download.zip', 'yl-x1-synthetic-data', 'DirListReq', 'TerminalOpened', 'yl-synthetic-file-body', 'TransferOffer', 'TerminalOpen', 'TerminalData', 'yl-pty-sentinel', 'yl_ext', 'YLX1'].flatMap(s =>
    [s, Buffer.from(s).toString('base64'), Buffer.from(s).toString('hex')]);
  const wss = relay.hub.wss;
  const upgrade = wss.handleUpgrade.bind(wss);
  wss.handleUpgrade = (req, socket, head, cb) => upgrade(req, socket, head, ws => {
    // Do not join two directions or two clients into one apparent byte stream.
    const tails = [Buffer.alloc(0), Buffer.alloc(0)];
    const scan = (data, direction) => {
      const chunk = Buffer.concat([tails[direction], Buffer.from(data)]);
      if (patterns.some(p => chunk.includes(p))) leaks++;
      tails[direction] = Buffer.from(chunk.subarray(-64));
    };
    ws.on('message', (data, binary) => {
      if (binary) bytes += data.length;
      if (extensions) scan(data, 0);
    });
    if (extensions) {
      const send = ws.send.bind(ws);
      ws.send = (data, ...args) => {
        if (typeof data !== 'string') outbound += data.byteLength;
        scan(data, 1);
        return send(data, ...args);
      };
    }
    cb(ws);
  });
  process.stdin.on('data', () => console.log(extensions ? JSON.stringify({bytes, outbound, leaks}) : bytes));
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
