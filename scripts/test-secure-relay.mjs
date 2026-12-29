// Disposable loopback relay for the Rust end-to-end integration test.
import { loadConfig } from '../server/src/config.js';
import { createYuanLianServer } from '../server/src/index.js';
const cluster = process.argv[3] === '--cluster';
const config = loadConfig({clusterKey: cluster ? 'ab'.repeat(32) : '', replica: false, host: '127.0.0.1', port: 0, p2pPort: 0, dataDir: process.argv[2]});
const relay = createYuanLianServer(config, { logger: { info() {}, warn() {}, error() {} } });
const address = await relay.start();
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
  for (const node of live.values()) await node.close();
  process.exit(0);
});
