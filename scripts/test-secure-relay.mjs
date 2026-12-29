// Disposable loopback relay for the Rust end-to-end integration test.
import { loadConfig } from '../server/src/config.js';
import { createYuanLianServer } from '../server/src/index.js';
const config = loadConfig({host: '127.0.0.1', port: 0, p2pPort: 0, dataDir: process.argv[2]});
const relay = createYuanLianServer(config, { logger: { info() {}, warn() {}, error() {} } });
const address = await relay.start();
console.log(address.port);
process.stdin.resume();
process.stdin.on('end', async () => { await relay.close(); process.exit(0); });
