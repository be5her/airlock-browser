/**
 * Builds this platform's installer into release/, with the `airlock` command inside. On Windows
 * also latest.json, which installed copies read to update themselves; that needs the key in
 * TAURI_SIGNING_PRIVATE_KEY (its text or a path). Without a key there is only the installer.
 *
 *   node scripts/release/package.mjs [--target <triple>] [--config <file.json>] [--base-url <url>]
 *
 * --base-url is where the files of all releases are downloaded from; the default is GitHub.
 */
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const args = {};
for (let i = 2; i < process.argv.length; i += 2) {
  const [name, value] = [process.argv[i], process.argv[i + 1]];
  if (!/^--(target|config|base-url)$/.test(name) || value === undefined) throw new Error(`unknown or incomplete option ${name}`);
  args[name.slice(2)] = value;
}
const root = fileURLToPath(new URL('../..', import.meta.url));
const app = join(root, 'crates/airlock-app');
const ui = join(app, 'ui');
const run = (program, a, cwd = root) => execFileSync(program, a, { cwd, stdio: 'inherit' });
const ask = (program, a) => execFileSync(program, a, { cwd: root, encoding: 'utf8' });

const host = /^host: (.+)$/m.exec(ask('rustc', ['-vV']))[1].trim();
const target = args.target ?? host;
const windows = target.includes('windows');
const exe = windows ? '.exe' : '';
const signed = windows && !!process.env.TAURI_SIGNING_PRIVATE_KEY;
const { packages, target_directory } = JSON.parse(ask('cargo', ['metadata', '--no-deps', '--format-version', '1']));
const version = packages.find((p) => p.name === 'airlock-app').version;
const built = join(target_directory, target, 'release');

// The scripts themselves instead of npm and npx, which are .cmd files on Windows.
run(process.execPath, ['node_modules/typescript/bin/tsc', '--noEmit'], ui);
run(process.execPath, ['node_modules/vite/bin/vite.js', 'build'], ui);
run('cargo', ['build', '--release', '--target', target, '-p', 'airlock-cli']);
// Tauri takes programs to include from a file named after the platform.
mkdirSync(join(app, 'binaries'), { recursive: true });
copyFileSync(join(built, `airlock${exe}`), join(app, 'binaries', `airlock-${target}${exe}`));

const bundles = join(built, 'bundle');
rmSync(bundles, { recursive: true, force: true });
const release = { bundle: { externalBin: ['binaries/airlock'], createUpdaterArtifacts: signed } };
run(
  process.execPath,
  [join(ui, 'node_modules/@tauri-apps/cli/tauri.js'), 'build', '--ci', '--target', target, '--config', JSON.stringify(release), ...(args.config ? ['--config', args.config] : [])],
  app,
);

const out = join(root, 'release');
rmSync(out, { recursive: true, force: true });
mkdirSync(out);
const files = readdirSync(bundles, { recursive: true }).filter((f) => /\.(dmg|deb)$|-setup\.exe$/.test(f));
if (files.length !== 1) throw new Error(`expected one installer, found ${files.join(', ') || 'none'}`);
const name = files[0].split(/[\\/]/).pop();
copyFileSync(join(bundles, files[0]), join(out, name));
if (signed) {
  const base = args['base-url'] ?? 'https://github.com/be5her/airlock-browser/releases/download';
  const signature = readFileSync(join(bundles, `${files[0]}.sig`), 'utf8');
  const platforms = { 'windows-x86_64': { signature, url: `${base}/v${version}/${name}` } };
  writeFileSync(join(out, 'latest.json'), `${JSON.stringify({ version, pub_date: new Date().toISOString(), platforms }, null, 2)}\n`);
} else if (windows) {
  console.warn('package: no TAURI_SIGNING_PRIVATE_KEY, so installed copies cannot update to this build');
}
console.log(`package: ${readdirSync(out).join(', ')} in ${out}`);
