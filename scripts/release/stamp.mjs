/**
 * Writes a version into the workspace's Cargo.toml, which the binaries and installers take it
 * from. Only release builds do this and it is never committed: the tags are the record.
 *
 *   node scripts/release/stamp.mjs 1.2.3-beta.4
 */
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { parseVersion } from './versioning.mjs';

const version = process.argv[2] ?? '';
if (!parseVersion(version) || version.startsWith('v')) {
  console.error(`stamp: ${JSON.stringify(version)} is not a version`);
  process.exit(1);
}
const file = fileURLToPath(new URL('../../Cargo.toml', import.meta.url));
const text = readFileSync(file, 'utf8');
const line = /(\[workspace\.package\]\r?\nversion = )"[^"]*"/;
if (!line.test(text)) throw new Error('no version in [workspace.package]');
writeFileSync(file, text.replace(line, `$1"${version}"`));
console.log(`stamp: ${version}`);
