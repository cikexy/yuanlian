// Local only. All profiles, captured output and test transfers are disposable.
// Usage and platform prerequisites: docs/session-extension-validation.md
import { spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, realpathSync, rmSync, statSync } from 'node:fs';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const { values: opts } = parseArgs({ options: {
  suite: { type: 'string', default: 'core' },
  bin: { type: 'string' }, vim: { type: 'string' }, target: { type: 'string' },
  release: { type: 'boolean' },
} });
const root = realpathSync(join(dirname(fileURLToPath(import.meta.url)), '..'));
const target = join(root, 'client', 'target');
const suite = opts.suite;
if (!['core', 'large', 'interactive', 'stress', 'vim', 'elevated-denial'].includes(suite)) throw Error('unknown test suite');
if (suite === 'vim' && (!opts.vim || !isAbsolute(opts.vim) || !statSync(opts.vim).isFile())) {
  throw Error('vim suite requires --vim <absolute Vim executable>');
}
if (!existsSync(join(root, 'server/node_modules/ws/package.json'))) throw Error('run npm ci --prefix server');
mkdirSync(target, { recursive: true });
function inside(parent, child) {
  const rel = relative(parent, realpathSync(child));
  if (!rel || isAbsolute(rel) || rel === '..' || rel.startsWith('..' + sep)) throw Error('outside test tree');
}
inside(root, target);
// Leave room for the Linux vault test's Unix socket in sockaddr_un.sun_path.
const work = mkdtempSync(join(target, 'yl-'));
inside(target, work);
const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^YUANLIAN_/i.test(k)));
const buildEnv = { ...env, TEMP: work, TMP: work, TMPDIR: work, CARGO_TARGET_DIR: target };
const runs = [];
function exec(cmd, args, environment, seconds, build = false) {
  console.log(process.platform, process.arch, suite, cmd, ...args);
  const log = join(work, 'output.log');
  const fd = openSync(log, 'w');
  let result;
  try {
    result = spawnSync(cmd, args, { cwd: root, env: environment, windowsHide: true,
      stdio: ['ignore', fd, fd], timeout: seconds * 1000 });
  } finally {
    closeSync(fd);
  }
  const text = readFileSync(log, 'utf8');
  const summary = text.match(/test result: ok\. (\d+) passed; 0 failed; (\d+) ignored;/);
  const ok = result.status === 0 && (build || Number(summary?.[1]) > 0);
  console.log('exit=' + result.status, summary?.[0] ?? (build ? 'build' : 'missing test count'));
  if (!ok) {
    console.error(text.slice(-6000));
    throw result.error ?? Error('failed or zero tests matched');
  }
  return text;
}
function testBinary() {
  if (opts.bin) return resolve(opts.bin);
  const args = ['test', '--locked', '--no-run', '--manifest-path', 'client/Cargo.toml',
    '--bin', 'yuanlian', '--message-format=json-render-diagnostics'];
  if (opts.release) args.push('--release');
  if (opts.target) args.push('--target', opts.target);
  const out = exec('cargo', args, buildEnv, 2400, true);
  for (const line of out.split('\n')) {
    if (!line.startsWith('{')) continue;
    const entry = JSON.parse(line);
    if (entry.reason === 'compiler-artifact' && entry.profile.test &&
        entry.target.name === 'yuanlian' && entry.executable) return entry.executable;
  }
  throw Error('cargo did not report the desktop test binary');
}

const host = 'host::integration::';
function schedule(route, filter, flags = {}) {
  runs.push({ route, filter, flags });
}
if (suite === 'core') {
  schedule('unit', '');
  for (const test of ['encrypted_relay_end_to_end', 'encrypted_relay_end_to_end_failover',
      'extensions::live_mux_and_video_window']) schedule('relay', host + test);
  for (const route of ['relay', 'lan', 'wan']) {
    for (const test of ['files::single', 'files::ui_loopback', 'files::backend::batch']) schedule(route, host + test);
  }
  for (const route of ['lan', 'wan', 'stun']) schedule(route, host + 'encrypted_relay_end_to_end');
  console.log('SKIP real PTY/Vim: require interactive desktop. Large file and minute loads use dedicated suites.');
} else if (suite === 'elevated-denial') {
  if (process.platform !== 'win32') throw Error('Windows elevated runner only');
  schedule('local', 'terminal_pty::tests::elevated_desktop_denies_terminal');
} else if (suite === 'large') {
  schedule('lan', host + 'files::backend::batch', { GIB: '1' });
} else if (suite === 'vim') {
  schedule('lan', host + 'terminal::ui_loopback', { VIM: opts.vim });
} else if (suite === 'interactive') {
  schedule('relay', 'terminal_pty::tests::user_shell');
  for (const test of ['ownership_generation_and_expiry', 'relay_failover', 'shared_window']) {
    schedule('relay', host + 'terminal::' + test);
  }
  for (const route of ['relay', 'lan', 'wan']) {
    for (const test of ['terminal::persistent', 'terminal::ui_loopback']) schedule(route, host + test);
  }
  schedule('switch', host + 'coexistence::mixed_load');
} else {
  for (const route of ['lan', 'relay', 'switch']) schedule(route, host + 'coexistence::mixed_load', { MINUTE: '1' });
}

try {
  const exe = testBinary();
  inside(target, exe);
  for (const [i, { route, filter, flags }] of runs.entries()) {
    const home = join(work, String(i));
    const profile = join(home, 'profile');
    const temp = join(home, 'tmp');
    for (const path of [home, temp, profile]) { mkdirSync(path); inside(work, path); }
    const child = { ...buildEnv, HOME: home, USERPROFILE: home, APPDATA: home, LOCALAPPDATA: home,
      XDG_CONFIG_HOME: home, XDG_DATA_HOME: home, XDG_CACHE_HOME: home, XDG_STATE_HOME: home,
      TEMP: temp, TMP: temp, TMPDIR: temp, YUANLIAN_CONFIG_DIR: profile };
    if (['lan', 'switch'].includes(route)) flags.LAN = '1';
    if (route === 'switch') flags.SWITCH = '1';
    if (['wan', 'stun'].includes(route)) { flags.WAN = '1'; child.YUANLIAN_DISABLE_NATIVE_VIDEO = '1'; }
    if (route === 'stun') flags.STUN = '1';
    for (const [k, v] of Object.entries(flags)) child['YUANLIAN_TEST_' + k] = v;
    console.log('route=' + route, 'flags=' + Object.keys(flags));
    const args = ['--test-threads=1', '--nocapture'];
    if (filter) args.push('--ignored', '--exact', filter);
    const out = exec(exe, args, child, 600);
    for (const line of out.split('\n')) {
      if (/^(WS \{|X1 |unique entries|resume size|relay compressed|Vim resize|relay bytes|attach:|UI two|datagram=|.*\.\.\. ignored,)/.test(line)) console.log(line.trim());
    }
    if (!filter && !out.includes('session_ext::tests::compat::')) throw Error('missing compatibility suite');
    if (flags.GIB && !out.includes('first=Some(3072) new=671088640')) throw Error('missing resume evidence');
    if (flags.VIM && !out.includes('Vim resize + reattach grid OK')) throw Error('missing Vim evidence');
    rmSync(home, { recursive: true, maxRetries: 4 });
  }
  console.log('PASS', suite, runs.length, 'invocations');
} finally {
  inside(target, work);
  rmSync(work, { recursive: true, maxRetries: 4 });
}
