#!/usr/bin/env node
/**
 * Writes what the release page and the summary say of a platform package:
 * the size of each program and of the package npm downloads, and how long the
 * build took.
 *
 *   node scripts/report-platform-sizes.mjs <package> <seconds> <file.json>
 */
import { existsSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';
import { platforms, programs } from './platform-package.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const [pkg, seconds, out] = process.argv.slice(2);
const target = platforms.find((t) => t.pkg === pkg);
if (!target || !out) {
  console.error('usage: node scripts/report-platform-sizes.mjs <package> <seconds> <file.json>');
  process.exit(2);
}
const files = programs.map((name) => [name, join(root, 'dist-platform', pkg, 'bin', name + target.ext)]);
const missing = files.find(([, file]) => !existsSync(file));
if (missing) {
  console.error(`report-platform-sizes: ${missing[1]} does not exist`);
  process.exit(1);
}
const report = {
  seconds: Number(seconds),
  programs: Object.fromEntries(files.map(([name, file]) => [name, statSync(file).size])),
  // npm packs with gzip too, one stream for the whole package.
  packed: gzipSync(Buffer.concat(files.map(([, file]) => readFileSync(file)))).length,
};
writeFileSync(out, JSON.stringify(report));
console.log(`${pkg}: ${JSON.stringify(report)}`);
