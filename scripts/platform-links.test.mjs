import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { neededGlibc } from './platform-links.mjs';
import { nativeShell, platformManifest, platforms, programs, programsOf, shells } from './platform-package.mjs';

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
  assert.ok(source.includes(`const NATIVE: &str = "${nativeShell}"`));
  for (const target of platforms) {
    const files = platformManifest(target, '1.0.0').publishConfig.executableFiles;
    assert.equal(files.includes(`./bin/${nativeShell}${target.ext}`), target.os === 'darwin');
    assert.equal(files.length, programsOf(target).length);
  }
  assert.ok(platforms.every((t) => /^(x86_64|aarch64)-/.test(t.rust)));
});
