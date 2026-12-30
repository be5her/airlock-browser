/**
 * Installs one version of Airlock, lets it update itself to the next through its own window, and
 * looks at what is left. Windows only, and only in CI: it installs and removes Airlock for the
 * user who runs it. An agent stays connected all the time, as it would be in real use.
 *
 *   node scripts/release/update-test.mjs
 */
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createReadStream, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

if (process.platform !== 'win32' || !process.env.CI) {
  console.error('update-test: it installs and removes Airlock, so it runs only in CI on Windows');
  process.exit(2);
}
const OLD = '0.0.1';
const NEW = '0.0.2';
const PORT = 8123;
const DEBUG = 9333;
const root = fileURLToPath(new URL('../..', import.meta.url));
const work = mkdtempSync(join(tmpdir(), 'airlock-update-'));
const node = (args, env = {}) => execFileSync(process.execPath, args, { cwd: root, stdio: 'inherit', env: { ...process.env, ...env } });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, seconds, f) {
  const end = Date.now() + seconds * 1000;
  let last;
  while (Date.now() < end) {
    try {
      const v = await f();
      if (v) return v;
    } catch (e) {
      last = e;
    }
    await sleep(500);
  }
  throw new Error(`${what} did not happen in ${seconds} seconds${last ? `: ${last.message}` : ''}`);
}

// Two versions, signed with a key made for this run. Less optimised, to be built faster.
const key = join(work, 'key');
node([join(root, 'crates/airlock-app/ui/node_modules/@tauri-apps/cli/tauri.js'), 'signer', 'generate', '--ci', '-w', key]);
const config = join(work, 'config.json');
writeFileSync(config, JSON.stringify({ plugins: { updater: { pubkey: readFileSync(`${key}.pub`, 'utf8').trim(), dangerousInsecureTransportProtocol: true } } }));
const files = join(work, 'files');
for (const version of [OLD, NEW]) {
  node(['scripts/release/stamp.mjs', version]);
  node(['scripts/release/package.mjs', '--config', config, '--base-url', `http://127.0.0.1:${PORT}/download`], {
    TAURI_SIGNING_PRIVATE_KEY: readFileSync(key, 'utf8'),
    CARGO_PROFILE_RELEASE_LTO: 'off',
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS: '16',
    CARGO_PROFILE_RELEASE_OPT_LEVEL: '1',
  });
  mkdirSync(files, { recursive: true });
  cpSync(join(root, 'release'), join(files, `v${version}`), { recursive: true });
}
const setup = (v) => join(files, `v${v}`, readdirSync(join(files, `v${v}`)).find((f) => f.endsWith('.exe')));

// What GitHub would answer. The first download is of a file that was tampered with.
let tamper = true;
const server = createServer((q, a) => {
  if (q.url === '/api/latest') return a.end(JSON.stringify({ tag_name: `v${NEW}`, draft: false, prerelease: false }));
  const file = join(files, decodeURIComponent(q.url.replace(/^\/download\//, '')));
  if (!q.url.startsWith('/download/') || !existsSync(file)) return a.writeHead(404).end();
  if (tamper && file.endsWith('.exe')) {
    tamper = false;
    const bytes = readFileSync(file);
    bytes[bytes.length - 1] ^= 1;
    return a.end(bytes);
  }
  a.setHeader('Content-Length', statSync(file).size);
  createReadStream(file).pipe(a);
}).listen(PORT, '127.0.0.1');

// The installer starts the app without these variables, so everything else has to be where a
// user would have it.
const env = { ...process.env, AIRLOCK_UPDATE_FEED: `http://127.0.0.1:${PORT}` };
const home = join(process.env.LOCALAPPDATA, 'Airlock');
assert.ok(!existsSync(home), 'a machine without Airlock');
// A policy, since WebView2 takes no arguments from the environment of an elevated program.
execFileSync('reg', ['add', 'HKLM\\Software\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments', '/v', 'airlock-app.exe', '/d', `--remote-debugging-port=${DEBUG}`, '/f']);
const folder = join(process.env.LOCALAPPDATA, 'Programs', 'Airlock');
const UNINSTALL = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Airlock';
const installed = () => /DisplayVersion\s+REG_SZ\s+(\S+)/.exec(execFileSync('reg', ['query', UNINSTALL], { encoding: 'utf8' }))?.[1];

execFileSync(setup(OLD), ['/S'], { env });
assert.equal(installed(), OLD);
assert.ok(existsSync(join(folder, 'airlock.exe')) && existsSync(join(folder, 'airlock-app.exe')), 'installed into its own folder');
assert.ok(!existsSync(join(home, 'airlock-app.exe')), 'not into the data folder');
console.log('update-test: installed');

// The agent. It starts the app in the background.
const agent = spawn(join(folder, 'airlock.exe'), ['mcp'], { env, stdio: ['pipe', 'pipe', 'inherit'] });
const answers = new Map();
createInterface({ input: agent.stdout }).on('line', (l) => {
  const m = JSON.parse(l);
  if (m.id !== undefined) answers.set(m.id, m);
});
let id = 0;
async function call(method, params = {}) {
  const mine = ++id;
  agent.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: mine, method, params })}\n`);
  return until(`an answer to ${method}`, 60, () => answers.get(mine));
}
const hello = await call('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'update-test', version: '1' } });
assert.equal(hello.result.serverInfo.version, OLD);
agent.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
assert.ok((await call('tools/list')).result.tools.length > 0);

// Asks the main window something over the DevTools protocol.
async function devtools(method, params) {
  const targets = await (await fetch(`http://127.0.0.1:${DEBUG}/json`)).json();
  const target = targets.find((t) => t.type === 'page' && !/approvals|notice/.test(t.url) && t.url.includes('tauri.localhost'));
  if (!target) throw new Error(`no main window among ${targets.map((t) => t.url).join(', ')}`);
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  try {
    return await new Promise((done, fail) => {
      socket.onerror = () => fail(new Error('no connection to the window'));
      socket.onopen = () => socket.send(JSON.stringify({ id: 1, method, params }));
      socket.onmessage = (e) => {
        const { result, error } = JSON.parse(e.data);
        error ? fail(new Error(error.message)) : done(result);
      };
      setTimeout(() => fail(new Error('the window does not answer')), 5000);
    });
  } finally {
    socket.close();
  }
}
async function page(code) {
  const r = await devtools('Runtime.evaluate', { expression: code, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? 'error in the window');
  return r.result.value;
}
const pictures = join(root, 'release', 'pictures');
mkdirSync(pictures, { recursive: true });
async function picture(name) {
  await page('document.querySelector(".updates")?.scrollIntoView()');
  writeFileSync(join(pictures, `${name}.png`), Buffer.from((await devtools('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
}
process.on('uncaughtException', (e) => {
  console.error(e);
  console.error(execFileSync('powershell', ['-NoProfile', '-Command', "Get-CimInstance Win32_Process | ? Name -match 'airlock|msedgewebview2|setup' | % CommandLine"], { encoding: 'utf8' }));
  process.exit(1);
});
const click = (text) =>
  until(`a button ${text}`, 60, () =>
    page(`(() => { const b = [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === ${JSON.stringify(text)} && !b.disabled); b?.click(); return !!b; })()`),
  );
/** The page about updates, also from the welcome that a new user sees. */
const openUpdates = () =>
  until('the page about updates', 60, () =>
    page(`(() => {
      const find = (text) => [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === text);
      const next = find("Updates") ?? find("Settings") ?? find("Look around first");
      next?.click();
      return next?.textContent.trim() === "Updates";
    })()`),
  );
const shows = (text, seconds = 60) => until(`the text ${text}`, seconds, () => page(`document.body.innerText.includes(${JSON.stringify(text)})`));

const app = join(folder, 'airlock-app.exe');
// Known and rare: an app that is opened, or whose debugging port is asked, while it makes its
// first window can stall there. This is about updates, so let it start first.
await sleep(5000);
spawn(app, [], { env, detached: true, stdio: 'ignore' }).unref();
await sleep(3000);
await openUpdates();
await shows(`Airlock ${OLD}`);
await click('Check for updates');
await shows(`Airlock ${NEW} is available`);
await picture('available');
await click(`Download ${NEW}`);
await shows('The update could not be downloaded');
console.log('update-test: refused the file that was tampered with');
await click(`Download ${NEW}`);
await shows(`Airlock ${NEW} is downloaded`);
await picture('downloaded');
await click(`Restart to install ${NEW}`);
await picture('asked');
await click('Restart now');

await until('the new version', 120, () => installed() === NEW);
await openUpdates();
await shows(`Airlock ${NEW}`);
await picture('updated');
console.log('update-test: updated, and the window is back');

// The same agent goes on, though its program was replaced under it.
const list = await until('the agent to be served again', 60, async () => {
  const r = await call('tools/list');
  return r.result;
});
assert.ok(list.tools.length > 0);
const old = readdirSync(folder).filter((f) => f.startsWith('airlock-old-'));
assert.equal(old.length, 1, 'the running program was moved out of the way');
const version = execFileSync(join(folder, 'airlock.exe'), ['--version'], { encoding: 'utf8' });
assert.ok(version.includes(NEW), version);
console.log('update-test: the agent went on');

agent.stdin.end();
agent.kill();
execFileSync(join(folder, 'uninstall.exe'), ['/S', `_?=${folder}`], { env });
assert.ok(!existsSync(app) && !existsSync(join(folder, 'airlock.exe')), 'uninstalled');
assert.ok(existsSync(home), 'the data stays');
console.log('update-test: uninstalled');
server.close();
process.exit(0);
