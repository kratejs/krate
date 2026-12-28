/**
 * What a released program may ask of the machine it runs on. The machines that
 * build and test the packages have compilers installed, so a program that needs
 * more than a user has would pass every other check.
 */
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';

/** Ubuntu 22.04 and Debian 12 have this glibc or a later one. */
export const oldestGlibc = [2, 35];

/** The glibc versions a program cannot run without, from `readelf -V`. */
export function neededGlibc(readelf) {
  const found = [...readelf.matchAll(/Name: GLIBC_(\d+)\.(\d+)\S*\s+Flags: (\S+)/g)];
  return found.filter((m) => m[3] !== 'WEAK').map((m) => [Number(m[1]), Number(m[2])]);
}

const later = (a, b) => a[0] > b[0] || (a[0] === b[0] && a[1] > b[1]);

/** What is wrong with the links of a program, as sentences. */
export function linkProblems(file, target, { shell }) {
  if (target.os === 'win32') {
    const dll = /(?:vcruntime|msvcp)\d+[\w]*\.dll/i.exec(readFileSync(file).toString('latin1'));
    return dll ? [`${file} needs ${dll[0]}, which a fresh Windows does not have`] : [];
  }
  if (target.os !== 'linux') return [];
  const res = spawnSync('readelf', ['-W', '-V', '-l', '-d', file], { encoding: 'utf8', maxBuffer: 1 << 26 });
  if (res.error || res.status !== 0) {
    console.warn(`    readelf did not run; the libraries of ${file} are not checked`);
    return [];
  }
  const problems = [];
  const loader = /interpreter: ([^\]]+)\]/.exec(res.stdout)?.[1];
  if (target.musl) {
    if (shell && !loader?.includes('ld-musl-')) problems.push(`${file} is started by ${loader ?? 'nothing'}, so it cannot load the webview on musl`);
    if (/NEEDED.*libgcc_s/.test(res.stdout)) problems.push(`${file} needs libgcc_s, which Alpine does not always have`);
    return problems;
  }
  const newest = neededGlibc(res.stdout).reduce((a, b) => (later(b, a) ? b : a), [0, 0]);
  if (later(newest, oldestGlibc)) problems.push(`${file} needs glibc ${newest.join('.')}, later than ${oldestGlibc.join('.')}`);
  return problems;
}
