import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { neededGlibc } from './platform-links.mjs';
import { nativeShell, platforms, programs, programsOf, shells } from './platform-package.mjs';

test('a weak version is no need', () => {
  const said = `  0x01e0:   Name: GLIBC_2.39  Flags: WEAK  Version: 19
  0x01f0:   Name: GLIBC_2.34  Flags: none  Version: 18
  0x0200:   Name: GLIBC_2.2.5  Flags: none  Version: 3`;
  assert.deepEqual(neededGlibc(said), [[2, 34], [2, 2]]);
});

test('the shells are the ones krate looks for', () => {
  const source = readFileSync(new URL('../crates/krate-native/src/app/shell.rs', import.meta.url), 'utf8');
  const named = [...source.matchAll(/\((true|false), (true|false)\) => "(krate-shell[a-z-]*)"/g)];
  const wanted = named.map(([, ts, db, name]) => ({ name, features: [...(ts === 'true' ? ['typescript'] : []), ...(db === 'true' ? ['sqlite'] : [])] }));
  assert.deepEqual(wanted, shells);
  assert.equal(new Set(programs).size, 5);
  assert.equal(nativeShell.name, /const NATIVE: &str = "([a-z-]+)"/.exec(source)?.[1]);
  const manifest = readFileSync(new URL(`../crates/${nativeShell.crate}/Cargo.toml`, import.meta.url), 'utf8');
  assert.ok(manifest.includes(`name = "${nativeShell.name}"`));
  for (const t of platforms) assert.equal(programsOf(t).length, t.os === 'darwin' ? 6 : 5);
  assert.ok(platforms.every((t) => /^(x86_64|aarch64)-/.test(t.rust)));
});
