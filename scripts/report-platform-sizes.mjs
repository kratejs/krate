#!/usr/bin/env node
/**
 * Prints the size of every program of the generated platform packages, and of
 * the package npm downloads, as a Markdown table. Appends it to the GitHub step
 * summary when GITHUB_STEP_SUMMARY is set.
 *
 *   node scripts/report-platform-sizes.mjs
 */
import { appendFileSync, existsSync, readFileSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';
import { nativeShell, platforms, programs as common } from './platform-package.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const mib = (n) => (n / (1024 * 1024)).toFixed(1);

const programs = [...common, nativeShell.name];
const lines = [
  '### Platform packages (MiB)',
  '',
  `| package | ${programs.join(' | ')} | unpacked | packed (gzip) |`,
  `|---|${programs.map(() => '---|').join('')}---|---|`,
];
let found = 0;
for (const t of platforms) {
  const files = programs.map((n) => join(root, 'dist-platform', t.pkg, 'bin', n + t.ext));
  if (!files.some((f) => existsSync(f))) continue;
  found++;
  const sizes = files.map((f) => (existsSync(f) ? statSync(f).size : 0));
  // npm packs with gzip too, one stream for the whole package.
  const packed = gzipSync(Buffer.concat(files.filter((f) => existsSync(f)).map((f) => readFileSync(f)))).length;
  const total = sizes.reduce((a, n) => a + n, 0);
  lines.push(`| @krate/${t.pkg} | ${sizes.map((n) => (n ? mib(n) : '-')).join(' | ')} | ${mib(total)} | ${mib(packed)} |`);
}
if (found === 0) {
  console.error('report-platform-sizes: no dist-platform/ packages; run scripts/build-platform-packages.mjs first');
  process.exit(1);
}
const text = lines.join('\n') + '\n';
console.log(text);
if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, text + '\n');
